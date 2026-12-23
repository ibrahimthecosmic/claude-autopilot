//! The account policy in the planner: thresholds per account, the switch-back, an `off` current account, and a rejected policy file.

use std::time::Duration;

use claude_autopilot_core::planner::{Action, Cswap, Input, Planner, Timer};
use claude_autopilot_core::policy::{Policy, PolicyRead};
use claude_autopilot_core::request::Then;
use serde_json::json;

use crate::limits::{LATER, Run, SOON, T, acct, has, notice, usage};
use crate::support::{compact, idle, logs};

fn valid(text: &str) -> Input {
    Input::Policy(PolicyRead::Valid(
        Policy::read(text.as_bytes()).expect("test policy reads"),
    ))
}

/// A planner under `policy` on account `n` (email `a<n>@x`), its status
/// line at `five`% and 10%.
fn on(n: u64, policy: Option<&str>, five: f64) -> Run {
    on_at(n, policy, five, 10.0)
}

/// [`on`] with the 7-day window at `seven`%.
fn on_at(n: u64, policy: Option<&str>, five: f64, seven: f64) -> Run {
    let mut p: Planner = idle();
    if let Some(text) = policy {
        p.on_event(valid(text), T);
    }
    p.start();
    let out = json!({"schemaVersion": 1, "activeAccountNumber": n, "email": format!("a{n}@x")});
    p.on_event(Input::Cswap(Cswap::Status, Ok(out.to_string())), T);
    usage(&mut p, "p1", five, seven, T);
    Run::on(p)
}

/// Runs a compaction and the check up to its `cswap list`.
fn check_to_list(r: &mut Run, n: u64) {
    let end = r.compact(compact(Then::Continue));
    assert!(has(&end, &Action::Lock), "{end:?}");
    r.feed(Input::Locked(true));
    let a = r.status(n);
    assert!(has(&a, &Action::Cswap(Cswap::List)), "{a:?}");
}

#[test]
fn an_accounts_threshold_replaces_quota_warn_at() {
    // 85% is past this account's 80, under the default 90.
    let mut r = on(4, Some("a4@x quota warn=80\n"), 85.0);
    assert!(r.p.exhausted());
    let text = notice(&mut r.p, T).expect("a quota notice");
    assert!(text.contains("past the warning threshold (80%)"), "{text}");
    // Raised to 95: no longer exhausted, the pending notice cleared.
    let mut r = on(4, Some("a4@x quota warn=80\n"), 85.0);
    let a = r.feed(valid("a4@x quota warn=95\n"));
    assert!(
        logs(&a).contains(&"notice cleared: below the account's threshold"),
        "{a:?}"
    );
    assert!(!r.p.exhausted());
    assert_eq!(notice(&mut r.p, T), None);
    // Lowered again: raised again at once.
    r.feed(valid("default warn=80\n"));
    assert!(r.p.exhausted());
    assert!(notice(&mut r.p, T).is_some_and(|t| t.contains("(80%)")));
    assert_eq!(r.p.status_json()["policy"]["current"]["threshold"], 80);

    // Eligibility and the wait use each account's own threshold: 1 at
    // 93% is under its 95.
    let mut r = on(4, Some("a1@x quota warn=95\n"), 95.0);
    check_to_list(&mut r, 4);
    let a = r.list(&[
        acct(1, "ok", (93.0, Some(SOON)), (10.0, Some(LATER))),
        acct(4, "ok", (95.0, Some(SOON)), (10.0, Some(LATER))),
    ]);
    assert!(has(&a, &Action::Cswap(Cswap::Switch(1))), "{a:?}");
}

