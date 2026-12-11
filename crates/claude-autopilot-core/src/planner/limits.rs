//! Usage limits in the planner: the current account, which snapshots count for it, the quota notice and whether the account is exhausted, at the account's threshold.
//!
//! Spec: specs/autopilot.md "Limits", "Notices (wrapper → Claude)";
//! specs/accounts.md "The current account's email".

use std::collections::BTreeSet;

use super::notices::{Kind, Notice};
use super::{Action, Planner};
use crate::cswap::{self, Usage};
use crate::field::Field;
use crate::snapshot::Snapshot;

/// The most quota notice keys remembered; the oldest resets go first.
const RAISED_MAX: usize = 64;

/// A cswap command the planner asks the wrapper to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cswap {
    /// `cswap status --json --offline`.
    Status,
    /// `cswap list --json`.
    List,
    /// `cswap switch <n>`.
    Switch(u64),
}

impl Cswap {
    /// The arguments after the binary.
    #[must_use]
    pub fn args(self) -> Vec<String> {
        match self {
            Cswap::Status => vec!["status".into(), "--json".into(), "--offline".into()],
            Cswap::List => vec!["list".into(), "--json".into()],
            Cswap::Switch(n) => vec!["switch".into(), n.to_string()],
        }
    }
}

/// Which snapshots count for the current account.
#[derive(Debug, Clone, PartialEq)]
enum Counting {
    /// Every snapshot.
    All,
    /// After a switch: a snapshot counts once its `prompt_id` differs from
    /// `prompt` and either its figures differ from `old` or that turn ended.
    AfterSwitch {
        old: Option<[Usage; 2]>,
        prompt: Option<String>,
        new_prompt: bool,
        turn_ended: bool,
    },
}

/// The planner's view of usage limits.
#[derive(Debug, Clone)]
pub(super) struct Limits {
    /// The current account's slot, once read.
    pub(super) account: Option<u64>,
    /// The current account's email, when known.
    pub(super) email: Option<String>,
    counting: Counting,
    /// The windows of the latest counted snapshot.
    pub(super) counted: Option<[Usage; 2]>,
    /// A `rate_limit` failure happened on the current account, and has
    /// not cleared.
    pub(super) rate_limited: bool,
    raised: BTreeSet<(Option<i64>, Option<u64>, &'static str)>,
    /// The running account check.
    pub(super) check: Option<super::check::Check>,
    /// A limit wait's end, Unix seconds.
    pub(super) limit_wait: Option<i64>,
    /// When the switches of the last hour were made.
    pub(super) switches: Vec<std::time::Duration>,
    /// Account checks that found the account exhausted since the last
    /// completed turn.
    pub(super) cycles: u8,
    /// A bound was passed: no limit actions until a turn completes.
    pub(super) stopped: bool,
    /// The account the wrapper switched away from, until a turn completes
    /// on the new one.
    pub(super) switched_from: Option<u64>,
    /// Each account's email, from the last `cswap list`.
    pub(super) emails: std::collections::BTreeMap<u64, String>,
    /// Every account this session has been seen on.
    pub(super) seen: BTreeSet<u64>,
    /// Each account's known available-at, by lowercase email.
    pub(super) known: std::collections::BTreeMap<String, i64>,
    /// The wall clock was asked for to decide a switch-back.
    pub(super) back_probe: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            account: None,
            email: None,
            counting: Counting::All,
            counted: None,
            rate_limited: false,
            raised: BTreeSet::new(),
            check: None,
            limit_wait: None,
            switches: Vec::new(),
            cycles: 0,
            stopped: false,
            switched_from: None,
            emails: std::collections::BTreeMap::new(),
            seen: BTreeSet::new(),
            known: std::collections::BTreeMap::new(),
            back_probe: false,
        }
    }
}

const WINDOWS: [&str; 2] = ["5-hour", "7-day"];

impl Planner {
    /// What to do when the wrapper starts: read the current account.
    pub fn start(&mut self) -> Vec<Action> {
        vec![
            Action::Log("reading the current account".into()),
            Action::Cswap(Cswap::Status),
        ]
    }

    /// The current account's slot, once read.
    #[must_use]
    pub fn account(&self) -> Option<u64> {
        self.limits.account
    }

    /// A cswap command finished.
    pub(super) fn on_cswap(
        &mut self,
        cmd: Cswap,
        result: Result<String, String>,
        now: std::time::Duration,
        out: &mut Vec<Action>,
    ) {
        if self.check_expects(cmd) {
            self.check_result(cmd, result, now, out);
            return;
        }
        match cmd {
            Cswap::Status => self.on_status(result, out),
            Cswap::List | Cswap::Switch(_) => out.push(Action::Log(format!(
                "cswap {} result ignored: no account check is running",
                cmd.args().join(" ")
            ))),
        }
    }

    /// A `cswap status` result outside an account check.
    fn on_status(&mut self, result: Result<String, String>, out: &mut Vec<Action>) {
        match result.and_then(|t| cswap::read_status(&t)) {
            Ok(st) => self.see_account(st.number, st.email, out),
            // Claude asked for nothing yet: logged only.
            Err(why) => out.push(Action::Log(format!("cswap status failed: {why}"))),
        }
    }

