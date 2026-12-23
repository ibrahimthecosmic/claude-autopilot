//! The account check: after a compaction the wrapper typed, or a limit failure, switch to an account with quota left, wait for the earliest reset, move off an `off` account or switch back up the ranks.
//!
//! The check and a limit wait only hold typing back: what follows (the
//! continue message, a wake, the `/compact` of a limit failure) is queued
//! as usual and typed once neither holds.
//! Spec: specs/autopilot.md "Limits" ("Account check"); specs/accounts.md
//! "The account choice".

use std::time::Duration;

use super::gather::{SwitchRecord, Want};
use super::limits::Cswap;
use super::{Action, Planner, Timer};
use crate::cswap::{self, Choice, Current};
use crate::policy::Mode;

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
pub(super) enum Step {
    /// Waiting for the other sessions to be ready.
    Gathering,
    /// Waiting for the switch lock.
    Locking,
    /// `cswap status` runs.
    Status,
    /// `cswap list` runs.
    List,
    /// `cswap switch` runs; a limit wait follows when `until` is set.
    Switch { to: u64, until: Option<i64> },
}

/// Why an account check runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Purpose {
    /// The current account is exhausted.
    Exhausted,
    /// The current account is `off`.
    Off,
    /// A higher-ranked account may have reset.
    Back,
}

/// What the check decided on `cswap list`.
enum Next {
    Switch(u64, Option<i64>),
    Wait(i64),
    End(Option<String>),
}

/// A running account check.
#[derive(Debug, Clone)]
pub(super) struct Check {
    pub(super) step: Step,
    /// The switch the peers are told of, until the check ends.
    pub(super) want: Option<Want>,
    purpose: Purpose,
    /// Switch straight to this account (switching back after an
    /// authentication failure); no status or list.
    forced: Option<u64>,
    give_up_at: Duration,
}

