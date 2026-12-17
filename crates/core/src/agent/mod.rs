//! Offline-capable agent loop. Each turn has its own event stream.
use futures_util::FutureExt;
use std::panic::AssertUnwindSafe;
mod model;
mod tools;
pub use model::*;
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, oneshot};
pub use tools::{Definition, Output, Registry, Tool};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    Allow,
    Ask,
    Deny,
}
pub trait PermissionPolicy: Send + Sync + 'static {
    fn decide(&self, call: &Call) -> Permission;
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    Failed(String),
    Cancelled,
    Limit,
}
#[derive(Debug)]
pub enum Event {
    Delta(String),
    Usage(Usage),
    Generating,
    WaitingApproval(Call, oneshot::Sender<bool>),
    Executing(Call),
    Message(Message),
    Finished(Outcome),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetPhase {
    Normal,
    Converging { remaining: usize },
    Finalizing,
}

#[derive(Debug)]
pub struct Stream<'a> {
    pub budget: BudgetPhase,
    sender: &'a mpsc::Sender<Update>,
    turn: u64,
    step: usize,
}
impl Stream<'_> {
    async fn send(&self, event: Event) -> Result<(), String> {
        self.sender
            .send(Update {
                turn: self.turn,
                step: self.step,
                event,
            })
            .await
            .map_err(|_| "cancelled".into())
    }
    pub async fn text(&self, text: &str) -> Result<(), String> {
        self.send(Event::Delta(text.into())).await
    }
    pub async fn usage(&self, usage: Usage) -> Result<(), String> {
        self.send(Event::Usage(usage)).await
    }
}

#[derive(Debug)]
pub struct Update {
    pub turn: u64,
    pub step: usize,
    pub event: Event,
}
/// Execution facts are separate from the provider's message protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallStatus {
    NotStarted,
    /// Validation or authorization prevented execution.
    Rejected,
    /// Execution began, but no result was observed. Never assume rollback.
    Unconfirmed,
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallRecord {
    pub step: usize,
    pub id: String,
    pub status: CallStatus,
}

#[derive(Debug, Clone)]
pub struct Record {
    pub turn: u64,
    pub messages: Vec<Message>,
    pub calls: Vec<CallRecord>,
    pub outcome: Outcome,
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    Generating,
    WaitingApproval,
    Executing,
    Cancelling,
}
#[derive(Default)]
struct Session {
    phase: Phase,
    records: Vec<Record>,
    context: Vec<Message>,
}
struct Services<P, A> {
    provider: P,
    policy: A,
    tools: Registry,
    max_steps: usize,
}

