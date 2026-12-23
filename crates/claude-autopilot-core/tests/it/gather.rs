//! Gathering before an account switch: who is asked, who holds, when the switch goes on.

use std::time::Duration;

use claude_autopilot_core::planner::{
    Action, CACHE_LIFE, Cswap, GATHER_KEYS, GATHER_MAX, Input, Key, Peer, PeerState, SWITCH_MAX,
    SwitchRecord, Timer, Want,
};
use claude_autopilot_core::protocol::Request;
use claude_autopilot_core::request::Then;
use claude_autopilot_core::snapshot::Snapshot;
use serde_json::json;

use crate::limits::{LATER, Run, SOON, account_planner, acct, has};
use crate::support::{compact, ev, printed};

const ME: u32 = 10;
const OTHER: u32 = 20;

fn peer(state: PeerState) -> Input {
    Input::Peers(vec![Peer {
        pid: OTHER,
        state: Some(state),
    }])
}

/// A peer waiting to leave account 4 since `since_ms`.
fn wanting(since_ms: u64) -> Input {
    peer(PeerState {
        want: Some(Want { from: 4, since_ms }),
        ..PeerState::default()
    })
}

fn published(a: &[Action]) -> Option<PeerState> {
    a.iter().rev().find_map(|a| match a {
        Action::Publish(s) => Some(s.clone()),
        _ => None,
    })
}

fn ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).expect("fits")
}

/// An exhausted session on account 4 with one busy, large peer, whose
/// compaction just ended; and its want.
fn wanter() -> (Run, Want) {
    let mut r = Run::new();
    r.p.set_pid(ME);
    r.feed(peer(PeerState {
        light: false,
        ..PeerState::default()
    }));
    let end = r.compact(compact(Then::Continue));
    assert!(!has(&end, &Action::Lock), "{end:?}");
    assert!(has(&end, &Action::ReadPeers), "{end:?}");
    let want = published(&end).expect("published").want.expect("a want");
    assert_eq!(want.from, 4);
    (r, want)
}

/// A session on account 4, not exhausted, with `tokens` of context.
fn session(tokens: u64) -> Run {
    let mut r = Run::on(account_planner(4));
    r.p.set_pid(ME);
    context(&mut r, tokens);
    r
}

fn context(r: &mut Run, tokens: u64) {
    let s = Snapshot::from_json(&json!({"session_id": "s",
        "context_window": {"current_usage": {"input_tokens": tokens,
            "cache_read_input_tokens": 0, "cache_creation_input_tokens": 0}, "context_window_size": 1_000_000}}));
    assert_eq!(s.context_tokens.known(), Some(&tokens));
    r.feed(Input::Snapshot(s));
}

fn finish_switch(r: &mut Run) -> Vec<Action> {
    r.feed(Input::Locked(true));
    r.status(4);
    let a = r.list(&[
        acct(1, "ok", (10.0, Some(SOON)), (50.0, Some(LATER))),
        acct(4, "ok", (95.0, Some(SOON)), (10.0, Some(LATER))),
    ]);
    assert!(has(&a, &Action::Cswap(Cswap::Switch(1))), "{a:?}");
    r.cswap(Cswap::Switch(1), Ok(String::new()))
}

#[test]
fn peer_state_survives_json_and_bad_input_does_not_read() {
    let s = PeerState {
        want: Some(Want {
            from: 4,
            since_ms: 7,
        }),
        light: false,
        ready: vec![(20, 9)],
    };
    assert_eq!(PeerState::from_json(&s.to_json()), Some(s.clone()));
    let mut v = s.to_json();
    v["v"] = 2.into();
    assert_eq!(PeerState::from_json(&v), None);
    let mut v = s.to_json();
    v["ready"] = json!([[1]]);
    assert_eq!(PeerState::from_json(&v), None);
    v["ready"] = json!(vec![[1, 1]; 65]);
    assert_eq!(PeerState::from_json(&v), None);
}

#[test]
fn alone_switches_at_once() {
    let mut r = Run::new();
    assert!(has(&r.compact(compact(Then::Continue)), &Action::Lock));
}

