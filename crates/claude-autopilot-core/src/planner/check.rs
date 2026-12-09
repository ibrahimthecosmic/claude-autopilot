//! The account check: after a compaction the wrapper typed, or a limit failure, switch to an account with quota left or wait for the earliest reset.
//!
//! The check and a limit wait only hold typing back: what follows (the
//! continue message, a wake, the `/compact` of a limit failure) is queued
//! as usual and typed once neither holds.
//! Spec: specs/autopilot.md "Limits" ("Account check").

use std::time::Duration;

use super::limits::Cswap;
use super::{Action, Planner, Timer};
use crate::cswap::{self, Choice, Current};

/// How often a held switch lock is tried again.
pub const LOCK_RETRY: Duration = Duration::from_secs(1);
/// How long a held switch lock is waited for.
pub const LOCK_WAIT: Duration = Duration::from_mins(2);
/// At most this many switches within [`SWITCH_WINDOW`].
pub const SWITCH_MAX: usize = 6;
/// The window [`SWITCH_MAX`] counts in.
pub const SWITCH_WINDOW: Duration = Duration::from_hours(1);
/// At most this many limit cycles without a completed turn.
pub const CYCLE_MAX: u8 = 3;

/// Where a running check is.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Step {
    /// Waiting for the switch lock.
    Locking,
    /// `cswap status` runs.
    Status,
    /// `cswap list` runs.
    List,
    /// `cswap switch` runs; a limit wait follows when `until` is set.
    Switch { to: u64, until: Option<i64> },
}

/// A running account check.
#[derive(Debug, Clone)]
pub(super) struct Check {
    step: Step,
    /// Switch straight to this account (switching back after an
    /// authentication failure); no status or list.
    forced: Option<u64>,
    give_up_at: Duration,
}

impl Planner {
    /// Whether the account check or a limit wait holds typing back.
    pub(super) fn limits_hold(&self) -> bool {
        self.limits.check.is_some() || self.limits.limit_wait.is_some()
    }

    /// Starts the account check (spec "Account check"); `why` for the log.
    pub(super) fn account_check(&mut self, why: &str, now: Duration, out: &mut Vec<Action>) {
        if self.limits.check.is_some() {
            return;
        }
        if self.limits.stopped {
            out.push(Action::Log(format!(
                "account check ({why}) skipped: stopped acting on limits until a turn completes"
            )));
            return;
        }
        if !self.exhausted() {
            out.push(Action::Log(format!("account check ({why}): not exhausted")));
            return;
        }
        self.limits.cycles += 1;
        if self.limits.cycles > CYCLE_MAX {
            self.stop_limits(
                &format!(
                    "{CYCLE_MAX} limit cycles ended in a limit again without a completed turn"
                ),
                out,
            );
            return;
        }
        out.push(Action::Log(format!(
            "account check ({why}): exhausted, cycle {}",
            self.limits.cycles
        )));
        self.begin(None, now, out);
    }

    /// Switches back to `to` after an authentication failure.
    pub(super) fn switch_back(&mut self, to: u64, now: Duration, out: &mut Vec<Action>) {
        if self.limits.check.is_some() {
            return;
        }
        self.begin(Some(to), now, out);
    }

    fn begin(&mut self, forced: Option<u64>, now: Duration, out: &mut Vec<Action>) {
        self.limits.check = Some(Check {
            step: Step::Locking,
            forced,
            give_up_at: now + LOCK_WAIT,
        });
        out.push(Action::Lock);
    }

    /// The answer to [`Action::Lock`].
    pub(super) fn on_locked(&mut self, taken: bool, now: Duration, out: &mut Vec<Action>) {
        let Some(c) = self
            .limits
            .check
            .as_mut()
            .filter(|c| c.step == Step::Locking)
        else {
            if taken {
                out.push(Action::Unlock);
            }
            return;
        };
        if !taken {
            if now >= c.give_up_at {
                self.end_check(
                    Some("the switch lock stayed held by another wrapper for 2 min"),
                    out,
                );
            } else {
                out.push(Action::SetTimer(Timer::Lock, now + LOCK_RETRY));
            }
            return;
        }
        if let Some(to) = c.forced {
            self.run_switch(to, None, now, out);
        } else {
            c.step = Step::Status;
            out.push(Action::Cswap(Cswap::Status));
        }
    }

    /// The lock retry timer.
    pub(super) fn on_lock_timer(&mut self, out: &mut Vec<Action>) {
        if self
            .limits
            .check
            .as_ref()
            .is_some_and(|c| c.step == Step::Locking)
        {
            out.push(Action::Lock);
        }
    }

    /// Whether the running check waits for this cswap command's result.
    pub(super) fn check_expects(&self, cmd: Cswap) -> bool {
        match self.limits.check.as_ref().map(|c| &c.step) {
            Some(Step::Status) => cmd == Cswap::Status,
            Some(Step::List) => cmd == Cswap::List,
            Some(Step::Switch { to, .. }) => cmd == Cswap::Switch(*to),
            Some(Step::Locking) | None => false,
        }
    }

