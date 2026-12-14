fn main() {
    let state = ragent_core::State::default();
    println!(
        "ragent {} · {}",
        env!("CARGO_PKG_VERSION"),
        ragent_tui::status(state)
    );
}