#[test]
fn waits_for_every_peer_then_switches() {
    let (mut r, want) = wanter();
    assert_eq!(r.idle(), "", "holds its continue message");
    // Ready for another want is not ready for this one.
    let state = |since| PeerState {
        ready: vec![(ME, since)],
        ..PeerState::default()
    };
    assert!(!has(&r.feed(peer(state(1))), &Action::Lock));
    assert!(has(&r.feed(peer(state(want.since_ms))), &Action::Lock));
    let a = finish_switch(&mut r);
    let at = |f: &dyn Fn(&Action) -> bool| a.iter().position(f).expect("present");
    let record = at(&|x| matches!(x, Action::RecordSwitch(s) if s.to == 1 && s.times.len() == 1));
    assert!(record < at(&|x| *x == Action::Unlock));
    assert!(record < at(&|x| matches!(x, Action::Publish(s) if s.want.is_none())));
    assert!(r.idle().contains("compaction done"));
}

#[test]
fn gives_up_waiting_after_ten_minutes() {
    let (mut r, _) = wanter();
    let a = r
        .after(GATHER_MAX.saturating_sub(Duration::from_secs(1)))
        .feed(Input::Timer(Timer::Gather));
    assert!(!has(&a, &Action::Lock));
    let a = r
        .after(Duration::from_secs(1))
        .feed(Input::Timer(Timer::Gather));
    assert!(has(&a, &Action::Lock), "{a:?}");
}

#[test]
fn a_dead_peer_is_not_waited_for() {
    let (mut r, _) = wanter();
    let a = r
        .after(Duration::from_secs(5))
        .feed(Input::Timer(Timer::Gather));
    assert!(has(&a, &Action::ReadPeers));
    assert!(has(&r.feed(Input::Peers(Vec::new())), &Action::Lock));
}

#[test]
fn an_unreadable_peer_is_not_ready() {
    let (mut r, _) = wanter();
    let a = r.feed(Input::Peers(vec![Peer {
        pid: OTHER,
        state: None,
    }]));
    assert!(!has(&a, &Action::Lock));
}

#[test]
fn a_busy_peer_gets_a_notice_once() {
    let mut r = session(300_000);
    r.feed(ev("UserPromptSubmit", &json!({"prompt": "work"})));
    let since = ms(r.now);
    let a = r.feed(wanting(since));
    assert!(published(&a).is_none_or(|s| s.ready.is_empty()), "{a:?}");
    let told = printed(&r.feed(ev("PostToolUse", &json!({})))).expect("told");
    assert!(told.contains("you continue after the switch"), "{told}");
    r.after(Duration::from_mins(5));
    let again = printed(&r.feed(ev("PostToolUse", &json!({}))));
    assert!(!again.is_some_and(|t| t.contains("another session")));
    // Its compaction makes it ready, whatever the context is after it.
    r.feed(ev("Stop", &json!({})));
    r.after(Duration::from_secs(3))
        .feed(Input::Timer(Timer::Settle));
    let a = r.compact(compact(Then::Continue));
    assert_eq!(published(&a).expect("published").ready, [(OTHER, since)]);
}

#[test]
fn an_idle_peer_is_asked_to_hand_off() {
    let mut r = session(300_000);
    let since = ms(r.now);
    r.feed(wanting(since));
    let asked = r.idle();
    assert!(
        asked.contains("Start no new work: write the handoff"),
        "{asked}"
    );
    assert!(
        asked.ends_with("--then stop --file <instructions>.\r"),
        "{asked}"
    );
    // Once, even when Claude does nothing about it.
    let prompt = asked.trim_end_matches('\r');
    r.feed(ev("UserPromptSubmit", &json!({"prompt": prompt})));
    r.feed(ev("Stop", &json!({})));
    assert_eq!(r.idle(), "");
}

#[test]
fn recent_keys_keep_an_idle_peer_unasked() {
    let mut r = session(300_000);
    r.feed(Input::Key(Key::Other));
    r.after(Duration::from_mins(1));
    let since = ms(r.now);
    r.feed(wanting(since));
    assert_eq!(r.idle(), "");
    r.after(GATHER_KEYS).feed(Input::Timer(Timer::Gather));
    assert!(r.idle().contains("another session"));
}

#[test]
fn a_cold_peer_is_ready() {
    let mut r = session(300_000);
    r.after(CACHE_LIFE);
    let since = ms(r.now);
    let a = r.feed(wanting(since));
    assert_eq!(published(&a).expect("published").ready, [(OTHER, since)]);
    assert_eq!(r.idle(), "", "left alone");
}

