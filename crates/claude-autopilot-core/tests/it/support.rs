//! Helpers shared by the planner's test modules.

use std::time::Duration;

use claude_autopilot_core::hook::Hook;
use claude_autopilot_core::planner::{Action, Input, Planner, SETTLE, Timer, TurnState};
use claude_autopilot_core::protocol::{Reply, Request};
use claude_autopilot_core::request::{Compact, DEFAULT_WAIT_TIMEOUT, Then};
use serde_json::{Value, json};

pub const T0: Duration = Duration::from_secs(100);

pub fn hook(v: &Value) -> Input {
    Input::Hook(Hook::from_json(v).expect("test hook reads"))
}

/// A hook event of session `s` with the given fields added.
pub fn ev(name: &str, extra: &Value) -> Input {
    let mut v = json!({"hook_event_name": name, "session_id": "s"});
    if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
        o.extend(e.clone());
    }
    hook(&v)
}

/// A planner past its first `SessionStart` of session `s` and settled to Idle.
pub fn idle() -> Planner {
    let mut p = Planner::new();
    p.on_event(ev("SessionStart", &json!({"source": "startup"})), T0);
    p.on_event(Input::Timer(Timer::Settle), T0 + SETTLE);
    assert_eq!(p.state(), TurnState::Idle);
    p
}

/// The one reply among `actions`.
pub fn reply(actions: &[Action]) -> &Reply {
    let mut r = actions.iter().filter_map(|a| match a {
        Action::Reply(r) => Some(r),
        _ => None,
    });
    let first = r.next().expect("a reply");
    assert!(r.next().is_none(), "more than one reply: {actions:?}");
    first
}

pub fn compact(then: Then) -> Compact {
    Compact {
        instructions: "Keep the task.".into(),
        then,
        wait_pid: None,
        wait_file: None,
        timeout: DEFAULT_WAIT_TIMEOUT,
        handoff: None,
    }
}

pub fn request(p: &mut Planner, r: Request, now: Duration) -> Reply {
    reply(&p.on_event(Input::Request(r), now)).clone()
}

pub fn logs(actions: &[Action]) -> Vec<&str> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Log(l) => Some(l.as_str()),
            _ => None,
        })
        .collect()
}

/// Every byte the actions type, in order.
pub fn written(actions: &[Action]) -> Vec<u8> {
    actions
        .iter()
        .filter_map(|a| match a {
            Action::Write(b) => Some(b.as_slice()),
            _ => None,
        })
        .flatten()
        .copied()
        .collect()
}

/// The last deadline the actions set for `t`.
pub fn timer(actions: &[Action], t: Timer) -> Option<Duration> {
    actions.iter().rev().find_map(|a| match a {
        Action::SetTimer(k, at) if *k == t => Some(*at),
        _ => None,
    })
}

/// What the actions' reply prints, if it is a hook's output.
pub fn printed(actions: &[Action]) -> Option<String> {
    actions.iter().find_map(|a| match a {
        Action::Reply(Reply::Print(p)) => Some(p.clone()),
        _ => None,
    })
}
