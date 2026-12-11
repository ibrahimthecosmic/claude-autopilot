//! The accounts screen's rows: cswap's accounts merged with the account policy, in policy order, edited in place and turned back into a policy; and `accounts --list`'s text.
//!
//! Spec: specs/accounts.md "The accounts screen".

use std::fmt::Write;

use crate::cswap::{List, Usage};
use crate::policy::{Entry, Mode, Policy, Threshold};

/// One row of the screen: an account cswap has, a policy line whose email
/// cswap does not have, or both.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// Its email; `None` for a cswap account without one (shown, never
    /// edited: no policy line can name it).
    pub email: Option<String>,
    /// Its cswap slot; `None` when cswap does not have it.
    pub slot: Option<u64>,
    /// Its mode.
    pub mode: Mode,
    /// Its own threshold (`warn=`).
    pub warn: Option<u8>,
    /// Its own 7-day threshold (`weekly=`).
    pub weekly: Option<u8>,
    /// Whether it is cswap's active account.
    pub active: bool,
    /// Whether cswap's usage figures are fresh (`usageStatus` `ok`).
    pub usage_ok: bool,
    /// The 5-hour window.
    pub five_hour: Usage,
    /// The weekly window.
    pub seven_day: Usage,
}

impl Row {
    /// Whether the row can be edited: it has an email.
    #[must_use]
    pub fn editable(&self) -> bool {
        self.email.is_some()
    }

    /// Whether cswap has this account.
    #[must_use]
    pub fn in_cswap(&self) -> bool {
        self.slot.is_some()
    }
}

/// The rows in screen order: ranked (by rank), then `quota`, then `off`,
/// then policy lines cswap does not have; within `quota` and `off`, file
/// order first, then cswap's other accounts by slot.
#[must_use]
pub fn rows(policy: &Policy, list: Option<&List>) -> Vec<Row> {
    let accounts = list.map_or(&[][..], |l| l.accounts.as_slice());
    let active = list.map(|l| l.active);
    let from_cswap = |email: &str| {
        accounts.iter().find(|a| {
            a.email
                .as_deref()
                .is_some_and(|e| e.eq_ignore_ascii_case(email))
        })
    };
    let mut named = Vec::new();
    for e in &policy.entries {
        let a = from_cswap(&e.email);
        named.push(Row {
            email: Some(
                a.and_then(|a| a.email.clone())
                    .unwrap_or_else(|| e.email.clone()),
            ),
            slot: a.map(|a| a.number),
            mode: e.mode,
            warn: e.warn,
            weekly: e.weekly,
            active: a.is_some_and(|a| Some(a.number) == active),
            usage_ok: a.is_some_and(|a| a.usage_ok),
            five_hour: a.map(|a| a.five_hour).unwrap_or_default(),
            seven_day: a.map(|a| a.seven_day).unwrap_or_default(),
        });
    }
    let mut unnamed: Vec<Row> = accounts
        .iter()
        .filter(|a| a.email.as_deref().is_none_or(|e| policy.entry(e).is_none()))
        .map(|a| Row {
            email: a.email.clone(),
            slot: Some(a.number),
            mode: Mode::Quota,
            warn: None,
            weekly: None,
            active: Some(a.number) == active,
            usage_ok: a.usage_ok,
            five_hour: a.five_hour,
            seven_day: a.seven_day,
        })
        .collect();
    unnamed.sort_by_key(|r| r.slot);
    let group = |rows: &[Row], mode: Mode, in_cswap: bool| -> Vec<Row> {
        rows.iter()
            .filter(|r| r.mode == mode && (r.in_cswap() == in_cswap || mode == Mode::Ranked))
            .cloned()
            .collect()
    };
    let mut out = group(&named, Mode::Ranked, true);
    out.extend(group(&named, Mode::Quota, true));
    out.extend(unnamed);
    out.extend(group(&named, Mode::Off, true));
    out.extend(
        named
            .iter()
            .filter(|r| !r.in_cswap() && r.mode != Mode::Ranked)
            .cloned(),
    );
    out
}

/// The `default` line's values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Defaults {
    /// `warn=`.
    pub warn: Option<u8>,
    /// `weekly=`.
    pub weekly: Option<u8>,
}

impl Defaults {
    /// The `default` line of `p`.
    #[must_use]
    pub fn of(p: &Policy) -> Self {
        Defaults {
            warn: p.default_warn,
            weekly: p.default_weekly,
        }
    }

    /// The threshold of an account without its own: these over `base`
    /// (as [`Policy::default_threshold`]).
    #[must_use]
    pub fn resolve(self, base: Threshold) -> Threshold {
        Threshold {
            five_hour: self.warn.unwrap_or(base.five_hour),
            seven_day: self.weekly.or(self.warn).unwrap_or(base.seven_day),
        }
    }

