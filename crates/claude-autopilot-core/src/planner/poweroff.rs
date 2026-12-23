//! Poweroff in the planner: the request checked with logind, the countdown from Idle, the second check and `systemctl poweroff`.
//!
//! Spec: specs/autopilot.md "Poweroff", "Requests (Claude → wrapper)".

use std::time::Duration;

use serde_json::{Value, json};

use super::{Action, Planner, Timer, TurnState};
use crate::protocol::Reply;
use crate::request::duration_text;

/// Where a poweroff is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) enum Poweroff {
    /// None requested.
    #[default]
    None,
    /// A request waits for logind's answer; its reply is held.
    Asking,
    /// Accepted: powers off once the conditions hold for the delay.
    Pending(Pending),
    /// `systemctl poweroff` was run.
    Started,
}

/// An accepted poweroff.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Pending {
    /// The countdown's end, while it runs.
    ends: Option<Duration>,
    /// The countdown may start: set when the state becomes Idle, cleared
    /// by a user key (someone is at the keyboard until the next turn ends).
    armed: bool,
    /// logind is being asked again at the countdown's end.
    asking: bool,
}

/// logind's `CanPowerOff` answer in `busctl call` output (`s "yes"`).
#[must_use]
pub fn can_power_off(stdout: &str) -> Option<&str> {
    let v = stdout.trim().strip_prefix("s ")?;
    let v = v.strip_prefix('"')?.strip_suffix('"')?;
    (!v.is_empty() && v.bytes().all(|b| b.is_ascii_lowercase() || b == b'-')).then_some(v)
}

impl Planner {
    /// `request poweroff`: refused without the opt-in, else logind is asked
    /// and the reply waits for its answer.
    pub(super) fn on_poweroff_request(&mut self, out: &mut Vec<Action>) {
        let reply = |out: &mut Vec<Action>, log: String, r: Reply| {
            out.push(Action::Log(log));
            out.push(Action::Reply(r));
        };
        if !self.config.poweroff {
            return reply(
                out,
                "poweroff request rejected: not allowed in this session".into(),
                Reply::Error(
                    "poweroff is not allowed in this session: start it with \
                     CLAUDE_AUTOPILOT_POWEROFF=1 or claude-autopilot --allow-poweroff"
                        .into(),
                ),
            );
        }
        if self.state == TurnState::Compacting {
            return reply(
                out,
                "poweroff request rejected: compacting".into(),
                Reply::Error("a compaction is running; ask again after it".into()),
            );
        }
        match &self.poweroff {
            Poweroff::Asking => reply(
                out,
                "poweroff request rejected: a check is running".into(),
                Reply::Error("a poweroff check is running".into()),
            ),
            Poweroff::Pending(_) => reply(
                out,
                "poweroff request: already pending".into(),
                Reply::Accepted("poweroff is already pending".into()),
            ),
            Poweroff::Started => reply(
                out,
                "poweroff request: already started".into(),
                Reply::Accepted("poweroff has already started".into()),
            ),
            Poweroff::None => {
                self.poweroff = Poweroff::Asking;
                out.push(Action::Log("poweroff request: asking logind".into()));
                out.push(Action::AskLogind);
                out.push(Action::Hold);
            }
        }
    }

    /// logind's answer (`busctl` stdout), or why there is none.
    pub(super) fn on_logind(
        &mut self,
        result: &Result<String, String>,
        now: Duration,
        out: &mut Vec<Action>,
    ) {
        let answer = match result {
            Ok(stdout) => can_power_off(stdout).map_or_else(
                || format!("unreadable answer {:?}", stdout.trim()),
                str::to_owned,
            ),
            Err(why) => format!("no answer ({why})"),
        };
        let yes = answer == "yes";
        match &mut self.poweroff {
            Poweroff::Asking => {
                out.push(Action::Log(format!("logind CanPowerOff: {answer}")));
                if yes {
                    self.poweroff = Poweroff::Pending(Pending {
                        armed: self.state == TurnState::Idle,
                        ..Pending::default()
                    });
                    out.push(Action::Answer(Reply::Accepted(format!(
                        "poweroff accepted (logind: yes); the machine powers off {} after the \
                         last turn ends, if nothing is pending",
                        duration_text(self.config.poweroff_delay)
                    ))));
                } else {
                    self.poweroff = Poweroff::None;
                    out.push(Action::Answer(Reply::Error(format!(
                        "logind does not allow a poweroff without a password: CanPowerOff is {answer}"
                    ))));
                }
            }
            Poweroff::Pending(p) if p.asking => {
                p.asking = false;
                out.push(Action::Log(format!("logind CanPowerOff again: {answer}")));
                if !yes {
                    self.poweroff = Poweroff::None;
                    out.push(Action::Log(
                        "poweroff dropped: logind no longer allows it".into(),
                    ));
                } else if p.armed && self.poweroff_may_start() {
                    self.poweroff = Poweroff::Started;
                    out.push(Action::Log("powering off: systemctl poweroff".into()));
                    out.push(Action::PowerOff);
                } else {
                    out.push(Action::Log(
                        "poweroff postponed: activity during the check".into(),
                    ));
                }
            }
            // Cancelled (or dropped) while logind was asked.
            _ => out.push(Action::Log(format!(
                "logind CanPowerOff: {answer} (no poweroff waits for it)"
            ))),
        }
        self.poweroff_tick(now, out);
    }

