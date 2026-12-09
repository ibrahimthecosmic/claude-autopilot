//! Compaction and waits: `/compact` typed, its instructions, the continue message, `--then wait`.

use std::time::Duration;

use claude_autopilot_core::planner::{
    Action, COMPACT_CAP, FALLBACK_INSTRUCTIONS, Input, Planner, SETTLE, Timer, TurnState,
};
use claude_autopilot_core::protocol::Request;
use claude_autopilot_core::request::{Compact, Then};
use serde_json::json;

use crate::support::{compact, ev, idle, printed, request, written};

const T: Duration = Duration::from_secs(200);

/// Feeds `input` at `now`, collecting what is typed.
struct Run {
    p: Planner,
    typed: Vec<u8>,
}

impl Run {
    fn new() -> Self {
        Run {
            p: idle(),
            typed: Vec::new(),
        }
    }

    fn at(&mut self, secs: u64, input: Input) -> Vec<Action> {
        let a = self.p.on_event(input, T + Duration::from_secs(secs));
        self.typed.extend(written(&a));
        a
    }

    fn at_ms(&mut self, ms: u64, input: Input) -> Vec<Action> {
        let a = self.p.on_event(input, T + Duration::from_millis(ms));
        self.typed.extend(written(&a));
        a
    }

    fn typed(&self) -> String {
        String::from_utf8(self.typed.clone()).expect("text")
    }

    /// Requests `c` at 0 s, and runs its `/compact` through `PreCompact`
    /// (at 1 s) and `PostCompact` (at 10 s); returns what `PreCompact` printed.
    fn compact(&mut self, c: Compact) -> Option<String> {
        self.at(0, Input::Request(Request::Compact(c)));
        self.at_ms(500, Input::Timer(Timer::Enter));
        assert_eq!(self.p.state(), TurnState::Compacting);
        let a = self.at(
            1,
            ev(
                "PreCompact",
                &json!({"trigger": "manual", "custom_instructions": null}),
            ),
        );
        self.at(10, ev("PostCompact", &json!({"trigger": "manual"})));
        self.at(10, ev("SessionStart", &json!({"source": "compact"})));
        printed(&a)
    }
}

#[test]
fn requested_compaction_types_once_and_continues_once() {
    let mut r = Run::new();
    assert_eq!(
        r.compact(compact(Then::Continue)).as_deref(),
        Some("Keep the task.")
    );
    assert_eq!(r.p.state(), TurnState::Settling);
    r.at(13, Input::Timer(Timer::Settle));
    r.at_ms(13_500, Input::Timer(Timer::Enter));
    let continue_text = "Autopilot: compaction done. Continue the task.";
    r.at(
        14,
        ev("UserPromptSubmit", &json!({"prompt": continue_text})),
    );
    assert_eq!(r.p.state(), TurnState::Busy);
    r.at(30, ev("Stop", &json!({})));
    r.at(33, Input::Timer(Timer::Settle));
    r.at(90, Input::Timer(Timer::Type));
    assert_eq!(r.typed(), format!("/compact\r{continue_text}\r"));
    assert!(r.p.failures().is_empty(), "{:?}", r.p.failures());
}

#[test]
fn continue_names_the_handoff_when_there_is_one() {
    let mut r = Run::new();
    let mut c = compact(Then::Continue);
    c.handoff = Some("/w/.tmp/handoff.md".into());
    r.compact(c);
    r.at(13, Input::Timer(Timer::Settle));
    assert!(
        r.typed().ends_with(
            "Autopilot: compaction done. Read /w/.tmp/handoff.md and continue the task."
        ),
        "{}",
        r.typed()
    );
}

