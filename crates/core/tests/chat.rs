use ragent_core::chat::{Chat, Provider, Update};
use serde_json::Value;
use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    thread,
    time::{Duration, Instant},
};

const OK: &str = "data: {\"choices\":[{\"delta\":{\"content\":\"你好\"}}]}\r\n\r\ndata: {\"choices\":[],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":2}}\n\ndata: [DONE]\n\n";

fn server(responses: Vec<&'static str>) -> (Chat, thread::JoinHandle<Vec<Value>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1/", listener.local_addr().unwrap());
    let chat =
        Chat::new(Provider::openai(&base, "test", Some("fixture".into()), true).unwrap()).unwrap();
    let handle = thread::spawn(move || {
        let mut requests = vec![];
        for body in responses {
            let (mut socket, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&socket);
            let mut length = 0;
            let mut auth = false;
            for line in reader.by_ref().lines() {
                let line = line.unwrap().to_lowercase();
                if line.is_empty() {
                    break;
                }
                if line.starts_with("post ") {
                    assert!(line.starts_with("post /v1/chat/completions "));
                }
                if let Some(n) = line.strip_prefix("content-length: ") {
                    length = n.parse().unwrap();
                }
                auth |= line == "authorization: bearer fixture";
            }
            assert!(auth);
            let mut data = vec![0; length];
            reader.read_exact(&mut data).unwrap();
            requests.push(serde_json::from_slice(&data).unwrap());
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
            for chunk in body.as_bytes().chunks(5) {
                socket.write_all(chunk).unwrap();
            }
        }
        requests
    });
    (chat, handle)
}

fn turn(chat: &mut Chat, input: &str) -> Result<String, String> {
    chat.start(input.into());
    let start = Instant::now();
    let mut reply = String::new();
    while start.elapsed() < Duration::from_secs(5) {
        match chat.poll() {
            Some(Update::Text(s)) => reply.push_str(&s),
            Some(Update::Done(usage)) => {
                let u = usage.unwrap();
                assert_eq!((u.prompt_tokens, u.completion_tokens), (7, 2));
                return Ok(reply);
            }
            Some(Update::Error(e)) => return Err(e),
            None => thread::sleep(Duration::from_millis(5)),
        }
    }
    panic!("timeout");
}
#[test]
fn stream_usage_context_and_reset() {
    let (mut chat, server) = server(vec![OK, OK, OK]);
    assert_eq!(turn(&mut chat, "one").unwrap(), "你好");
    turn(&mut chat, "two").unwrap();
    chat.reset();
    turn(&mut chat, "three").unwrap();
    let r = server.join().unwrap();
    assert_eq!(r[0]["stream_options"]["include_usage"], true);
    assert_eq!(r[1]["messages"][1]["content"], "你好");
    assert_eq!(r[1]["messages"][2]["content"], "two");
    assert_eq!(r[2]["messages"].as_array().unwrap().len(), 1);
}

#[test]
fn errors_do_not_commit_partial_turns() {
    let (mut chat, server) = server(vec![
        "data: invalid\n\n",
        "data: {\"choices\":[{\"delta\":{\"content\":\"cut\"}}]}\n\n",
        OK,
    ]);
    assert!(turn(&mut chat, "one").is_err());
    assert!(turn(&mut chat, "two").is_err());
    turn(&mut chat, "three").unwrap();
    let r = server.join().unwrap();
    assert_eq!(r[2]["messages"].as_array().unwrap().len(), 1);
}

#[test]
fn cancel_discards_buffered_updates() {
    let mut chat = Chat::new(Provider::Mock).unwrap();
    chat.start("one".into());
    thread::sleep(Duration::from_millis(90));
    chat.cancel();
    assert!(chat.poll().is_none());
}

#[test]
fn rejects_nonlocal_plain_http() {
    assert!(Provider::openai("http://example.com", "test", None, false).is_err());
}