    /// The current account as cswap reports it; another than the one last
    /// seen is a switch the wrapper did not make.
    pub(super) fn see_account(&mut self, n: u64, email: Option<String>, out: &mut Vec<Action>) {
        match self.limits.account {
            None => out.push(Action::Log(format!("current account: {n}"))),
            Some(old) if old == n => {}
            Some(old) => {
                out.push(Action::Log(format!(
                    "account switched from {old} to {n}, not by this wrapper"
                )));
                self.switched_to(n, out);
            }
        }
        self.limits.account = Some(n);
        self.limits.seen.insert(n);
        if email.is_some() {
            self.limits.email = email;
        }
    }

    /// The account is now `n`: snapshots count again once the new account
    /// shows in them.
    pub(super) fn switched_to(&mut self, n: u64, out: &mut Vec<Action>) {
        self.clear_notice(Kind::Quota, "the account changed", out);
        let l = &mut self.limits;
        l.account = Some(n);
        l.seen.insert(n);
        l.email = l.emails.get(&n).cloned();
        // The failure was the old account's.
        l.rate_limited = false;
        l.counting = Counting::AfterSwitch {
            old: l.counted.take(),
            prompt: self
                .snapshot
                .as_ref()
                .and_then(|s| s.prompt_id.known().cloned()),
            new_prompt: false,
            turn_ended: false,
        };
    }

    /// A turn ended (`Stop` or `StopFailure`): after a switch, the next
    /// snapshot's figures are the new account's.
    pub(super) fn limits_turn_ended(&mut self, completed: bool, out: &mut Vec<Action>) {
        if let Counting::AfterSwitch {
            new_prompt: true,
            turn_ended,
            ..
        } = &mut self.limits.counting
        {
            *turn_ended = true;
        }
        if completed {
            let l = &mut self.limits;
            l.cycles = 0;
            l.switched_from = None;
            if l.stopped {
                l.stopped = false;
                out.push(Action::Log(
                    "a turn completed: acting on limits again".into(),
                ));
            }
        }
        if completed && self.limits.rate_limited {
            self.limits.rate_limited = false;
            out.push(Action::Log(
                "a turn completed: the rate limit has cleared".into(),
            ));
        }
    }

    /// A `rate_limit` failure on the current account.
    pub(super) fn rate_limit_hit(&mut self, out: &mut Vec<Action>) {
        self.limits.rate_limited = true;
        out.push(Action::Log(format!(
            "rate limit hit on account {}",
            self.limits
                .account
                .map_or_else(|| "?".to_owned(), |n| n.to_string())
        )));
    }

    /// Whether this snapshot counts for the current account; updates the
    /// counting state.
    fn counts(&mut self, s: &Snapshot) -> bool {
        let figures = cswap::snapshot_usage(s);
        match &mut self.limits.counting {
            Counting::All => true,
            Counting::AfterSwitch {
                old,
                prompt,
                new_prompt,
                turn_ended,
            } => {
                if let Field::Known(p) = &s.prompt_id
                    && prompt.as_ref() != Some(p)
                {
                    *new_prompt = true;
                }
                let counts = *new_prompt && (*turn_ended || old.is_none_or(|o| o != figures));
                if counts {
                    self.limits.counting = Counting::All;
                }
                counts
            }
        }
    }

    /// The quota side of a snapshot: counted or not, and the notice.
    pub(super) fn check_quota(&mut self, s: &Snapshot, out: &mut Vec<Action>) {
        if !self.counts(s) {
            return;
        }
        let windows = cswap::snapshot_usage(s);
        self.limits.counted = Some(windows);
        self.quota_notice(windows, false, out);
    }

    /// Raises the quota notice for each window at or past the current
    /// account's threshold; with `recheck` (the threshold changed), also
    /// clears a pending one that no window reaches any more.
    pub(super) fn quota_notice(
        &mut self,
        windows: [Usage; 2],
        recheck: bool,
        out: &mut Vec<Action>,
    ) {
        let threshold = self.current_threshold();
        if recheck && !cswap::reached(&windows, threshold) {
            // Below again: a later lower threshold raises it anew.
            let account = self.limits.account;
            self.limits.raised.retain(|k| k.1 != account);
            self.clear_quota(out);
            return;
        }
        for (i, (w, name)) in windows.iter().zip(WINDOWS).enumerate() {
            let threshold = threshold.window(i);
            let Some(pct) = w.pct.filter(|&p| p >= f64::from(threshold)) else {
                continue;
            };
            let key = (w.resets_at.map(|r| r / 60), self.limits.account, name);
            if !self.limits.raised.insert(key) {
                continue;
            }
            if self.limits.raised.len() > RAISED_MAX {
                self.limits.raised.pop_first();
            }
            let resets = w.resets_at.map_or_else(
                || "resets at an unknown time".to_owned(),
                |r| format!("resets {} UTC", crate::utc::minute(r)),
            );
            let text = format!(
                "Autopilot: this account's {name} usage is at {pct:.0}% ({resets}), past the \
                 warning threshold ({threshold}%). Stop starting new work; finish or park the current \
                 step, write the handoff, then run claude-autopilot request compact --file \
                 <instructions>; the wrapper switches accounts after the compaction."
            );
            out.push(Action::Log(format!("notice raised: {text}")));
            self.notices.retain(|n| n.kind != Kind::Quota);
            self.notices.push(Notice::new(Kind::Quota, text));
        }
    }

    /// Whether the current account is exhausted: a window at or past
    /// its threshold in its latest counted snapshot, or a `rate_limit`
    /// failure on it.
    #[must_use]
    pub fn exhausted(&self) -> bool {
        let threshold = self.current_threshold();
        self.limits.rate_limited
            || self
                .limits
                .counted
                .is_some_and(|ws| cswap::reached(&ws, threshold))
    }
}
