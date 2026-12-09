//! cswap's output read (`list --json`, `status --json`) and the account choice: switch to an available account, or wait for the earliest reset.
//!
//! Spec: specs/autopilot.md "Limits".

use serde_json::Value;

use crate::snapshot::Snapshot;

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

/// Reads `cswap status --json`: the active account's slot.
///
/// # Errors
/// What does not read, for the failure notice.
pub fn read_status(text: &str) -> Result<u64, String> {
    let v = document(text)?;
    v.get("activeAccountNumber")
        .and_then(Value::as_u64)
        .ok_or_else(|| "no activeAccountNumber".to_owned())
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
pub struct Current {
    /// Its slot.
    pub number: u64,
    /// Its windows from its latest counted snapshot, when there is one.
    pub snapshot: Option<[Usage; 2]>,
    /// Whether a `rate_limit` failure made it exhausted.
    pub rate_limited: bool,
}

/// The account choice (spec "Account check"): the available account with
/// the lowest maximum window (ties: lowest slot); else the account,
/// current included, with the earliest available-at.
#[must_use]
pub fn choose(list: &List, current: &Current, warn_at: f64, margin_secs: i64) -> Choice {
    let below = |u: &Usage| u.pct.is_some_and(|p| p < warn_at);
    let available = list
        .accounts
        .iter()
        .filter(|a| a.number != current.number && a.usage_ok)
        .filter(|a| below(&a.five_hour) && below(&a.seven_day))
        .min_by(|a, b| {
            max_pct(a)
                .total_cmp(&max_pct(b))
                .then(a.number.cmp(&b.number))
        });
    if let Some(a) = available {
        return Choice::Switch(a.number);
    }
    let mut best: Option<(i64, bool, u64)> = None;
    for a in &list.accounts {
        let is_current = a.number == current.number;
        let at = if is_current {
            let windows = current.snapshot.unwrap_or([a.five_hour, a.seven_day]);
            available_at(&windows, warn_at).or_else(|| {
                current
                    .rate_limited
                    .then(|| earliest_reset(&windows))
                    .flatten()
            })
        } else if a.usage_ok {
            available_at(&[a.five_hour, a.seven_day], warn_at)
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

fn max_pct(a: &Account) -> f64 {
    let p = |u: &Usage| u.pct.unwrap_or(f64::INFINITY);
    p(&a.five_hour).max(p(&a.seven_day))
}

/// The latest reset among the windows at or past `warn_at`; `None` when
/// none is, or one of them has no reset.
fn available_at(windows: &[Usage], warn_at: f64) -> Option<i64> {
    let mut latest = None;
    for w in windows
        .iter()
        .filter(|w| w.pct.is_some_and(|p| p >= warn_at))
    {
        let r = w.resets_at?;
        latest = Some(latest.map_or(r, |l: i64| l.max(r)));
    }
    latest
}

fn earliest_reset(windows: &[Usage]) -> Option<i64> {
    windows.iter().filter_map(|w| w.resets_at).min()
}
