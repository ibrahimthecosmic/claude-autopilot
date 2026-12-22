//! Notices and hook output: what each hook prints, and when.

use std::time::Duration;

use claude_autopilot_core::config::{Config, HandoffAt};
use claude_autopilot_core::planner::{
    Input, NOTICE_GAP, Planner, SETTLE, Timer, TurnState, agent_guide,
};
use claude_autopilot_core::protocol::Request;
use claude_autopilot_core::request::Then;
use claude_autopilot_core::snapshot::Snapshot;
use serde_json::{Value, json};

use crate::support::{T0, compact, ev, printed, request};

const T: Duration = Duration::from_secs(200);

fn planner(handoff_at: HandoffAt) -> Planner {
    let mut p = Planner::with_config(Config {
        handoff_at,
        context_window: 1_000_000,
        ..Config::default()
    });
    p.on_event(ev("SessionStart", &json!({"source": "startup"})), T0);
    p.on_event(Input::Timer(Timer::Settle), T0 + SETTLE);
    p
}

fn context(p: &mut Planner, tokens: u64, window: u64, now: Duration) {
    let v = json!({"session_id": "s", "context_window": {
        "context_window_size": window,
        "current_usage": {"input_tokens": tokens, "cache_read_input_tokens": 0,
                          "cache_creation_input_tokens": 0},
    }});
    p.on_event(Input::Snapshot(Snapshot::from_json(&v)), now);
}

