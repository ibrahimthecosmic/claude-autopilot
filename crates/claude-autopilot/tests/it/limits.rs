//! Limits end to end: a fake claude and a fake cswap, the wrapper switching and waiting.
//!
//! The fake cswap keeps its active account in a file, answers `status`
//! and `list` from files the test writes, and records every call, so a
//! test sees exactly what the wrapper ran.

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use claude_autopilot_core::planner::FALLBACK_INSTRUCTIONS;
use serde_json::{Value, json};

use crate::compaction::{ENV, compaction, got, idle_session, quiet, request, turn, wait_state};
use crate::harness::test_dir;
use crate::session::Session;

const FAKE_CSWAP: &str = r#"#!/bin/sh
d=$(dirname "$0")
echo "$*" >> "$d/calls"
case "$1" in
status) printf '{"schemaVersion":1,"activeAccountNumber":%s}\n' "$(cat "$d/active")" ;;
list) [ -f "$d/list-fails" ] && exit 1; cat "$d/list.json" ;;
switch) echo "$2" > "$d/active"; echo "Switched to $2" ;;
esac
"#;

/// The fake cswap, its active account `active`, `cswap list` answering
/// with `accounts`.
struct Cswap {
    dir: PathBuf,
}

impl Cswap {
    fn new(name: &str, active: u64, accounts: &[Value]) -> Self {
        let dir = test_dir(&format!("{name}-cswap"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir is writable");
        let bin = dir.join("cswap");
        std::fs::write(&bin, FAKE_CSWAP).expect("temp dir is writable");
        std::fs::set_permissions(&bin, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .expect("own file");
        std::fs::write(dir.join("active"), active.to_string()).expect("temp dir");
        let list = json!({"schemaVersion": 1, "activeAccountNumber": active, "accounts": accounts});
        std::fs::write(dir.join("list.json"), list.to_string()).expect("temp dir");
        Cswap { dir }
    }

    fn bin(&self) -> String {
        self.dir.join("cswap").display().to_string()
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.join("calls"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn active(&self) -> String {
        std::fs::read_to_string(self.dir.join("active"))
            .expect("written")
            .trim()
            .to_owned()
    }
}

fn now() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("after 1970")
            .as_secs(),
    )
    .expect("fits")
}

fn iso(t: i64) -> String {
    claude_autopilot_core::utc::timestamp(t, 0).replace(".000Z", "Z")
}

fn account(n: u64, five: f64, resets: i64) -> Value {
    json!({"number": n, "email": "x", "active": false, "usageStatus": "ok",
           "usage": {"fiveHour": {"pct": five, "resetsAt": iso(resets)},
                     "sevenDay": {"pct": 10.0, "resetsAt": null}}})
}

/// A session whose wrapper runs `cswap`, Idle after its first turn.
fn session(name: &str, cswap: &Cswap, extra: &[(&str, &str)]) -> Session {
    let bin = cswap.bin();
    let mut env: Vec<(&str, &str)> = ENV.to_vec();
    env.push(("CSWAP", &bin));
    env.extend_from_slice(extra);
    idle_session(name, &env)
}

/// Runs the wrapper's status line with a snapshot of the 5-hour window at
/// `five` under `prompt`, and waits until the wrapper has it.
fn snapshot(s: &mut Session, prompt: &str, five: f64, resets: i64) {
    let cmd = s.settings["statusLine"]["command"]
        .as_str()
        .expect("the wrapper's status line")
        .to_owned();
    let v = json!({"session_id": "s1", "prompt_id": prompt, "rate_limits": {
        "five_hour": {"used_percentage": five, "resets_at": resets},
        "seven_day": {"used_percentage": 10, "resets_at": resets + 86_400}}});
    s.run(&cmd, &v);
    let deadline = Instant::now() + Duration::from_secs(5);
    while s.status()["snapshot"]["five_hour"]["used_percentage"] != five {
        assert!(
            Instant::now() < deadline,
            "snapshot never arrived: {}",
            s.status()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Waits until the fake cswap has been called with `args`.
fn wait_call(c: &Cswap, s: &Session, args: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !c.calls().iter().any(|l| l == args) {
        assert!(
            Instant::now() < deadline,
            "cswap {args} never ran: {:?}\n{}",
            c.calls(),
            s.w.log()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn quota_notice_then_compact_switch_continue() {
    let reset = now() + 3600;
    let c = Cswap::new(
        "e2e-quota",
        4,
        &[account(1, 10.0, reset), account(4, 95.0, reset)],
    );
    let mut s = session("e2e-quota", &c, &[]);
    // The current account was read at start.
    assert_eq!(
        c.calls().first().map(String::as_str),
        Some("status --json --offline")
    );
    assert_eq!(s.status()["account"], 4);
    snapshot(&mut s, "p1", 95.0, reset);
    // The next hook carries the quota notice.
    turn(&mut s, "more work");
    assert!(s.w.output.contains("usage is at 95%"), "{}", s.w.output);
    wait_state(&s, "Idle");

    let instructions = "Keep: the QUOTAMARK task";
    request(&s, &[], instructions);
    compaction(&mut s, instructions);
    wait_call(&c, &s, "switch 1");
    let cont = "Autopilot: compaction done. Continue the task.";
    s.w.expect(&format!("GOT:{cont}"));
    assert_eq!(c.active(), "1");
    assert_eq!(
        c.calls(),
        [
            "status --json --offline",
            "status --json --offline",
            "list --json",
            "switch 1"
        ]
    );
    turn(&mut s, cont);
    wait_state(&s, "Idle");
    quiet(&mut s, 2);
    assert_eq!(got(&s, cont), 1, "{}", s.w.output);
    assert_eq!(s.status()["account"], 1);
    let log = s.w.log();
    assert!(
        log.contains("switch lock taken") && log.contains("switch lock released"),
        "{log}"
    );
    s.exit();
}

#[test]
fn no_account_left_waits_for_the_reset_then_continues() {
    // Account 4 frees in 2 s; account 1 not before an hour.
    let soon = now() + 2;
    let c = Cswap::new(
        "e2e-reset",
        4,
        &[account(1, 99.0, soon + 3600), account(4, 95.0, soon)],
    );
    let mut s = session("e2e-reset", &c, &[("RESET_MARGIN", "1s")]);
    snapshot(&mut s, "p1", 95.0, soon);
    turn(&mut s, "more work");
    wait_state(&s, "Idle");
    let instructions = "Keep: the RESETMARK task";
    request(&s, &[], instructions);
    compaction(&mut s, instructions);
    wait_call(&c, &s, "list --json");
    let cont = "Autopilot: compaction done. Continue the task.";
    s.w.expect(&format!("GOT:{cont}"));
    let log = s.w.log();
    assert!(
        log.contains("limit wait until") && log.contains("limit wait over"),
        "{log}"
    );
    assert!(
        !c.calls().iter().any(|l| l.starts_with("switch")),
        "{:?}",
        c.calls()
    );
    s.exit();
}

#[test]
fn rate_limit_then_switch_compact_continue() {
    let reset = now() + 3600;
    let c = Cswap::new(
        "e2e-ratelimit",
        4,
        &[account(1, 10.0, reset), account(4, 40.0, reset)],
    );
    let mut s = session("e2e-ratelimit", &c, &[]);
    s.hook(
        "UserPromptSubmit",
        &json!({"session_id": "s1", "prompt": "work"}),
    );
    s.hook(
        "StopFailure",
        &json!({"session_id": "s1", "error": "rate_limit"}),
    );
    // Switch first, then /compact with the fallback instructions, then continue.
    wait_call(&c, &s, "switch 1");
    compaction(&mut s, FALLBACK_INSTRUCTIONS);
    let cont = "Autopilot: compaction done. Continue the task.";
    s.w.expect(&format!("GOT:{cont}"));
    let log = s.w.log();
    let switched = log.find("switched from account 4 to 1").expect("switched");
    let typed = log.find("typing \"/compact\"").expect("typed");
    assert!(switched < typed, "{log}");
    s.exit();
}

#[test]
fn cswap_failing_gives_a_failure_notice() {
    let reset = now() + 3600;
    let c = Cswap::new("e2e-cswapfail", 4, &[]);
    std::fs::write(c.dir.join("list-fails"), "").expect("temp dir");
    let mut s = session("e2e-cswapfail", &c, &[]);
    snapshot(&mut s, "p1", 95.0, reset);
    turn(&mut s, "more work");
    wait_state(&s, "Idle");
    let instructions = "Keep: the FAILMARK task";
    request(&s, &[], instructions);
    compaction(&mut s, instructions);
    // The continue is still typed; the failure reaches Claude with its turn.
    let cont = "Autopilot: compaction done. Continue the task.";
    s.w.expect(&format!("GOT:{cont}"));
    s.hook(
        "UserPromptSubmit",
        &json!({"session_id": "s1", "prompt": cont}),
    );
    s.w.expect("cswap list exited with exit status: 1");
    assert!(
        s.w.output.contains("the wrapper has stopped acting on it"),
        "{}",
        s.w.output
    );
    s.exit();
}
