//! Compaction and waits: `/compact` typed, its instructions, the continue message, `--then wait`.

use std::time::Duration;

use claude_autopilot_core::planner::{
    Action, COMPACT_CAP, FALLBACK_INSTRUCTIONS, Input, Key, Planner, SETTLE, Timer, TurnState,
    WALL_CHECK, Watch,
};
use claude_autopilot_core::protocol::{Reply, Request};
use claude_autopilot_core::request::{Compact, Then};
use claude_autopilot_core::snapshot::Snapshot;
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
fn the_compacts_own_prompt_id_is_no_turn() {
    let mut r = Run::new();
    let snap = |id: &str| {
        Input::Snapshot(Snapshot::from_json(
            &json!({"session_id": "s", "version": "2.1.340", "prompt_id": id}),
        ))
    };
    r.at(0, snap("p-before"));
    r.compact(compact(Then::Continue));
    // Claude Code's status line reports the `/compact` prompt just after.
    r.at(10, snap("p-compact"));
    assert_eq!(r.p.state(), TurnState::Settling);
    r.at(13, Input::Timer(Timer::Settle));
    assert!(
        r.typed()
            .ends_with("Autopilot: compaction done. Continue the task."),
        "{}",
        r.typed()
    );
    // A later prompt_id is a turn again.
    r.at_ms(13_500, Input::Timer(Timer::Enter));
    r.at(20, snap("p-next"));
    assert_eq!(r.p.state(), TurnState::Busy);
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
    p.on_event(Input::Key(Key::Other), T);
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

/// Requests a compaction, types it and gets its `PreCompact` at 1 s; the user
/// then cancels it, which Claude Code reports with no event at all.
fn cancelled(then: Then) -> Run {
    let mut r = Run::new();
    r.at(0, Input::Request(Request::Compact(compact(then))));
    r.at_ms(500, Input::Timer(Timer::Enter));
    r.at(1, ev("PreCompact", &json!({"trigger": "manual"})));
    r.at(20, Input::Key(Key::Interrupt));
    r
}

#[test]
fn a_turn_after_a_cancelled_compaction_frees_the_session() {
    let mut r = cancelled(Then::Continue);
    let a = r.at(60, ev("UserPromptSubmit", &json!({"prompt": "compact"})));
    assert_eq!(r.p.state(), TurnState::Busy);
    let told = printed(&a).expect("Claude is told");
    assert!(told.contains("cancelled"), "{told}");
    // Asking again works, and only the new request is typed.
    let mut again = compact(Then::Continue);
    again.instructions = "Second.".into();
    let reply = request(
        &mut r.p,
        Request::Compact(again),
        T + Duration::from_secs(61),
    );
    assert!(matches!(reply, Reply::Accepted(_)), "{reply:?}");
    r.at(62, ev("Stop", &json!({})));
    r.at(65, Input::Timer(Timer::Settle));
    r.at_ms(65_500, Input::Timer(Timer::Enter));
    let a = r.at(66, ev("PreCompact", &json!({"trigger": "manual"})));
    assert_eq!(printed(&a).as_deref(), Some("Second."));
    // The first compaction's cap does not end the second.
    r.at(COMPACT_CAP.as_secs() + 1, Input::Timer(Timer::CompactCap));
    assert_eq!(r.p.state(), TurnState::Compacting);
}

#[test]
fn a_turn_before_the_precompact_is_no_cancel() {
    let mut r = Run::new();
    r.at(0, Input::Request(Request::Compact(compact(Then::Continue))));
    r.at_ms(500, Input::Timer(Timer::Enter));
    r.at_ms(510, ev("UserPromptSubmit", &json!({"prompt": "x"})));
    let a = r.at(5, ev("PreCompact", &json!({"trigger": "manual"})));
    assert_eq!(printed(&a).as_deref(), Some("Keep the task."));
}

#[test]
fn a_bare_compact_retyped_after_a_cancel_gets_the_instructions() {
    let mut r = cancelled(Then::Continue);
    let late = 5 * 60;
    r.at(late, Input::Key(Key::Enter));
    let a = r.at(late, ev("PreCompact", &json!({"trigger": "manual"})));
    assert_eq!(printed(&a).as_deref(), Some("Keep the task."));
    // The cap counts from the compaction that runs.
    r.at(COMPACT_CAP.as_secs() + 1, Input::Timer(Timer::CompactCap));
    assert_eq!(r.p.state(), TurnState::Compacting);
    let end = COMPACT_CAP.as_secs() + 2;
    r.at(end, ev("PostCompact", &json!({})));
    r.at(end + 3, Input::Timer(Timer::Settle));
    assert_eq!(
        r.typed(),
        "/compact\rAutopilot: compaction done. Continue the task."
    );
}

#[test]
fn the_users_own_instructions_after_a_cancel_drop_the_request() {
    let mut r = cancelled(Then::Continue);
    let a = r.at(
        30,
        ev(
            "PreCompact",
            &json!({"trigger": "manual", "custom_instructions": "keep X"}),
        ),
    );
    assert_eq!(printed(&a), None);
    r.at(40, ev("PostCompact", &json!({})));
    r.at(100, Input::Timer(Timer::Settle));
    assert_eq!(r.typed(), "/compact\r", "not compacted a second time");
}

#[test]
fn a_bare_compact_by_the_user_carries_out_the_pending_request() {
    let mut r = Run::new();
    r.at(0, Input::Key(Key::Other));
    r.at(0, Input::Request(Request::Compact(compact(Then::Continue))));
    let a = r.at(1, ev("PreCompact", &json!({"trigger": "manual"})));
    assert_eq!(printed(&a).as_deref(), Some("Keep the task."));
    assert!(r.p.pending().is_none());
    r.at(5, ev("PostCompact", &json!({})));
    r.at(60, Input::Timer(Timer::Settle));
    assert!(!r.typed().contains("/compact"), "{}", r.typed());
    assert!(r.typed().contains("compaction done"), "{}", r.typed());
}

#[test]
fn a_turn_before_the_continue_message_receives_it_instead() {
    let mut r = Run::new();
    let mut c = compact(Then::Continue);
    c.handoff = Some("/w/h.md".into());
    r.compact(c);
    // A background task finished during the compaction: its turn comes first.
    let a = r.at(
        11,
        ev(
            "UserPromptSubmit",
            &json!({"prompt": "<task-notification>done</task-notification>"}),
        ),
    );
    let told = printed(&a).expect("context for the turn");
    assert!(
        told.contains("Autopilot: compaction done. Read /w/h.md"),
        "{told}"
    );
    r.at(2000, ev("Stop", &json!({})));
    r.at(2003, Input::Timer(Timer::Settle));
    assert_eq!(r.p.state(), TurnState::Idle);
    assert_eq!(r.typed(), "/compact\r", "no stale continue message");
}

#[test]
fn a_turn_while_the_continue_message_is_typed_leaves_it() {
    let mut r = Run::new();
    r.compact(compact(Then::Continue));
    r.at(13, Input::Timer(Timer::Settle));
    let a = r.at_ms(
        13_200,
        ev(
            "UserPromptSubmit",
            &json!({"prompt": "<task-notification>"}),
        ),
    );
    assert_eq!(printed(&a), None);
    r.at_ms(13_500, Input::Timer(Timer::Enter));
    assert_eq!(r.typed().matches("Autopilot:").count(), 1);
    assert!(r.typed().ends_with("task.\r"), "{}", r.typed());
}

/// A `--then wait` request for `/w/done` or pid 77, compacted; the wait is
/// armed at 10 s and the wall clock first read at 10 s (Unix 1000).
fn waiting(timeout: Duration) -> (Run, Vec<Action>) {
    let mut r = Run::new();
    let mut c = compact(Then::Wait);
    c.wait_file = Some("/w/done".into());
    c.wait_pid = Some(77);
    c.timeout = timeout;
    c.handoff = Some("/w/h.md".into());
    r.at(0, Input::Request(Request::Compact(c)));
    r.at_ms(500, Input::Timer(Timer::Enter));
    r.at(1, ev("PreCompact", &json!({"trigger": "manual"})));
    let armed = r.at(10, ev("PostCompact", &json!({})));
    r.at(10, Input::Wall(1000));
    (r, armed)
}

#[test]
fn then_wait_types_nothing_and_wakes_once() {
    let (mut r, armed) = waiting(Duration::from_hours(12));
    assert!(armed.contains(&Action::Watch(Watch::Pid(77))), "{armed:?}");
    assert!(armed.contains(&Action::Watch(Watch::File("/w/done".into()))));
    r.at(13, Input::Timer(Timer::Settle));
    r.at(90, Input::Timer(Timer::Type));
    assert_eq!(r.typed(), "/compact\r", "nothing typed while waiting");
    assert_eq!(r.p.status_json()["state"], "Waiting");
    let a = r.at(100, Input::PidExited(77));
    assert!(a.contains(&Action::Unwatch));
    let wake = "Autopilot: pid 77 exited. Read /w/h.md and continue.";
    assert!(r.typed().ends_with(wake), "{}", r.typed());
    r.at_ms(100_500, Input::Timer(Timer::Enter));
    r.at(101, ev("UserPromptSubmit", &json!({"prompt": wake})));
    // The other conditions are spent: they wake nothing.
    r.at(200, Input::FileAppeared("/w/done".into()));
    r.at(200, Input::Wall(1_000_000));
    r.at(300, ev("Stop", &json!({})));
    r.at(303, Input::Timer(Timer::Settle));
    assert_eq!(r.typed().matches("Autopilot:").count(), 1, "{}", r.typed());
}

#[test]
fn wake_survives_unrelated_turns() {
    let (mut r, _) = waiting(Duration::from_hours(12));
    // A background task finishing starts a turn of its own meanwhile.
    r.at(
        20,
        ev(
            "UserPromptSubmit",
            &json!({"prompt": "<task-notification>done</task-notification>"}),
        ),
    );
    r.at(40, ev("Stop", &json!({})));
    r.at(43, Input::Timer(Timer::Settle));
    // The file appears while another turn runs: the wake waits for Idle.
    r.at(
        50,
        ev(
            "UserPromptSubmit",
            &json!({"prompt": "<task-notification>x</task-notification>"}),
        ),
    );
    r.at(51, Input::FileAppeared("/w/done".into()));
    assert_eq!(r.typed(), "/compact\r");
    r.at(60, ev("Stop", &json!({})));
    r.at(63, Input::Timer(Timer::Settle));
    assert!(
        r.typed()
            .ends_with("Autopilot: /w/done appeared. Read /w/h.md and continue."),
        "{}",
        r.typed()
    );
}

#[test]
fn then_stop_types_nothing_after_the_compaction() {
    let mut r = Run::new();
    let sent = compact(Then::Stop);
    assert_eq!(Compact::from_json(&sent.to_json()), Some(sent.clone()));
    r.compact(sent);
    r.at(13, Input::Timer(Timer::Settle));
    r.at(90, Input::Timer(Timer::Type));
    assert_eq!(r.p.state(), TurnState::Idle);
    assert_eq!(r.typed(), "/compact\r");
}

/// [`waiting`], with pid 77 gone while a turn runs (from 20 s).
fn fired_during_a_turn() -> Run {
    let (mut r, _) = waiting(Duration::from_hours(12));
    r.at(13, Input::Timer(Timer::Settle));
    r.at(20, ev("UserPromptSubmit", &json!({"prompt": "something"})));
    r.at(21, ev("PreToolUse", &json!({})));
    r.at(30, Input::PidExited(77));
    r
}

#[test]
fn a_new_request_drops_a_wake_that_already_fired() {
    let mut r = fired_during_a_turn();
    r.at(
        31,
        Input::Request(Request::Compact(compact(Then::Continue))),
    );
    let a = r.at(32, ev("PostToolUse", &json!({})));
    assert_eq!(printed(&a), None);
    r.at(40, ev("Stop", &json!({})));
    r.at(43, Input::Timer(Timer::Settle));
    assert_eq!(r.typed(), "/compact\r/compact", "the request comes next");
}

#[test]
fn cancel_drops_a_wake_that_already_fired() {
    let mut r = fired_during_a_turn();
    r.at(31, Input::Request(Request::Cancel));
    r.at(40, ev("Stop", &json!({})));
    r.at(43, Input::Timer(Timer::Settle));
    assert_eq!(r.typed(), "/compact\r");
}

#[test]
fn a_wake_during_a_turn_is_given_to_it_not_typed_after() {
    let mut r = fired_during_a_turn();
    let a = r.at(32, ev("PostToolUse", &json!({})));
    let told = printed(&a).expect("context for the turn");
    assert!(
        told.contains("Autopilot: pid 77 exited. Read /w/h.md and continue. This came during"),
        "{told}"
    );
    let a = r.at(33, ev("PostToolUse", &json!({})));
    assert_eq!(printed(&a), None, "given once");
    r.at(40, ev("Stop", &json!({})));
    r.at(43, Input::Timer(Timer::Settle));
    assert_eq!(r.typed(), "/compact\r", "no stale wake message");
}

#[test]
fn a_turn_before_the_wake_message_receives_it_instead() {
    let (mut r, _) = waiting(Duration::from_hours(12));
    r.at(13, Input::Timer(Timer::Settle));
    // The user is typing: the wake message is held back, then they submit.
    r.at(20, Input::Key(Key::Other));
    r.at(21, Input::PidExited(77));
    let a = r.at(25, ev("UserPromptSubmit", &json!({"prompt": "do this"})));
    let told = printed(&a).expect("context for the turn");
    assert!(told.contains("Autopilot: pid 77 exited."), "{told}");
    r.at(100, ev("Stop", &json!({})));
    r.at(103, Input::Timer(Timer::Settle));
    assert_eq!(r.typed(), "/compact\r", "no stale wake message");
}

#[test]
fn wait_times_out() {
    let (mut r, _) = waiting(Duration::from_mins(90));
    r.at(13, Input::Timer(Timer::Settle));
    r.at(70, Input::Wall(1000 + 90 * 60 - 1));
    assert_eq!(r.typed(), "/compact\r");
    r.at(130, Input::Wall(1000 + 90 * 60));
    assert!(
        r.typed()
            .ends_with("Autopilot: the wait timed out. Read /w/h.md and continue."),
        "{}",
        r.typed()
    );
}

#[test]
fn wall_clock_wake_only_while_waiting() {
    let (mut r, armed) = waiting(Duration::from_hours(12));
    // Armed: the wall clock is read at once, then every minute at most.
    assert_eq!(
        armed
            .iter()
            .filter(|a| matches!(a, Action::SetTimer(Timer::Wall, _)))
            .count(),
        1
    );
    let a = r.at(70, Input::Wall(1060));
    assert_eq!(
        a.iter().find_map(|a| match a {
            Action::SetTimer(Timer::Wall, at) => Some(*at),
            _ => None,
        }),
        Some(T + Duration::from_secs(70) + WALL_CHECK)
    );
    // Near the deadline the check comes sooner.
    let a = r.at(80, Input::Wall(1000 + 12 * 3600 - 5));
    assert!(
        a.contains(&Action::SetTimer(Timer::Wall, T + Duration::from_secs(85))),
        "{a:?}"
    );
    // Cancelled: no more wall-clock wakes.
    let a = r.at(81, Input::Request(Request::Cancel));
    assert!(a.contains(&Action::Unwatch));
    let a = r.at(85, Input::Wall(1000 + 12 * 3600));
    assert!(
        !a.iter()
            .any(|a| matches!(a, Action::SetTimer(Timer::Wall, _))),
        "{a:?}"
    );
    assert_eq!(r.typed(), "/compact\r");
    // Without a wait the planner never asks for the wall clock.
    let mut p = Planner::new();
    let mut all = Vec::new();
    all.extend(p.on_event(ev("SessionStart", &json!({"source": "startup"})), T));
    all.extend(p.on_event(Input::Timer(Timer::Settle), T + SETTLE));
    assert!(
        !all.iter()
            .any(|a| matches!(a, Action::SetTimer(Timer::Wall, _)))
    );
}
