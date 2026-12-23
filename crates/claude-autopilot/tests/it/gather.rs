//! Two wrappers of one user, end to end: both sessions compact, then one switches the account for both.

use std::time::{Duration, Instant};

use serde_json::json;

use crate::compaction::{compaction, got, quiet, request, turn, wait_state};
use crate::limits::{Cswap, account, now, session, snapshot, wait_call};

#[test]
fn two_sessions_compact_then_one_switch() {
    let reset = now() + 3600;
    let c = Cswap::new(
        "e2e-two",
        4,
        &[account(1, 10.0, reset), account(4, 95.0, reset)],
    );
    let mut a = session("e2e-two-a", &c, &[]);
    let run = a.w.dir.join("run").display().to_string();
    let mut b = session("e2e-two-b", &c, &[("XDG_RUNTIME_DIR", &run)]);

    // B works, with a large context.
    let cmd = b.settings["statusLine"]["command"]
        .as_str()
        .expect("the wrapper's status line")
        .to_owned();
    b.hook(
        "UserPromptSubmit",
        &json!({"session_id": "s1", "prompt": "big work"}),
    );
    b.run(
        &cmd,
        &json!({"session_id": "s1", "context_window": {"context_window_size": 1_000_000,
            "current_usage": {"input_tokens": 300_000, "cache_read_input_tokens": 0,
                "cache_creation_input_tokens": 0}}}),
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while b.status()["snapshot"].is_null() {
        assert!(Instant::now() < deadline, "no snapshot: {}", b.status());
        std::thread::sleep(Duration::from_millis(50));
    }

    // A is exhausted and compacts: it waits for B.
    snapshot(&mut a, "p1", 95.0, reset);
    turn(&mut a, "more work");
    wait_state(&a, "Idle");
    request(&a, &[], "Keep: the AMARK task");
    compaction(&mut a, "Keep: the AMARK task");
    a.w.expect_log("gathering: 1 other session(s)");
    b.w.expect_log("another session is about to switch the account");
    b.hook("PostToolUse", &json!({"session_id": "s1"}));
    b.w.expect("you continue after the switch");
    let switched = |c: &Cswap| c.calls().iter().filter(|l| l.starts_with("switch")).count();
    assert_eq!(switched(&c), 0);

    // B compacts: the switch, and both go on.
    request(&b, &[], "Keep: the BMARK task");
    b.hook(
        "Stop",
        &json!({"session_id": "s1", "stop_hook_active": false}),
    );
    compaction(&mut b, "Keep: the BMARK task");
    wait_call(&c, &a, "switch 1");
    let cont = "Autopilot: compaction done. Continue the task.";
    a.w.expect(&format!("GOT:{cont}"));
    b.w.expect(&format!("GOT:{cont}"));
    b.w.expect_log("account switched to 1 by another session's wrapper");
    assert_eq!(a.status()["account"], 1);
    assert_eq!(b.status()["account"], 1);
    turn(&mut a, cont);
    turn(&mut b, cont);
    quiet(&mut b, 2);
    assert_eq!((got(&a, cont), got(&b, cont)), (1, 1));
    assert_eq!(switched(&c), 1);
    a.exit();
    b.exit();
}
