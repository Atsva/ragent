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
    fixture(responses, |p| Chat::new(p).unwrap())
}

fn fixture(
    responses: Vec<&'static str>,
    make: impl FnOnce(Provider) -> Chat,
) -> (Chat, thread::JoinHandle<Vec<Value>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}/v1/", listener.local_addr().unwrap());
    let chat = make(Provider::openai(&base, "test", Some("fixture".into()), true).unwrap());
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
    run(chat, input, (7, 2))
}
fn run(chat: &mut Chat, input: &str, tokens: (u64, u64)) -> Result<String, String> {
    chat.start(input.into());
    let start = Instant::now();
    let mut reply = String::new();
    while start.elapsed() < Duration::from_secs(5) {
        match chat.poll() {
            Some(Update::Text(s)) => reply.push_str(&s),
            Some(Update::Done(usage)) => {
                let u = usage.unwrap();
                assert_eq!((u.prompt_tokens, u.completion_tokens), tokens);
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
    assert!(r[0].get("tools").is_none());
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
    assert!(chat.cancel());
    assert!(chat.poll().is_none());
}

#[test]
fn rejects_nonlocal_plain_http() {
    assert!(Provider::openai("http://example.com", "test", None, false).is_err());
}

#[cfg(unix)]
#[test]
fn readonly_stream_pairs_interleaved_calls_and_sums_usage() {
    const TOOLS: &str = r#"data: {"choices":[{"delta":{"content":"检查","tool_calls":[{"index":1,"id":"b","function":{"name":"read_file","arguments":"{\"path\":\"./"}},{"index":0,"id":"a","function":{"name":"list_dir","arguments":"{"}}]}}]}

data: {"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"}"}},{"index":1,"function":{"arguments":"demo.rs\",\"start_line\":2,\"limit\":1}"}}]},"finish_reason":"tool_calls"}]}

data: {"choices":[],"usage":{"prompt_tokens":8,"completion_tokens":3}}

data: [DONE]

"#;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("demo.rs"), "first\n示例\nlast").unwrap();
    let (mut chat, server) = fixture(vec![TOOLS, OK, OK], |p| {
        Chat::read_only(p, dir.path()).unwrap()
    });
    let text = run(&mut chat, "check", (15, 5)).unwrap();
    assert_eq!(text, "检查\n· list_dir .\n\n· read_file demo.rs\n你好");
    turn(&mut chat, "more").unwrap();
    let requests = server.join().unwrap();
    assert_eq!(requests[0]["tools"][1]["function"]["name"], "read_file");
    let m = &requests[1]["messages"];
    assert_eq!(m[2]["tool_calls"][0]["id"], "a");
    assert_eq!(m[3]["tool_call_id"], "a");
    assert_eq!(m[3]["content"], "demo.rs");
    assert_eq!(m[4]["tool_call_id"], "b");
    assert_eq!(m[4]["content"], "2: 示例\n[truncated] next start_line=3");
    assert_eq!(requests[2]["messages"][5]["content"], "你好");
}