pub struct AgentRuntime<P, A> {
    services: Arc<Services<P, A>>,
    session: Arc<Mutex<Session>>,
    turn: u64,
    cancel: Option<mpsc::Sender<()>>,
}
pub struct Turn {
    pub id: u64,
    pub events: mpsc::Receiver<Update>,
}
const QUEUE: usize = 16;
impl<P: Provider, A: PermissionPolicy> AgentRuntime<P, A> {
    pub fn new(provider: P, tools: Registry, policy: A, max_steps: usize) -> Self {
        Self {
            services: Arc::new(Services {
                provider,
                policy,
                tools,
                max_steps,
            }),
            session: Default::default(),
            turn: 0,
            cancel: None,
        }
    }
    pub fn reset(&mut self) {
        self.cancel.take();
        self.session = Default::default();
    }
    pub fn records(&self) -> Vec<Record> {
        self.session.lock().unwrap().records.clone()
    }
    pub(crate) fn tool_names(&self) -> Vec<&'static str> {
        self.services
            .tools
            .definitions()
            .iter()
            .map(|d| d.name)
            .collect()
    }
    // Avoid cloning file contents or records from previous turns.
    pub(crate) fn remaining_calls(
        &self,
        turn: u64,
        delivered: &std::collections::HashSet<(usize, String)>,
    ) -> Vec<(CallRecord, Call, Option<String>)> {
        let session = self.session.lock().unwrap();
        let Some(record) = session.records.last().filter(|r| r.turn == turn) else {
            return vec![];
        };
        record.undelivered(delivered)
    }
    pub fn phase(&self) -> Phase {
        self.session.lock().unwrap().phase
    }
    pub fn cancel(&self, id: u64) -> bool {
        let mut state = self.session.lock().unwrap();
        if state.phase != Phase::Cancelling
            && id == self.turn
            && self
                .cancel
                .as_ref()
                .is_some_and(|tx| tx.try_send(()).is_ok())
        {
            state.phase = Phase::Cancelling;
            true
        } else {
            false
        }
    }
    /// Requires a Tokio runtime. A busy session rejects concurrent submissions.
    pub fn start(&mut self, input: String) -> Result<Turn, &'static str> {
        if self.cancel.as_ref().is_some_and(|tx| !tx.is_closed()) {
            return Err("busy");
        }
        if input.trim().is_empty() {
            return Err("empty input");
        }
        self.turn += 1;
        let id = self.turn;
        let (tx, mut cancel) = mpsc::channel(1);
        self.cancel = Some(tx);
        let (sender, events) = mpsc::channel(QUEUE + 1);
        // Reserve terminal capacity before the first progress update.
        let terminal = sender.clone().try_reserve_owned().unwrap();
        let session = self.session.clone();
        session.lock().unwrap().phase = Phase::Generating;
        let mut runner = TurnRunner {
            session: session.clone(),
            services: self.services.clone(),
            sender,
            id,
            step: 0,
            calls: Vec::new(),
            history: session.lock().unwrap().context.clone(),
            messages: vec![Message::User(input)],
        };
        tokio::spawn(async move {
            let disconnect = runner.sender.clone();
            let outcome = tokio::select! {
                biased;
                _ = cancel.recv() => Outcome::Cancelled,
                _ = disconnect.closed() => Outcome::Cancelled,
                // Never resume a panicked runner. Only its records survive finalization.
                result = AssertUnwindSafe(runner.run()).catch_unwind() => match result {
                    Ok(result) => result.unwrap_or_else(Outcome::Failed),
                    Err(_) => Outcome::Failed("agent turn panicked".into()),
                },
            };
            let mut state = session.lock().unwrap();
            let outcome = if state.phase == Phase::Cancelling {
                Outcome::Cancelled
            } else {
                outcome
            };
            state.phase = Phase::Idle;
            if outcome == Outcome::Completed {
                state.context.extend(runner.messages.iter().cloned())
            }
            state.records.push(Record {
                turn: id,
                messages: runner.messages,
                calls: runner.calls,
                outcome: outcome.clone(),
            });
            cancel.close();
            terminal.send(Update {
                turn: id,
                step: runner.step,
                event: Event::Finished(outcome),
            });
        });
        Ok(Turn { id, events })
    }
}

struct TurnRunner<P, A> {
    session: Arc<Mutex<Session>>,
    services: Arc<Services<P, A>>,
    sender: mpsc::Sender<Update>,
    id: u64,
    step: usize,
    history: Vec<Message>,
    calls: Vec<CallRecord>,
    messages: Vec<Message>,
}
impl<P: Provider, A: PermissionPolicy> TurnRunner<P, A> {
    async fn emit(&self, event: Event) -> Result<(), String> {
        {
            let mut state = self.session.lock().unwrap();
            state.phase = match (&state.phase, &event) {
                (Phase::Cancelling, _) => return Err("cancelled".into()),
                (_, Event::Generating) => Phase::Generating,
                (_, Event::Executing(_)) => Phase::Executing,
                (_, Event::WaitingApproval(..)) => Phase::WaitingApproval,
                _ => state.phase,
            };
        }
        self.sender
            .send(Update {
                turn: self.id,
                step: self.step,
                event,
            })
            .await
            .map_err(|_| "receiver dropped".into())
    }
    async fn execute(&mut self, call: &Call, index: usize) -> Output {
        let (arguments, action) = self.services.tools.prepare(call).inspect_err(|_| {
            self.calls[index].status = CallStatus::Rejected;
        })?;
        let call = Call {
            arguments,
            ..call.clone()
        };
        let allowed = match self.services.policy.decide(&call) {
            Permission::Allow => true,
            Permission::Deny => false,
            Permission::Ask => {
                let (tx, rx) = oneshot::channel();
                self.emit(Event::WaitingApproval(call.clone(), tx)).await?;
                rx.await.unwrap_or(false)
            }
        };
        if !allowed {
            self.calls[index].status = CallStatus::Rejected;
            return Err("denied".into());
        }
        self.emit(Event::Executing(call.clone())).await?;
        tokio::task::yield_now().await;
        // Serialize the start decision with cancel(). Do not hold the lock across tool code.
        {
            let state = self.session.lock().unwrap();
            if state.phase == Phase::Cancelling {
                return Err("cancelled".into());
            }
            self.calls[index].status = CallStatus::Unconfirmed;
        }
        let result = action.await;
        self.calls[index].status = if result.is_ok() {
            CallStatus::Succeeded
        } else {
            CallStatus::Failed
        };
        result
    }
    async fn run(&mut self) -> Result<Outcome, String> {
        let services = self.services.clone();
        let definitions = services.tools.definitions();
        let mut copied = 0;
        while self.step < self.services.max_steps {
            self.step += 1;
            self.emit(Event::Generating).await?;
            self.history.extend(self.messages[copied..].iter().cloned());
            copied = self.messages.len();
            tokio::task::yield_now().await;
            // Count the current request. A plain chat has no exploration phase.
            let budget = match (definitions.is_empty(), services.max_steps - self.step + 1) {
                (false, 1) => BudgetPhase::Finalizing,
                (false, remaining @ 2..=3) => BudgetPhase::Converging { remaining },
                _ => BudgetPhase::Normal,
            };
            let finalizing = budget == BudgetPhase::Finalizing;
            let (text, calls) = self
                .services
                .provider
                .generate(
                    &self.history,
                    if finalizing { &[] } else { &definitions },
                    Stream {
                        budget,
                        sender: &self.sender,
                        turn: self.id,
                        step: self.step,
                    },
                )
                .await?
                .finish()?;
            // Register the entire batch before the first possible backpressure point.
            let base = self.calls.len();
            self.calls.extend(calls.iter().map(|call| CallRecord {
                step: self.step,
                id: call.id.clone(),
                status: CallStatus::NotStarted,
            }));
            let reply = Message::Assistant {
                text,
                calls: calls.clone(),
            };
            self.messages.push(reply.clone());
            self.emit(Event::Message(reply)).await?;
            if calls.is_empty() {
                return Ok(Outcome::Completed);
            }
            // A provider may return calls even without tool declarations.
            if finalizing {
                return Ok(Outcome::Limit);
            }
            for (offset, call) in calls.into_iter().enumerate() {
                let result = self.execute(&call, base + offset).await;
                let message = Message::Tool {
                    id: call.id,
                    result,
                };
                self.messages.push(message.clone());
                self.emit(Event::Message(message)).await?;
            }
        }
        Ok(Outcome::Limit)
    }
}