    /// The header's `default threshold 90% (built-in)`, with `, weekly
    /// 95%` when the weekly one differs; `base_source` says where `base`
    /// came from.
    #[must_use]
    pub fn text(self, base: Threshold, base_source: &str) -> String {
        let t = self.resolve(base);
        let weekly = if t.seven_day == t.five_hour {
            String::new()
        } else {
            format!(", weekly {}%", t.seven_day)
        };
        let source = if self.warn.is_some() || self.weekly.is_some() {
            "policy file"
        } else {
            base_source
        };
        format!("default threshold {}%{weekly} ({source})", t.five_hour)
    }
}

/// The policy the rows say, in row order: every row with an email that
/// is ranked, `off`, has its own threshold, or is in the file already as
/// `quota`, gets a line; `quota` accounts with nothing set get none (an
/// account no line names is `quota`).
#[must_use]
pub fn to_policy(default: Defaults, rows: &[Row], old: &Policy) -> Policy {
    let entries = rows
        .iter()
        .filter_map(|r| {
            let email = r.email.clone()?;
            let keep = r.mode != Mode::Quota
                || r.warn.is_some()
                || r.weekly.is_some()
                || old.entry(&email).is_some();
            keep.then_some(Entry {
                email,
                mode: r.mode,
                warn: r.warn,
                weekly: r.weekly,
            })
        })
        .collect();
    Policy {
        default_warn: default.warn,
        default_weekly: default.weekly,
        entries,
    }
}

/// The rank of row `i` (from 1) among the ranked rows.
#[must_use]
pub fn rank_of(rows: &[Row], i: usize) -> Option<usize> {
    if rows.get(i)?.mode != Mode::Ranked {
        return None;
    }
    Some(rows[..i].iter().filter(|r| r.mode == Mode::Ranked).count() + 1)
}

/// A window as `42% 14:05` (its reset as `HH:MM` UTC, or the date when
/// over a day away) or `-` when unknown; `now` is Unix seconds.
#[must_use]
pub fn window(u: &Usage, now: i64) -> String {
    let Some(p) = u.pct else {
        return "-".to_owned();
    };
    let reset = u.resets_at.map_or_else(String::new, |r| {
        let t = crate::utc::minute(r);
        // `YYYY-MM-DD HH:MM`
        if r - now > 86_400 {
            format!(" {}", &t[5..10])
        } else {
            format!(" {}", &t[11..16])
        }
    });
    format!("{p:.0}%{reset}")
}

/// The threshold column: an account's own (`95`, `80/95` when the
/// weekly one differs) or the default's (`90*`), `default` being
/// [`Defaults::resolve`]'s.
#[must_use]
pub fn threshold_text(r: &Row, default: Threshold) -> String {
    if r.warn.is_none() && r.weekly.is_none() {
        return format!("{}*", default.text());
    }
    Threshold {
        five_hour: r.warn.unwrap_or(default.five_hour),
        seven_day: r.weekly.or(r.warn).unwrap_or(default.seven_day),
    }
    .text()
}

/// The mode column: the rank, `quota` or `off`.
#[must_use]
pub fn mode_text(rows: &[Row], i: usize) -> String {
    rank_of(rows, i).map_or_else(|| rows[i].mode.word().to_owned(), |r| r.to_string())
}

