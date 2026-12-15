use super::{Definition, Output};
use std::{
    collections::{BTreeMap, HashSet},
    future::Future,
};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Call {
    pub id: String,
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    System(String),
    User(String),
    Assistant { text: String, calls: Vec<Call> },
    Tool { id: String, result: Output },
}

#[derive(Debug, Clone, Copy, serde::Deserialize, Default)]
pub struct Usage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
}

pub trait Provider: Send + Sync + 'static {
    fn generate(
        &self,
        messages: &[Message],
        tools: &[&Definition],
        stream: super::Stream<'_>,
    ) -> impl Future<Output = Result<Response, String>> + Send;
}

/// Only return this buffer from generate after a complete response.
#[derive(Default)]
pub struct Response {
    pub text: String,
    calls: BTreeMap<usize, Call>,
}

impl Response {
    pub fn fragment(
        &mut self,
        index: usize,
        id: Option<&str>,
        name: &str,
        args: &str,
    ) -> Result<(), String> {
        let call = self.calls.entry(index).or_default();
        if let Some(id) = id {
            if id.trim().is_empty() || (!call.id.is_empty() && call.id != id) {
                return Err("invalid call id".into());
            }
            call.id = id.to_owned();
        }
        call.name.push_str(name);
        call.arguments.push_str(args);
        Ok(())
    }

    pub(crate) fn finish(self) -> Result<(String, Vec<Call>), String> {
        if self.calls.is_empty() && self.text.trim().is_empty() {
            return Err("empty response".into());
        }
        let mut ids = HashSet::new();
        for (index, (key, call)) in self.calls.iter().enumerate() {
            if index != *key
                || call.id.is_empty()
                || !ids.insert(&call.id)
                || call.name.trim().is_empty()
            {
                return Err("invalid tool call batch".into());
            }
        }
        Ok((self.text, self.calls.into_values().collect()))
    }
}
