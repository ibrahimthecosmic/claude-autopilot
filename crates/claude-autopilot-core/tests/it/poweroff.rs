//! Poweroff in the planner: the request, the reply that waits for logind, the countdown and the second check.
//!
//! Spec: specs/autopilot.md "Poweroff".

use std::time::Duration;

use claude_autopilot_core::config::Config;
use claude_autopilot_core::planner::{Action, Input, Key, Planner, SETTLE, Timer, TurnState};
use claude_autopilot_core::protocol::{Reply, Request};
use claude_autopilot_core::request::Then;
use serde_json::{Value, json};

use crate::support::{T0, compact, ev, logs, reply, timer};

const YES: &str = "s \"yes\"\n";
const DELAY: Duration = Duration::from_mins(1);

/// A planner with poweroff allowed, Idle.
fn allowed() -> Planner {
    let mut p = Planner::with_config(Config {
        poweroff: true,
        ..Config::default()
    });
    p.on_event(ev("SessionStart", &json!({"source": "startup"})), T0);
    p.on_event(Input::Timer(Timer::Settle), T0 + SETTLE);
    assert_eq!(p.state(), TurnState::Idle);
    p
}

fn has(actions: &[Action], want: &Action) -> bool {
    actions.contains(want)
}

/// The reply to the held request, if `actions` give it.
fn answer(actions: &[Action]) -> Option<&Reply> {
    actions.iter().find_map(|a| match a {
        Action::Answer(r) => Some(r),
        _ => None,
    })
}

fn logind(p: &mut Planner, stdout: &str, now: Duration) -> Vec<Action> {
    p.on_event(Input::Logind(Ok(stdout.to_owned())), now)
}

fn stop(background: &Value, crons: &Value) -> Input {
    ev(
        "Stop",
        &json!({"stop_hook_active": false, "background_tasks": background, "session_crons": crons}),
    )
}

/// One whole turn from `at`, ending Idle at the returned instant.
fn turn(p: &mut Planner, at: Duration) -> Duration {
    p.on_event(ev("UserPromptSubmit", &json!({"prompt": "go"})), at);
    p.on_event(stop(&json!([]), &json!([])), at + Duration::from_secs(1));
    let idle = at + Duration::from_secs(1) + SETTLE;
    p.on_event(Input::Timer(Timer::Settle), idle);
    assert_eq!(p.state(), TurnState::Idle);
    idle
}

/// Requests a poweroff during a turn (as Claude does) and lets logind say
/// yes; the turn is still running.
fn accepted_in_a_turn(p: &mut Planner, at: Duration) {
    p.on_event(
        ev(
            "UserPromptSubmit",
            &json!({"prompt": "power off when done"}),
        ),
        at,
    );
    let a = p.on_event(Input::Request(Request::Poweroff), at);
    assert!(
        has(&a, &Action::Hold) && has(&a, &Action::AskLogind),
        "{a:?}"
    );
    let a = logind(p, YES, at);
    assert!(matches!(answer(&a), Some(Reply::Accepted(_))), "{a:?}");
    assert_eq!(timer(&a, Timer::Poweroff), None, "no countdown while Busy");
}

/// Ends the turn started by [`accepted_in_a_turn`]; returns when Idle.
fn end_turn(p: &mut Planner, at: Duration) -> (Duration, Vec<Action>) {
    p.on_event(stop(&json!([]), &json!([])), at);
    let idle = at + SETTLE;
    (idle, p.on_event(Input::Timer(Timer::Settle), idle))
}

#[test]
fn rejected_without_the_opt_in() {
    let mut p = crate::support::idle();
    let a = p.on_event(Input::Request(Request::Poweroff), T0 + SETTLE);
    match reply(&a) {
        Reply::Error(e) => assert!(e.contains("not allowed in this session"), "{e}"),
        r => panic!("{r:?}"),
    }
    assert!(!has(&a, &Action::AskLogind) && !has(&a, &Action::Hold));
    assert_eq!(p.poweroff_status(T0), Value::Null);
}

