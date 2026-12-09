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
status) a=$(cat "$d/active"); printf '{"schemaVersion":1,"activeAccountNumber":%s,"email":"a%s@x"}\n' "$a" "$a" ;;
list) [ -f "$d/list-fails" ] && exit 1; cat "$d/list.json" ;;
switch) echo "$2" > "$d/active"; echo "Switched to $2" ;;
esac
"#;

/// The fake cswap, its active account `active`, `cswap list` answering
/// with `accounts`.
pub(crate) struct Cswap {
    dir: PathBuf,
}

impl Cswap {
    pub(crate) fn new(name: &str, active: u64, accounts: &[Value]) -> Self {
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

    pub(crate) fn bin(&self) -> String {
        self.dir.join("cswap").display().to_string()
    }

    pub(crate) fn calls(&self) -> Vec<String> {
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

pub(crate) fn now() -> i64 {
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

/// A `cswap list` account; its email is `a<n>@x`, as the fake's `status` gives.
pub(crate) fn account(n: u64, five: f64, resets: i64) -> Value {
    json!({"number": n, "email": format!("a{n}@x"), "active": false, "usageStatus": "ok",
           "usage": {"fiveHour": {"pct": five, "resetsAt": iso(resets)},
                     "sevenDay": {"pct": 10.0, "resetsAt": null}}})
}

/// A session whose wrapper runs `cswap`, Idle after its first turn.
pub(crate) fn session(name: &str, cswap: &Cswap, extra: &[(&str, &str)]) -> Session {
    let bin = cswap.bin();
    let mut env: Vec<(&str, &str)> = ENV.to_vec();
    env.push(("CSWAP", &bin));
    env.extend_from_slice(extra);
    idle_session(name, &env)
}

/// Runs the wrapper's status line with a snapshot of the 5-hour window at
/// `five` under `prompt`, and waits until the wrapper has it.
pub(crate) fn snapshot(s: &mut Session, prompt: &str, five: f64, resets: i64) {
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
pub(crate) fn wait_call(c: &Cswap, s: &Session, args: &str) {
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

/// Claude Code's account-move dialogs, drawn as its renderer does (cursor
/// moves, and only the changed cells on a key), in raw mode. Echoes and
/// runs each line like the fake claude until the continue message, which it holds
/// behind the dialogs and prints as `SUBMITTED:` once both are answered.
/// Any other key exits 9.
const DIALOG: &str = r#"#!/usr/bin/env bash
old=$1 new=$2
echo "DIALOG-READY"
while IFS= read -r line; do
  echo "GOT:$line"
  case $line in
    "Autopilot: compaction done"*) break ;;
    run:*) eval "${line#run:}"; echo "RAN:$?" ;;
  esac
done
stty -icanon -echo min 1 time 0
key() { IFS= read -rsn1 k; if [ "$k" = $'\e' ]; then IFS= read -rsn2 r; k="ESC$r"; fi; }
printf '\e[2J\e[3;3HThis session belongs to another account'
printf '\e[5;3HStarted as    %s\e[6;3HLogged in as  %s (Org)' "$old" "$new"
opts=("Exit Claude Code" "Change login" "Copy to $new (Org) and continue"
      "Continue, and don't ask again for $old → $new (Org)")
for i in 0 1 2 3; do printf '\e[%d;5H%s' $((8 + i)) "${opts[$i]}"; done
printf '\e[14;3HEnter to confirm · Esc to exit\e[8;3H❯'
sel=0
while key; do
  case $k in
    'ESC[B') printf '\e[%d;3H \e[%d;3H❯' $((8 + sel)) $((9 + sel)); sel=$((sel + 1)) ;;
    '') [ $sel -eq 3 ] && break; echo "WRONG:$sel"; exit 9 ;;
    *) echo "KEY:$k"; exit 9 ;;
  esac
done
printf '\e[2J\e[3;3HContinue this session as %s (Org)?' "$new"
printf '\e[5;5HContinue\e[6;5HGo Back\e[8;3HEnter to confirm · Esc to cancel\e[6;3H❯'
sel=1
while key; do
  case $k in
    'ESC[A') printf '\e[6;3H \e[5;3H❯'; sel=0 ;;
    '') [ $sel -eq 0 ] && break; echo "WRONG2"; exit 9 ;;
    *) echo "KEY2:$k"; exit 9 ;;
  esac
done
stty icanon echo
printf '\e[2J\e[H'
echo "SUBMITTED:$line"
"#;

#[test]
fn a_switch_answers_the_account_move_dialog() {
    let reset = now() + 3600;
    let mut a1 = account(1, 10.0, reset);
    a1["email"] = json!("one@example.com");
    let mut a4 = account(4, 95.0, reset);
    a4["email"] = json!("four@example.com");
    let c = Cswap::new("e2e-dialog", 4, &[a1, a4]);
    let mut s = session("e2e-dialog", &c, &[]);
    let script = s.w.dir.join("dialog.sh");
    std::fs::write(&script, DIALOG).expect("test dir");
    s.w.send(
        format!(
            "run:bash {} four@example.com one@example.com\r",
            script.display()
        )
        .as_bytes(),
    );
    s.w.expect("DIALOG-READY");
    snapshot(&mut s, "p1", 95.0, reset);
    turn(&mut s, "more work");
    wait_state(&s, "Idle");
    let instructions = "Keep: the DIALOGMARK task";
    request(&s, &[], instructions);
    compaction(&mut s, instructions);
    wait_call(&c, &s, "switch 1");
    let cont = "Autopilot: compaction done. Continue the task.";
    s.w.expect(&format!("SUBMITTED:{cont}"));
    // Claude Code submits the held message.
    turn(&mut s, cont);
    let log = s.w.log();
    for line in [
        "account-move dialog shown",
        "account-move dialog: Down",
        "account-move dialog: Enter on \"Continue, and don't ask again\"",
        "account-move dialog: Up",
        "account-move dialog: Enter on \"Continue\"",
    ] {
        assert!(log.contains(line), "{line:?} missing:\n{log}");
    }
    assert_eq!(log.matches("account-move dialog: Down").count(), 3, "{log}");
    assert!(
        s.status()["notices"].as_array().expect("array").is_empty(),
        "{}",
        s.status()
    );
    wait_state(&s, "Idle");
    s.exit();
}
