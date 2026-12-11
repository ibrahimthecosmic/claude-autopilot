//! cswap's output read (`list --json`, `status --json`) and the account choice under the account policy: switch to the first eligible account, switch back up the ranks, or wait for the earliest reset.
//!
//! Spec: specs/autopilot.md "Limits"; specs/accounts.md "The account choice".

use serde_json::Value;

use crate::policy::{Mode, Policy, Threshold};
use crate::snapshot::Snapshot;

/// How far below its threshold every window of a higher-ranked account
/// must be for a switch back to it, in percentage points: closer, the
/// next snapshot would make it exhausted again, and each round trip
/// costs a compaction.
pub const SWITCH_BACK_GAP: f64 = 10.0;

/// The `schemaVersion` this wrapper reads.
const SCHEMA: u64 = 1;

/// One usage window of an account: its percentage and reset, each
/// unknown when cswap (or the snapshot) has none.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Usage {
    /// Percent used, 0–100.
    pub pct: Option<f64>,
    /// When it resets, Unix seconds.
    pub resets_at: Option<i64>,
}

/// One account of `cswap list`.
#[derive(Debug, Clone, PartialEq)]
pub struct Account {
    /// Its slot number, what `cswap switch` takes.
    pub number: u64,
    /// Its login's email, to recognise it in Claude Code's account-move
    /// dialog; `None` when missing (the dialog then goes unanswered).
    pub email: Option<String>,
    /// Whether `usageStatus` is `ok` (fetched now, not cached or failed).
    pub usage_ok: bool,
    /// The 5-hour window.
    pub five_hour: Usage,
    /// The weekly window.
    pub seven_day: Usage,
}

/// What `cswap list --json` says.
#[derive(Debug, Clone, PartialEq)]
pub struct List {
    /// The account Claude Code is logged in as.
    pub active: u64,
    /// Every stored account.
    pub accounts: Vec<Account>,
}

/// What `cswap status --json` says about the active account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// Its slot.
    pub number: u64,
    /// Its login's email, when cswap gives one.
    pub email: Option<String>,
}

/// Reads `cswap status --json`: the active account's slot and email.
///
/// # Errors
/// What does not read, for the failure notice.
pub fn read_status(text: &str) -> Result<Status, String> {
    let v = document(text)?;
    let number = v
        .get("activeAccountNumber")
        .and_then(Value::as_u64)
        .ok_or_else(|| "no activeAccountNumber".to_owned())?;
    Ok(Status {
        number,
        email: v.get("email").and_then(Value::as_str).map(str::to_owned),
    })
}

/// Reads `cswap list --json`. An account without usage figures is kept
/// (it is never available and has no reset to wait for); a field of the
/// wrong type is an error.
///
/// # Errors
/// What does not read, for the failure notice.
pub fn read_list(text: &str) -> Result<List, String> {
    let v = document(text)?;
    let active = v
        .get("activeAccountNumber")
        .and_then(Value::as_u64)
        .ok_or("no activeAccountNumber")?;
    let accounts = v
        .get("accounts")
        .and_then(Value::as_array)
        .ok_or("no accounts array")?
        .iter()
        .map(account)
        .collect::<Result<_, _>>()?;
    Ok(List { active, accounts })
}

fn document(text: &str) -> Result<Value, String> {
    let v: Value = serde_json::from_str(text).map_err(|e| format!("not JSON: {e}"))?;
    match v.get("schemaVersion").and_then(Value::as_u64) {
        Some(SCHEMA) => Ok(v),
        Some(n) => Err(format!("schemaVersion {n}, not {SCHEMA}")),
        None => Err("no schemaVersion".to_owned()),
    }
}

fn account(v: &Value) -> Result<Account, String> {
    let number = v
        .get("number")
        .and_then(Value::as_u64)
        .ok_or("an account without a number")?;
    let status = v
        .get("usageStatus")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("account {number}: no usageStatus"))?;
    let usage = v.get("usage").filter(|u| !u.is_null());
    let window = |name: &str| -> Result<Usage, String> {
        let Some(w) = usage.and_then(|u| u.get(name)).filter(|w| !w.is_null()) else {
            return Ok(Usage::default());
        };
        let pct = match w.get("pct") {
            None | Some(Value::Null) => None,
            Some(p) => Some(
                p.as_f64()
                    .filter(|x| x.is_finite())
                    .ok_or_else(|| format!("account {number}: {name}.pct is not a number"))?,
            ),
        };
        let resets_at = match w.get("resetsAt") {
            None | Some(Value::Null) => None,
            Some(r) => Some(
                r.as_str()
                    .and_then(crate::utc::parse)
                    .ok_or_else(|| format!("account {number}: {name}.resetsAt does not read"))?,
            ),
        };
        Ok(Usage { pct, resets_at })
    };
    Ok(Account {
        number,
        email: v.get("email").and_then(Value::as_str).map(str::to_owned),
        usage_ok: status == "ok",
        five_hour: window("fiveHour")?,
        seven_day: window("sevenDay")?,
    })
}

