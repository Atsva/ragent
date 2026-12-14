//! Presentation of runtime state.
use ragent_core::State;

pub fn status(state: State) -> &'static str {
    match state {
        State::Idle => "就绪",
        State::Generating => "生成中",
    }
}

#[test]
fn status_tracks_runtime() {
    let mut state = State::default();
    assert_eq!(status(state), "就绪");
    state.handle(ragent_core::Command::Start);
    assert_eq!(status(state), "生成中");
}
