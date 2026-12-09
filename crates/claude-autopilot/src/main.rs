//! The `claude-autopilot` binary: command line and I/O around `claude-autopilot-core`.

fn main() {
    let name = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "world".to_owned());
    println!("{}", claude_autopilot_core::greeting(&name));
}
