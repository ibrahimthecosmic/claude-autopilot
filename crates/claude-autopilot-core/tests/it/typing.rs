//! Typing: when the planner may type, and how.

use std::time::Duration;

use claude_autopilot_core::config::Config;
use claude_autopilot_core::keys;
use claude_autopilot_core::planner::{
    Action, ENTER_DELAY, Input, Key, MESSAGE_REACTION, Planner, SETTLE, Timer, TurnState,
};
use claude_autopilot_core::protocol::Request;
use claude_autopilot_core::request::Then;
use claude_autopilot_core::snapshot::Snapshot;
use serde_json::json;

use crate::support::{T0, compact, ev, idle, logs, request, timer, written};

const LATER: Duration = Duration::from_secs(200);

fn ask(p: &mut Planner, now: Duration) -> Vec<Action> {
    p.on_event(
        Input::Request(Request::Compact(compact(Then::Continue))),
        now,
    )
}

#[test]
fn never_types_while_starting_busy_settling_or_compacting() {
    // Starting: a request waits.
    let mut p = Planner::new();
    assert!(written(&ask(&mut p, LATER)).is_empty());
    // Busy.
    let mut p = idle();
    p.on_event(ev("UserPromptSubmit", &json!({"prompt": "go"})), LATER);
    assert!(written(&ask(&mut p, LATER + SETTLE * 2)).is_empty());
    // Settling.
    p.on_event(ev("Stop", &json!({})), LATER + SETTLE * 3);
    assert_eq!(p.state(), TurnState::Settling);
    assert!(written(&ask(&mut p, LATER + SETTLE * 3)).is_empty());
    // Idle: now it types.
    let a = p.on_event(Input::Timer(Timer::Settle), LATER + SETTLE * 4);
    assert_eq!(written(&a), b"/compact");
    // Compacting (the user's own): nothing.
    let mut p = idle();
    p.on_event(
        ev(
            "PreCompact",
            &json!({"trigger": "manual", "custom_instructions": "x"}),
        ),
        LATER,
    );
    assert!(written(&ask(&mut p, LATER)).is_empty());
}

#[test]
fn waits_out_idle_guard_after_a_key() {
    let cfg = Config {
        idle_guard: Duration::from_secs(30),
        ..Config::default()
    };
    let mut p = Planner::with_config(cfg);
    p.on_event(ev("SessionStart", &json!({"source": "startup"})), T0);
    p.on_event(Input::Timer(Timer::Settle), T0 + SETTLE);
    p.on_event(Input::Key(Key::Enter), LATER);
    let a = ask(&mut p, LATER + Duration::from_secs(10));
    assert!(written(&a).is_empty());
    let at = timer(&a, Timer::Type).expect("a re-check armed");
    assert_eq!(at, LATER + Duration::from_secs(30));
    // A key in the meantime moves the guard.
    p.on_event(Input::Key(Key::Enter), LATER + Duration::from_secs(20));
    let a = p.on_event(Input::Timer(Timer::Type), at);
    assert!(written(&a).is_empty());
    let at = timer(&a, Timer::Type).expect("re-armed");
    assert_eq!(at, LATER + Duration::from_secs(50));
    assert_eq!(
        written(&p.on_event(Input::Timer(Timer::Type), at)),
        b"/compact"
    );
}

#[test]
fn waits_3s_after_the_last_event() {
    let mut p = idle();
    // A notification refreshes nothing in Idle but is an event all the same.
    p.on_event(
        ev(
            "Notification",
            &json!({"notification_type": "auth_success"}),
        ),
        LATER,
    );
    let a = ask(&mut p, LATER + Duration::from_secs(1));
    assert!(written(&a).is_empty());
    assert_eq!(timer(&a, Timer::Type), Some(LATER + SETTLE));
    assert_eq!(
        written(&p.on_event(Input::Timer(Timer::Type), LATER + SETTLE)),
        b"/compact"
    );
}

#[test]
fn vim_mode_blocks_typing() {
    let mut p = idle();
    let vim = json!({"session_id": "s", "vim": {"mode": "INSERT"}});
    p.on_event(Input::Snapshot(Snapshot::from_json(&vim)), LATER);
    let a = ask(&mut p, LATER);
    assert!(written(&a).is_empty());
    assert!(
        logs(&a).iter().any(|l| l.contains("Vim mode is on")),
        "{a:?}"
    );
    // Vim off again: the next snapshot lets it type.
    let off = json!({"session_id": "s"});
    let a = p.on_event(Input::Snapshot(Snapshot::from_json(&off)), LATER);
    assert_eq!(written(&a), b"/compact");
}