/// The current account's windows from a snapshot.
#[must_use]
pub fn snapshot_usage(s: &Snapshot) -> [Usage; 2] {
    [&s.five_hour, &s.seven_day].map(|w| Usage {
        pct: w.used_percentage.known().copied(),
        resets_at: w.resets_at.known().copied(),
    })
}

/// What the account check does once the current account is exhausted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// Switch to this slot, then continue.
    Switch(u64),
    /// A limit wait.
    Wait {
        /// The account to switch to first, when it is not the current one.
        switch: Option<u64>,
        /// When the wait ends, Unix seconds: available-at + `RESET_MARGIN`.
        until: i64,
    },
    /// No account to switch to and no reset to wait for.
    Nothing,
}

/// What the choice knows about the current account.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Current<'a> {
    /// Its slot.
    pub number: u64,
    /// Its email, when known (`cswap status`).
    pub email: Option<&'a str>,
    /// Its windows from its latest counted snapshot, when there is one.
    pub snapshot: Option<[Usage; 2]>,
    /// Whether a `rate_limit` failure made it exhausted.
    pub rate_limited: bool,
}

/// The policy in force and the base threshold, as the choice applies
/// them.
#[derive(Debug, Clone, Copy)]
pub struct Rules<'a> {
    /// The account policy; `None`: no policy (every account `quota`).
    pub policy: Option<&'a Policy>,
    /// The configuration's threshold (`QUOTA_WARN_AT`,
    /// `QUOTA_WEEKLY_WARN_AT`).
    pub base: Threshold,
}

impl Rules<'_> {
    /// No policy: every account alike at `base`.
    #[must_use]
    pub fn plain(base: Threshold) -> Rules<'static> {
        Rules { policy: None, base }
    }

    /// The threshold of an account (an unknown email: the default).
    #[must_use]
    pub fn threshold(&self, email: Option<&str>) -> Threshold {
        match self.policy {
            Some(p) => match email {
                Some(e) => p.threshold(e, self.base),
                None => p.default_threshold(self.base),
            },
            None => self.base,
        }
    }

    /// The mode of an account; an unknown email or no policy: `quota`.
    #[must_use]
    pub fn mode(&self, email: Option<&str>) -> Mode {
        match (self.policy, email) {
            (Some(p), Some(e)) => p.mode(e),
            _ => Mode::Quota,
        }
    }

    /// The rank of a `ranked` account.
    #[must_use]
    pub fn rank(&self, email: Option<&str>) -> Option<usize> {
        self.policy.zip(email).and_then(|(p, e)| p.rank(e))
    }

    /// Whether `a` may be switched to: not the current one, not `off`,
    /// fetched now, every window below its threshold; with a policy, an
    /// account without an email cannot be told from an `off` one.
    fn eligible(&self, a: &Account, current: u64) -> bool {
        let email = a.email.as_deref();
        if a.number == current || !a.usage_ok || self.mode(email) == Mode::Off {
            return false;
        }
        if self.policy.is_some() && email.is_none() {
            return false;
        }
        let t = self.threshold(email);
        let below = |u: &Usage, i| u.pct.is_some_and(|p| p < f64::from(t.window(i)));
        below(&a.five_hour, 0) && below(&a.seven_day, 1)
    }

    /// The order key of an eligible account: ranked by rank, then the
    /// rest by the lowest maximum window, then the lowest slot.
    fn order(&self, a: &Account) -> (usize, f64, u64) {
        let rank = self.rank(a.email.as_deref()).unwrap_or(usize::MAX);
        (rank, max_pct(a), a.number)
    }
}

/// The account choice when the current account must be left (exhausted,
/// or `off`): the first eligible account in the order (specs/accounts.md
/// "The account choice"); else the account not `off`, the current one
/// included unless it is `off`, with the earliest available-at. With no
/// policy this is the choice of specs/autopilot.md "Account check".
#[must_use]
pub fn choose(list: &List, current: &Current<'_>, rules: &Rules<'_>, margin_secs: i64) -> Choice {
    let first = list
        .accounts
        .iter()
        .filter(|a| rules.eligible(a, current.number))
        .min_by(|a, b| {
            let (ra, pa, na) = rules.order(a);
            let (rb, pb, nb) = rules.order(b);
            ra.cmp(&rb).then(pa.total_cmp(&pb)).then(na.cmp(&nb))
        });
    if let Some(a) = first {
        return Choice::Switch(a.number);
    }
    let mut best: Option<(i64, bool, u64)> = None;
    for a in &list.accounts {
        let is_current = a.number == current.number;
        let email = if is_current {
            current.email.or(a.email.as_deref())
        } else {
            a.email.as_deref()
        };
        if rules.mode(email) == Mode::Off
            || (!is_current && rules.policy.is_some() && email.is_none())
        {
            continue;
        }
        let warn = rules.threshold(email);
        let at = if is_current {
            let windows = current.snapshot.unwrap_or([a.five_hour, a.seven_day]);
            available_at(&windows, warn).or_else(|| {
                current
                    .rate_limited
                    .then(|| earliest_reset(&windows))
                    .flatten()
            })
        } else if a.usage_ok {
            available_at(&[a.five_hour, a.seven_day], warn)
        } else {
            None
        };
        let Some(at) = at else { continue };
        // Earliest first; on a tie the current account (no switch), then the lowest slot.
        let key = (at, !is_current, a.number);
        if best.is_none_or(|b| key < b) {
            best = Some(key);
        }
    }
    match best {
        Some((at, not_current, number)) => Choice::Wait {
            switch: not_current.then_some(number),
            until: at.saturating_add(margin_secs),
        },
        None => Choice::Nothing,
    }
}