    /// `systemctl poweroff` finished.
    pub(super) fn on_powered_off(&mut self, result: Result<(), String>, out: &mut Vec<Action>) {
        match result {
            Ok(()) => out.push(Action::Log("systemctl poweroff accepted".into())),
            Err(why) => {
                self.poweroff = Poweroff::None;
                out.push(Action::Log(format!(
                    "systemctl poweroff failed: {why}; poweroff dropped"
                )));
            }
        }
    }

    /// The countdown's timer.
    pub(super) fn on_poweroff_timer(&mut self, now: Duration, out: &mut Vec<Action>) {
        let may = self.poweroff_may_start();
        let Poweroff::Pending(p) = &mut self.poweroff else {
            return;
        };
        let Some(ends) = p.ends else {
            return;
        };
        if now < ends {
            return;
        }
        p.ends = None;
        if may && p.armed {
            p.asking = true;
            out.push(Action::Log(
                "poweroff countdown ended: asking logind again".into(),
            ));
            out.push(Action::AskLogind);
        }
    }

    /// A user key: someone is at the keyboard until the next Idle.
    pub(super) fn poweroff_key(&mut self, out: &mut Vec<Action>) {
        if let Poweroff::Pending(p) = &mut self.poweroff {
            p.armed = false;
            if p.ends.take().is_some() {
                out.push(Action::Log(
                    "poweroff countdown stopped: a key; it starts again at the next Idle".into(),
                ));
            }
        }
    }

    /// The state became Idle: the countdown may start again.
    pub(super) fn poweroff_idle(&mut self) {
        if let Poweroff::Pending(p) = &mut self.poweroff {
            p.armed = true;
        }
    }

    /// After every input: stops the countdown when its conditions no longer
    /// hold, starts it when they do.
    pub(super) fn poweroff_tick(&mut self, now: Duration, out: &mut Vec<Action>) {
        let may = self.poweroff_may_start();
        let delay = self.config.poweroff_delay;
        let Poweroff::Pending(p) = &mut self.poweroff else {
            return;
        };
        if p.asking {
            return;
        }
        match (p.ends, may && p.armed) {
            (Some(_), false) => {
                p.ends = None;
                out.push(Action::Log(
                    "poweroff countdown stopped: activity; it starts again at the next Idle".into(),
                ));
                p.armed = false;
            }
            (None, true) => {
                p.ends = Some(now + delay);
                out.push(Action::Log(format!(
                    "poweroff countdown: {}",
                    duration_text(delay)
                )));
                out.push(Action::SetTimer(Timer::Poweroff, now + delay));
            }
            _ => {}
        }
    }

    /// Drops the poweroff (cancel, a new conversation); says what went.
    pub(super) fn drop_poweroff(&mut self, out: &mut Vec<Action>) -> Option<String> {
        match std::mem::take(&mut self.poweroff) {
            Poweroff::None => None,
            Poweroff::Asking => {
                out.push(Action::Answer(Reply::Error("cancelled".into())));
                Some("the poweroff request".into())
            }
            Poweroff::Pending(_) => Some("the poweroff".into()),
            // Too late to stop: say so, and keep the record.
            Poweroff::Started => {
                self.poweroff = Poweroff::Started;
                None
            }
        }
    }

    /// Whether the countdown's conditions hold: Idle, and nothing pending,
    /// typed, waited for or in flight.
    fn poweroff_may_start(&self) -> bool {
        self.state == TurnState::Idle
            && self.pending.is_none()
            && self.active.is_none()
            && self.next_message.is_none()
            && self.typing.is_none()
            && self.awaiting.is_none()
            && self.compaction.is_none()
            && self.wait.is_none()
            && !self.limits_hold()
            && !self.held_for_switch()
            && !self.dialog_showing()
            && self.retry_due().is_none()
            && self.background_tasks + self.session_crons == 0
    }

    /// Whether a countdown runs (the state shows as Waiting).
    pub(super) fn poweroff_counting(&self) -> bool {
        matches!(&self.poweroff, Poweroff::Pending(p) if p.ends.is_some() || p.asking)
    }

    /// The poweroff for `status`, its countdown in seconds left at `now`.
    #[must_use]
    pub fn poweroff_status(&self, now: Duration) -> Value {
        match &self.poweroff {
            Poweroff::None => Value::Null,
            Poweroff::Asking => json!("asking logind"),
            Poweroff::Pending(Pending { ends: Some(e), .. }) => json!(format!(
                "pending: powers off in {}",
                duration_text(Duration::from_secs(e.saturating_sub(now).as_secs()))
            )),
            Poweroff::Pending(Pending { asking: true, .. }) => {
                json!("pending: asking logind again")
            }
            Poweroff::Pending(_) => json!("pending: waits for the last turn to end"),
            Poweroff::Started => json!("started"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busctl_answer_is_read() {
        assert_eq!(can_power_off("s \"yes\"\n"), Some("yes"));
        assert_eq!(can_power_off("s \"challenge\""), Some("challenge"));
        assert_eq!(can_power_off("yes"), None);
        assert_eq!(can_power_off("s \"\""), None);
        assert_eq!(can_power_off("s \"y\\\"es\""), None);
    }
}