impl Record {
    fn undelivered(
        &self,
        delivered: &std::collections::HashSet<(usize, String)>,
    ) -> Vec<(CallRecord, Call, Option<String>)> {
        // A step has one assistant message followed by its tool results. The
        // result may be recorded even when cancellation interrupted delivery.
        let mut messages = self.messages.iter().peekable();
        let mut records = self.calls.iter();
        let mut missing = Vec::new();
        while let Some(message) = messages.next() {
            let Message::Assistant { calls, .. } = message else {
                continue;
            };
            for call in calls {
                let Some(fact) = records.next() else {
                    return missing;
                };
                debug_assert_eq!(fact.id, call.id);
                let error = match messages.peek() {
                    Some(Message::Tool { id, result }) if id == &call.id => {
                        let error = result.as_ref().err();
                        messages.next();
                        error
                    }
                    _ => None,
                };
                if !delivered.contains(&(fact.step, fact.id.clone())) {
                    let cause = match fact.status {
                        CallStatus::Failed | CallStatus::Rejected => error.cloned(),
                        _ => None,
                    };
                    missing.push((fact.clone(), call.clone(), cause));
                }
            }
        }
        missing
    }
}

#[cfg(test)]
mod recovery_tests {
    use super::*;
    #[test]
    fn errors_stay_with_their_step_when_ids_repeat() {
        let mut record = Record {
            turn: 1,
            messages: vec![],
            calls: vec![],
            outcome: Outcome::Cancelled,
        };
        for (i, status) in [
            CallStatus::Rejected,
            CallStatus::Failed,
            CallStatus::NotStarted,
        ]
        .into_iter()
        .enumerate()
        {
            let call = Call {
                id: "same".into(),
                ..Default::default()
            };
            record.calls.push(CallRecord {
                step: i + 1,
                id: call.id.clone(),
                status,
            });
            record.messages.push(Message::Assistant {
                text: String::new(),
                calls: vec![call],
            });
            record.messages.push(Message::Tool {
                id: "same".into(),
                result: Err(["invalid arguments", "cannot open", "cancelled"][i].into()),
            });
        }
        let missing = record.undelivered(&[(1, "same".into())].into());
        assert_eq!(missing.len(), 2);
        assert_eq!(missing[0].2.as_deref(), Some("cannot open"));
        assert!(missing[1].2.is_none());
    }
}