#[cfg(unix)]
#[test]
fn truncated_call_never_reaches_next_request() {
    let partial = r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a","function":{"name":"list_dir","arguments":"{}"}}]},"finish_reason":"tool_calls"}]}

"#;
    let dir = tempfile::tempdir().unwrap();
    let (mut chat, server) = fixture(vec![partial, OK], |p| {
        Chat::read_only(p, dir.path()).unwrap()
    });
    assert!(turn(&mut chat, "fail").is_err());
    turn(&mut chat, "retry").unwrap();
    assert_eq!(
        server.join().unwrap()[1]["messages"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[cfg(unix)]
#[test]
fn missing_step_usage_hides_partial_totals() {
    let call = r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a","function":{"name":"list_dir","arguments":"{}"}}]},"finish_reason":"tool_calls"}]}

data: [DONE]

"#;
    let dir = tempfile::tempdir().unwrap();
    let (mut chat, server) = fixture(vec![call, OK], |p| Chat::read_only(p, dir.path()).unwrap());
    chat.start("test".into());
    let start = Instant::now();
    loop {
        assert!(start.elapsed() < Duration::from_secs(5));
        match chat.poll() {
            Some(Update::Done(usage)) => {
                assert!(usage.is_none());
                break;
            }
            Some(Update::Error(e)) => panic!("{e}"),
            _ => thread::sleep(Duration::from_millis(5)),
        }
    }
    server.join().unwrap();
}

#[test]
fn completed_turn_survives_cancel_before_first_poll() {
    let (mut chat, server) = server(vec![OK, OK]);
    chat.start("first".into());
    let start = Instant::now();
    while chat.phase() != ragent_core::agent::Phase::Idle {
        assert!(start.elapsed() < Duration::from_secs(5));
        thread::yield_now();
    }
    assert!(!chat.cancel());
    assert!(matches!(chat.poll(), Some(Update::Text(s)) if s=="你好"));
    assert!(
        matches!(chat.poll(), Some(Update::Done(Some(u))) if u.prompt_tokens==7 && u.completion_tokens==2)
    );
    assert!(chat.poll().is_none());
    turn(&mut chat, "next").unwrap();
    let requests = server.join().unwrap();
    assert_eq!(requests[1]["messages"][1]["content"], "你好");
}

#[cfg(unix)]
#[test]
fn read_ranges_match_schema_and_report_errors_by_file() {
    let calls = r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a","function":{"name":"read_file","arguments":"{\"path\":\"first.rs\",\"start_line\":0}"}},{"index":1,"id":"b","function":{"name":"read_file","arguments":"{\"path\":\"second.rs\",\"limit\":-1}"}},{"index":2,"id":"c","function":{"name":"read_file","arguments":"{\"path\":\"third.rs\",\"limit\":201}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":1,"completion_tokens":1}}

data: [DONE]

"#;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("third.rs"), "x\n".repeat(201)).unwrap();
    let (mut chat, server) = fixture(vec![calls, OK], |p| {
        Chat::read_only_with_budget(p, dir.path(), 2.try_into().unwrap()).unwrap()
    });
    let text = run(&mut chat, "check", (8, 3)).unwrap();
    assert!(text.contains("read_file first.rs — start_line=0"));
    assert!(text.contains("read_file second.rs — limit=-1"));
    assert!(text.contains("read_file third.rs (limit=201 capped at 200 lines)"));
    let requests = server.join().unwrap();
    let props = &requests[0]["tools"][1]["function"]["parameters"]["properties"];
    assert_eq!(props["start_line"]["minimum"].as_f64(), Some(1.0));
    assert_eq!(props["limit"]["minimum"].as_f64(), Some(1.0));
    assert_eq!(props["limit"]["maximum"].as_f64(), Some(200.0));
    let m = &requests[1]["messages"];
    assert!(
        m[0]["content"]
            .as_str()
            .unwrap()
            .contains("1 successful, 2 errors or rejections")
    );
    assert!(m[3]["content"].as_str().unwrap().contains("start_line=0"));
    assert!(
        m[4]["content"]
            .as_str()
            .unwrap()
            .contains("limit=-1 must be in 1..=200")
    );
    let result = m[5]["content"].as_str().unwrap();
    assert!(result.starts_with("[limit=201 capped at 200 lines]"));
    assert!(result.ends_with("200: x\n[truncated] next start_line=201"));
}

#[cfg(unix)]
const TOOL_STEP: &str = r#"data: {"choices":[{"delta":{"tool_calls":[{"index":0,"id":"a","function":{"name":"list_dir","arguments":"{}"}}]},"finish_reason":"tool_calls"}],"usage":{"prompt_tokens":1,"completion_tokens":1}}

data: [DONE]

"#;

#[cfg(unix)]
#[test]
fn budget_reserves_last_request_and_does_not_leak_instructions() {
    let dir = tempfile::tempdir().unwrap();
    let (mut chat, server) = fixture(vec![TOOL_STEP, TOOL_STEP, TOOL_STEP, OK, OK], |p| {
        Chat::read_only_with_budget(p, dir.path(), 4.try_into().unwrap()).unwrap()
    });
    let text = run(&mut chat, "explore", (10, 5)).unwrap();
    assert_eq!(text.matches("list_dir").count(), 3);
    assert!(text.ends_with("你好"));
    turn(&mut chat, "early answer").unwrap();
    let r = server.join().unwrap();
    for (i, req) in r.iter().enumerate() {
        assert_eq!(req.get("tools").is_none(), i == 3);
        let messages = req["messages"].as_array().unwrap();
        assert_eq!(messages.iter().filter(|m| m["role"] == "system").count(), 1);
    }
    let instruction = |i: usize| r[i]["messages"][0]["content"].as_str().unwrap();
    assert!(instruction(1).contains("3 requests remain"));
    assert!(instruction(2).contains("2 requests remain"));
    assert!(instruction(3).contains("Final request"));
    assert_eq!(r[3]["messages"][7]["role"], "tool");
    assert_eq!(instruction(4), instruction(0));
}

#[cfg(unix)]
#[test]
fn final_request_rejects_tools_and_keeps_next_turn_clean() {
    let dir = tempfile::tempdir().unwrap();
    let (mut chat, server) = fixture(vec![TOOL_STEP, OK], |p| {
        Chat::read_only_with_budget(p, dir.path(), 1.try_into().unwrap()).unwrap()
    });
    assert!(
        turn(&mut chat, "try")
            .unwrap_err()
            .contains("Step limit reached (1)")
    );
    assert_eq!(turn(&mut chat, "retry").unwrap(), "你好");
    for req in server.join().unwrap() {
        assert!(req.get("tools").is_none());
        assert_eq!(req["messages"].as_array().unwrap().len(), 2);
    }
}

#[cfg(unix)]
#[test]
fn final_answer_counts_only_current_turn_results() {
    let dir = tempfile::tempdir().unwrap();
    let mut responses = vec![TOOL_STEP; 15];
    responses.push(OK);
    responses.extend([TOOL_STEP; 15]);
    responses.push(OK);
    let (mut chat, server) = fixture(responses, |p| Chat::read_only(p, dir.path()).unwrap());
    for input in ["read 17 times", "repeat"] {
        run(&mut chat, input, (22, 17)).unwrap();
    }
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 32);
    for batch in requests.as_chunks::<16>().0 {
        let last = &batch[15];
        assert!(last.get("tools").is_none());
        let prompt = last["messages"][0]["content"].as_str().unwrap();
        assert!(prompt.contains("15 successful, 0 errors"));
        assert!(prompt.contains("matching tool results"));
        assert!(prompt.contains("unfinished due to the step budget"));
    }
}