#[test]
fn the_reply_waits_for_logind_and_names_its_answer() {
    let mut p = allowed();
    let t = T0 + Duration::from_secs(10);
    for (result, want) in [
        (
            Ok("s \"challenge\"\n".to_owned()),
            "CanPowerOff is challenge",
        ),
        (Ok("s \"na\"".to_owned()), "CanPowerOff is na"),
        (Ok("garbage".to_owned()), "unreadable answer"),
        (
            Err("no answer within 2s".to_owned()),
            "no answer (no answer within 2s)",
        ),
    ] {
        let a = p.on_event(Input::Request(Request::Poweroff), t);
        assert!(
            has(&a, &Action::Hold) && has(&a, &Action::AskLogind),
            "{a:?}"
        );
        assert!(!a.iter().any(|x| matches!(x, Action::Reply(_))), "{a:?}");
        let a = p.on_event(Input::Logind(result), t);
        match answer(&a) {
            Some(Reply::Error(e)) => assert!(e.contains(want), "{e} vs {want}"),
            r => panic!("{r:?}"),
        }
        assert_eq!(p.poweroff_status(t), Value::Null);
    }
    p.on_event(Input::Request(Request::Poweroff), t);
    let a = logind(&mut p, YES, t);
    match answer(&a) {
        Some(Reply::Accepted(m)) => assert!(m.contains("logind: yes") && m.contains("1m"), "{m}"),
        r => panic!("{r:?}"),
    }
}

#[test]
fn a_request_while_checking_is_rejected_and_while_pending_accepted() {
    let mut p = allowed();
    let t = T0 + Duration::from_secs(10);
    p.on_event(Input::Request(Request::Poweroff), t);
    let a = p.on_event(Input::Request(Request::Poweroff), t);
    assert_eq!(
        reply(&a),
        &Reply::Error("a poweroff check is running".into())
    );
    assert!(!has(&a, &Action::AskLogind));
    logind(&mut p, YES, t);
    let a = p.on_event(Input::Request(Request::Poweroff), t);
    assert_eq!(
        reply(&a),
        &Reply::Accepted("poweroff is already pending".into())
    );
    assert!(!has(&a, &Action::AskLogind) && !has(&a, &Action::Hold));
}

#[test]
fn a_compact_request_leaves_the_poweroff_pending() {
    let mut p = allowed();
    let t = T0 + Duration::from_mins(1);
    p.on_event(Input::Request(Request::Poweroff), t);
    let a = logind(&mut p, YES, t);
    // Accepted while Idle: the countdown starts at once.
    assert_eq!(timer(&a, Timer::Poweroff), Some(t + DELAY));
    let a = p.on_event(Input::Request(Request::Compact(compact(Then::Continue))), t);
    assert!(matches!(reply(&a), Reply::Accepted(_)), "{a:?}");
    assert!(
        logs(&a)
            .iter()
            .any(|l| l.starts_with("poweroff countdown stopped")),
        "{a:?}"
    );
    assert_eq!(
        p.poweroff_status(t),
        json!("pending: waits for the last turn to end")
    );
    // The countdown's old timer does nothing.
    let a = p.on_event(Input::Timer(Timer::Poweroff), t + DELAY);
    assert!(!has(&a, &Action::AskLogind), "{a:?}");
}

#[test]
fn countdown_starts_at_idle_and_ends_in_a_second_check() {
    let mut p = allowed();
    let t = T0 + Duration::from_mins(1);
    accepted_in_a_turn(&mut p, t);
    let (idle, a) = end_turn(&mut p, t + Duration::from_mins(5));
    assert_eq!(timer(&a, Timer::Poweroff), Some(idle + DELAY));
    assert_eq!(p.status_json()["state"], json!("Waiting"));
    assert_eq!(
        p.poweroff_status(idle + Duration::from_secs(20)),
        json!("pending: powers off in 40s")
    );
    // Early: nothing.
    let a = p.on_event(
        Input::Timer(Timer::Poweroff),
        idle + Duration::from_secs(59),
    );
    assert!(!has(&a, &Action::AskLogind));
    let end = idle + DELAY;
    let a = p.on_event(Input::Timer(Timer::Poweroff), end);
    assert!(has(&a, &Action::AskLogind), "{a:?}");
    assert!(!has(&a, &Action::PowerOff));
    let a = logind(&mut p, YES, end);
    assert!(has(&a, &Action::PowerOff), "{a:?}");
    // Logged before it is run (I3).
    let log = a
        .iter()
        .position(|x| matches!(x, Action::Log(l) if l.starts_with("powering off")))
        .expect("logged");
    let run = a.iter().position(|x| *x == Action::PowerOff).expect("run");
    assert!(log < run);
    let a = p.on_event(Input::PoweredOff(Ok(())), end);
    assert!(logs(&a).contains(&"systemctl poweroff accepted"), "{a:?}");
    assert_eq!(p.poweroff_status(end), json!("started"));
}

