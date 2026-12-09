//! Requests: `request compact` and `cancel` parsed, accepted or rejected, the one pending slot.

use std::time::Duration;

use claude_autopilot_core::planner::{Input, SETTLE, Timer, TurnState};
use claude_autopilot_core::protocol::{Message, Reply, Request, request_line};
use claude_autopilot_core::request::{
    Command, Compact, CompactArgs, DEFAULT_WAIT_TIMEOUT, InstructionsFrom, MAX_INSTRUCTIONS, Then,
    parse,
};
use serde_json::json;

use crate::support::{T0, compact, ev, idle, request};

fn args(s: &[&str]) -> Vec<String> {
    s.iter().map(|&a| a.to_owned()).collect()
}

fn compact_args(s: &[&str]) -> CompactArgs {
    match parse(&args(s), "/w/proj/", true) {
        Ok(Command::Compact(c)) => c,
        other => panic!("{s:?}: {other:?}"),
    }
}

#[test]
fn compact_arguments_parse_and_relative_paths_become_absolute() {
    let c = compact_args(&[
        "compact",
        "--then",
        "wait",
        "--wait-file=out/done",
        "--timeout",
        "90m",
        "--handoff",
        "/abs/h.md",
        "--file",
        "notes.txt",
        "--wait-pid",
        "7",
    ]);
    assert_eq!(
        c,
        CompactArgs {
            then: Then::Wait,
            wait_pid: Some(7),
            wait_file: Some("/w/proj/out/done".into()),
            timeout: Duration::from_mins(90),
            handoff: Some("/abs/h.md".into()),
            from: InstructionsFrom::File("/w/proj/notes.txt".into()),
        }
    );
    // Defaults: continue, the 12 h timeout, instructions on piped stdin.
    let d = match parse(&args(&["compact"]), "/w", false) {
        Ok(Command::Compact(c)) => c,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        (d.then, d.timeout, d.from.clone()),
        (
            Then::Continue,
            DEFAULT_WAIT_TIMEOUT,
            InstructionsFrom::Stdin
        )
    );
    // The CLI's found handoff fills in only when none was given.
    let r = d.into_compact("i".into(), Some("/w/.tmp/handoff.md".into()));
    assert_eq!(r.handoff.as_deref(), Some("/w/.tmp/handoff.md"));

    assert_eq!(parse(&args(&["cancel"]), "/w", true), Ok(Command::Cancel));
    assert_eq!(
        parse(&args(&["poweroff"]), "/w", true),
        Ok(Command::Poweroff)
    );
    for bad in [
        &[][..],
        &["reboot"],
        &["cancel", "now"],
        &["compact"], // stdin is a terminal and no --file
        &["compact", "--file"],
        &["compact", "--file", "a", "--file", "b"],
        &["compact", "--then", "later", "--file", "a"],
        &["compact", "--timeout", "0", "--file", "a"],
        &["compact", "--timeout", "soon", "--file", "a"],
        &[
            "compact",
            "--wait-pid",
            "-3",
            "--then",
            "wait",
            "--file",
            "a",
        ],
        &["compact", "--force", "--file", "a"],
    ] {
        assert!(parse(&args(bad), "/w", true).is_err(), "{bad:?} parsed");
    }
}

#[test]
fn wait_options_need_then_wait() {
    for opts in [&["--wait-pid", "7"][..], &["--wait-file", "f"]] {
        let mut a = vec!["compact", "--file", "i"];
        a.extend_from_slice(opts);
        let e = parse(&args(&a), "/w", true).expect_err("refused without --then wait");
        assert!(e.0.contains("--then wait"), "{e}");
        a.extend_from_slice(&["--then", "wait"]);
        assert!(parse(&args(&a), "/w", true).is_ok(), "{a:?}");
    }
    // The wrapper checks again: a forged request gets the same answer.
    let mut c = compact(Then::Continue);
    c.wait_pid = Some(7);
    let mut p = idle();
    let r = request(&mut p, Request::Compact(c), T0);
    assert!(
        matches!(&r, Reply::Error(e) if e.contains("--then wait")),
        "{r:?}"
    );
    assert!(p.pending().is_none());
}

