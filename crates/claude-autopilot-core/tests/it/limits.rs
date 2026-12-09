//! Limits: the quota notice, the account check, switches, limit waits and failures.

use claude_autopilot_core::cswap::{Choice, Current, List, Usage, choose, read_list, read_status};
use serde_json::{Value, json};

const WARN: f64 = 90.0;
const MARGIN: i64 = 300;
/// 2026-12-09T20:40:00Z, and a day later.
const SOON: i64 = 1_797_108_000;
const LATER: i64 = SOON + 86_400;

fn iso(t: i64) -> String {
    claude_autopilot_core::utc::timestamp(t, 0).replace(".000Z", "Z")
}

/// A `cswap list --json` account: slot, `usageStatus`, (5h pct, reset), (7d pct, reset).
fn acct(n: u64, status: &str, five: (f64, Option<i64>), seven: (f64, Option<i64>)) -> Value {
    let w = |(p, r): (f64, Option<i64>)| json!({"label": "x", "pct": p, "resetsAt": r.map(iso)});
    json!({"number": n, "email": "x", "active": false, "usageStatus": status,
           "usage": {"fiveHour": w(five), "sevenDay": w(seven)}})
}

fn list(active: u64, accounts: &[Value]) -> List {
    let text = json!({"schemaVersion": 1, "activeAccountNumber": active, "accounts": accounts});
    read_list(&text.to_string()).expect("test list reads")
}

fn current(n: u64) -> Current {
    Current {
        number: n,
        snapshot: None,
        rate_limited: false,
    }
}

#[test]
fn cswap_output_is_read_and_bad_output_is_a_failure() {
    assert_eq!(
        read_status(r#"{"schemaVersion":1,"activeAccountNumber":4,"managed":true}"#),
        Ok(4)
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
    assert_eq!(choose(&l, &current(4), WARN, MARGIN), Choice::Switch(2));
    // A window at exactly the threshold is not below it.
    let l = list(4, &[acct(1, "ok", (90.0, Some(SOON)), (0.0, None))]);
    assert_ne!(choose(&l, &current(4), WARN, MARGIN), Choice::Switch(1));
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
        choose(&l, &current(4), WARN, MARGIN),
        Choice::Wait {
            switch: Some(2),
            until: SOON + 60 + MARGIN
        }
    );
    // The current account, from its snapshot, resets first: no switch.
    let cur = Current {
        number: 4,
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
        choose(&l, &cur, WARN, MARGIN),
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
        choose(&l2, &current(4), WARN, MARGIN),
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
        choose(&l3, &limited, WARN, MARGIN),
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
        choose(&l4, &current(4), WARN, MARGIN),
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
    assert_eq!(choose(&l, &current(4), WARN, MARGIN), Choice::Nothing);
    // The current account missing from the list, others stale.
    let l = list(4, &[acct(1, "stale", (95.0, Some(SOON)), (0.0, None))]);
    assert_eq!(choose(&l, &current(4), WARN, MARGIN), Choice::Nothing);
}
