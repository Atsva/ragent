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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    Started,
    Cancelled,
}

impl State {
    /// Ignore commands that do not apply to the current state.
    pub fn handle(&mut self, command: Command) -> Option<Event> {
        let (next, event) = match (*self, command) {
            (Self::Idle, Command::Start) => (Self::Generating, Event::Started),
            (Self::Generating, Command::Cancel) => (Self::Idle, Event::Cancelled),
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