#[test]
fn a_weekly_threshold_decides_the_seven_day_window() {
    // 85% on both windows: past the weekly 80, under the 5-hour 90.
    let mut r = on_at(4, Some("a4@x quota weekly=80\n"), 85.0, 85.0);
    assert!(r.p.exhausted());
    let text = notice(&mut r.p, T).expect("a quota notice");
    assert!(
        text.contains("7-day usage is at 85%") && text.contains("(80%)"),
        "{text}"
    );
    assert!(!text.contains("5-hour"), "{text}");
    let cur = &r.p.status_json()["policy"]["current"];
    assert_eq!(
        (&cur["threshold"], &cur["weekly_threshold"]),
        (&json!(90), &json!(80))
    );

    // The other way round: the 5-hour window past 80, the weekly under 95.
    let mut r = on_at(4, Some("default warn=80 weekly=95\n"), 85.0, 85.0);
    let text = notice(&mut r.p, T).expect("a quota notice");
    assert!(text.contains("5-hour usage is at 85%"), "{text}");
    // Raising the 5-hour one leaves the weekly under its own: cleared.
    let a = r.feed(valid("default warn=90 weekly=95\n"));
    assert!(
        logs(&a).contains(&"notice cleared: below the account's threshold"),
        "{a:?}"
    );
    assert!(!r.p.exhausted());

    // `warn=` alone still covers both windows.
    let r = on_at(4, Some("a4@x quota warn=80\n"), 10.0, 85.0);
    assert!(r.p.exhausted());

    // Eligibility, available-at and the switch-back gap use each
    // window's own threshold: 1's weekly 93% is under its 98.
    let mut r = on_at(4, Some("a1@x quota weekly=98\n"), 95.0, 10.0);
    check_to_list(&mut r, 4);
    let a = r.list(&[
        acct(1, "ok", (10.0, Some(SOON)), (93.0, Some(LATER))),
        acct(2, "ok", (10.0, Some(SOON)), (93.0, Some(LATER))),
        acct(4, "ok", (95.0, Some(SOON)), (10.0, Some(LATER))),
    ]);
    assert!(has(&a, &Action::Cswap(Cswap::Switch(1))), "{a:?}");
    // 2's weekly 60% is past its 50 (under the default 90): not eligible,
    // so a limit wait, on 2, which frees at its weekly reset before 4's.
    let mut r = on_at(4, Some("a2@x quota weekly=50\n"), 95.0, 10.0);
    check_to_list(&mut r, 4);
    let a = r.list(&[
        acct(
            2,
            "ok",
            (10.0, Some(SOON - 3600)),
            (60.0, Some(SOON - 1800)),
        ),
        acct(4, "ok", (95.0, Some(SOON)), (10.0, Some(LATER))),
    ]);
    assert!(has(&a, &Action::Cswap(Cswap::Switch(2))), "{a:?}");
    let a = r.cswap(Cswap::Switch(2), Ok(String::new()));
    let until = claude_autopilot_core::utc::minute(SOON - 1800 + 300);
    assert!(
        logs(&a).contains(&format!("limit wait until {until} UTC").as_str()),
        "{a:?}"
    );
}

#[test]
fn switch_back_after_compaction_when_the_higher_account_reset() {
    let mut r = on(4, Some("a1@x ranked\na4@x ranked\n"), 20.0);
    assert!(!r.p.exhausted());
    let end = r.compact(compact(Then::Continue));
    // Not exhausted: the wall clock, to decide; nothing typed meanwhile.
    assert!(has(&end, &Action::SetTimer(Timer::Wall, r.now)), "{end:?}");
    assert!(!has(&end, &Action::Lock));
    assert_eq!(r.idle(), "");
    // Nothing known about rank 1: due.
    let a = r.feed(Input::Wall(SOON));
    assert!(has(&a, &Action::Lock), "{a:?}");
    r.feed(Input::Locked(true));
    assert!(has(&r.status(4), &Action::Cswap(Cswap::List)));
    let a = r.list(&[
        acct(1, "ok", (5.0, Some(SOON)), (30.0, Some(LATER))),
        acct(4, "ok", (20.0, Some(SOON)), (10.0, Some(LATER))),
    ]);
    assert!(
        logs(&a).contains(&"switching back up the ranks to account 1"),
        "{a:?}"
    );
    assert!(has(&a, &Action::Cswap(Cswap::Switch(1))), "{a:?}");
    r.cswap(Cswap::Switch(1), Ok(String::new()));
    assert_eq!(r.p.account(), Some(1));
    assert!(r.idle().starts_with("Autopilot: compaction done."));
    assert_eq!(r.p.status_json()["policy"]["current"]["rank"], 1);
    // On rank 1: no switch-back question at the next compaction.
    r.turn_completes("p2", 10.0);
    let end = r.compact(compact(Then::Continue));
    assert!(!has(&end, &Action::SetTimer(Timer::Wall, r.now)), "{end:?}");
    assert!(r.idle().starts_with("Autopilot: compaction done."));
}

