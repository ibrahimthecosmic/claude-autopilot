//! Wait conditions after a `--then wait` compaction: a pid exit, a file appearing or a timeout, whichever first, and the wake message.
//!
//! The planner has no clock: it arms [`Timer::Wall`], and the wrapper
//! answers that timer with [`super::Input::Wall`], the wall clock, which
//! timeouts are measured on.
//! Spec: specs/autopilot.md "Compaction" (step 5), "Clocks".

use std::time::Duration;

use super::{Action, Planner, Timer};
use crate::request::{Compact, duration_text};

/// While a wait is armed, the wall clock is read at least this often.
pub const WALL_CHECK: Duration = Duration::from_mins(1);

/// What the wrapper watches for a wait.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Watch {
    /// The process of the request's pidfd.
    Pid(i32),
    /// This path appearing.
    File(String),
}

/// An armed wait.
#[derive(Debug, Clone)]
pub(super) struct Wait {
    req: Compact,
    /// Unix seconds; set by the first wall clock reading.
    deadline: Option<i64>,
}

impl Wait {
    fn summary(&self) -> String {
        let mut what = Vec::new();
        if let Some(p) = self.req.wait_pid {
            what.push(format!("pid {p} to exit"));
        }
        if let Some(f) = &self.req.wait_file {
            what.push(format!("{f} to appear"));
        }
        what.push(format!("at most {}", duration_text(self.req.timeout)));
        what.join(", ")
    }
}

/// The message typed when a wait fires.
#[must_use]
pub fn wake_message(event: &str, handoff: Option<&str>) -> String {
    match handoff {
        Some(h) => format!("Autopilot: {event}. Read {h} and continue."),
        None => format!("Autopilot: {event}. Continue the task."),
    }
}

impl Planner {
    /// Arms the wait of a `--then wait` request whose compaction ended.
    pub(super) fn arm_wait(&mut self, req: Compact, now: Duration, out: &mut Vec<Action>) {
        let w = Wait {
            req,
            deadline: None,
        };
        out.push(Action::Log(format!("waiting for {}", w.summary())));
        if let Some(p) = w.req.wait_pid {
            out.push(Action::Watch(Watch::Pid(p)));
        }
        if let Some(f) = &w.req.wait_file {
            out.push(Action::Watch(Watch::File(f.clone())));
        }
        // Read the wall clock now, to fix the deadline.
        out.push(Action::SetTimer(Timer::Wall, now));
        self.wait = Some(w);
    }

    /// Drops an armed wait; says which, for the caller's log line.
    pub(super) fn disarm_wait(&mut self, out: &mut Vec<Action>) -> Option<String> {
        let w = self.wait.take()?;
        out.push(Action::Unwatch);
        Some(format!("the wait for {}", w.summary()))
    }

    /// The wall clock, at the planner's request: ends a wait or a limit
    /// wait that is due, and reads it again within [`WALL_CHECK`] while
    /// one is pending.
    pub(super) fn on_wall(&mut self, wall: i64, now: Duration, out: &mut Vec<Action>) {
        let mut left = self.limit_wall(wall, out);
        if let Some(w) = &mut self.wait {
            let timeout = i64::try_from(w.req.timeout.as_secs()).unwrap_or(i64::MAX);
            let deadline = *w.deadline.get_or_insert(wall.saturating_add(timeout));
            if wall >= deadline {
                self.wake("the wait timed out", out);
            } else {
                let l = u64::try_from(deadline - wall).unwrap_or(0);
                left = Some(left.map_or(l, |x| x.min(l)));
            }
        }
        if let Some(l) = left {
            out.push(Action::SetTimer(
                Timer::Wall,
                now + WALL_CHECK.min(Duration::from_secs(l)),
            ));
        }
    }

    /// A watched process exited.
    pub(super) fn on_pid_exit(&mut self, pid: i32, out: &mut Vec<Action>) {
        if self.wait.as_ref().and_then(|w| w.req.wait_pid) == Some(pid) {
            self.wake(&format!("pid {pid} exited"), out);
        }
    }

    /// A watched path appeared.
    pub(super) fn on_file(&mut self, path: &str, out: &mut Vec<Action>) {
        if self.wait.as_ref().and_then(|w| w.req.wait_file.as_deref()) == Some(path) {
            self.wake(&format!("{path} appeared"), out);
        }
    }

    /// The wait fired: disarm it and queue the wake message, typed once
    /// under the typing rules whatever ran meanwhile.
    fn wake(&mut self, event: &str, out: &mut Vec<Action>) {
        let Some(w) = self.wait.take() else {
            return;
        };
        out.push(Action::Unwatch);
        out.push(Action::Log(format!("wait fired: {event}")));
        self.next_message = Some(wake_message(event, w.req.handoff.as_deref()));
    }

    /// The armed wait for `status`.
    pub(super) fn wait_summary(&self) -> Option<String> {
        self.wait.as_ref().map(Wait::summary)
    }
}