#[test]
fn users_own_compact_keeps_its_instructions() {
    let mut p = idle();
    // The user types `/compact keep X` while a request is pending but not
    // yet typed (the user's keys hold the guard off).
    p.on_event(Input::Key(claude_autopilot_core::planner::Key::Other), T);
    request(&mut p, Request::Compact(compact(Then::Continue)), T);
    let a = p.on_event(
        ev(
            "PreCompact",
            &json!({"trigger": "manual", "custom_instructions": "keep X"}),
        ),
        T + Duration::from_secs(1),
    );
    assert_eq!(printed(&a), None);
    assert!(p.pending().is_some(), "the request stays pending");
    p.on_event(ev("PostCompact", &json!({})), T + Duration::from_secs(5));
    // No continue for the user's compaction; the request runs at the next idle.
    let a = p.on_event(Input::Timer(Timer::Settle), T + Duration::from_secs(40));
    assert_eq!(written(&a), b"\x15/compact");
}

#[test]
fn auto_compaction_gets_pending_or_fallback_instructions_and_no_continue() {
    // Mid-turn, nothing pending: the fallback, and back to Busy.
    let mut p = idle();
    p.on_event(ev("UserPromptSubmit", &json!({"prompt": "work"})), T);
    let a = p.on_event(ev("PreCompact", &json!({"trigger": "auto"})), T);
    assert_eq!(printed(&a).as_deref(), Some(FALLBACK_INSTRUCTIONS));
    p.on_event(ev("PostCompact", &json!({})), T + Duration::from_secs(5));
    assert_eq!(p.state(), TurnState::Busy);

    // Mid-turn with a request pending: its instructions, consumed, no continue.
    let mut p = idle();
    p.on_event(ev("UserPromptSubmit", &json!({"prompt": "work"})), T);
    request(&mut p, Request::Compact(compact(Then::Continue)), T);
    let a = p.on_event(ev("PreCompact", &json!({"trigger": "auto"})), T);
    assert_eq!(printed(&a).as_deref(), Some("Keep the task."));
    assert!(p.pending().is_none());
    p.on_event(ev("PostCompact", &json!({})), T + Duration::from_secs(5));
    p.on_event(ev("Stop", &json!({})), T + Duration::from_secs(9));
    let a = p.on_event(Input::Timer(Timer::Settle), T + Duration::from_mins(1));
    assert_eq!(p.state(), TurnState::Idle);
    assert!(
        written(&a).is_empty(),
        "no continue after an automatic compaction"
    );
}

#[test]
fn failed_compaction_ends_idle_with_a_notice() {
    // StopFailure while compacting.
    let mut r = Run::new();
    r.at(0, Input::Request(Request::Compact(compact(Then::Continue))));
    r.at(1, Input::Timer(Timer::Enter));
    r.at(2, ev("PreCompact", &json!({"trigger": "manual"})));
    r.at(3, ev("StopFailure", &json!({"error": "server_error"})));
    assert_eq!(r.p.state(), TurnState::Idle);
    assert_eq!(r.p.failures().len(), 1);
    r.at(30, Input::Timer(Timer::Type));
    assert_eq!(r.typed(), "/compact\r", "nothing typed after the failure");

    // No end within the cap.
    let mut r = Run::new();
    r.at(0, Input::Request(Request::Compact(compact(Then::Continue))));
    r.at(1, Input::Timer(Timer::Enter));
    r.at(2, ev("PreCompact", &json!({"trigger": "manual"})));
    let cap = 1 + COMPACT_CAP.as_secs();
    r.at(cap - 1, Input::Timer(Timer::CompactCap));
    assert_eq!(r.p.state(), TurnState::Compacting);
    r.at(cap, Input::Timer(Timer::CompactCap));
    assert_eq!(r.p.state(), TurnState::Idle);
    assert_eq!(r.p.failures().len(), 1);
    // A late PostCompact changes nothing and types nothing.
    r.at(cap + 5, ev("PostCompact", &json!({})));
    r.at(cap + 60, Input::Timer(Timer::Settle));
    assert_eq!(r.typed(), "/compact\r");
}

#[test]
fn then_wait_types_nothing_and_wakes_once() {
    let mut r = Run::new();
    let mut c = compact(Then::Wait);
    c.wait_file = Some("/w/done".into());
    r.compact(c);
    r.at(10 + SETTLE.as_secs(), Input::Timer(Timer::Settle));
    r.at(90, Input::Timer(Timer::Type));
    assert_eq!(
        r.typed(),
        "/compact\r",
        "nothing typed after a --then wait compaction"
    );
}