#[test]
fn a_switch_back_asks_nobody() {
    use claude_autopilot_core::planner::{Input as I, Peer, PeerState};
    let peer = |light| {
        I::Peers(vec![Peer {
            pid: 20,
            state: Some(PeerState {
                light,
                ..PeerState::default()
            }),
        }])
    };
    // A peer with a large context puts it off, unasked.
    let mut r = on(4, Some("a1@x ranked\na4@x ranked\n"), 20.0);
    r.feed(peer(false));
    r.compact(compact(Then::Continue));
    let a = r.feed(Input::Wall(SOON));
    assert!(!has(&a, &Action::Lock), "{a:?}");
    assert!(!a.iter().any(|x| matches!(x, Action::Publish(_))), "{a:?}");
    assert!(r.idle().starts_with("Autopilot: compaction done."));
    // A small one does not.
    let mut r = on(4, Some("a1@x ranked\na4@x ranked\n"), 20.0);
    r.feed(peer(true));
    r.compact(compact(Then::Continue));
    assert!(has(&r.feed(Input::Wall(SOON)), &Action::Lock));
}

#[test]
fn no_list_while_the_higher_account_has_not_reset() {
    // Rank 1 exhausted: the check moves to rank 2 and learns when 1 frees.
    let mut r = on(1, Some("a1@x ranked\na4@x ranked\n"), 95.0);
    check_to_list(&mut r, 1);
    let a = r.list(&[
        acct(1, "ok", (95.0, Some(SOON)), (10.0, Some(LATER))),
        acct(4, "ok", (10.0, Some(SOON)), (10.0, Some(LATER))),
    ]);
    assert!(has(&a, &Action::Cswap(Cswap::Switch(4))), "{a:?}");
    r.cswap(Cswap::Switch(4), Ok(String::new()));
    assert!(r.idle().starts_with("Autopilot: compaction done."));
    r.turn_completes("p2", 10.0);

    // Before rank 1's reset: no lock, no list; the continue goes out.
    let end = r.compact(compact(Then::Continue));
    assert!(has(&end, &Action::SetTimer(Timer::Wall, r.now)), "{end:?}");
    let a = r.feed(Input::Wall(SOON - 60));
    assert!(!has(&a, &Action::Lock), "{a:?}");
    assert!(logs(&a).contains(&"switch-back not due: no higher-ranked account has reset"));
    assert!(r.idle().starts_with("Autopilot: compaction done."));
    let lists = r
        .actions
        .iter()
        .filter(|a| **a == Action::Cswap(Cswap::List))
        .count();
    assert_eq!(lists, 1, "only the first check listed");
    r.turn_completes("p3", 10.0);

    // After it: due.
    r.compact(compact(Then::Continue));
    let a = r.feed(Input::Wall(SOON + 1));
    assert!(has(&a, &Action::Lock), "{a:?}");
}

#[test]
fn no_switch_back_inside_the_gap() {
    let mut r = on(4, Some("a1@x ranked\na4@x ranked\n"), 20.0);
    r.compact(compact(Then::Continue));
    r.feed(Input::Wall(SOON));
    r.feed(Input::Locked(true));
    r.status(4);
    // 85% is under 90 but inside the 10-point gap.
    let a = r.list(&[
        acct(1, "ok", (85.0, Some(SOON)), (10.0, Some(LATER))),
        acct(4, "ok", (20.0, Some(SOON)), (10.0, Some(LATER))),
    ]);
    assert!(
        !a.iter()
            .any(|x| matches!(x, Action::Cswap(Cswap::Switch(_)))),
        "{a:?}"
    );
    assert!(has(&a, &Action::Unlock));
    assert!(logs(&a).contains(&"switch-back: no higher-ranked account is ready; staying"));
    assert!(r.failures().is_empty());
    assert!(r.idle().starts_with("Autopilot: compaction done."));
}