/// `accounts --list`'s table, one line per row, then `notes` (the file's
/// state, a cswap failure).
#[must_use]
pub fn list_text(rows: &[Row], default: Threshold, now: i64, notes: &[String]) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{:<6} {:>4}  {:<32} {:<14} {:<14} {:>8}",
        "rank", "slot", "email", "5-hour", "7-day", "warn"
    );
    for (i, r) in rows.iter().enumerate() {
        let slot = r.slot.map_or_else(|| "-".to_owned(), |s| s.to_string());
        let email = r.email.as_deref().unwrap_or("(no email)");
        let mut tail = String::new();
        if r.active {
            tail.push_str("  active");
        }
        if !r.in_cswap() {
            tail.push_str("  not in cswap");
        } else if !r.usage_ok {
            tail.push_str("  usage not fresh");
        }
        let _ = writeln!(
            out,
            "{:<6} {:>4}  {:<32} {:<14} {:<14} {:>8}{tail}",
            mode_text(rows, i),
            slot,
            email,
            window(&r.five_hour, now),
            window(&r.seven_day, now),
            threshold_text(r, default)
        );
    }
    for n in notes {
        let _ = writeln!(out, "{n}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cswap::{Account, List};

    fn acct(n: u64, email: Option<&str>, five: f64) -> Account {
        Account {
            number: n,
            email: email.map(str::to_owned),
            usage_ok: true,
            five_hour: Usage {
                pct: Some(five),
                resets_at: Some(1_797_108_000),
            },
            seven_day: Usage::default(),
        }
    }

    fn sample() -> (Policy, List) {
        let p = Policy::read(
            b"default warn=90\nb@x ranked warn=95\na@x ranked\nw@x off\ngone@x quota\nc@x quota\n",
        )
        .expect("valid");
        let l = List {
            active: 2,
            accounts: vec![
                acct(1, Some("A@x"), 10.0),
                acct(2, Some("b@x"), 20.0),
                acct(3, Some("w@x"), 0.0),
                acct(4, Some("d@x"), 5.0),
                acct(5, None, 7.0),
                acct(6, Some("c@x"), 1.0),
            ],
        };
        (p, l)
    }

    #[test]
    fn rows_merge_cswap_and_the_policy_in_policy_order() {
        let (p, l) = sample();
        let r = rows(&p, Some(&l));
        let order: Vec<(Option<&str>, Option<u64>, Mode)> = r
            .iter()
            .map(|r| (r.email.as_deref(), r.slot, r.mode))
            .collect();
        assert_eq!(
            order,
            vec![
                (Some("b@x"), Some(2), Mode::Ranked),
                (Some("A@x"), Some(1), Mode::Ranked),
                (Some("c@x"), Some(6), Mode::Quota),
                (Some("d@x"), Some(4), Mode::Quota),
                (None, Some(5), Mode::Quota),
                (Some("w@x"), Some(3), Mode::Off),
                (Some("gone@x"), None, Mode::Quota),
            ]
        );
        assert!(r[0].active && !r[1].active);
        assert_eq!(rank_of(&r, 1), Some(2));
        assert_eq!(mode_text(&r, 0), "1");
        let d = Threshold::both(90);
        assert_eq!(threshold_text(&r[0], d), "95");
        assert_eq!(threshold_text(&r[1], d), "90*");
        let mut weekly = r[0].clone();
        weekly.weekly = Some(99);
        assert_eq!(threshold_text(&weekly, d), "95/99");
        weekly.warn = None;
        assert_eq!(threshold_text(&weekly, d), "90/99", "own weekly only");
        let split = Threshold {
            five_hour: 80,
            seven_day: 95,
        };
        assert_eq!(threshold_text(&r[1], split), "80/95*");
        let defaults = Defaults {
            warn: None,
            weekly: Some(95),
        };
        assert_eq!(
            defaults.resolve(Threshold::both(90)),
            Threshold {
                five_hour: 90,
                seven_day: 95
            }
        );
        assert_eq!(
            defaults.text(Threshold::both(90), "built-in"),
            "default threshold 90%, weekly 95% (policy file)"
        );
        assert_eq!(
            Defaults::default().text(Threshold::both(90), "built-in"),
            "default threshold 90% (built-in)"
        );
        assert!(!r[4].editable());
        // No cswap: the policy's lines only.
        assert_eq!(rows(&p, None).len(), 5);
    }

    #[test]
    fn to_policy_keeps_what_was_set_in_row_order() {
        let (p, l) = sample();
        let mut r = rows(&p, Some(&l));
        // Rank 2 up to rank 1; d@x off.
        r.swap(0, 1);
        r[3].mode = Mode::Off;
        let out = to_policy(Defaults::of(&p), &r, &p);
        assert_eq!(
            out.to_string(),
            "default warn 90; rank 1 A@x; rank 2 b@x warn 95; quota c@x; off d@x; off w@x; quota gone@x"
        );
        // A cswap account with nothing set and no line gets none.
        let plain = to_policy(
            Defaults::default(),
            &rows(&Policy::default(), Some(&l)),
            &Policy::default(),
        );
        assert!(plain.entries.is_empty());
    }

    #[test]
    fn the_list_text_shows_every_row_and_the_notes() {
        let (p, l) = sample();
        let r = rows(&p, Some(&l));
        let text = list_text(
            &r,
            Threshold::both(90),
            1_797_100_000,
            &["policy file: valid".to_owned()],
        );
        assert!(text.lines().next().is_some_and(|h| h.starts_with("rank")));
        assert!(text.contains("b@x"), "{text}");
        assert!(text.contains("20% 20:40"), "{text}");
        assert!(text.contains("active"), "{text}");
        assert!(text.contains("(no email)"), "{text}");
        assert!(text.contains("not in cswap"), "{text}");
        assert!(text.trim_end().ends_with("policy file: valid"));
        assert_eq!(text.lines().count(), 1 + 7 + 1);
    }
}
