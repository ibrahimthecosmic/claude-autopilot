//! The account policy end to end: the policy file read and watched by a running wrapper, and `claude-autopilot accounts`.

use std::time::{Duration, Instant};

use crate::compaction::{compaction, request, turn, wait_state};
use crate::limits::{Cswap, account, now, session, snapshot, wait_call};
use crate::session::Session;

/// Waits until the wrapper's `status` shows the policy in `state`.
fn wait_policy(s: &Session, state: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while s.status()["policy"]["state"] != state {
        assert!(
            Instant::now() < deadline,
            "policy never {state}: {}\n{}",
            s.status(),
            s.w.log()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_saved_policy_is_applied_by_a_running_wrapper() {
    let reset = now() + 3600;
    let c = Cswap::new(
        "e2e-policy",
        4,
        &[
            account(1, 10.0, reset),
            account(2, 50.0, reset),
            account(4, 95.0, reset),
        ],
    );
    let mut s = session("e2e-policy", &c, &[]);
    assert_eq!(s.status()["policy"]["state"], "none");
    assert_eq!(s.status()["policy"]["current"]["email"], "a4@x");

    // Saved the way the accounts screen saves, into a directory that did
    // not exist when the wrapper started.
    let dir = s.w.dir.join("xdg-config/claude-autopilot");
    std::fs::create_dir_all(&dir).expect("test dir is writable");
    std::fs::write(dir.join(".accounts.tmp"), "a1@x off\n").expect("write");
    std::fs::rename(dir.join(".accounts.tmp"), dir.join("accounts")).expect("rename");
    wait_policy(&s, "valid");

    // Account 1 has the most quota left but is off: the switch goes to 2.
    snapshot(&mut s, "p1", 95.0, reset);
    turn(&mut s, "more work");
    wait_state(&s, "Idle");
    let instructions = "Keep: the POLICYMARK task";
    request(&s, &[], instructions);
    compaction(&mut s, instructions);
    wait_call(&c, &s, "switch 2");
    assert!(
        !c.calls().iter().any(|l| l == "switch 1"),
        "{:?}",
        c.calls()
    );
    let log = s.w.log();
    assert!(log.contains("account policy: off a1@x"), "{log}");

    // An invalid save is rejected; the valid policy stays.
    std::fs::write(dir.join("accounts"), "nonsense\n").expect("write");
    wait_policy(&s, "last good");
    s.exit();
}