#[test]
fn an_off_current_account_is_left_at_the_check() {
    let mut r = on(4, Some("a4@x off\n"), 20.0);
    check_to_list(&mut r, 4);
    let a = r.list(&[
        acct(1, "ok", (10.0, Some(SOON)), (10.0, Some(LATER))),
        acct(4, "ok", (20.0, Some(SOON)), (10.0, Some(LATER))),
    ]);
    assert!(has(&a, &Action::Cswap(Cswap::Switch(1))), "{a:?}");

    // No other account: stay, a failure notice, the session continues.
    let mut r = on(4, Some("a4@x off\n"), 20.0);
    check_to_list(&mut r, 4);
    let a = r.list(&[
        acct(1, "ok", (95.0, Some(SOON)), (10.0, Some(LATER))),
        acct(4, "ok", (20.0, Some(SOON)), (10.0, Some(LATER))),
    ]);
    assert!(
        !a.iter()
            .any(|x| matches!(x, Action::Cswap(Cswap::Switch(_)))),
        "{a:?}"
    );
    assert!(has(&a, &Action::Unlock));
    assert!(
        r.failures().iter().any(|f| f.contains("off limits")),
        "{:?}",
        r.failures()
    );
    assert_eq!(r.p.status_json()["limit_wait"], serde_json::Value::Null);
    assert!(r.idle().starts_with("Autopilot: compaction done."));
}

#[test]
fn a_rejected_file_keeps_the_last_good_policy() {
    let mut r = on(4, Some("a1@x off\n"), 95.0);
    let a = r.feed(Input::Policy(PolicyRead::Rejected("line 1: bad".into())));
    assert!(
        logs(&a).iter().any(|l| l.contains("last valid one stays")),
        "{a:?}"
    );
    assert_eq!(r.failures().len(), 1);
    // The same reason again: logged, not noticed twice.
    r.feed(Input::Policy(PolicyRead::Rejected("line 1: bad".into())));
    assert_eq!(r.failures().len(), 1);
    assert_eq!(r.p.status_json()["policy"]["state"], "last good");
    assert_eq!(r.p.status_json()["policy"]["rejected"], "line 1: bad");
    // Account 1 is still off.
    check_to_list(&mut r, 4);
    let a = r.list(&[
        acct(1, "ok", (0.0, Some(SOON)), (0.0, Some(LATER))),
        acct(2, "ok", (50.0, Some(SOON)), (10.0, Some(LATER))),
        acct(4, "ok", (95.0, Some(SOON)), (10.0, Some(LATER))),
    ]);
    assert!(has(&a, &Action::Cswap(Cswap::Switch(2))), "{a:?}");
}

#[test]
fn a_broken_policy_at_start_never_switches() {
    let mut p: Planner = idle();
    p.on_event(Input::Policy(PolicyRead::Rejected("line 3: bad".into())), T);
    p.start();
    let out = json!({"schemaVersion": 1, "activeAccountNumber": 4, "email": "a4@x"});
    p.on_event(Input::Cswap(Cswap::Status, Ok(out.to_string())), T);
    usage(&mut p, "p1", 95.0, 10.0, T);
    assert_eq!(p.status_json()["policy"]["state"], "broken");
    let mut r = Run::on(p);
    let end = r.compact(compact(Then::Continue));
    assert!(!has(&end, &Action::Lock), "{end:?}");
    assert!(
        r.failures().iter().any(|f| f.contains("no account switch")),
        "{:?}",
        r.failures()
    );
    assert!(r.idle().starts_with("Autopilot: compaction done."));

    // A valid file read later: switching again.
    r.turn_completes("p2", 95.0);
    r.feed(Input::Policy(PolicyRead::Missing));
    assert_eq!(r.p.status_json()["policy"]["state"], "none");
    let end = r
        .after(Duration::from_secs(1))
        .compact(compact(Then::Continue));
    assert!(has(&end, &Action::Lock), "{end:?}");
}