#[test]
fn turns_keys_and_typing_stop_the_countdown_until_the_next_idle() {
    let mut p = allowed();
    let t = T0 + Duration::from_mins(1);
    accepted_in_a_turn(&mut p, t);
    let (idle, _) = end_turn(&mut p, t + Duration::from_secs(30));
    // A key stops it, and nothing restarts it while the session stays Idle.
    let a = p.on_event(Input::Key(Key::Other), idle + Duration::from_secs(10));
    assert!(
        logs(&a)
            .iter()
            .any(|l| l.starts_with("poweroff countdown stopped: a key")),
        "{a:?}"
    );
    let a = p.on_event(Input::Timer(Timer::Poweroff), idle + DELAY);
    assert!(!has(&a, &Action::AskLogind));
    assert_eq!(timer(&a, Timer::Poweroff), None);
    // The next turn ends: the countdown starts again.
    let at = idle + Duration::from_mins(2);
    p.on_event(ev("UserPromptSubmit", &json!({"prompt": "go"})), at);
    let (idle, a) = end_turn(&mut p, at + Duration::from_secs(1));
    assert_eq!(timer(&a, Timer::Poweroff), Some(idle + DELAY));
    // A turn stops it.
    let a = p.on_event(
        ev("UserPromptSubmit", &json!({"prompt": "more"})),
        idle + Duration::from_secs(5),
    );
    assert!(
        logs(&a)
            .iter()
            .any(|l| l.starts_with("poweroff countdown stopped: activity")),
        "{a:?}"
    );
    let (idle, _) = end_turn(&mut p, idle + Duration::from_secs(9));
    // A key while logind is asked again: no poweroff, and the next Idle
    // starts over.
    let end = idle + DELAY;
    let a = p.on_event(Input::Timer(Timer::Poweroff), end);
    assert!(has(&a, &Action::AskLogind));
    p.on_event(Input::Key(Key::Other), end);
    let a = logind(&mut p, YES, end);
    assert!(!has(&a, &Action::PowerOff), "{a:?}");
    assert!(logs(&a).iter().any(|l| l.starts_with("poweroff postponed")));
    assert_eq!(
        p.poweroff_status(end),
        json!("pending: waits for the last turn to end")
    );
    let idle = turn(&mut p, end + Duration::from_mins(1));
    assert_eq!(p.poweroff_status(idle), json!("pending: powers off in 1m"));
}

#[test]
fn pending_request_wait_or_background_work_holds_the_countdown() {
    let mut p = allowed();
    let t = T0 + Duration::from_mins(1);
    for (bg, crons) in [
        (json!([{"id": "b", "status": "running"}]), json!([])),
        (json!([]), json!([{"id": "c", "recurring": true}])),
    ] {
        accepted_in_a_turn(&mut p, t);
        p.on_event(stop(&bg, &crons), t + Duration::from_secs(1));
        let a = p.on_event(
            Input::Timer(Timer::Settle),
            t + Duration::from_secs(1) + SETTLE,
        );
        assert_eq!(p.state(), TurnState::Idle);
        assert_eq!(timer(&a, Timer::Poweroff), None, "{bg} {crons}");
        assert_eq!(p.status_json()["state"], json!("Idle"));
        p.on_event(Input::Request(Request::Cancel), t + Duration::from_secs(10));
    }
    // A wait after a compaction holds it too: the compaction itself is
    // activity, and the wait keeps the session Waiting, not counting.
    accepted_in_a_turn(&mut p, t);
    let mut c = compact(Then::Wait);
    c.wait_file = Some("/w/done".into());
    p.on_event(Input::Request(Request::Compact(c)), t);
    let (idle, a) = end_turn(&mut p, t + Duration::from_secs(1));
    assert_eq!(timer(&a, Timer::Poweroff), None);
    assert_eq!(
        p.poweroff_status(idle),
        json!("pending: waits for the last turn to end")
    );
}