/// The ranked accounts above the current one: every ranked account when
/// the current one is not ranked.
fn ranked_above(policy: &Policy, current_rank: Option<usize>) -> impl Iterator<Item = &str> {
    policy
        .entries
        .iter()
        .filter(|e| e.mode == Mode::Ranked)
        .take(current_rank.map_or(usize::MAX, |r| r - 1))
        .map(|e| e.email.as_str())
}

/// Whether a switch-back is due (specs/accounts.md "The account choice",
/// step 2): a ranked account above the current one that cswap has
/// (`cswap_emails`; empty: not yet listed, so every one counts) has no
/// known available-at, or one at or before `now` (Unix seconds).
/// `known` gives an account's known available-at by email. The current
/// account's email must be known and the current account not `off`.
pub fn switch_back_due(
    rules: &Rules<'_>,
    current_email: Option<&str>,
    cswap_emails: &[&str],
    known: impl Fn(&str) -> Option<i64>,
    now: i64,
) -> bool {
    let (Some(policy), Some(email)) = (rules.policy, current_email) else {
        return false;
    };
    if rules.mode(Some(email)) == Mode::Off {
        return false;
    }
    ranked_above(policy, rules.rank(Some(email)))
        .filter(|e| {
            cswap_emails.is_empty() || cswap_emails.iter().any(|c| c.eq_ignore_ascii_case(e))
        })
        .any(|e| known(e).is_none_or(|at| at <= now))
}

/// The switch-back on `cswap list`: the first ranked account above the
/// current one that is eligible with every window at least
/// [`SWITCH_BACK_GAP`] below its threshold.
#[must_use]
pub fn switch_back(list: &List, current: &Current<'_>, rules: &Rules<'_>) -> Option<u64> {
    let policy = rules.policy?;
    let email = current.email?;
    for above in ranked_above(policy, rules.rank(Some(email))) {
        let Some(a) = list.accounts.iter().find(|a| {
            a.email
                .as_deref()
                .is_some_and(|e| e.eq_ignore_ascii_case(above))
        }) else {
            continue;
        };
        if !rules.eligible(a, current.number) {
            continue;
        }
        let t = rules.threshold(a.email.as_deref());
        let clear = |u: &Usage, i| {
            u.pct
                .is_some_and(|p| p <= f64::from(t.window(i)) - SWITCH_BACK_GAP)
        };
        if clear(&a.five_hour, 0) && clear(&a.seven_day, 1) {
            return Some(a.number);
        }
    }
    None
}

/// The known available-at of each account in a list, by email: its
/// available-at at its threshold, for the accounts that have one.
#[must_use]
pub fn known_available_at(list: &List, rules: &Rules<'_>) -> Vec<(String, Option<i64>)> {
    list.accounts
        .iter()
        .filter_map(|a| {
            let email = a.email.clone()?;
            let at = a
                .usage_ok
                .then(|| available_at(&[a.five_hour, a.seven_day], rules.threshold(Some(&email))))
                .flatten();
            Some((email, at))
        })
        .collect()
}

/// An account's available-at from its windows at `threshold`: the
/// latest reset among the windows at or past theirs.
#[must_use]
pub fn available_at_at(windows: &[Usage; 2], threshold: Threshold) -> Option<i64> {
    available_at(windows, threshold)
}

/// Whether any window is at or past its threshold.
#[must_use]
pub fn reached(windows: &[Usage; 2], threshold: Threshold) -> bool {
    windows
        .iter()
        .enumerate()
        .any(|(i, w)| at_or_past(w, threshold, i))
}

/// Whether window `i` is at or past its threshold.
fn at_or_past(w: &Usage, threshold: Threshold, i: usize) -> bool {
    w.pct.is_some_and(|p| p >= f64::from(threshold.window(i)))
}

fn max_pct(a: &Account) -> f64 {
    let p = |u: &Usage| u.pct.unwrap_or(f64::INFINITY);
    p(&a.five_hour).max(p(&a.seven_day))
}

/// The latest reset among the windows at or past their thresholds;
/// `None` when none is, or one of them has no reset.
fn available_at(windows: &[Usage; 2], threshold: Threshold) -> Option<i64> {
    let mut latest = None;
    for (_, w) in windows
        .iter()
        .enumerate()
        .filter(|&(i, w)| at_or_past(w, threshold, i))
    {
        let r = w.resets_at?;
        latest = Some(latest.map_or(r, |l: i64| l.max(r)));
    }
    latest
}

fn earliest_reset(windows: &[Usage]) -> Option<i64> {
    windows.iter().filter_map(|w| w.resets_at).min()
}