impl Planner {
    /// Whether the account check or a limit wait holds typing back.
    pub(super) fn limits_hold(&self) -> bool {
        self.limits.check.is_some() || self.limits.limit_wait.is_some() || self.limits.back_probe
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
        let exhausted = self.exhausted();
        if self.rules().is_none() {
            if exhausted {
                self.fail(
                    "the account is exhausted, but the account policy file was rejected and no valid one was read; no account switch",
                    out,
                );
            } else {
                out.push(Action::Log(format!(
                    "account check ({why}): not exhausted (account policy broken)"
                )));
            }
            return;
        }
        if !exhausted {
            if self.current_mode() == Mode::Off {
                out.push(Action::Log(format!(
                    "account check ({why}): the current account is off limits"
                )));
                self.begin(None, Purpose::Off, now, out);
            } else if self.switch_back_possible() {
                out.push(Action::Log(format!(
                    "account check ({why}): not exhausted; is a switch-back due?"
                )));
                self.limits.back_probe = true;
                out.push(Action::SetTimer(Timer::Wall, now));
            } else {
                out.push(Action::Log(format!("account check ({why}): not exhausted")));
            }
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
        self.begin(None, Purpose::Exhausted, now, out);
    }

    /// The wall clock asked for by a switch-back question: list when due.
    pub(super) fn switch_back_wall(&mut self, wall: i64, now: Duration, out: &mut Vec<Action>) {
        if !std::mem::take(&mut self.limits.back_probe) || self.limits.check.is_some() {
            return;
        }
        if self.switch_back_due(wall) && !self.peers_light() {
            out.push(Action::Log(
                "switch-back put off: another session has a large context".into(),
            ));
            // A crashed peer must not put it off for ever.
            out.push(Action::ReadPeers);
        } else if self.switch_back_due(wall) {
            out.push(Action::Log(
                "switch-back due: a higher-ranked account may have reset".into(),
            ));
            self.begin(None, Purpose::Back, now, out);
        } else {
            out.push(Action::Log(
                "switch-back not due: no higher-ranked account has reset".into(),
            ));
        }
    }

    /// Switches back to `to` after an authentication failure.
    pub(super) fn switch_back(&mut self, to: u64, now: Duration, out: &mut Vec<Action>) {
        if self.limits.check.is_some() {
            return;
        }
        self.begin(Some(to), Purpose::Exhausted, now, out);
    }

    fn begin(
        &mut self,
        forced: Option<u64>,
        purpose: Purpose,
        now: Duration,
        out: &mut Vec<Action>,
    ) {
        let want = if forced.is_none() && purpose != Purpose::Back {
            self.new_want(now)
        } else {
            None
        };
        self.limits.check = Some(Check {
            step: if want.is_some() {
                Step::Gathering
            } else {
                Step::Locking
            },
            want,
            purpose,
            forced,
            give_up_at: now + LOCK_WAIT,
        });
        if want.is_some() {
            out.push(Action::Log(format!(
                "gathering: {} other session(s) to get ready for the switch",
                self.gather.peers.len()
            )));
            out.push(Action::ReadPeers);
        } else {
            out.push(Action::Lock);
        }
    }

    /// Gathering is over: the check goes on with the switch lock.
    pub(super) fn lock_for_check(&mut self, now: Duration, out: &mut Vec<Action>) {
        if let Some(c) = &mut self.limits.check {
            c.step = Step::Locking;
            c.give_up_at = now + LOCK_WAIT;
            out.push(Action::Lock);
        }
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
            Some(Step::Gathering | Step::Locking) | None => false,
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
                        self.see_account(n, st.email, out);
                        let changed = before.is_some_and(|b| b != n);
                        let purpose = self.limits.check.as_ref().map(|c| c.purpose);
                        let list = if self.current_mode() == Mode::Off {
                            self.set_purpose(Purpose::Off);
                            true
                        } else {
                            // After someone else's switch, what needed the
                            // check was the old account.
                            !changed && purpose != Some(Purpose::Off)
                        };
                        if list {
                            self.set_step(Step::List);
                            out.push(Action::Cswap(Cswap::List));
                        } else {
                            self.end_check(None, out);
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
                    // The account left: when it frees up, for a later switch-back.
                    if let (Some(email), Some(w)) = (self.limits.email.clone(), self.limits.counted)
                    {
                        let at = cswap::available_at_at(&w, self.current_threshold());
                        self.know(&email, at);
                    }
                    out.push(Action::Log(format!(
                        "switched from account {} to {to}",
                        from.map_or_else(|| "?".to_owned(), |f| f.to_string())
                    )));
                    self.limits.switches.push(now);
                    let back = self.limits.check.as_ref().and_then(|c| c.forced).is_some();
                    self.limits.switched_from = if back { None } else { from };
                    self.switched_to(to, out);
                    self.arm_dialog(to);
                    out.push(Action::RecordSwitch(SwitchRecord {
                        to,
                        email: self.limits.email.clone(),
                        times: self.limits.switches.clone(),
                    }));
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

    fn set_purpose(&mut self, purpose: Purpose) {
        if let Some(c) = &mut self.limits.check {
            c.purpose = purpose;
        }
    }

    /// The account choice on `cswap list`.
    fn decide(&mut self, list: &cswap::List, now: Duration, out: &mut Vec<Action>) {
        let Some(number) = self.limits.account else {
            self.end_check(Some("the current account is unknown"), out);
            return;
        };
        let purpose = self
            .limits
            .check
            .as_ref()
            .map_or(Purpose::Exhausted, |c| c.purpose);
        let margin = i64::try_from(self.config.reset_margin.as_secs()).unwrap_or(i64::MAX);
        let (known, next) = {
            let Some(rules) = self.rules() else {
                self.end_check(
                    Some("the account policy file was rejected and no valid one was read"),
                    out,
                );
                return;
            };
            let current = Current {
                number,
                email: self.limits.email.as_deref(),
                snapshot: self.limits.counted,
                rate_limited: self.limits.rate_limited,
            };
            let known = cswap::known_available_at(list, &rules);
            let next = match purpose {
                Purpose::Exhausted => match cswap::choose(list, &current, &rules, margin) {
                    Choice::Switch(to) => Next::Switch(to, None),
                    Choice::Wait {
                        switch: Some(to),
                        until,
                    } => Next::Switch(to, Some(until)),
                    Choice::Wait {
                        switch: None,
                        until,
                    } => Next::Wait(until),
                    Choice::Nothing => Next::End(Some(
                        "no account has quota left and no reset time is known".into(),
                    )),
                },
                Purpose::Off => match cswap::choose(list, &current, &rules, margin) {
                    Choice::Switch(to) => Next::Switch(to, None),
                    // Not exhausted: the session can keep working here.
                    Choice::Wait { .. } | Choice::Nothing => Next::End(Some(
                        "the current account is off limits and no other account is available; staying on it"
                            .into(),
                    )),
                },
                Purpose::Back => match cswap::switch_back(list, &current, &rules) {
                    Some(to) => Next::Switch(to, None),
                    None => Next::End(None),
                },
            };
            (known, next)
        };
        for (email, at) in known {
            self.know(&email, at);
        }
        match next {
            Next::Switch(to, until) => {
                if purpose == Purpose::Back {
                    out.push(Action::Log(format!(
                        "switching back up the ranks to account {to}"
                    )));
                }
                self.run_switch(to, until, now, out);
            }
            Next::Wait(until) => {
                self.start_limit_wait(until, now, out);
                self.end_check(None, out);
            }
            Next::End(failure) => {
                if failure.is_none() {
                    out.push(Action::Log(
                        "switch-back: no higher-ranked account is ready; staying".into(),
                    ));
                }
                self.end_check(failure.as_deref(), out);
            }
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
    pub(super) fn end_check(&mut self, failure: Option<&str>, out: &mut Vec<Action>) {
        if let Some(c) = self.limits.check.take()
            && !matches!(c.step, Step::Gathering | Step::Locking)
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