/// The additional context a `UserPromptSubmit` at `now` gets, if any.
fn on_prompt(p: &mut Planner, now: Duration) -> Option<String> {
    let a = p.on_event(ev("UserPromptSubmit", &json!({"prompt": "go"})), now);
    printed(&a).map(|out| {
        let v: Value = serde_json::from_str(&out).expect("JSON");
        assert_eq!(v["hookSpecificOutput"]["hookEventName"], "UserPromptSubmit");
        v["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .expect("text")
            .to_owned()
    })
}

#[test]
fn context_notice_at_threshold_and_every_further_10_percent() {
    let mut p = planner(HandoffAt::Tokens(350_000));
    context(&mut p, 349_999, 1_000_000, T);
    assert_eq!(on_prompt(&mut p, T), None);
    context(&mut p, 350_000, 1_000_000, T);
    let n = on_prompt(&mut p, T).expect("raised at the threshold");
    assert!(
        n.starts_with("Autopilot: the context is at 350k tokens (35% of the window), past the handoff threshold (350k).")
            && n.contains("claude-autopilot request compact --file"),
        "{n}"
    );
    // Within the same tenth: not raised again (and not due before the gap).
    context(&mut p, 449_999, 1_000_000, T + NOTICE_GAP);
    let again = on_prompt(&mut p, T + NOTICE_GAP).expect("redelivered after the gap");
    assert!(again.contains("350k tokens"), "{again}");
    // The next tenth raises it afresh, with the new figure.
    context(&mut p, 450_000, 1_000_000, T + NOTICE_GAP);
    let next = on_prompt(&mut p, T + NOTICE_GAP).expect("raised at +10%");
    assert!(next.contains("450k tokens (45% of the window)"), "{next}");
}

#[test]
fn threshold_is_clamped_to_85_percent_and_0_turns_it_off() {
    // 35% of a configured 1M window is 350k, but this session's window is
    // 200k: the threshold is 85% of 200k.
    let mut p = planner(HandoffAt::Percent(35));
    context(&mut p, 169_999, 200_000, T);
    assert_eq!(on_prompt(&mut p, T), None);
    context(&mut p, 170_000, 200_000, T);
    let n = on_prompt(&mut p, T).expect("raised at 85%");
    assert!(n.contains("threshold (170k)"), "{n}");

    let mut p = planner(HandoffAt::Off);
    context(&mut p, 990_000, 1_000_000, T);
    assert_eq!(on_prompt(&mut p, T), None);
}

#[test]
fn delivered_at_most_3_times_2_min_apart() {
    let mut p = planner(HandoffAt::Tokens(100_000));
    context(&mut p, 100_000, 1_000_000, T);
    let mut got = Vec::new();
    for i in 0..10u32 {
        // Every minute: only every second one is past the gap.
        let now = T + Duration::from_mins(1) * i;
        got.push(on_prompt(&mut p, now).is_some());
        p.on_event(ev("Stop", &json!({"stop_hook_active": true})), now);
    }
    assert_eq!(
        got,
        [
            true, false, true, false, true, false, false, false, false, false
        ]
    );
}

#[test]
fn held_while_compacting_and_cleared_after() {
    let mut p = planner(HandoffAt::Tokens(100_000));
    // A failure and the context notice are both pending; a compact request
    // holds them and clears the context notice (it asked for the request).
    context(&mut p, 200_000, 1_000_000, T);
    request(&mut p, Request::Compact(compact(Then::Continue)), T);
    assert_eq!(
        on_prompt(&mut p, T),
        None,
        "held while a request is pending"
    );
    let status = p.status_json();
    assert_eq!(status["notices"], json!([]), "{status}");
    // A failure while compacting is held until the compaction is over.
    let mut p = planner(HandoffAt::Tokens(100_000));
    context(&mut p, 200_000, 1_000_000, T);
    p.on_event(
        ev(
            "PreCompact",
            &json!({"trigger": "manual", "custom_instructions": "x"}),
        ),
        T,
    );
    assert_eq!(p.state(), TurnState::Compacting);
    // A tool's hook can still arrive during a compaction; a prompt cannot.
    let a = p.on_event(ev("PostToolUse", &json!({})), T);
    assert_eq!(printed(&a), None, "held while compacting");
    p.on_event(ev("PostCompact", &json!({})), T);
    // The compaction cleared the context notice; a later snapshot below the
    // threshold raises nothing.
    context(&mut p, 20_000, 1_000_000, T + SETTLE);
    assert_eq!(on_prompt(&mut p, T + NOTICE_GAP), None);
    // Past the threshold again: raised again.
    context(&mut p, 150_000, 1_000_000, T + NOTICE_GAP);
    assert!(on_prompt(&mut p, T + NOTICE_GAP * 2).is_some());
}

#[test]
fn subagent_events_receive_no_notice() {
    let mut p = planner(HandoffAt::Tokens(100_000));
    context(&mut p, 200_000, 1_000_000, T);
    for name in ["PostToolUse", "Stop", "UserPromptSubmit"] {
        let a = p.on_event(ev(name, &json!({"agent_id": "a1", "prompt": "p"})), T);
        assert_eq!(printed(&a), None, "{name}");
    }
    // The main thread still gets it.
    let a = p.on_event(ev("PostToolUse", &json!({})), T);
    let out: Value = serde_json::from_str(&printed(&a).expect("printed")).expect("JSON");
    assert_eq!(out["hookSpecificOutput"]["hookEventName"], "PostToolUse");
}

#[test]
fn stop_is_blocked_with_the_notice_unless_stop_hook_active() {
    let mut p = planner(HandoffAt::Tokens(100_000));
    p.on_event(ev("UserPromptSubmit", &json!({"prompt": "go"})), T);
    context(&mut p, 200_000, 1_000_000, T);
    // Already continued by a Stop hook: not blocked again.
    let a = p.on_event(ev("Stop", &json!({"stop_hook_active": true})), T);
    assert_eq!(printed(&a), None);
    assert_eq!(p.state(), TurnState::Settling);
    let a = p.on_event(ev("Stop", &json!({"stop_hook_active": false})), T + SETTLE);
    let out: Value = serde_json::from_str(&printed(&a).expect("printed")).expect("JSON");
    assert_eq!(out["decision"], "block");
    assert!(
        out["reason"]
            .as_str()
            .expect("reason")
            .contains("past the handoff threshold")
    );
    assert_eq!(
        p.state(),
        TurnState::Busy,
        "a blocked Stop keeps the turn going"
    );
}

#[test]
fn session_start_prints_the_agent_guide_and_the_handoff_line() {
    let guide = agent_guide(false);
    assert!(guide.contains("Poweroff is not allowed in this session."));
    let allowed = agent_guide(true);
    assert!(
        allowed.contains("Poweroff is allowed in this session")
            && allowed.contains("`claude-autopilot request poweroff`"),
        "{allowed}"
    );
    let mut p = Planner::with_config(Config {
        poweroff: true,
        ..Config::default()
    });
    let a = p.on_event(ev("SessionStart", &json!({"source": "startup"})), T0);
    assert_eq!(printed(&a).as_deref(), Some(allowed.as_str()));
    let mut p = Planner::new();
    let a = p.on_event(ev("SessionStart", &json!({"source": "startup"})), T0);
    assert_eq!(printed(&a).as_deref(), Some(guide.as_str()));
    p.on_event(Input::Timer(Timer::Settle), T0 + SETTLE);
    // A compaction the wrapper typed for a request naming a handoff.
    let mut c = compact(Then::Continue);
    c.handoff = Some("/w/.tmp/handoff.md".into());
    request(&mut p, Request::Compact(c), T);
    p.on_event(Input::Timer(Timer::Enter), T + Duration::from_secs(1));
    p.on_event(
        ev("PreCompact", &json!({"trigger": "manual"})),
        T + Duration::from_secs(2),
    );
    let a = p.on_event(
        ev("SessionStart", &json!({"source": "compact"})),
        T + Duration::from_secs(9),
    );
    let out = printed(&a).expect("printed");
    assert_eq!(
        out,
        format!("{guide}\n\nCompacted by autopilot; read /w/.tmp/handoff.md first.")
    );
    // The line comes once: a later SessionStart has the guide only.
    let a = p.on_event(
        ev("SessionStart", &json!({"source": "compact"})),
        T + Duration::from_secs(10),
    );
    assert_eq!(printed(&a).as_deref(), Some(guide.as_str()));
}
