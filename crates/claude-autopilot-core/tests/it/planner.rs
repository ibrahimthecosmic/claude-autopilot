//! The planner: turn state from hook events, snapshots and keystrokes.

use std::time::Duration;

use claude_autopilot_core::hook::Hook;
use claude_autopilot_core::planner::{
    Action, Input, Key, LONG_BUSY, Planner, SETTLE, Timer, TurnState,
};
use claude_autopilot_core::snapshot::Snapshot;
use serde_json::{Value, json};

fn hook(v: &Value) -> Input {
    Input::Hook(Hook::from_json(v).expect("test hook reads"))
}

fn event(name: &str, session: &str) -> Value {
    json!({
        "hook_event_name": name, "session_id": session, "source": "startup",
        "prompt": "p", "notification_type": "idle_prompt", "trigger": "auto",
    })
}

fn snap(session: &str, prompt_id: Option<&str>) -> Input {
    let mut v = json!({"session_id": session, "version": "2.1.340"});
    if let Some(p) = prompt_id {
        v["prompt_id"] = json!(p);
    }
    Input::Snapshot(Snapshot::from_json(&v))
}

const T0: Duration = Duration::from_secs(100);

/// A planner past its first `SessionStart` of session `s` and settled to Idle.
fn idle() -> Planner {
    let mut p = Planner::new();
    p.on_event(hook(&event("SessionStart", "s")), T0);
    p.on_event(Input::Timer(Timer::Settle), T0 + SETTLE);
    assert_eq!(p.state(), TurnState::Idle);
    p
}

fn logs(actions: &[Action]) -> Vec<&str> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Log(l) => Some(l.as_str()),
            Action::SetTimer(..) | Action::Reply(_) => None,
        })
        .collect()
}

#[test]
fn starting_until_session_start() {
    let mut p = Planner::new();
    assert_eq!(p.state(), TurnState::Starting);
    // Events before SessionStart are dropped, and snapshots do not start a turn.
    let a = p.on_event(hook(&event("UserPromptSubmit", "s")), T0);
    assert_eq!(p.state(), TurnState::Starting);
    assert!(
        logs(&a)
            .iter()
            .any(|l| l.contains("before SessionStart dropped"))
    );
    p.on_event(snap("s", Some("p1")), T0);
    p.on_event(snap("s", Some("p2")), T0);
    assert_eq!(p.state(), TurnState::Starting);

    let a = p.on_event(hook(&event("SessionStart", "s")), T0);
    assert_eq!(p.session_id(), Some("s"));
    assert_eq!(p.state(), TurnState::Settling);
    assert!(a.contains(&Action::SetTimer(Timer::Settle, T0 + SETTLE)));
}

#[test]
fn busy_on_prompt_tools_and_new_prompt_id() {
    for name in ["UserPromptSubmit", "PreToolUse", "PostToolUse"] {
        let mut p = idle();
        let a = p.on_event(hook(&event(name, "s")), T0);
        assert_eq!(p.state(), TurnState::Busy, "{name}");
        assert!(a.contains(&Action::SetTimer(Timer::LongBusy, T0 + LONG_BUSY)));
    }

    // A first prompt_id does not count (a resumed session shows its old one);
    // a change does.
    let mut p = idle();
    p.on_event(snap("s", Some("p1")), T0);
    assert_eq!(p.state(), TurnState::Idle);
    p.on_event(snap("s", Some("p1")), T0);
    assert_eq!(p.state(), TurnState::Idle);
    p.on_event(snap("s", Some("p2")), T0);
    assert_eq!(p.state(), TurnState::Busy);
}

#[test]
fn settles_then_idle_after_3s_without_events() {
    for end in ["Stop", "StopFailure", "Notification"] {
        let mut p = idle();
        p.on_event(hook(&event("UserPromptSubmit", "s")), T0);
        p.on_event(hook(&event(end, "s")), T0);
        assert_eq!(p.state(), TurnState::Settling, "{end}");

        // A hook event during the settle period moves its end.
        let a = p.on_event(
            hook(&event("PostCompact", "s")),
            T0 + Duration::from_secs(2),
        );
        let later = T0 + Duration::from_secs(2) + SETTLE;
        assert!(a.contains(&Action::SetTimer(Timer::Settle, later)));
        // The first timer is stale now: still Settling.
        p.on_event(Input::Timer(Timer::Settle), T0 + SETTLE);
        assert_eq!(p.state(), TurnState::Settling);
        // A snapshot does not count as an event (a refreshInterval would
        // otherwise keep it Settling).
        p.on_event(snap("s", None), T0 + Duration::from_millis(4_999));
        p.on_event(Input::Timer(Timer::Settle), later);
        assert_eq!(p.state(), TurnState::Idle, "{end}");
    }

    // A Busy event while Settling returns to Busy.
    let mut p = idle();
    p.on_event(hook(&event("Stop", "s")), T0);
    p.on_event(hook(&event("PreToolUse", "s")), T0);
    assert_eq!(p.state(), TurnState::Busy);
    p.on_event(Input::Timer(Timer::Settle), T0 + SETTLE);
    assert_eq!(p.state(), TurnState::Busy);
}