#[test]
fn logind_no_or_a_failed_systemctl_drops_the_poweroff() {
    for second in [
        Ok("s \"challenge\"".to_owned()),
        Err("killed after 2s".to_owned()),
    ] {
        let mut p = allowed();
        let t = T0 + Duration::from_mins(1);
        accepted_in_a_turn(&mut p, t);
        let (idle, _) = end_turn(&mut p, t + Duration::from_secs(1));
        p.on_event(Input::Timer(Timer::Poweroff), idle + DELAY);
        let a = p.on_event(Input::Logind(second), idle + DELAY);
        assert!(!has(&a, &Action::PowerOff), "{a:?}");
        assert!(
            logs(&a).iter().any(|l| l.starts_with("poweroff dropped")),
            "{a:?}"
        );
        assert_eq!(p.poweroff_status(idle + DELAY), Value::Null);
        // Nothing comes back by itself.
        let idle = turn(&mut p, idle + Duration::from_mins(5));
        assert_eq!(p.poweroff_status(idle), Value::Null);
    }
    let mut p = allowed();
    let t = T0 + Duration::from_mins(1);
    accepted_in_a_turn(&mut p, t);
    let (idle, _) = end_turn(&mut p, t + Duration::from_secs(1));
    p.on_event(Input::Timer(Timer::Poweroff), idle + DELAY);
    let a = logind(&mut p, YES, idle + DELAY);
    assert!(has(&a, &Action::PowerOff));
    let a = p.on_event(Input::PoweredOff(Err("exit status 1".into())), idle + DELAY);
    assert!(
        logs(&a).contains(&"systemctl poweroff failed: exit status 1; poweroff dropped"),
        "{a:?}"
    );
    assert_eq!(p.poweroff_status(idle + DELAY), Value::Null);
}

#[test]
fn cancel_and_a_new_conversation_drop_the_poweroff() {
    let mut p = allowed();
    let t = T0 + Duration::from_mins(1);
    p.on_event(Input::Request(Request::Poweroff), t);
    logind(&mut p, YES, t);
    let a = p.on_event(Input::Request(Request::Cancel), t);
    assert_eq!(reply(&a), &Reply::Accepted("cancelled the poweroff".into()));
    assert_eq!(p.poweroff_status(t), Value::Null);
    let a = p.on_event(Input::Timer(Timer::Poweroff), t + DELAY);
    assert!(!has(&a, &Action::AskLogind));
    // Cancelled while logind is asked: the held request is told, and the
    // late answer changes nothing.
    p.on_event(Input::Request(Request::Poweroff), t);
    let a = p.on_event(Input::Request(Request::Cancel), t);
    assert_eq!(answer(&a), Some(&Reply::Error("cancelled".into())));
    assert_eq!(
        reply(&a),
        &Reply::Accepted("cancelled the poweroff request".into())
    );
    let a = logind(&mut p, YES, t);
    assert_eq!(answer(&a), None);
    assert_eq!(p.poweroff_status(t), Value::Null);
    // A new conversation (`/clear`) drops it.
    p.on_event(Input::Request(Request::Poweroff), t);
    logind(&mut p, YES, t);
    let a = p.on_event(
        ev(
            "SessionStart",
            &json!({"source": "clear", "session_id": "s2"}),
        ),
        t + Duration::from_secs(5),
    );
    assert!(
        logs(&a).iter().any(|l| l.contains("dropped the poweroff")),
        "{a:?}"
    );
    assert_eq!(p.poweroff_status(t), Value::Null);
}