    /// The result of the cswap command the check waits for.
    pub(super) fn check_result(
        &mut self,
        cmd: Cswap,
        result: Result<String, String>,
        now: Duration,
        out: &mut Vec<Action>,
    ) {
        let Some(step) = self.limits.check.as_ref().map(|c| c.step.clone()) else {
            return;
        };
        match (step, cmd) {
            (Step::Status, Cswap::Status) => {
                match result.and_then(|t| cswap::read_status(&t)) {
                    Ok(st) => {
                        let n = st.number;
                        let before = self.limits.account;
                        self.see_account(n, out);
                        if before.is_some_and(|b| b != n) {
                            // What was exhausted was the old account.
                            self.end_check(None, out);
                        } else {
                            self.set_step(Step::List);
                            out.push(Action::Cswap(Cswap::List));
                        }
                    }
                    Err(why) => self.end_check(Some(&format!("cswap status failed: {why}")), out),
                }
            }
            (Step::List, Cswap::List) => match result.and_then(|t| cswap::read_list(&t)) {
                Ok(list) => {
                    self.limits.emails = list
                        .accounts
                        .iter()
                        .filter_map(|a| Some((a.number, a.email.clone()?)))
                        .collect();
                    self.decide(&list, now, out);
                }
                Err(why) => self.end_check(Some(&format!("cswap list failed: {why}")), out),
            },
            (Step::Switch { to, until }, Cswap::Switch(n)) if n == to => match result {
                Ok(_) => {
                    let from = self.limits.account;
                    out.push(Action::Log(format!(
                        "switched from account {} to {to}",
                        from.map_or_else(|| "?".to_owned(), |f| f.to_string())
                    )));
                    self.limits.switches.push(now);
                    let back = self.limits.check.as_ref().and_then(|c| c.forced).is_some();
                    self.limits.switched_from = if back { None } else { from };
                    self.switched_to(to, out);
                    self.arm_dialog(to);
                    if let Some(until) = until {
                        self.start_limit_wait(until, now, out);
                    }
                    self.end_check(None, out);
                }
                Err(why) => self.end_check(Some(&format!("cswap switch {to} failed: {why}")), out),
            },
            _ => {}
        }
    }

    fn set_step(&mut self, step: Step) {
        if let Some(c) = &mut self.limits.check {
            c.step = step;
        }
    }

    /// The account choice on `cswap list`.
    fn decide(&mut self, list: &cswap::List, now: Duration, out: &mut Vec<Action>) {
        let Some(number) = self.limits.account else {
            self.end_check(Some("the current account is unknown"), out);
            return;
        };
        let current = Current {
            number,
            email: None,
            snapshot: self.limits.counted,
            rate_limited: self.limits.rate_limited,
        };
        let margin = i64::try_from(self.config.reset_margin.as_secs()).unwrap_or(i64::MAX);
        match cswap::choose(
            list,
            &current,
            &cswap::Rules::plain(self.config.quota_warn_at),
            margin,
        ) {
            Choice::Switch(to) => self.run_switch(to, None, now, out),
            Choice::Wait {
                switch: Some(to),
                until,
            } => self.run_switch(to, Some(until), now, out),
            Choice::Wait {
                switch: None,
                until,
            } => {
                self.start_limit_wait(until, now, out);
                self.end_check(None, out);
            }
            Choice::Nothing => self.end_check(
                Some("no account has quota left and no reset time is known"),
                out,
            ),
        }
    }

    /// `cswap switch to`, within the switch cap.
    fn run_switch(&mut self, to: u64, until: Option<i64>, now: Duration, out: &mut Vec<Action>) {
        self.limits
            .switches
            .retain(|&t| now.saturating_sub(t) < SWITCH_WINDOW);
        if self.limits.switches.len() >= SWITCH_MAX {
            out.push(Action::Unlock);
            self.limits.check = None;
            self.stop_limits(
                &format!("{SWITCH_MAX} account switches within an hour"),
                out,
            );
            return;
        }
        self.set_step(Step::Switch { to, until });
        out.push(Action::Log(format!("switching to account {to}")));
        out.push(Action::Cswap(Cswap::Switch(to)));
    }

    /// Ends the check, the lock released; a failure is noticed.
    fn end_check(&mut self, failure: Option<&str>, out: &mut Vec<Action>) {
        if let Some(c) = self.limits.check.take()
            && c.step != Step::Locking
        {
            out.push(Action::Unlock);
        }
        if let Some(what) = failure {
            self.fail(what, out);
        }
    }

    /// A bound was passed: no more limit actions until a turn completes.
    fn stop_limits(&mut self, why: &str, out: &mut Vec<Action>) {
        self.limits.stopped = true;
        self.fail(
            &format!("{why}; no more account switches until a turn completes"),
            out,
        );
    }

    fn start_limit_wait(&mut self, until: i64, now: Duration, out: &mut Vec<Action>) {
        out.push(Action::Log(format!(
            "limit wait until {} UTC",
            crate::utc::minute(until)
        )));
        self.limits.limit_wait = Some(until);
        out.push(Action::SetTimer(Timer::Wall, now));
    }

    /// The wall clock for a limit wait: how long until it ends, or `None`
    /// once it has (or there is none).
    pub(super) fn limit_wall(&mut self, wall: i64, out: &mut Vec<Action>) -> Option<u64> {
        let until = self.limits.limit_wait?;
        if wall >= until {
            self.limits.limit_wait = None;
            self.limits.rate_limited = false;
            // Its figures predate the reset.
            self.limits.counted = None;
            out.push(Action::Log("limit wait over".into()));
            None
        } else {
            u64::try_from(until - wall).ok()
        }
    }

    /// `request cancel`: ends a limit wait and what it held back.
    pub(super) fn cancel_limit_wait(&mut self) -> Option<String> {
        let until = self.limits.limit_wait.take()?;
        self.next_message = None;
        Some(format!(
            "the limit wait until {} UTC",
            crate::utc::minute(until)
        ))
    }

    /// The limit wait for `status`: its end, Unix seconds.
    pub(super) fn limit_wait_until(&self) -> Option<i64> {
        self.limits.limit_wait
    }
}
