//! Limits: the quota notice, the account check, switches, limit waits and failures.

use claude_autopilot_core::cswap::{
    Choice, Current, List, Rules, Status, Usage, choose, known_available_at, read_list,
    read_status, switch_back, switch_back_due,
};
use claude_autopilot_core::policy::{Policy, Threshold};
use serde_json::{Value, json};

const WARN: Rules<'static> = Rules {
    policy: None,
    base: Threshold {
        five_hour: 90,
        seven_day: 90,
    },
};
const MARGIN: i64 = 300;
/// 2026-12-12T20:40:00Z, and a day later.
pub(crate) const SOON: i64 = 1_797_108_000;
pub(crate) const LATER: i64 = SOON + 86_400;

fn iso(t: i64) -> String {
    claude_autopilot_core::utc::timestamp(t, 0).replace(".000Z", "Z")
}

/// A `cswap list --json` account: slot, `usageStatus`, (5h pct, reset), (7d pct, reset);
/// its email is `a<slot>@x`.
pub(crate) fn acct(
    n: u64,
    status: &str,
    five: (f64, Option<i64>),
    seven: (f64, Option<i64>),
) -> Value {
    let w = |(p, r): (f64, Option<i64>)| json!({"label": "x", "pct": p, "resetsAt": r.map(iso)});
    json!({"number": n, "email": format!("a{n}@x"), "active": false, "usageStatus": status,
           "usage": {"fiveHour": w(five), "sevenDay": w(seven)}})
}

pub(crate) fn list(active: u64, accounts: &[Value]) -> List {
    let text = json!({"schemaVersion": 1, "activeAccountNumber": active, "accounts": accounts});
    read_list(&text.to_string()).expect("test list reads")
}

fn current(n: u64) -> Current<'static> {
    Current {
        number: n,
        email: None,
        snapshot: None,
        rate_limited: false,
    }
}

