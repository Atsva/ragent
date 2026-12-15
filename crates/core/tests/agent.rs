use ragent_core::agent::*;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::time::timeout;

#[derive(serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(deny_unknown_fields)]
struct Args {
    a: i32,
    b: i32,
}
#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<i32>>>);
struct Add(&'static str, Log);
impl Tool for Add {
    type Args = Args;
    fn name(&self) -> &'static str {
        self.0
    }
    fn description(&self) -> &'static str {
        "Add two integers"
    }
    async fn run(&self, args: Args) -> Output {
        self.1.0.lock().unwrap().push(args.a);
        match args.a {
            -1 => Err("failed".into()),
            -2 => std::future::pending().await,
            _ => Ok((i64::from(args.a) + i64::from(args.b)).to_string()),
        }
    }
}
struct Policy;
impl PermissionPolicy for Policy {
    fn decide(&self, c: &Call) -> Permission {
        match c.name.as_str() {
            "ask" => Permission::Ask,
            "deny" => Permission::Deny,
            _ => Permission::Allow,
        }
    }
}
struct Script;
impl Provider for Script {
    async fn generate(
        &self,
        m: &[Message],
        tools: &[&Definition],
        stream: Stream<'_>,
    ) -> Result<Response, String> {
        if stream.budget == BudgetPhase::Finalizing {
            assert!(tools.is_empty())
        } else {
            assert_eq!(
                tools.iter().map(|d| d.name).collect::<Vec<_>>(),
                ["add", "ask", "deny"]
            );
            assert_eq!(tools[0].parameters["properties"]["a"]["type"], "integer");
        }
        let mut r = Response::default();
        match m.last().unwrap() {
            Message::User(s) => match s.as_str() {
                "chat" => {
                    assert_eq!(m.len(), 1);
                    r.text = "ok".into()
                }
                "panic" => panic!("provider panic"),
                "cancel_batch" => {
                    for (id, a) in [2, -2, 4].into_iter().enumerate() {
                        r.fragment(
                            id,
                            Some(&format!("c{id}")),
                            "add",
                            &format!(r#"{{"a":{a},"b":3}}"#),
                        )?;
                    }
                }
                "hang" => std::future::pending().await,
                "many" => {
                    for i in 0..30 {
                        r.fragment(i, Some(&format!("c{i}")), "add", r#"{"a":2,"b":3}"#)?
                    }
                }
                "bad" => {
                    r.fragment(0, Some("x"), "add", r#"{"a":2,"b":3}"#)?;
                    r.fragment(1, Some("x"), "add", "{}")?
                }
                "missing" => r.fragment(0, None, "add", "{}")?,
                "mixed" => {
                    for (i, name) in ["add", "unknown", "deny", "add", "add"].iter().enumerate() {
                        let args = match i {
                            0 => "{}",
                            3 => r#"{"a":-1,"b":1}"#,
                            _ => r#"{"a":4,"b":1}"#,
                        };
                        r.fragment(i, Some(&i.to_string()), name, args)?;
                    }
                }
                "split" => {
                    for i in [1, 0] {
                        r.fragment(i, Some(&i.to_string()), "a", r#"{"a":"#)?
                    }
                    for i in [0, 1] {
                        r.fragment(i, None, "dd", &format!("{i},\"b\":3}}"))?
                    }
                }
                _ => r.fragment(
                    0,
                    Some("c1"),
                    if s == "ask" { "ask" } else { "add" },
                    if s == "slow" {
                        r#"{"a":-2,"b":3}"#
                    } else {
                        r#"{"a":2,"b":3}"#
                    },
                )?,
            },
            Message::Tool { .. } => {
                if m[0] == Message::User("计算 2 + 3".into()) {
                    assert!(
                        matches!(m,[_,Message::Assistant{calls,..},Message::Tool{id,result:Ok(v)}] if calls.len()==1 && calls[0].id=="c1" && id=="c1" && v=="5")
                    );
                }
                r.text = "结果是 5".into()
            }
            _ => panic!(),
        }
        Ok(r)
    }
}
fn setup(limit: usize) -> (AgentRuntime<Script, Policy>, Log) {
    let log = Log::default();
    let mut tools = Registry::default();
    for name in ["deny", "ask", "add"] {
        tools.register(Add(name, log.clone())).unwrap()
    }
    assert!(tools.register(Add("add", Log::default())).is_err());
    (AgentRuntime::new(Script, tools, Policy, limit), log)
}
async fn drain(mut t: Turn) -> (Vec<Event>, Outcome) {
    timeout(Duration::from_secs(2), async {
        let mut events = vec![];
        while let Some(u) = t.events.recv().await {
            assert_eq!(u.turn, t.id);
            if let Event::Finished(o) = u.event {
                assert!(t.events.recv().await.is_none());
                return (events, o);
            }
            events.push(u.event)
        }
        panic!("missing terminal event")
    })
    .await
    .unwrap()
}
#[tokio::test]
async fn add_round_trip() {
    let (mut rt, log) = setup(2);
    let turn = rt.start("计算 2 + 3".into()).unwrap();
    assert!(rt.start("busy".into()).is_err());
    let (events, o) = drain(turn).await;
    assert_eq!(o, Outcome::Completed);
    assert!(
        matches!(&events[..],[Event::Generating,Event::Message(_),Event::Executing(_),Event::Message(Message::Tool{..}),Event::Generating,Event::Message(Message::Assistant{text,..})] if text=="结果是 5")
    );
    assert_eq!(*log.0.lock().unwrap(), [2]);
    assert_eq!(rt.records()[0].messages.len(), 4);
}
#[tokio::test]
async fn serial_batches() {
    for (input, expected) in [("mixed", vec![-1, 4]), ("split", vec![0, 1])] {
        let (mut rt, log) = setup(2);
        let (events, o) = drain(rt.start(input.into()).unwrap()).await;
        assert_eq!(o, Outcome::Completed);
        assert_eq!(*log.0.lock().unwrap(), expected);
        if input == "mixed" {
            use CallStatus::*;
            assert_eq!(
                rt.records()[0]
                    .calls
                    .iter()
                    .map(|c| c.status)
                    .collect::<Vec<_>>(),
                [Rejected, Rejected, Rejected, Failed, Succeeded]
            );
        }
        let results = events
            .into_iter()
            .filter_map(|e| match e {
                Event::Message(Message::Tool { id, result }) => Some((id, result)),
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(results.len(), if input == "mixed" { 5 } else { 2 });
        for (i, (id, r)) in results.iter().enumerate() {
            assert_eq!(id, &i.to_string());
            assert_eq!(r.is_err(), input == "mixed" && i < 4)
        }
    }
}
#[tokio::test]
async fn protocol_and_budget() {
    for input in ["bad", "missing", "limit"] {
        let (mut rt, log) = setup(1);
        let (_, o) = drain(rt.start(input.into()).unwrap()).await;
        if input == "limit" {
            assert_eq!(o, Outcome::Limit);
            assert!(log.0.lock().unwrap().is_empty());
            assert_eq!(rt.records()[0].calls[0].status, CallStatus::NotStarted);
        } else {
            assert!(matches!(o, Outcome::Failed(_)));
            assert!(log.0.lock().unwrap().is_empty())
        }
        assert_eq!(
            drain(rt.start("chat".into()).unwrap()).await.1,
            Outcome::Completed
        );
    }
}
async fn approval(t: &mut Turn) -> tokio::sync::oneshot::Sender<bool> {
    loop {
        if let Event::WaitingApproval(c, tx) = t.events.recv().await.unwrap().event {
            assert_eq!(c.name, "ask");
            return tx;
        }
    }
}
#[tokio::test]
async fn approve_or_reject() {
    for allow in [true, false] {
        let (mut rt, log) = setup(2);
        let mut turn = rt.start("ask".into()).unwrap();
        approval(&mut turn).await.send(allow).unwrap();
        assert_eq!(drain(turn).await.1, Outcome::Completed);
        assert_eq!(log.0.lock().unwrap().len(), usize::from(allow));
    }
}
#[tokio::test]
async fn cancellation_isolated() {
    for input in ["hang", "ask", "slow", "many"] {
        let (mut rt, log) = setup(2);
        let mut turn = rt.start(input.into()).unwrap();
        let late = timeout(Duration::from_secs(2), async {
            if input == "ask" {
                return Some(approval(&mut turn).await);
            }
            while match input {
                "hang" => turn.events.is_empty(),
                "slow" => log.0.lock().unwrap().is_empty(),
                _ => turn.events.capacity() != 0,
            } {
                tokio::task::yield_now().await
            }
            None
        })
        .await
        .unwrap();
        let n = log.0.lock().unwrap().len();
        assert!(rt.cancel(turn.id));
        assert!(!rt.cancel(turn.id));
        timeout(Duration::from_secs(2), async {
            while rt.phase() != Phase::Idle {
                tokio::task::yield_now().await
            }
        })
        .await
        .unwrap();
        if input == "ask" {
            assert_eq!(rt.records()[0].calls[0].status, CallStatus::NotStarted);
        }
        let next = rt.start("chat".into()).unwrap();
        assert!(!rt.cancel(turn.id));
        if let Some(tx) = late {
            assert!(tx.send(true).is_err())
        }
        assert_eq!(drain(turn).await.1, Outcome::Cancelled);
        assert_eq!(drain(next).await.1, Outcome::Completed);
        assert_eq!(log.0.lock().unwrap().len(), n);
    }
}

#[tokio::test]
async fn incomplete_stream_never_executes_or_enters_context() {
    struct Partial;
    impl Provider for Partial {
        async fn generate(
            &self,
            m: &[Message],
            _: &[&Definition],
            _: Stream<'_>,
        ) -> Result<Response, String> {
            let mut r = Response::default();
            assert_eq!(m.len(), 1);
            r.fragment(0, Some("x"), "add", r#"{"a":2,"#)?;
            Err("stream interrupted".into())
        }
    }
    let log = Log::default();
    let mut tools = Registry::default();
    tools.register(Add("add", log.clone())).unwrap();
    let mut rt = AgentRuntime::new(Partial, tools, Policy, 2);
    for _ in 0..2 {
        assert_eq!(
            drain(rt.start("partial".into()).unwrap()).await.1,
            Outcome::Failed("stream interrupted".into())
        );
    }
    assert!(log.0.lock().unwrap().is_empty());
}

#[tokio::test]
async fn provider_panic_finishes_once_and_allows_retry() {
    let (mut rt, _) = setup(2);
    let (events, outcome) = drain(rt.start("panic".into()).unwrap()).await;
    assert!(matches!(events.as_slice(), [Event::Generating]));
    assert!(matches!(outcome, Outcome::Failed(_)));
    assert_eq!(rt.phase(), Phase::Idle);
    let records = rt.records();
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].outcome, outcome);
    assert_eq!(
        drain(rt.start("chat".into()).unwrap()).await.1,
        Outcome::Completed
    );
}

#[tokio::test]
async fn cancellation_preserves_each_call_in_a_batch() {
    let (mut rt, log) = setup(2);
    let turn = rt.start("cancel_batch".into()).unwrap();
    timeout(Duration::from_secs(2), async {
        while log.0.lock().unwrap().len() < 2 {
            tokio::task::yield_now().await
        }
    })
    .await
    .unwrap();
    assert!(rt.cancel(turn.id));
    assert_eq!(drain(turn).await.1, Outcome::Cancelled);
    assert_eq!(*log.0.lock().unwrap(), [2, -2]);
    let records = rt.records();
    let calls: Vec<_> = records[0]
        .calls
        .iter()
        .map(|c| (c.step, c.id.as_str(), c.status))
        .collect();
    assert_eq!(
        calls,
        [
            (1, "c0", CallStatus::Succeeded),
            (1, "c1", CallStatus::Unconfirmed),
            (1, "c2", CallStatus::NotStarted)
        ]
    );
    // Script checks that the next request contains only its new user message.
    assert_eq!(
        drain(rt.start("chat".into()).unwrap()).await.1,
        Outcome::Completed
    );
}

#[tokio::test]
async fn cancel_during_final_answer_preserves_prior_tool_facts() {
    struct Paused;
    impl Provider for Paused {
        async fn generate(
            &self,
            _: &[Message],
            tools: &[&Definition],
            stream: Stream<'_>,
        ) -> Result<Response, String> {
            if stream.budget == BudgetPhase::Finalizing {
                assert!(tools.is_empty());
                stream.text("partial").await?;
                return std::future::pending().await;
            }
            let mut r = Response::default();
            r.fragment(0, Some("a"), "add", r#"{"a":2,"b":3}"#)?;
            Ok(r)
        }
    }
    let mut tools = Registry::default();
    tools.register(Add("add", Log::default())).unwrap();
    let mut rt = AgentRuntime::new(Paused, tools, Policy, 2);
    let mut t = rt.start("go".into()).unwrap();
    timeout(Duration::from_secs(2), async {
        loop {
            let update = t.events.recv().await.unwrap();
            if matches!(update.event, Event::Delta(_)) {
                assert_eq!(update.step, 2);
                break;
            }
        }
    })
    .await
    .unwrap();
    assert!(rt.cancel(t.id));
    assert_eq!(drain(t).await.1, Outcome::Cancelled);
    assert_eq!(rt.records()[0].calls[0].status, CallStatus::Succeeded);
    assert_eq!(rt.phase(), Phase::Idle);
}