#[test]
fn esc_or_ctrl_c_while_busy_settles() {
    let mut p = idle();
    p.on_event(Input::Key(Key::Interrupt), T0);
    assert_eq!(
        p.state(),
        TurnState::Idle,
        "an interrupt key while Idle changes nothing"
    );
    p.on_event(hook(&event("UserPromptSubmit", "s")), T0);
    p.on_event(Input::Key(Key::Other), T0);
    assert_eq!(p.state(), TurnState::Busy);
    p.on_event(Input::Key(Key::Interrupt), T0);
    assert_eq!(p.state(), TurnState::Settling);
}

#[test]
fn other_session_events_are_dropped() {
    let mut p = idle();
    let a = p.on_event(hook(&event("UserPromptSubmit", "nested")), T0);
    assert_eq!(p.state(), TurnState::Idle);
    assert!(
        logs(&a)
            .iter()
            .any(|l| l.contains("another session nested"))
    );
    // Logged once per id.
    let a = p.on_event(hook(&event("PreToolUse", "nested")), T0);
    assert!(!logs(&a).iter().any(|l| l.contains("another session")));
    // A second startup of another id is another session, not a new conversation.
    p.on_event(hook(&event("SessionStart", "other")), T0);
    assert_eq!(p.session_id(), Some("s"));
    // Its snapshots are dropped too.
    p.on_event(snap("other", Some("x")), T0);
    assert!(p.snapshot().is_none());
}

#[test]
fn clear_adopts_the_new_session_id() {
    for source in ["clear", "resume", "fork"] {
        let mut p = idle();
        p.on_event(snap("s", Some("p1")), T0);
        let mut v = event("SessionStart", "s2");
        v["source"] = json!(source);
        let a = p.on_event(hook(&v), T0);
        assert_eq!(p.session_id(), Some("s2"), "{source}");
        assert!(logs(&a).iter().any(|l| l.contains("adopted")));
        assert!(p.snapshot().is_none(), "the old session's snapshot is gone");
        p.on_event(hook(&event("UserPromptSubmit", "s2")), T0);
        assert_eq!(p.state(), TurnState::Busy);
    }
}

#[test]
fn subagent_events_change_no_state() {
    let mut p = idle();
    for name in ["PreToolUse", "PostToolUse", "Stop", "UserPromptSubmit"] {
        let mut v = event(name, "s");
        v["agent_id"] = json!("a1");
        let a = p.on_event(hook(&v), T0);
        assert_eq!(p.state(), TurnState::Idle, "{name}");
        assert!(
            a.iter().all(|x| matches!(x, Action::Log(_))),
            "{name}: no timers"
        );
    }
}

#[test]
fn ill_typed_snapshot_fields_are_unknown() {
    let mut p = idle();
    let bad = json!({
        "session_id": "s", "version": 7,
        "context_window": {"current_usage": {"input_tokens": "many"}, "context_window_size": 1_000_000},
    });
    let a = p.on_event(Input::Snapshot(Snapshot::from_json(&bad)), T0);
    let l = logs(&a);
    assert!(l.iter().any(|x| x.contains("version missing or ill-typed")));
    assert!(
        l.iter()
            .any(|x| x.contains("current_usage missing or ill-typed"))
    );
    let s = p.snapshot().expect("kept");
    assert!(s.version.known().is_none() && s.context_tokens.known().is_none());
    assert_eq!(s.context_window_size.known(), Some(&1_000_000));
    // Logged once.
    let a = p.on_event(Input::Snapshot(Snapshot::from_json(&bad)), T0);
    assert!(!logs(&a).iter().any(|x| x.contains("ill-typed")));
    assert_eq!(p.status_json()["snapshot"]["claude_version"], Value::Null);
}

#[test]
fn long_busy_is_logged_once() {
    let mut p = idle();
    p.on_event(hook(&event("UserPromptSubmit", "s")), T0);
    let a = p.on_event(Input::Timer(Timer::LongBusy), T0 + LONG_BUSY);
    assert!(logs(&a).iter().any(|l| l.contains("busy for over 2 h")));
    let a = p.on_event(Input::Timer(Timer::LongBusy), T0 + LONG_BUSY * 2);
    assert!(logs(&a).is_empty());
    assert_eq!(p.state(), TurnState::Busy);
}

#[test]
fn work_in_flight_is_recorded() {
    let mut p = idle();
    let v = json!({
        "hook_event_name": "Stop", "session_id": "s", "stop_hook_active": false,
        "background_tasks": [{"id": "b", "status": "running"}], "session_crons": [],
    });
    let a = p.on_event(hook(&v), T0);
    assert!(logs(&a).iter().any(|l| l.contains("1 background tasks")));
    assert_eq!(p.status_json()["background_tasks"], json!(1));
}
