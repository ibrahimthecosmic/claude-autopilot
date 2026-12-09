//! Turns that end on an API error (`StopFailure`): a usage limit starts the limit flow, transient errors are retried after 1, 5 and 15 min, the rest are logged.
//!
//! Spec: specs/autopilot.md "Limits" ("Limit hit without a handoff",
//! "Other failures").

use std::time::Duration;

use super::{Action, Planner, Timer, typing::FALLBACK_INSTRUCTIONS};
use crate::request::{Compact, DEFAULT_WAIT_TIMEOUT, Then};

/// The delays before each retry of a turn that failed on a transient error.
pub const RETRY_DELAYS: [Duration; 3] = [
    Duration::from_mins(1),
    Duration::from_mins(5),
    Duration::from_mins(15),
];

/// Errors worth a retry: the server's, and Claude Code's catch-all.
const TRANSIENT: [&str; 2] = ["server_error", "unknown"];

/// The message typed to retry a failed turn.
#[must_use]
pub fn retry_message(error: &str) -> String {
    format!("Autopilot: the last turn failed ({error}); continue the task.")
}

/// Retries of a turn that failed on a transient error.
#[derive(Debug, Clone, Default)]
pub(super) struct Retry {
    /// Retries scheduled since the last completed turn.
    count: usize,
    /// When the next retry is typed, and for which error.
    due: Option<(Duration, String)>,
}

impl Planner {
    /// A `StopFailure` outside a compaction.
    pub(super) fn on_failure(&mut self, error: &str, now: Duration, out: &mut Vec<Action>) {
        if error == "rate_limit" {
            self.rate_limit_hit(out);
            self.limit_flow(now, out);
        } else if error == "authentication_failed"
            && let Some(from) = self.limits.switched_from.take()
        {
            self.fail(
                &format!(
                    "authentication failed right after the switch to account {}; switching back to {from}",
                    self.limits
                        .account
                        .map_or_else(|| "?".to_owned(), |n| n.to_string())
                ),
                out,
            );
            self.switch_back(from, now, out);
        } else if TRANSIENT.contains(&error) {
            self.schedule_retry(error, now, out);
        } else {
            out.push(Action::Log(format!("StopFailure {error}: logged only")));
        }
    }

    /// A `rate_limit` failure while Compacting: the compaction failed for
    /// lack of quota, so its request waits for the limit flow.
    pub(super) fn rate_limit_while_compacting(&mut self, now: Duration, out: &mut Vec<Action>) {
        self.compaction = None;
        self.awaiting = None;
        if let Some(c) = self.active.take() {
            out.push(Action::Log(format!(
                "the compaction hit the usage limit; {} waits for the account check",
                c.summary()
            )));
            self.pending = Some(c);
        }
        self.go(
            super::TurnState::Idle,
            "compaction hit the usage limit",
            out,
        );
        self.rate_limit_hit(out);
        self.limit_flow(now, out);
    }

    /// A limit hit without a handoff: the account check, then `/compact`
    /// with the pending request or the fallback instructions, then the
    /// continue message.
    fn limit_flow(&mut self, now: Duration, out: &mut Vec<Action>) {
        if self.limits.stopped {
            out.push(Action::Log(
                "limit hit while stopped acting on limits: nothing typed".into(),
            ));
            return;
        }
        if self.pending.is_none() {
            out.push(Action::Log(
                "limit hit without a request: the fallback instructions".into(),
            ));
            self.pending = Some(Compact {
                instructions: FALLBACK_INSTRUCTIONS.into(),
                then: Then::Continue,
                wait_pid: None,
                wait_file: None,
                timeout: DEFAULT_WAIT_TIMEOUT,
                handoff: None,
            });
        }
        self.account_check("usage limit hit", now, out);
    }

    fn schedule_retry(&mut self, error: &str, now: Duration, out: &mut Vec<Action>) {
        let Some(&delay) = RETRY_DELAYS.get(self.retry.count) else {
            self.retry.due = None;
            if self.retry.count > RETRY_DELAYS.len() {
                out.push(Action::Log(format!(
                    "turn failed ({error}): retries are spent until a turn completes"
                )));
                return;
            }
            self.retry.count += 1;
            self.fail(
                &format!(
                    "the turn failed ({error}) again after {} retries",
                    RETRY_DELAYS.len()
                ),
                out,
            );
            return;
        };
        self.retry.count += 1;
        out.push(Action::Log(format!(
            "turn failed ({error}): retry {} in {} min",
            self.retry.count,
            delay.as_secs() / 60
        )));
        self.retry.due = Some((now + delay, error.to_owned()));
        out.push(Action::SetTimer(Timer::Retry, now + delay));
    }

    /// The retry timer: the retry message is due.
    pub(super) fn on_retry_timer(&mut self, now: Duration, out: &mut Vec<Action>) {
        let Some((_, error)) = self.retry.due.take_if(|(at, _)| now >= *at) else {
            return;
        };
        out.push(Action::Log(format!(
            "retrying the turn that failed ({error})"
        )));
        self.next_message = Some(retry_message(&error));
    }

    /// When a retry is due, if one is scheduled.
    pub(super) fn retry_due(&self) -> Option<Duration> {
        self.retry.due.as_ref().map(|(at, _)| *at)
    }

    /// A completed turn resets the retries.
    pub(super) fn turn_completed_retry(&mut self) {
        self.retry = Retry::default();
    }
}
