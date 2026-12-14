//! One channel per turn. Dropping the receiver isolates cancelled requests.
use eventsource_stream::Eventsource;
use futures_util::StreamExt;
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};
use tokio::{
    runtime::Runtime,
    sync::mpsc::{self, Sender},
    task::JoinHandle,
};

#[derive(Clone, Serialize)]
struct Message {
    role: &'static str,
    content: String,
}
#[derive(Clone, Copy, Deserialize)]
pub struct Usage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}
pub enum Update {
    Text(String),
    Done(Option<Usage>),
    Error(String),
}

pub struct OpenAi {
    client: Client,
    endpoint: Url,
    model: String,
    key: Option<String>,
    include_usage: bool,
}
pub enum Provider {
    Mock,
    OpenAi(Box<OpenAi>),
}

impl Provider {
    pub fn openai(
        base: &str,
        model: &str,
        key: Option<String>,
        include_usage: bool,
    ) -> Result<Self, String> {
        let endpoint = Url::parse(&format!("{}/chat/completions", base.trim_end_matches('/')))
            .map_err(|_| "Invalid base_url")?;
        let local = matches!(
            endpoint.host_str(),
            Some("localhost" | "127.0.0.1" | "[::1]")
        );
        if !(endpoint.scheme() == "https" || local && endpoint.scheme() == "http")
            || endpoint.query().is_some()
            || endpoint.fragment().is_some()
            || !endpoint.username().is_empty()
            || endpoint.password().is_some()
        {
            return Err(
                "Use HTTPS or loopback HTTP without embedded credentials, query or fragment".into(),
            );
        }
        let client = Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(90))
            .build()
            .map_err(|_| "Cannot initialize HTTP client")?;
        Ok(Self::OpenAi(Box::new(OpenAi {
            client,
            endpoint,
            model: model.into(),
            key,
            include_usage,
        })))
    }

    async fn stream(
        &self,
        messages: Vec<Message>,
        tx: &Sender<Update>,
    ) -> Result<Option<Usage>, String> {
        let Self::OpenAi(api) = self else {
            for c in "This is a simulated reply. Try typing your next message while I stream, or press Esc to interrupt.\n你好，输入中文也可以。".chars(){
 tokio::time::sleep(Duration::from_millis(35)).await;
 tx.send(Update::Text(c.to_string())).await.map_err(|_|"Cancelled")?;
 }
            return Ok(None);
        };
        let mut body = json!({"model":api.model,"messages":messages,"stream":true});
        if api.include_usage {
            body["stream_options"] = json!({"include_usage":true});
        }
        let mut req = api.client.post(api.endpoint.clone()).json(&body);
        if let Some(key) = &api.key {
            req = req.bearer_auth(key);
        }
        let response = req.send().await.map_err(|e| {
            if e.is_timeout() {
                "Request timed out"
            } else {
                "Request failed. Check endpoint and network"
            }
        })?;
        if response.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Err(if api.key.is_some() {
                "HTTP 401 Unauthorized · Key sent. Check provider, key and access permissions"
            } else {
                "HTTP 401 Unauthorized · No key sent. Set api_key or api_key_env"
            }
            .into());
        }
        if !response.status().is_success() {
            return Err(format!("HTTP {}", response.status()));
        }
        let mut events = response.bytes_stream().eventsource();
        let mut usage = None;
        let mut received = false;
        let mut finish = None;
        while let Some(event) = events.next().await {
            let data = event.map_err(|_| "Stream interrupted or invalid SSE")?.data;
            if data.trim() == "[DONE]" {
                if !received {
                    return Err("Model returned no text".into());
                }
                if let Some(reason) = finish
                    && reason != "stop"
                {
                    return Err(format!("Incomplete reply ({reason})"));
                }
                return Ok(usage);
            }
            if data.trim().is_empty() {
                continue;
            }
            let chunk: Value =
                serde_json::from_str(&data).map_err(|_| "Invalid JSON in model stream")?;
            if !chunk["error"].is_null() {
                return Err("Provider reported a stream error".into());
            }
            if let Ok(u) = serde_json::from_value::<Usage>(chunk["usage"].clone()) {
                usage = Some(u);
            }
            let choice = &chunk["choices"][0];
            if let Some(reason) = choice["finish_reason"].as_str() {
                finish = Some(reason.to_owned());
            }
            if let Some(delta) = choice["delta"]["content"]
                .as_str()
                .filter(|s| !s.is_empty())
            {
                received = true;
                tx.send(Update::Text(delta.into()))
                    .await
                    .map_err(|_| "Cancelled")?;
            }
        }
        Err("Stream ended before [DONE]".into())
    }
}

struct Turn {
    task: JoinHandle<()>,
    rx: mpsc::Receiver<Update>,
    input: String,
    reply: String,
}
impl Drop for Turn {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub struct Chat {
    active: Option<Turn>,
    context: Vec<Message>,
    provider: Arc<Provider>,
    runtime: Runtime,
}
impl Chat {
    pub fn new(provider: Provider) -> std::io::Result<Self> {
        Ok(Self {
            active: None,
            context: vec![],
            provider: Arc::new(provider),
            runtime: tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()?,
        })
    }
    pub fn cancel(&mut self) {
        self.active = None;
    }
    pub fn reset(&mut self) {
        self.cancel();
        self.context.clear();
    }
    pub fn start(&mut self, input: String) {
        self.cancel();
        let mut messages = self.context.clone();
        messages.push(Message {
            role: "user",
            content: input.clone(),
        });
        let (tx, rx) = mpsc::channel(128);
        let provider = self.provider.clone();
        let task = self.runtime.spawn(async move {
            let result = provider.stream(messages, &tx).await;
            let _ = tx
                .send(match result {
                    Ok(u) => Update::Done(u),
                    Err(e) => Update::Error(e),
                })
                .await;
        });
        self.active = Some(Turn {
            task,
            rx,
            input,
            reply: String::new(),
        });
    }
    pub fn poll(&mut self) -> Option<Update> {
        let turn = self.active.as_mut()?;
        let update = match turn.rx.try_recv() {
            Ok(u) => u,
            Err(mpsc::error::TryRecvError::Empty) => return None,
            Err(_) => Update::Error("Provider stopped unexpectedly".into()),
        };
        match &update {
            Update::Text(s) => turn.reply.push_str(s),
            Update::Done(_) => {
                self.context.push(Message {
                    role: "user",
                    content: std::mem::take(&mut turn.input),
                });
                self.context.push(Message {
                    role: "assistant",
                    content: std::mem::take(&mut turn.reply),
                });
                self.cancel();
            }
            Update::Error(_) => self.cancel(),
        }
        Some(update)
    }
}