#[test]
fn dirty_line_is_cleared_with_ctrl_u_first() {
    let mut p = idle();
    p.on_event(Input::Key(Key::Other), T0);
    let a = ask(&mut p, LATER);
    assert_eq!(written(&a), b"\x15/compact");
    // After an Enter of the user's, the line is clean.
    let mut p = idle();
    p.on_event(Input::Key(Key::Other), T0);
    p.on_event(Input::Key(Key::Enter), T0);
    assert_eq!(written(&ask(&mut p, LATER)), b"/compact");
}

#[test]
fn an_interrupt_key_dirties_the_line() {
    // Claude Code puts what it cancelled back on the input line.
    let mut p = idle();
    p.on_event(Input::Key(Key::Interrupt), T0 + SETTLE);
    let a = ask(&mut p, T0 + Duration::from_mins(5));
    assert_eq!(written(&a), b"\x15/compact");
}

#[test]
fn focus_and_mouse_reports_do_not_dirty_the_line() {
    for report in [&b"\x1b[I"[..], b"\x1b[O", b"\x1b[<0;3;4M", b"\x1b[12;40R"] {
        let k = keys::classify(report);
        // What the wrapper hands the planner: nothing at all for a report.
        assert!(!k.interrupt && !k.other && !k.enter_last, "{report:?}");
    }
    let k = keys::classify(b"ls\r");
    assert!(k.other && k.enter_last);
}

#[test]
fn text_then_enter_after_500ms_control_characters_replaced() {
    let mut p = idle();
    // A continue message with a newline in its handoff path is typed as one line.
    let mut c = compact(Then::Continue);
    c.handoff = Some("/w/a\nb.md".into());
    request(&mut p, Request::Compact(c), LATER);
    p.on_event(Input::Timer(Timer::Enter), LATER + ENTER_DELAY);
    p.on_event(
        ev("PreCompact", &json!({"trigger": "manual"})),
        LATER + ENTER_DELAY,
    );
    p.on_event(
        ev("PostCompact", &json!({})),
        LATER + Duration::from_secs(5),
    );
    let t = LATER + Duration::from_secs(5) + SETTLE;
    let a = p.on_event(Input::Timer(Timer::Settle), t);
    let typed = String::from_utf8(written(&a)).expect("text");
    assert_eq!(
        typed,
        "Autopilot: compaction done. Read /w/a b.md and continue the task."
    );
    assert_eq!(timer(&a, Timer::Enter), Some(t + ENTER_DELAY));
    // Too early: nothing.
    assert!(written(&p.on_event(Input::Timer(Timer::Enter), t + ENTER_DELAY / 2)).is_empty());
    assert_eq!(
        written(&p.on_event(Input::Timer(Timer::Enter), t + ENTER_DELAY)),
        b"\r"
    );
}

#[test]
fn no_reaction_is_logged_noticed_and_never_retyped() {
    // A typed /compact with no PreCompact.
    let mut p = idle();
    ask(&mut p, LATER);
    let enter = LATER + ENTER_DELAY;
    let a = p.on_event(Input::Timer(Timer::Enter), enter);
    let deadline = timer(&a, Timer::Reaction).expect("reaction deadline");
    assert_eq!(deadline, enter + Duration::from_mins(1));
    let a = p.on_event(Input::Timer(Timer::Reaction), deadline);
    assert!(written(&a).is_empty());
    assert_eq!(p.state(), TurnState::Idle);
    assert!(p.pending().is_none());
    assert_eq!(p.failures().len(), 1, "{:?}", p.failures());
    // Nothing more is ever typed for it.
    let a = p.on_event(Input::Timer(Timer::Type), deadline + Duration::from_mins(5));
    assert!(written(&a).is_empty());

    // A typed message with no UserPromptSubmit.
    let mut p = idle();
    request(&mut p, Request::Compact(compact(Then::Continue)), LATER);
    p.on_event(Input::Timer(Timer::Enter), enter);
    p.on_event(ev("PreCompact", &json!({"trigger": "manual"})), enter);
    p.on_event(ev("PostCompact", &json!({})), enter);
    let t = enter + SETTLE;
    p.on_event(Input::Timer(Timer::Settle), t);
    let a = p.on_event(Input::Timer(Timer::Enter), t + ENTER_DELAY);
    let deadline = timer(&a, Timer::Reaction).expect("reaction deadline");
    assert_eq!(deadline, t + ENTER_DELAY + MESSAGE_REACTION);
    p.on_event(Input::Timer(Timer::Reaction), deadline);
    assert_eq!(p.failures().len(), 1);
    assert!(written(&p.on_event(Input::Timer(Timer::Type), deadline + SETTLE)).is_empty());
}
