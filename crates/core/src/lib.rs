//! Terminal-independent lifecycle of a single turn.

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum State {
    #[default]
    Idle,
    Generating,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    Start,
    Cancel,
    Finish,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Started,
    Cancelled,
    Finished,
}

impl State {
    /// Ignore commands that do not apply to the current state.
    pub fn handle(&mut self, command: Command) -> Option<Event> {
        let (next, event) = match (*self, command) {
            (Self::Idle, Command::Start) => (Self::Generating, Event::Started),
            (Self::Generating, Command::Cancel) => (Self::Idle, Event::Cancelled),
            (Self::Generating, Command::Finish) => (Self::Idle, Event::Finished),
            _ => return None,
        };
        *self = next;
        Some(event)
    }
}

#[test]
fn one_active_turn_at_a_time() {
    let mut state = State::default();
    assert_eq!(state.handle(Command::Cancel), None);
    assert_eq!(state.handle(Command::Start), Some(Event::Started));
    assert_eq!(state.handle(Command::Start), None);
    assert_eq!(state.handle(Command::Cancel), Some(Event::Cancelled));
    assert_eq!(state, State::Idle);
}

#[test]
fn completion_allows_another_turn() {
    let mut state = State::default();
    state.handle(Command::Start);
    assert_eq!(state.handle(Command::Finish), Some(Event::Finished));
    assert_eq!(state.handle(Command::Finish), None);
    assert_eq!(state.handle(Command::Start), Some(Event::Started));
}
/// Maximum effective line count per workspace read.
pub const READ_LIMIT: i64 = 200;

pub mod agent;
pub mod chat;
#[cfg(unix)]
mod workspace;
#[cfg(unix)]
pub use workspace::edit;
