//! The public greeting API, as a caller sees it.

#[test]
fn greeting_is_stable() {
    assert_eq!(claude_autopilot_core::greeting("agent"), "hello, agent");
}