#[test]
fn instructions_over_10000_characters_or_empty_are_rejected() {
    let mut p = idle();
    for (text, ok) in [
        ("é".repeat(MAX_INSTRUCTIONS), true), // characters, not bytes
        ("x".repeat(MAX_INSTRUCTIONS + 1), false),
        (" \n".into(), false),
    ] {
        let mut c = compact(Then::Continue);
        c.instructions = text;
        let r = request(&mut p, Request::Compact(c), T0);
        assert_eq!(matches!(r, Reply::Accepted(_)), ok, "{r:?}");
    }
    // A 10,000-character request fits one protocol line.
    let mut c = compact(Then::Continue);
    c.instructions = "\u{1}".repeat(MAX_INSTRUCTIONS);
    let line = request_line(&Request::Compact(c.clone()));
    assert_eq!(
        Message::parse(line.as_bytes()),
        Ok(Message::Request(Request::Compact(c)))
    );
}

#[test]
fn a_new_request_replaces_the_pending_one_and_says_so() {
    let mut p = idle();
    let first = request(&mut p, Request::Compact(compact(Then::Continue)), T0);
    assert!(
        matches!(&first, Reply::Accepted(m) if !m.contains("replaced")),
        "{first:?}"
    );
    let mut second = compact(Then::Wait);
    second.wait_file = Some("/w/done".into());
    let r = request(&mut p, Request::Compact(second.clone()), T0);
    assert!(
        matches!(&r, Reply::Accepted(m) if m.contains("replaced")),
        "{r:?}"
    );
    assert_eq!(p.pending(), Some(&second));
}

#[test]
fn requests_while_compacting_are_rejected() {
    let mut p = idle();
    // The user's own /compact.
    p.on_event(
        ev(
            "PreCompact",
            &json!({"trigger": "manual", "custom_instructions": "mine"}),
        ),
        T0,
    );
    assert_eq!(p.state(), TurnState::Compacting);
    let r = request(&mut p, Request::Compact(compact(Then::Continue)), T0);
    assert!(
        matches!(&r, Reply::Error(e) if e.contains("compaction is running")),
        "{r:?}"
    );
    assert!(p.pending().is_none());
    // Events while compacting do not move the state; its end does.
    p.on_event(ev("UserPromptSubmit", &json!({"prompt": "x"})), T0);
    assert_eq!(p.state(), TurnState::Compacting);
    p.on_event(ev("PostCompact", &json!({})), T0);
    assert_eq!(p.state(), TurnState::Settling);
    let r = request(&mut p, Request::Compact(compact(Then::Continue)), T0);
    assert!(matches!(r, Reply::Accepted(_)), "{r:?}");
}

#[test]
fn cancel_drops_the_request_and_the_wait() {
    // An armed wait (from a --then wait compaction) is cancelled too.
    let mut p = idle();
    request(&mut p, Request::Compact(compact(Then::Wait)), T0 + SETTLE);
    p.on_event(Input::Timer(Timer::Enter), T0 + SETTLE * 2);
    p.on_event(
        ev("PreCompact", &json!({"trigger": "manual"})),
        T0 + SETTLE * 2,
    );
    p.on_event(ev("PostCompact", &json!({})), T0 + SETTLE * 3);
    assert!(p.status_json()["wait"].is_string());
    let r = request(&mut p, Request::Cancel, T0 + SETTLE * 4);
    assert!(
        matches!(&r, Reply::Accepted(m) if m.contains("the wait for")),
        "{r:?}"
    );
    assert_eq!(p.status_json()["wait"], json!(null));

    let mut p = idle();
    let r = request(&mut p, Request::Cancel, T0);
    assert_eq!(r, Reply::Accepted("nothing to cancel".into()));
    request(&mut p, Request::Compact(compact(Then::Wait)), T0);
    let r = request(&mut p, Request::Cancel, T0);
    assert!(
        matches!(&r, Reply::Accepted(m) if m.contains("cancelled")),
        "{r:?}"
    );
    assert!(p.pending().is_none());
    // Poweroff waits for its milestone.
    let r = request(&mut p, Request::Poweroff, T0);
    assert!(
        matches!(&r, Reply::Error(e) if e.contains("not available")),
        "{r:?}"
    );
}

#[test]
fn status_shows_the_pending_request_and_wait() {
    let mut p = idle();
    assert_eq!(p.status_json()["request"], json!(null));
    let mut c: Compact = compact(Then::Wait);
    c.wait_pid = Some(4242);
    c.timeout = Duration::from_hours(2);
    request(&mut p, Request::Compact(c), T0);
    let s = p.status_json()["request"]
        .as_str()
        .expect("a summary")
        .to_owned();
    assert!(
        s.contains("then wait") && s.contains("pid 4242") && s.contains("timeout 2h"),
        "{s}"
    );
}