#[test]
fn a_ready_peer_types_nothing_until_released() {
    let mut r = session(50_000);
    let since = ms(r.now);
    let a = r.feed(wanting(since));
    assert_eq!(published(&a).expect("published").ready, [(OTHER, since)]);
    // Its own compaction still runs; the continue message waits.
    r.compact(compact(Then::Continue));
    assert_eq!(r.idle(), "");
    assert_eq!(r.p.status_json()["state"], "Waiting");
    r.feed(Input::Peers(Vec::new()));
    assert!(r.idle().contains("compaction done"));
}

#[test]
fn a_want_from_another_account_holds_nothing() {
    let mut r = session(50_000);
    r.feed(peer(PeerState {
        want: Some(Want {
            from: 2,
            since_ms: ms(r.now),
        }),
        ..PeerState::default()
    }));
    r.compact(compact(Then::Continue));
    assert!(r.idle().contains("compaction done"));
}

#[test]
fn a_due_message_or_a_wait_survives_the_gathering() {
    // A wait armed: the session is told to renew it.
    let mut r = session(50_000);
    let mut c = compact(Then::Wait);
    c.wait_file = Some("/w/done".into());
    r.compact(c);
    r.idle();
    context(&mut r, 300_000);
    r.after(Duration::from_secs(1));
    let since = ms(r.now);
    r.feed(wanting(since));
    let asked = r.idle();
    assert!(
        asked.contains("--then wait, with the wait condition"),
        "{asked}"
    );
    // It fires while the session answers: kept, not given to that turn.
    let prompt = asked.trim_end_matches('\r');
    let a = r.feed(ev("UserPromptSubmit", &json!({"prompt": prompt})));
    assert_eq!(printed(&a), None);
    r.feed(Input::FileAppeared("/w/done".into()));
    assert_eq!(printed(&r.feed(ev("PostToolUse", &json!({})))), None);
    r.feed(ev("Stop", &json!({})));
    assert_eq!(r.idle(), "");
    r.feed(Input::Peers(Vec::new()));
    assert!(r.idle().contains("/w/done appeared"));
}

#[test]
fn a_rate_limit_does_not_gather() {
    let mut r = session(300_000);
    r.feed(peer(PeerState {
        light: false,
        ..PeerState::default()
    }));
    let a = r.feed(ev("StopFailure", &json!({"error": "rate_limit"})));
    assert!(has(&a, &Action::Lock), "{a:?}");
    // Nor does it go on gathering.
    let (mut r, _) = wanter();
    let a = r.feed(ev("StopFailure", &json!({"error": "rate_limit"})));
    assert!(has(&a, &Action::Lock), "{a:?}");
}

#[test]
fn cancel_leaves_the_gathering() {
    let mut r = session(300_000);
    let since = ms(r.now);
    r.feed(ev("UserPromptSubmit", &json!({"prompt": "work"})));
    r.feed(wanting(since));
    let a = r.feed(Input::Request(Request::Cancel));
    assert_eq!(published(&a).expect("published").ready, [(OTHER, since)]);
    // In the wanter it ends the check.
    let (mut r, _) = wanter();
    let a = r.feed(Input::Request(Request::Cancel));
    assert_eq!(published(&a).expect("published").want, None);
    assert!(!has(&a, &Action::Unlock), "the lock was never taken");
    assert_eq!(r.idle(), "");
}

fn record(to: u64, times: Vec<Duration>) -> Input {
    Input::Switched(SwitchRecord {
        to,
        email: Some(format!("a{to}@x")),
        times,
    })
}

#[test]
fn a_recorded_switch_moves_the_account_and_arms_the_dialog() {
    let (mut r, _) = wanter();
    let a = r.feed(record(2, vec![r.now]));
    assert_eq!(r.p.account(), Some(2));
    assert!(r.p.reads_screen(), "the dialog is answered");
    assert!(!r.p.exhausted());
    assert!(
        !has(&a, &Action::Lock) && !has(&a, &Action::Unlock),
        "{a:?}"
    );
    assert!(r.idle().contains("compaction done"), "goes on");
}

#[test]
fn the_switch_bound_is_shared() {
    let mut r = Run::new();
    r.feed(Input::SwitchTimes(vec![r.now; SWITCH_MAX]));
    r.compact(compact(Then::Continue));
    r.feed(Input::Locked(true));
    r.status(4);
    let a = r.list(&[acct(1, "ok", (10.0, Some(SOON)), (50.0, Some(LATER)))]);
    assert!(!has(&a, &Action::Cswap(Cswap::Switch(1))), "{a:?}");
    assert!(r.failures()[0].contains("account switches within an hour"));
}