#[test]
fn cswap_output_is_read_and_bad_output_is_a_failure() {
    assert_eq!(
        read_status(r#"{"schemaVersion":1,"activeAccountNumber":4,"managed":true}"#),
        Ok(Status {
            number: 4,
            email: None
        })
    );
    assert_eq!(
        read_status(r#"{"schemaVersion":1,"activeAccountNumber":2,"email":"b@x"}"#),
        Ok(Status {
            number: 2,
            email: Some("b@x".into())
        })
    );
    let l = list(
        4,
        &[
            acct(1, "ok", (0.0, None), (19.0, Some(LATER))),
            acct(4, "stale", (7.0, Some(SOON)), (76.0, Some(LATER))),
        ],
    );
    assert_eq!(l.active, 4);
    assert_eq!(l.accounts.len(), 2);
    assert!(l.accounts[0].usage_ok && !l.accounts[1].usage_ok);
    assert_eq!(
        l.accounts[0].five_hour,
        Usage {
            pct: Some(0.0),
            resets_at: None
        }
    );
    assert_eq!(
        l.accounts[1].seven_day,
        Usage {
            pct: Some(76.0),
            resets_at: Some(LATER)
        }
    );
    // An account without usage is kept, with nothing known.
    let bare = json!({"schemaVersion": 1, "activeAccountNumber": 1,
        "accounts": [{"number": 1, "active": true, "usageStatus": "error", "usage": null}]});
    let l = read_list(&bare.to_string()).expect("no usage reads");
    assert_eq!(l.accounts[0].five_hour, Usage::default());

    for bad in [
        "not json".to_owned(),
        json!({"schemaVersion": 2, "activeAccountNumber": 1, "accounts": []}).to_string(),
        json!({"activeAccountNumber": 1, "accounts": []}).to_string(),
        json!({"schemaVersion": 1, "accounts": []}).to_string(),
        json!({"schemaVersion": 1, "activeAccountNumber": 1}).to_string(),
        json!({"schemaVersion": 1, "activeAccountNumber": 1, "accounts": [{"number": 1}]}).to_string(),
        json!({"schemaVersion": 1, "activeAccountNumber": 1, "accounts": [{"number": 1, "usageStatus": "ok",
            "usage": {"fiveHour": {"pct": "high"}}}]}).to_string(),
        json!({"schemaVersion": 1, "activeAccountNumber": 1, "accounts": [{"number": 1, "usageStatus": "ok",
            "usage": {"fiveHour": {"pct": 1, "resetsAt": "tomorrow"}}}]}).to_string(),
    ] {
        assert!(read_list(&bad).is_err(), "{bad}");
    }
    assert!(read_status(r#"{"schemaVersion":1}"#).is_err());
    assert!(read_status(r#"{"schemaVersion":3,"activeAccountNumber":1}"#).is_err());
}

#[test]
fn the_available_account_with_the_lowest_window_is_chosen() {
    let l = list(
        4,
        &[
            acct(1, "ok", (10.0, Some(SOON)), (60.0, Some(LATER))), // max 60
            acct(2, "ok", (50.0, Some(SOON)), (20.0, Some(LATER))), // max 50
            acct(3, "ok", (50.0, Some(SOON)), (40.0, Some(LATER))), // max 50, higher slot
            acct(5, "stale", (0.0, None), (0.0, None)),             // not fetched now
            acct(6, "ok", (95.0, Some(SOON)), (0.0, None)),         // past the threshold
            acct(4, "ok", (0.0, None), (0.0, None)),                // the current one
        ],
    );
    assert_eq!(choose(&l, &current(4), &WARN, MARGIN), Choice::Switch(2));
    // A window at exactly the threshold is not below it.
    let l = list(4, &[acct(1, "ok", (90.0, Some(SOON)), (0.0, None))]);
    assert_ne!(choose(&l, &current(4), &WARN, MARGIN), Choice::Switch(1));
}

#[test]
fn no_account_available_waits_for_the_earliest_reset_plus_margin() {
    // Account 1 is free at its 7-day reset (the latest window past the
    // threshold), account 2 at its 5-hour reset: 2 is earlier.
    let l = list(
        4,
        &[
            acct(1, "ok", (95.0, Some(SOON)), (92.0, Some(LATER))),
            acct(2, "ok", (99.0, Some(SOON + 60)), (10.0, Some(LATER))),
            acct(4, "ok", (100.0, Some(LATER)), (50.0, Some(LATER))),
        ],
    );
    assert_eq!(
        choose(&l, &current(4), &WARN, MARGIN),
        Choice::Wait {
            switch: Some(2),
            until: SOON + 60 + MARGIN
        }
    );
    // The current account, from its snapshot, resets first: no switch.
    let cur = Current {
        number: 4,
        email: None,
        snapshot: Some([
            Usage {
                pct: Some(97.0),
                resets_at: Some(SOON),
            },
            Usage {
                pct: Some(5.0),
                resets_at: None,
            },
        ]),
        rate_limited: false,
    };
    assert_eq!(
        choose(&l, &cur, &WARN, MARGIN),
        Choice::Wait {
            switch: None,
            until: SOON + MARGIN
        }
    );
    // A tie goes to the current account.
    let l2 = list(
        4,
        &[
            acct(1, "ok", (95.0, Some(SOON)), (0.0, None)),
            acct(4, "ok", (95.0, Some(SOON)), (0.0, None)),
        ],
    );
    assert_eq!(
        choose(&l2, &current(4), &WARN, MARGIN),
        Choice::Wait {
            switch: None,
            until: SOON + MARGIN
        }
    );
    // Exhausted by a rate_limit failure alone: its earliest reset.
    let l3 = list(4, &[acct(4, "ok", (40.0, Some(LATER)), (80.0, Some(SOON)))]);
    let limited = Current {
        rate_limited: true,
        ..current(4)
    };
    assert_eq!(
        choose(&l3, &limited, &WARN, MARGIN),
        Choice::Wait {
            switch: None,
            until: SOON + MARGIN
        }
    );
    // A stale account's reset is not trusted.
    let l4 = list(
        4,
        &[
            acct(1, "stale", (95.0, Some(SOON)), (0.0, None)),
            acct(4, "ok", (95.0, Some(LATER)), (0.0, None)),
        ],
    );
    assert_eq!(
        choose(&l4, &current(4), &WARN, MARGIN),
        Choice::Wait {
            switch: None,
            until: LATER + MARGIN
        }
    );
}

#[test]
fn no_computable_reset_is_a_failure_and_no_action() {
    // Every window past the threshold has no reset.
    let l = list(
        4,
        &[
            acct(1, "ok", (95.0, None), (0.0, None)),
            acct(4, "ok", (99.0, None), (0.0, None)),
        ],
    );
    assert_eq!(choose(&l, &current(4), &WARN, MARGIN), Choice::Nothing);
    // The current account missing from the list, others stale.
    let l = list(4, &[acct(1, "stale", (95.0, Some(SOON)), (0.0, None))]);
    assert_eq!(choose(&l, &current(4), &WARN, MARGIN), Choice::Nothing);
}

// The planner's side: the current account, counted snapshots, the quota
// notice and exhaustion.

use std::time::Duration;

use claude_autopilot_core::planner::{Cswap, Input, NOTICE_GAP, Planner};
use claude_autopilot_core::protocol::Request;
use claude_autopilot_core::request::Then;
use claude_autopilot_core::snapshot::Snapshot;

use crate::support::{compact, ev, idle, logs, printed, request};

pub(crate) const T: Duration = Duration::from_secs(200);

/// A snapshot of session `s`: prompt id, 5-hour and 7-day percentages.
pub(crate) fn usage(
    p: &mut Planner,
    prompt: &str,
    five: f64,
    seven: f64,
    now: Duration,
) -> Vec<claude_autopilot_core::planner::Action> {
    let v = json!({"session_id": "s", "prompt_id": prompt, "rate_limits": {
        "five_hour": {"used_percentage": five, "resets_at": SOON},
        "seven_day": {"used_percentage": seven, "resets_at": LATER},
    }});
    p.on_event(Input::Snapshot(Snapshot::from_json(&v)), now)
}

fn status_result(p: &mut Planner, n: u64) -> Vec<claude_autopilot_core::planner::Action> {
    let out = json!({"schemaVersion": 1, "activeAccountNumber": n}).to_string();
    p.on_event(Input::Cswap(Cswap::Status, Ok(out)), T)
}

/// The additional context a `UserPromptSubmit` at `now` gets, if any.
pub(crate) fn notice(p: &mut Planner, now: Duration) -> Option<String> {
    let a = p.on_event(ev("UserPromptSubmit", &json!({"prompt": "go"})), now);
    printed(&a).map(|out| {
        let v: Value = serde_json::from_str(&out).expect("JSON");
        v["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .expect("text")
            .to_owned()
    })
}

pub(crate) fn account_planner(n: u64) -> Planner {
    let mut p = idle();
    assert_eq!(
        p.start().last(),
        Some(&claude_autopilot_core::planner::Action::Cswap(
            Cswap::Status
        ))
    );
    status_result(&mut p, n);
    assert_eq!(p.account(), Some(n));
    p
}

#[test]
fn quota_notice_per_key_held_and_cleared_on_compaction() {
    let mut p = account_planner(4);
    usage(&mut p, "p1", 89.0, 50.0, T);
    assert_eq!(notice(&mut p, T), None);
    assert!(!p.exhausted());
    usage(&mut p, "p1", 91.4, 50.0, T);
    assert!(p.exhausted());
    let n = notice(&mut p, T).expect("raised at the threshold");
    assert_eq!(
        n,
        "Autopilot: this account's 5-hour usage is at 91% (resets 2026-12-12 20:40 UTC), past the \
         warning threshold (90%). Stop starting new work; finish or park the current step, write \
         the handoff, then run claude-autopilot request compact --file <instructions>; the \
         wrapper switches accounts after the compaction."
    );
    // The same key is not raised again; the pending notice is redelivered
    // after the gap, at most 3 times.
    usage(&mut p, "p1", 95.0, 50.0, T);
    assert_eq!(notice(&mut p, T + Duration::from_secs(1)), None);
    assert!(notice(&mut p, T + NOTICE_GAP).is_some());
    assert!(notice(&mut p, T + NOTICE_GAP * 2).is_some());
    assert_eq!(notice(&mut p, T + NOTICE_GAP * 3), None);
    // The 7-day window is another key.
    usage(&mut p, "p1", 95.0, 90.0, T);
    let n = notice(&mut p, T + NOTICE_GAP * 4).expect("7-day raised");
    assert!(n.contains("7-day usage is at 90%"), "{n}");

    // Held while a compact request is pending; cleared by it.
    let mut p = account_planner(4);
    usage(&mut p, "p1", 95.0, 10.0, T);
    request(&mut p, Request::Compact(compact(Then::Continue)), T);
    assert_eq!(notice(&mut p, T), None);

    // Cleared by any compaction, here an automatic one.
    let mut p = account_planner(4);
    usage(&mut p, "p1", 95.0, 10.0, T);
    p.on_event(
        ev(
            "PreCompact",
            &json!({"trigger": "auto", "custom_instructions": null}),
        ),
        T,
    );
    p.on_event(ev("PostCompact", &json!({"trigger": "auto"})), T);
    assert_eq!(notice(&mut p, T), None);
    // Still exhausted: the figures are what they are.
    assert!(p.exhausted());
}

#[test]
fn snapshots_after_a_switch_count_once_the_new_account_shows() {
    let mut p = account_planner(4);
    usage(&mut p, "p1", 95.0, 10.0, T);
    assert!(p.exhausted());
    // Someone else switched to 2 (cswap status says so).
    let a = status_result(&mut p, 2);
    assert!(
        logs(&a).contains(&"account switched from 4 to 2, not by this wrapper"),
        "{a:?}"
    );
    assert!(!p.exhausted(), "nothing counted for account 2 yet");
    // The same prompt, or a new prompt with the old account's figures:
    // not counted yet.
    usage(&mut p, "p1", 20.0, 10.0, T);
    usage(&mut p, "p2", 95.0, 10.0, T);
    assert!(!p.exhausted());
    assert_eq!(notice(&mut p, T), None);
    // The turn ended: the next snapshot is the new account's, even with
    // the same figures.
    p.on_event(ev("Stop", &json!({"stop_hook_active": false})), T);
    usage(&mut p, "p2", 95.0, 10.0, T);
    assert!(p.exhausted());

    // New figures on a new prompt count at once.
    let mut p = account_planner(4);
    usage(&mut p, "p1", 95.0, 10.0, T);
    status_result(&mut p, 2);
    usage(&mut p, "p2", 30.0, 10.0, T);
    assert!(!p.exhausted());
    usage(&mut p, "p2", 92.0, 10.0, T);
    assert!(p.exhausted(), "counting again");
}

#[test]
fn a_rate_limit_failure_exhausts_until_a_turn_completes() {
    let mut p = account_planner(4);
    usage(&mut p, "p1", 40.0, 10.0, T);
    p.on_event(ev("StopFailure", &json!({"error": "rate_limit"})), T);
    assert!(p.exhausted(), "a limit outside the two windows");
    usage(&mut p, "p1", 40.0, 10.0, T);
    assert!(p.exhausted(), "low figures do not clear it");
    p.on_event(ev("Stop", &json!({"stop_hook_active": false})), T);
    assert!(!p.exhausted());
}

// The account check.

use claude_autopilot_core::planner::{
    Action, CYCLE_MAX, LOCK_RETRY, LOCK_WAIT, SETTLE, SWITCH_MAX, Timer, TurnState, Watch,
    continue_message,
};
use claude_autopilot_core::request::Compact;

use crate::support::{timer, written};

/// A planner on account 4 with a 5-hour window at 95%, and what it typed.
pub(crate) struct Run {
    pub(crate) p: Planner,
    pub(crate) now: Duration,
    typed: Vec<u8>,
    /// How much of `typed` the last `idle` reported.
    mark: usize,
    pub(crate) actions: Vec<Action>,
}

impl Run {
    pub(crate) fn new() -> Self {
        let mut p = account_planner(4);
        usage(&mut p, "p1", 95.0, 10.0, T);
        Run::on(p)
    }

    pub(crate) fn on(p: Planner) -> Self {
        Run {
            p,
            now: T,
            typed: Vec::new(),
            mark: 0,
            actions: Vec::new(),
        }
    }

    pub(crate) fn feed(&mut self, input: Input) -> Vec<Action> {
        let a = self.p.on_event(input, self.now);
        self.typed.extend(written(&a));
        self.actions.extend(a.clone());
        a
    }

    pub(crate) fn after(&mut self, d: Duration) -> &mut Self {
        self.now += d;
        self
    }

    pub(crate) fn typed(&self) -> String {
        String::from_utf8(self.typed.clone()).expect("text")
    }

    /// Runs `c` through its `/compact` to `PostCompact`; returns the actions of the end.
    pub(crate) fn compact(&mut self, c: Compact) -> Vec<Action> {
        self.feed(Input::Request(Request::Compact(c)));
        self.after(Duration::from_millis(500))
            .feed(Input::Timer(Timer::Enter));
        assert_eq!(self.p.state(), TurnState::Compacting);
        self.after(Duration::from_secs(1)).feed(ev(
            "PreCompact",
            &json!({"trigger": "manual", "custom_instructions": null}),
        ));
        let end = self
            .after(Duration::from_secs(5))
            .feed(ev("PostCompact", &json!({"trigger": "manual"})));
        self.mark = self.typed.len();
        end
    }

    /// Settles to Idle and lets the typing rules pass; returns what was
    /// typed since the last call (by the inputs fed in between too).
    pub(crate) fn idle(&mut self) -> String {
        self.after(SETTLE).feed(Input::Timer(Timer::Settle));
        self.feed(Input::Timer(Timer::Type));
        self.after(Duration::from_millis(500))
            .feed(Input::Timer(Timer::Enter));
        let text = String::from_utf8(self.typed[self.mark..].to_vec()).expect("text");
        self.mark = self.typed.len();
        text
    }

    /// Claude Code receives the typed continue message, and the turn ends
    /// without completing (a failure that is only logged).
    /// Its status line shows the 5-hour window at 95% under `prompt`.
    fn turn_fails(&mut self, prompt: &str) {
        self.feed(ev(
            "UserPromptSubmit",
            &json!({"prompt": continue_message(None)}),
        ));
        usage(&mut self.p, prompt, 95.0, 10.0, self.now);
        self.feed(ev("StopFailure", &json!({"error": "billing_error"})));
        self.after(SETTLE).feed(Input::Timer(Timer::Settle));
    }

    /// Like `turn_fails`, but the turn completes, its status line showing
    /// the 5-hour window at `five` (under `prompt`, before and after `Stop`).
    pub(crate) fn turn_completes(&mut self, prompt: &str, five: f64) {
        self.feed(ev(
            "UserPromptSubmit",
            &json!({"prompt": continue_message(None)}),
        ));
        usage(&mut self.p, prompt, five, 10.0, self.now);
        self.feed(ev("Stop", &json!({"stop_hook_active": false})));
        usage(&mut self.p, prompt, five, 10.0, self.now);
        self.after(SETTLE).feed(Input::Timer(Timer::Settle));
    }

    pub(crate) fn cswap(&mut self, cmd: Cswap, out: Result<String, String>) -> Vec<Action> {
        self.feed(Input::Cswap(cmd, out))
    }

    pub(crate) fn status(&mut self, n: u64) -> Vec<Action> {
        let out = json!({"schemaVersion": 1, "activeAccountNumber": n, "email": format!("a{n}@x")})
            .to_string();
        self.cswap(Cswap::Status, Ok(out))
    }

    pub(crate) fn list(&mut self, accounts: &[Value]) -> Vec<Action> {
        let out = json!({"schemaVersion": 1, "activeAccountNumber": 4, "accounts": accounts});
        self.cswap(Cswap::List, Ok(out.to_string()))
    }

    pub(crate) fn failures(&self) -> Vec<String> {
        self.p.failures().into_iter().map(str::to_owned).collect()
    }
}

pub(crate) fn has(a: &[Action], want: &Action) -> bool {
    a.contains(want)
}

#[test]
fn account_check_after_a_typed_compaction_before_the_continue() {
    let mut r = Run::new();
    let end = r.compact(compact(Then::Continue));
    // Compact first on the old account, then the check: lock, status, list, switch.
    assert!(has(&end, &Action::Lock), "{end:?}");
    assert_eq!(r.idle(), "", "nothing typed while the check runs");
    assert!(has(
        &r.feed(Input::Locked(true)),
        &Action::Cswap(Cswap::Status)
    ));
    assert!(has(&r.status(4), &Action::Cswap(Cswap::List)));
    let a = r.list(&[
        acct(1, "ok", (10.0, Some(SOON)), (50.0, Some(LATER))),
        acct(4, "ok", (95.0, Some(SOON)), (10.0, Some(LATER))),
    ]);
    assert!(has(&a, &Action::Cswap(Cswap::Switch(1))), "{a:?}");
    assert_eq!(r.idle(), "");
    let a = r.cswap(Cswap::Switch(1), Ok(String::new()));
    assert!(has(&a, &Action::Unlock));
    assert_eq!(r.p.account(), Some(1));
    assert!(!r.p.exhausted(), "nothing counted for the new account yet");
    // Now the continue message, once.
    r.feed(Input::Timer(Timer::Type));
    r.after(Duration::from_millis(500))
        .feed(Input::Timer(Timer::Enter));
    assert_eq!(r.typed(), format!("/compact\r{}\r", continue_message(None)));
    assert_eq!(r.p.status_json()["account"], 1);

    // Not exhausted: no check, the continue at once.
    let mut p = account_planner(4);
    usage(&mut p, "p1", 50.0, 10.0, T);
    let mut r = Run::on(p);
    let end = r.compact(compact(Then::Continue));
    assert!(!has(&end, &Action::Lock));
    assert!(r.idle().starts_with("Autopilot: compaction done."));
}

#[test]
fn a_switch_by_someone_else_is_noticed_at_the_account_check() {
    let mut r = Run::new();
    r.compact(compact(Then::Continue));
    r.feed(Input::Locked(true));
    let a = r.status(2);
    assert!(
        logs(&a).contains(&"account switched from 4 to 2, not by this wrapper"),
        "{a:?}"
    );
    // What was exhausted was account 4: no list, no switch, the lock released.
    assert!(
        has(&a, &Action::Unlock) && !has(&a, &Action::Cswap(Cswap::List)),
        "{a:?}"
    );
    assert!(r.idle().starts_with("Autopilot: compaction done."));
}

#[test]
fn no_account_available_waits_then_continues() {
    let mut r = Run::new();
    r.compact(compact(Then::Continue));
    r.feed(Input::Locked(true));
    r.status(4);
    // Account 1 frees at SOON, the current one (from its snapshot) at SOON too: stay.
    let a = r.list(&[
        acct(1, "ok", (95.0, Some(SOON + 60)), (10.0, None)),
        acct(4, "ok", (95.0, Some(SOON)), (10.0, None)),
    ]);
    assert!(has(&a, &Action::Unlock), "{a:?}");
    assert!(has(&a, &Action::SetTimer(Timer::Wall, r.now)));
    assert_eq!(r.p.status_json()["limit_wait"], SOON + 300);
    assert_eq!(r.idle(), "");
    assert_eq!(r.p.status_json()["state"], "Waiting");
    // The wall clock: before the end, read again within a minute.
    let a = r.feed(Input::Wall(SOON + 299));
    assert_eq!(timer(&a, Timer::Wall), Some(r.now + Duration::from_secs(1)));
    assert_eq!(r.idle(), "");
    let before = r.typed.len();
    r.feed(Input::Wall(SOON + 300));
    r.idle();
    assert!(r.typed()[before..].starts_with("Autopilot: compaction done."));

    // With a switch first when another account frees earlier.
    let mut r = Run::new();
    r.compact(compact(Then::Continue));
    r.feed(Input::Locked(true));
    r.status(4);
    let a = r.list(&[
        acct(1, "ok", (95.0, Some(SOON - 60)), (10.0, None)),
        acct(4, "ok", (95.0, Some(SOON)), (10.0, None)),
    ]);
    assert!(has(&a, &Action::Cswap(Cswap::Switch(1))), "{a:?}");
    r.cswap(Cswap::Switch(1), Ok(String::new()));
    assert_eq!(r.p.status_json()["limit_wait"], SOON - 60 + 300);
}

#[test]
fn no_computable_reset_ends_the_check_with_a_failure_notice() {
    // The snapshot's 5-hour window past the threshold has no reset.
    let mut p = account_planner(4);
    let v = json!({"session_id": "s", "prompt_id": "p1", "rate_limits": {
        "five_hour": {"used_percentage": 95.0, "resets_at": null}}});
    p.on_event(Input::Snapshot(Snapshot::from_json(&v)), T);
    let mut r = Run::on(p);
    r.compact(compact(Then::Continue));
    r.feed(Input::Locked(true));
    r.status(4);
    let a = r.list(&[acct(1, "ok", (95.0, None), (10.0, None))]);
    assert!(
        has(&a, &Action::Unlock) && !a.iter().any(|x| matches!(x, Action::Cswap(_))),
        "{a:?}"
    );
    assert!(
        r.failures()
            .iter()
            .any(|f| f.contains("no account has quota left")),
        "{:?}",
        r.failures()
    );
    // The continue is still typed: Claude goes on until the limit stops it.
    assert!(r.idle().starts_with("Autopilot: compaction done."));
}

#[test]
fn a_limit_wait_holds_the_wake_of_a_then_wait() {
    let mut r = Run::new();
    let mut c = compact(Then::Wait);
    c.wait_pid = Some(77);
    r.compact(c);
    assert!(r.actions.contains(&Action::Watch(Watch::Pid(77))));
    r.feed(Input::Locked(true));
    r.status(4);
    r.list(&[acct(4, "ok", (95.0, Some(SOON)), (10.0, None))]);
    r.feed(Input::PidExited(77));
    assert_eq!(r.idle(), "", "the limit wait holds the wake");
    let before = r.typed.len();
    r.feed(Input::Wall(SOON + 300));
    r.idle();
    assert_eq!(
        &r.typed()[before..],
        "Autopilot: pid 77 exited. Continue the task.\r"
    );
}

#[test]
fn at_most_6_switches_an_hour_and_3_cycles() {
    // Switches: six succeed within the hour, the seventh is refused.
    let mut r = Run::new();
    for i in 0..=SWITCH_MAX {
        let to = if i % 2 == 0 { 1 } else { 4 };
        r.compact(compact(Then::Continue));
        r.feed(Input::Locked(true));
        r.status(if i % 2 == 0 { 4 } else { 1 });
        let a = r.list(&[acct(to, "ok", (10.0, None), (10.0, None))]);
        if i < SWITCH_MAX {
            assert!(
                has(&a, &Action::Cswap(Cswap::Switch(to))),
                "switch {i}: {a:?}"
            );
            r.cswap(Cswap::Switch(to), Ok(String::new()));
            r.idle();
            // Exhausted again on the new account.
            r.turn_completes(&format!("q{i}"), 95.0);
            r.after(Duration::from_mins(5));
        } else {
            assert!(
                !a.iter()
                    .any(|x| matches!(x, Action::Cswap(Cswap::Switch(_)))),
                "{a:?}"
            );
            assert!(has(&a, &Action::Unlock));
            assert!(
                r.failures()
                    .iter()
                    .any(|f| f.contains("6 account switches within an hour")),
                "{:?}",
                r.failures()
            );
        }
    }

    // Cycles: exhausted at each check with no completed turn in between.
    let mut r = Run::new();
    for i in 1..=u64::from(CYCLE_MAX) + 1 {
        r.compact(compact(Then::Continue));
        if i <= u64::from(CYCLE_MAX) {
            assert!(r.actions.ends_with(&[Action::Lock]) || has(&r.actions, &Action::Lock));
            r.feed(Input::Locked(true));
            r.status(4);
            r.list(&[acct(4, "ok", (95.0, Some(SOON)), (10.0, None))]);
            r.feed(Input::Wall(SOON + 300));
            r.idle();
            r.turn_fails(&format!("c{i}"));
            r.actions.clear();
        } else {
            assert!(!has(&r.actions, &Action::Lock), "{:?}", r.actions);
            assert!(
                r.failures().iter().any(|f| f.contains("limit cycles")),
                "{:?}",
                r.failures()
            );
        }
    }
    // A completed turn: acting on limits again.
    r.idle();
    r.turn_completes("z", 95.0);
    r.actions.clear();
    r.compact(compact(Then::Continue));
    assert!(has(&r.actions, &Action::Lock));
}

#[test]
fn a_held_lock_is_retried_then_given_up() {
    let mut r = Run::new();
    r.compact(compact(Then::Continue));
    let a = r.feed(Input::Locked(false));
    assert_eq!(timer(&a, Timer::Lock), Some(r.now + LOCK_RETRY));
    assert!(has(
        &r.after(LOCK_RETRY).feed(Input::Timer(Timer::Lock)),
        &Action::Lock
    ));
    r.after(LOCK_WAIT).feed(Input::Locked(false));
    assert!(
        r.failures().iter().any(|f| f.contains("switch lock")),
        "{:?}",
        r.failures()
    );
    assert!(r.idle().starts_with("Autopilot: compaction done."));
}

#[test]
fn authentication_failure_after_a_switch_switches_back() {
    let mut r = Run::new();
    r.compact(compact(Then::Continue));
    r.feed(Input::Locked(true));
    r.status(4);
    r.list(&[acct(1, "ok", (10.0, None), (10.0, None))]);
    r.cswap(Cswap::Switch(1), Ok(String::new()));
    r.idle();
    r.feed(ev(
        "UserPromptSubmit",
        &json!({"prompt": continue_message(None)}),
    ));
    let a = r.feed(ev(
        "StopFailure",
        &json!({"error": "authentication_failed"}),
    ));
    assert!(has(&a, &Action::Lock), "{a:?}");
    let a = r.feed(Input::Locked(true));
    assert!(
        has(&a, &Action::Cswap(Cswap::Switch(4))),
        "straight back: {a:?}"
    );
    r.cswap(Cswap::Switch(4), Ok(String::new()));
    assert_eq!(r.p.account(), Some(4));
    assert!(
        r.failures()
            .iter()
            .any(|f| f.contains("authentication failed")),
        "{:?}",
        r.failures()
    );
    // Once back, another authentication failure is only logged.
    let a = r.feed(ev(
        "StopFailure",
        &json!({"error": "authentication_failed"}),
    ));
    assert!(!has(&a, &Action::Lock));
}

#[test]
fn cancel_ends_a_limit_wait() {
    let mut r = Run::new();
    r.compact(compact(Then::Continue));
    r.feed(Input::Locked(true));
    r.status(4);
    r.list(&[acct(4, "ok", (95.0, Some(SOON)), (10.0, None))]);
    let reply = request(&mut r.p, Request::Cancel, r.now);
    assert!(
        format!("{reply:?}").contains("the limit wait until"),
        "{reply:?}"
    );
    assert_eq!(r.p.status_json()["limit_wait"], Value::Null);
    assert_eq!(r.idle(), "", "the continue is not typed");
}

// Failures: a limit hit without a handoff, transient errors.

use claude_autopilot_core::planner::{FALLBACK_INSTRUCTIONS, RETRY_DELAYS, retry_message};

impl Run {
    /// Goes through the check's lock, status and list, switching to `to`.
    fn check_switches_to(&mut self, to: u64) {
        assert!(self.actions.contains(&Action::Lock), "{:?}", self.actions);
        self.feed(Input::Locked(true));
        let current = self.p.account().expect("known");
        self.status(current);
        self.list(&[acct(to, "ok", (10.0, None), (10.0, None))]);
        self.cswap(Cswap::Switch(to), Ok(String::new()));
        assert_eq!(self.p.account(), Some(to));
    }
}

#[test]
fn rate_limit_failure_switches_then_compacts_then_continues() {
    let mut p = account_planner(4);
    usage(&mut p, "p1", 40.0, 10.0, T);
    let mut r = Run::on(p);
    r.feed(ev("UserPromptSubmit", &json!({"prompt": "work"})));
    r.feed(ev("StopFailure", &json!({"error": "rate_limit"})));
    // Switch first: compaction needs quota.
    assert_eq!(r.idle(), "");
    r.check_switches_to(1);
    // Then /compact with the fallback instructions.
    assert_eq!(r.idle(), "/compact\r");
    let a = r.after(Duration::from_secs(1)).feed(ev(
        "PreCompact",
        &json!({"trigger": "manual", "custom_instructions": null}),
    ));
    assert_eq!(printed(&a).as_deref(), Some(FALLBACK_INSTRUCTIONS));
    r.actions.clear();
    r.after(Duration::from_secs(5))
        .feed(ev("PostCompact", &json!({"trigger": "manual"})));
    assert!(
        !r.actions.contains(&Action::Lock),
        "the new account is not exhausted"
    );
    // Then the continue message, once.
    assert_eq!(r.idle(), format!("{}\r", continue_message(None)));
    assert_eq!(r.typed(), format!("/compact\r{}\r", continue_message(None)));

    // With a request pending, its instructions and handoff.
    let mut p = account_planner(4);
    usage(&mut p, "p1", 40.0, 10.0, T);
    let mut r = Run::on(p);
    r.feed(ev("UserPromptSubmit", &json!({"prompt": "work"})));
    let mut c = compact(Then::Continue);
    c.handoff = Some("/w/.tmp/handoff.md".into());
    request(&mut r.p, Request::Compact(c), r.now);
    r.feed(ev("StopFailure", &json!({"error": "rate_limit"})));
    r.check_switches_to(1);
    assert_eq!(r.idle(), "/compact\r");
    let a = r.after(Duration::from_secs(1)).feed(ev(
        "PreCompact",
        &json!({"trigger": "manual", "custom_instructions": null}),
    ));
    assert_eq!(printed(&a).as_deref(), Some("Keep the task."));
    r.after(Duration::from_secs(5))
        .feed(ev("PostCompact", &json!({"trigger": "manual"})));
    assert_eq!(
        r.idle(),
        format!("{}\r", continue_message(Some("/w/.tmp/handoff.md")))
    );
}

#[test]
fn rate_limit_while_compacting_restarts_the_flow_with_the_request() {
    let mut r = Run::new();
    r.feed(Input::Request(Request::Compact(compact(Then::Continue))));
    r.after(Duration::from_millis(500))
        .feed(Input::Timer(Timer::Enter));
    r.after(Duration::from_secs(1)).feed(ev(
        "PreCompact",
        &json!({"trigger": "manual", "custom_instructions": null}),
    ));
    r.feed(ev("StopFailure", &json!({"error": "rate_limit"})));
    assert_eq!(r.p.state(), TurnState::Idle);
    assert!(
        r.failures().is_empty(),
        "no failure notice: {:?}",
        r.failures()
    );
    assert!(r.p.pending().is_some(), "the request waits for the check");
    r.check_switches_to(1);
    r.idle();
    // The first /compact got its PreCompact, then failed for lack of
    // quota: once more, on the new account.
    assert_eq!(r.typed(), "/compact\r/compact\r");
    let a = r.after(Duration::from_secs(1)).feed(ev(
        "PreCompact",
        &json!({"trigger": "manual", "custom_instructions": null}),
    ));
    assert_eq!(printed(&a).as_deref(), Some("Keep the task."));
}

#[test]
fn transient_failure_retries_after_1_5_15_min_then_stops() {
    let mut r = Run::new();
    for (i, delay) in RETRY_DELAYS.iter().enumerate() {
        r.feed(ev("UserPromptSubmit", &json!({"prompt": "x"})));
        let a = r.feed(ev("StopFailure", &json!({"error": "server_error"})));
        assert_eq!(timer(&a, Timer::Retry), Some(r.now + *delay), "retry {i}");
        assert_eq!(r.idle(), "", "not before the delay");
        r.after(*delay).feed(Input::Timer(Timer::Retry));
        assert_eq!(r.idle(), format!("{}\r", retry_message("server_error")));
    }
    r.feed(ev(
        "UserPromptSubmit",
        &json!({"prompt": retry_message("server_error")}),
    ));
    let a = r.feed(ev("StopFailure", &json!({"error": "unknown"})));
    assert_eq!(timer(&a, Timer::Retry), None);
    assert!(
        r.failures().iter().any(|f| f.contains("after 3 retries")),
        "{:?}",
        r.failures()
    );
    // A completed turn resets the count.
    r.after(SETTLE).feed(Input::Timer(Timer::Settle));
    r.turn_completes("p9", 10.0);
    r.feed(ev("UserPromptSubmit", &json!({"prompt": "x"})));
    let a = r.feed(ev("StopFailure", &json!({"error": "server_error"})));
    assert_eq!(timer(&a, Timer::Retry), Some(r.now + RETRY_DELAYS[0]));

    // Other errors are logged only.
    for e in [
        "billing_error",
        "max_output_tokens",
        "invalid_request",
        "model_not_found",
        "something_new",
    ] {
        let mut r = Run::new();
        r.feed(ev("UserPromptSubmit", &json!({"prompt": "x"})));
        let a = r.feed(ev("StopFailure", &json!({"error": e})));
        assert!(
            logs(&a).contains(&format!("StopFailure {e}: logged only").as_str()),
            "{a:?}"
        );
        assert_eq!(timer(&a, Timer::Retry), None);
        assert!(!a.contains(&Action::Lock));
    }
}

fn policy(text: &str) -> Policy {
    Policy::read(text.as_bytes()).expect("test policy reads")
}

fn rules(p: &Policy) -> Rules<'_> {
    Rules {
        policy: Some(p),
        base: Threshold::both(90),
    }
}

fn on(n: u64) -> Current<'static> {
    let email: &'static str = Box::leak(format!("a{n}@x").into_boxed_str());
    Current {
        email: Some(email),
        ..current(n)
    }
}

#[test]
fn no_policy_chooses_as_before() {
    // An empty policy file and no policy file choose alike: quota left.
    let empty = Policy::default();
    let l = list(
        4,
        &[
            acct(1, "ok", (10.0, Some(SOON)), (60.0, Some(LATER))),
            acct(2, "ok", (50.0, Some(SOON)), (20.0, Some(LATER))),
            acct(4, "ok", (95.0, Some(SOON)), (0.0, None)),
        ],
    );
    assert_eq!(choose(&l, &on(4), &WARN, MARGIN), Choice::Switch(2));
    assert_eq!(
        choose(&l, &on(4), &rules(&empty), MARGIN),
        Choice::Switch(2)
    );
    // No policy: never a switch-back.
    assert!(!switch_back_due(&WARN, Some("a4@x"), &[], |_| None, SOON));
    assert_eq!(switch_back(&l, &on(4), &WARN), None);
}

#[test]
fn an_off_account_is_never_chosen() {
    let p = policy("a2@x off\n");
    // 2 has the most quota left but is off.
    let l = list(
        4,
        &[
            acct(1, "ok", (40.0, Some(SOON)), (60.0, Some(LATER))),
            acct(2, "ok", (0.0, Some(SOON)), (0.0, Some(LATER))),
            acct(4, "ok", (95.0, Some(SOON)), (0.0, None)),
        ],
    );
    assert_eq!(choose(&l, &on(4), &rules(&p), MARGIN), Choice::Switch(1));
    // Not by a limit wait either: 2 resets first but is off.
    let l = list(
        4,
        &[
            acct(1, "ok", (95.0, Some(LATER)), (0.0, None)),
            acct(2, "ok", (95.0, Some(SOON)), (0.0, None)),
            acct(4, "ok", (95.0, Some(LATER + 60)), (0.0, None)),
        ],
    );
    assert_eq!(
        choose(&l, &on(4), &rules(&p), MARGIN),
        Choice::Wait {
            switch: Some(1),
            until: LATER + MARGIN
        }
    );
    // An off current account is not waited for: the wait moves away.
    let p_cur = policy("a4@x off\n");
    let l = list(
        4,
        &[
            acct(1, "ok", (95.0, Some(LATER)), (0.0, None)),
            acct(4, "ok", (95.0, Some(SOON)), (0.0, None)),
        ],
    );
    assert_eq!(
        choose(&l, &on(4), &rules(&p_cur), MARGIN),
        Choice::Wait {
            switch: Some(1),
            until: LATER + MARGIN
        }
    );
    // Every other account off: nothing to switch to or wait for.
    let all_off = policy("a1@x off\na4@x off\n");
    assert_eq!(
        choose(&l, &on(4), &rules(&all_off), MARGIN),
        Choice::Nothing
    );
    // With a policy, an account without an email is never eligible.
    let mut no_email = acct(3, "ok", (0.0, None), (0.0, None));
    no_email.as_object_mut().expect("object").remove("email");
    let l = list(
        4,
        &[no_email, acct(4, "ok", (95.0, Some(SOON)), (0.0, None))],
    );
    assert_eq!(
        choose(&l, &on(4), &rules(&p), MARGIN),
        Choice::Wait {
            switch: None,
            until: SOON + MARGIN
        }
    );
    assert_eq!(
        choose(&l, &on(4), &WARN, MARGIN),
        Choice::Switch(3),
        "no policy: as before"
    );
}

#[test]
fn ranked_before_quota_in_rank_order() {
    let p = policy("a3@x ranked\na1@x ranked warn=99\n");
    let l = list(
        4,
        &[
            acct(1, "ok", (93.0, Some(SOON)), (10.0, Some(LATER))), // rank 2, under its own 99
            acct(2, "ok", (0.0, Some(SOON)), (0.0, Some(LATER))),   // quota, most left
            acct(3, "ok", (95.0, Some(SOON)), (0.0, Some(LATER))),  // rank 1, past 90
            acct(4, "ok", (95.0, Some(SOON)), (0.0, None)),
        ],
    );
    assert_eq!(choose(&l, &on(4), &rules(&p), MARGIN), Choice::Switch(1));
    // Rank 1 under its threshold wins over rank 2.
    let l = list(
        4,
        &[
            acct(1, "ok", (0.0, Some(SOON)), (0.0, Some(LATER))),
            acct(3, "ok", (80.0, Some(SOON)), (0.0, Some(LATER))),
            acct(4, "ok", (95.0, Some(SOON)), (0.0, None)),
        ],
    );
    assert_eq!(choose(&l, &on(4), &rules(&p), MARGIN), Choice::Switch(3));
}

#[test]
fn switch_back_candidates_and_the_gap() {
    let p = policy("a1@x ranked\na2@x ranked\n");
    let r = rules(&p);
    // On rank 2: rank 1 with no known available-at is due; one in the
    // future is not; one past is.
    assert!(switch_back_due(&r, Some("a2@x"), &[], |_| None, SOON));
    assert!(!switch_back_due(
        &r,
        Some("a2@x"),
        &[],
        |_| Some(LATER),
        SOON
    ));
    assert!(switch_back_due(&r, Some("a2@x"), &[], |_| Some(SOON), SOON));
    // On rank 1: nothing above.
    assert!(!switch_back_due(&r, Some("a1@x"), &[], |_| None, SOON));
    // Unranked current: every ranked account is above.
    assert!(switch_back_due(
        &r,
        Some("a7@x"),
        &[],
        |e| (e == "a2@x").then_some(LATER),
        SOON
    ));
    // Unknown current email: not considered.
    assert!(!switch_back_due(&r, None, &[], |_| None, SOON));
    // A ranked account cswap does not have is not a reason to list.
    assert!(!switch_back_due(
        &r,
        Some("a2@x"),
        &["a2@x", "a4@x"],
        |_| None,
        SOON
    ));

    let at = |p1: f64| {
        list(
            2,
            &[
                acct(1, "ok", (p1, Some(SOON)), (0.0, Some(LATER))),
                acct(2, "ok", (50.0, Some(SOON)), (0.0, Some(LATER))),
            ],
        )
    };
    assert_eq!(
        switch_back(&at(80.0), &on(2), &r),
        Some(1),
        "80 is 10 under 90"
    );
    assert_eq!(switch_back(&at(85.0), &on(2), &r), None, "inside the gap");
    assert_eq!(
        switch_back(&at(80.0), &on(1), &r),
        None,
        "nothing above rank 1"
    );

    // Known available-at from a list: at each account's own threshold.
    let l = list(
        2,
        &[
            acct(1, "ok", (95.0, Some(SOON)), (0.0, Some(LATER))),
            acct(2, "ok", (50.0, Some(SOON)), (0.0, Some(LATER))),
        ],
    );
    let known = known_available_at(&l, &r);
    assert_eq!(
        known,
        vec![("a1@x".into(), Some(SOON)), ("a2@x".into(), None)]
    );
    let lenient = policy("a1@x ranked warn=96\n");
    assert_eq!(
        known_available_at(&l, &rules(&lenient))[0],
        ("a1@x".into(), None)
    );

    // Each window against its own threshold: 1's weekly 80% is inside the
    // gap of a weekly 85, clear of the 5-hour 90's.
    let weekly = policy("a1@x ranked weekly=85\na2@x ranked\n");
    let w = list(
        2,
        &[
            acct(1, "ok", (10.0, Some(SOON)), (80.0, Some(LATER))),
            acct(2, "ok", (50.0, Some(SOON)), (0.0, Some(LATER))),
        ],
    );
    assert_eq!(switch_back(&w, &on(2), &r), Some(1), "under the gap of 90");
    assert_eq!(
        switch_back(&w, &on(2), &rules(&weekly)),
        None,
        "inside 85's"
    );
    let past = list(
        2,
        &[
            acct(1, "ok", (10.0, Some(SOON)), (86.0, Some(LATER))),
            acct(2, "ok", (50.0, Some(SOON)), (0.0, Some(LATER))),
        ],
    );
    assert_eq!(
        known_available_at(&past, &rules(&weekly))[0],
        ("a1@x".into(), Some(LATER)),
        "freed at the weekly reset"
    );
}
