//! The planner: the turn state, from hook events, snapshots, keystrokes and timers; events in, actions out.
//!
//! No I/O and no clock: `now` is an argument (`CLOCK_BOOTTIME` since an
//! arbitrary origin, as the wrapper reads it), and timers are actions the
//! wrapper arms and feeds back as [`Input::Timer`].
//! Spec: specs/autopilot.md "Turn state", "Requests (Claude → wrapper)",
//! "Compaction", "Planner (core, pure)".

use std::collections::BTreeSet;
use std::fmt;
use std::time::Duration;

use serde_json::{Value, json};

use crate::field::Field;
use crate::hook::{Hook, HookKind, Source};
use crate::protocol::{Reply, Request};
use crate::request::Compact;
use crate::snapshot::Snapshot;

/// How long after the last hook event a Settling session counts as Idle.
pub const SETTLE: Duration = Duration::from_secs(3);
/// A Busy state longer than this is logged.
pub const LONG_BUSY: Duration = Duration::from_hours(2);

/// The planner's view of the session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnState {
    /// Before the first `SessionStart`: a trust dialog may be showing.
    Starting,
    /// Claude is working on a turn.
    Busy,
    /// The turn seems to have ended; Idle after [`SETTLE`] without a hook event.
    Settling,
    /// Nothing is running.
    Idle,
    /// A compaction is running.
    Compacting,
}

impl fmt::Display for TurnState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            TurnState::Starting => "Starting",
            TurnState::Busy => "Busy",
            TurnState::Settling => "Settling",
            TurnState::Idle => "Idle",
            TurnState::Compacting => "Compacting",
        })
    }
}

/// A timer the planner asks the wrapper to arm; one deadline per kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Timer {
    /// The end of a settle period.
    Settle,
    /// The point a Busy state becomes long.
    LongBusy,
}

/// A user keystroke, as far as the turn state cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// Esc or Ctrl-C: interrupts a running turn.
    Interrupt,
    /// Any other key.
    Other,
}

/// What the planner is told.
#[derive(Debug, Clone, PartialEq)]
pub enum Input {
    /// A hook event.
    Hook(Hook),
    /// A status line JSON.
    Snapshot(Snapshot),
    /// A user keystroke.
    Key(Key),
    /// A timer the planner armed has fired.
    Timer(Timer),
    /// A request from a client; the planner's answer is a [`Action::Reply`].
    Request(Request),
}

/// What the planner asks the wrapper to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Write one line to the log.
    Log(String),
    /// Arm (or move) the timer of this kind to fire at this instant.
    SetTimer(Timer, Duration),
    /// Answer the message being handled (at most one per input).
    Reply(Reply),
}

/// A running compaction: how it started, and the state it interrupted.
#[derive(Debug, Clone, Copy)]
struct Compaction {
    auto: bool,
    from: TurnState,
}

/// The planner's state.
#[derive(Debug, Clone)]
pub struct Planner {
    state: TurnState,
    session_id: Option<String>,
    settle_at: Duration,
    busy_since: Option<Duration>,
    long_busy_logged: bool,
    snapshot: Option<Snapshot>,
    last_prompt_id: Option<String>,
    bad_logged: BTreeSet<&'static str>,
    foreign_logged: BTreeSet<String>,
    background_tasks: usize,
    session_crons: usize,
    pending: Option<Compact>,
    compaction: Option<Compaction>,
}

impl Default for Planner {
    fn default() -> Self {
        Self::new()
    }
}

impl Planner {
    /// A planner for a session that has not started yet.
    #[must_use]
    pub fn new() -> Self {
        Planner {
            state: TurnState::Starting,
            session_id: None,
            settle_at: Duration::ZERO,
            busy_since: None,
            long_busy_logged: false,
            snapshot: None,
            last_prompt_id: None,
            bad_logged: BTreeSet::new(),
            foreign_logged: BTreeSet::new(),
            background_tasks: 0,
            session_crons: 0,
            pending: None,
            compaction: None,
        }
    }

    /// The turn state.
    #[must_use]
    pub fn state(&self) -> TurnState {
        self.state
    }

    /// The session id adopted so far.
    #[must_use]
    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }

    /// The last snapshot of this session.
    #[must_use]
    pub fn snapshot(&self) -> Option<&Snapshot> {
        self.snapshot.as_ref()
    }

    /// The pending compact request.
    #[must_use]
    pub fn pending(&self) -> Option<&Compact> {
        self.pending.as_ref()
    }

    /// Takes one input at `now` and returns what to do, in order.
    pub fn on_event(&mut self, input: Input, now: Duration) -> Vec<Action> {
        let mut out = Vec::new();
        match input {
            Input::Hook(h) => self.on_hook(&h, now, &mut out),
            Input::Snapshot(s) => self.on_snapshot(s, now, &mut out),
            Input::Key(Key::Interrupt) if self.state == TurnState::Busy => {
                self.settle(now, "interrupt key", &mut out);
            }
            Input::Key(_) => {}
            Input::Timer(Timer::Settle) => {
                if self.state == TurnState::Settling && now >= self.settle_at {
                    self.go(TurnState::Idle, "settled", &mut out);
                }
            }
            Input::Request(r) => self.on_request(r, &mut out),
            Input::Timer(Timer::LongBusy) => {
                if let Some(since) = self.busy_since
                    && self.state == TurnState::Busy
                    && !self.long_busy_logged
                    && now.saturating_sub(since) >= LONG_BUSY
                {
                    self.long_busy_logged = true;
                    out.push(Action::Log(format!(
                        "busy for over {} h (no action)",
                        LONG_BUSY.as_secs() / 3600
                    )));
                }
            }
        }
        out
    }

    /// The state for `status`: unknown is `null`.
    #[must_use]
    pub fn status_json(&self) -> Value {
        json!({
            "state": self.state.to_string(),
            "session_id": self.session_id,
            "snapshot": self.snapshot.as_ref().map(Snapshot::to_json),
            "background_tasks": self.background_tasks,
            "session_crons": self.session_crons,
            "request": self.pending.as_ref().map(Compact::summary),
        })
    }

    fn on_request(&mut self, r: Request, out: &mut Vec<Action>) {
        let reply = match r {
            Request::Status => Reply::Status(self.status_json()),
            Request::Compact(c) => self.on_compact(c, out),
            Request::Cancel => {
                if let Some(old) = self.pending.take() {
                    out.push(Action::Log(format!("request cancelled: {}", old.summary())));
                    Reply::Accepted("cancelled the pending compact request".into())
                } else {
                    out.push(Action::Log("cancel with nothing pending".into()));
                    Reply::Accepted("nothing to cancel".into())
                }
            }
            Request::Poweroff => {
                out.push(Action::Log(
                    "poweroff request rejected: not available".into(),
                ));
                Reply::Error("poweroff is not available in this version".into())
            }
        };
        out.push(Action::Reply(reply));
    }

    fn on_compact(&mut self, c: Compact, out: &mut Vec<Action>) -> Reply {
        let reject = |why: String, out: &mut Vec<Action>| {
            out.push(Action::Log(format!("compact request rejected: {why}")));
            Reply::Error(why)
        };
        if self.state == TurnState::Compacting {
            return reject("a compaction is running; ask again after it".into(), out);
        }
        if let Err(why) = c.check() {
            return reject(why, out);
        }
        out.push(Action::Log(format!("request accepted: {}", c.summary())));
        let mut msg = String::new();
        if let Some(old) = self.pending.replace(c) {
            out.push(Action::Log(format!("request replaced: {}", old.summary())));
            msg.push_str("replaced the pending compact request; ");
        }
        msg.push_str("/compact will be typed when the session is idle");
        Reply::Accepted(msg)
    }

    fn on_hook(&mut self, h: &Hook, now: Duration, out: &mut Vec<Action>) {
        out.push(Action::Log(h.summary()));
        let start_source = match &h.kind {
            HookKind::SessionStart { source } => Some(source),
            _ => None,
        };
        match (&self.session_id, start_source) {
            (None, Some(_)) => {
                out.push(Action::Log(format!("session {} adopted", h.session_id)));
                self.session_id = Some(h.session_id.clone());
            }
            (None, None) => {
                out.push(Action::Log(format!(
                    "{} before SessionStart dropped",
                    h.kind.name()
                )));
                return;
            }
            (Some(cur), _) if *cur == h.session_id => {}
            (Some(_), Some(source)) if source.adopts() => {
                let dropped = match self.pending.take() {
                    Some(c) => format!("dropped {}", c.summary()),
                    None => "nothing pending to drop".into(),
                };
                out.push(Action::Log(format!(
                    "session {} adopted ({source}); {dropped}",
                    h.session_id
                )));
                self.session_id = Some(h.session_id.clone());
                self.last_prompt_id = None;
                self.snapshot = None;
            }
            (Some(_), _) => {
                self.log_foreign(&h.session_id, out);
                return;
            }
        }
        if h.agent_id.is_some() {
            // A subagent's tool calls say nothing about the main turn.
            return;
        }
        if self.state == TurnState::Compacting {
            self.while_compacting(h, now, out);
            return;
        }
        match &h.kind {
            HookKind::PreCompact { trigger, .. } => {
                self.compaction = Some(Compaction {
                    auto: trigger == "auto",
                    from: self.state,
                });
                self.go(TurnState::Compacting, &format!("PreCompact {trigger}"), out);
            }
            HookKind::UserPromptSubmit { .. } | HookKind::PreToolUse | HookKind::PostToolUse => {
                self.busy(now, h.kind.name(), out);
            }
            HookKind::Stop {
                background_tasks,
                session_crons,
                ..
            } => {
                self.background_tasks = *background_tasks;
                self.session_crons = *session_crons;
                if background_tasks + session_crons > 0 {
                    out.push(Action::Log(format!(
                        "turn ended with work in flight: {background_tasks} background tasks, {session_crons} session crons"
                    )));
                }
                self.settle(now, "Stop", out);
            }
            HookKind::StopFailure { .. } => self.settle(now, "StopFailure", out),
            HookKind::Notification { notification_type } if notification_type == "idle_prompt" => {
                self.settle(now, "idle_prompt", out);
            }
            HookKind::SessionStart { source: _ } if self.state == TurnState::Starting => {
                self.settle(now, "SessionStart", out);
            }
            // Other events refresh a settle period: something still happens.
            HookKind::SessionStart { .. }
            | HookKind::Notification { .. }
            | HookKind::PostCompact => {
                if self.state == TurnState::Settling {
                    self.settle(now, h.kind.name(), out);
                }
            }
        }
    }

    /// Only the end of the compaction changes the state while it runs.
    fn while_compacting(&mut self, h: &Hook, now: Duration, out: &mut Vec<Action>) {
        let ended = matches!(
            h.kind,
            HookKind::PostCompact
                | HookKind::SessionStart {
                    source: Source::Compact
                }
        );
        if !ended {
            return;
        }
        let c = self.compaction.take().unwrap_or(Compaction {
            auto: false,
            from: TurnState::Idle,
        });
        let why = format!("{} ends the compaction", h.kind.name());
        match (c.auto, c.from) {
            (true, TurnState::Busy) => {
                self.go(TurnState::Busy, &why, out);
            }
            _ => self.settle(now, &why, out),
        }
    }

    fn on_snapshot(&mut self, s: Snapshot, now: Duration, out: &mut Vec<Action>) {
        if let (Field::Known(id), Some(cur)) = (&s.session_id, &self.session_id)
            && id != cur
        {
            let id = id.clone();
            self.log_foreign(&id, out);
            return;
        }
        for name in s.bad_fields() {
            if self.bad_logged.insert(name) {
                out.push(Action::Log(format!(
                    "snapshot field {name} missing or ill-typed: unknown"
                )));
            }
        }
        if self.figures_changed(&s) {
            out.push(Action::Log(snapshot_summary(&s)));
        }
        if let Field::Known(p) = &s.prompt_id {
            let new_prompt = self.last_prompt_id.as_ref().is_some_and(|last| last != p);
            self.last_prompt_id = Some(p.clone());
            if new_prompt && !matches!(self.state, TurnState::Starting | TurnState::Compacting) {
                self.busy(now, "new prompt_id", out);
            }
        }
        self.snapshot = Some(s);
    }

    fn figures_changed(&self, s: &Snapshot) -> bool {
        self.snapshot.as_ref().is_none_or(|old| {
            old.context_tokens != s.context_tokens
                || old.context_window_size != s.context_window_size
                || old.five_hour != s.five_hour
                || old.seven_day != s.seven_day
                || old.version != s.version
                || old.vim != s.vim
        })
    }

    fn log_foreign(&mut self, id: &str, out: &mut Vec<Action>) {
        if self.foreign_logged.insert(id.to_owned()) {
            out.push(Action::Log(format!(
                "events of another session {id} dropped"
            )));
        }
    }

    fn busy(&mut self, now: Duration, why: &str, out: &mut Vec<Action>) {
        if self.state == TurnState::Busy {
            return;
        }
        self.busy_since = Some(now);
        self.long_busy_logged = false;
        self.go(TurnState::Busy, why, out);
        out.push(Action::SetTimer(Timer::LongBusy, now + LONG_BUSY));
    }

    fn settle(&mut self, now: Duration, why: &str, out: &mut Vec<Action>) {
        self.settle_at = now + SETTLE;
        if self.state != TurnState::Settling {
            self.busy_since = None;
            self.go(TurnState::Settling, why, out);
        }
        out.push(Action::SetTimer(Timer::Settle, self.settle_at));
    }

    fn go(&mut self, to: TurnState, why: &str, out: &mut Vec<Action>) {
        out.push(Action::Log(format!("state {} -> {to} ({why})", self.state)));
        self.state = to;
    }
}

fn snapshot_summary(s: &Snapshot) -> String {
    fn show<T: fmt::Display>(f: &Field<T>) -> String {
        f.known()
            .map_or_else(|| "?".to_owned(), ToString::to_string)
    }
    format!(
        "snapshot context={}/{} five_hour={}% seven_day={}% version={} vim={}",
        show(&s.context_tokens),
        show(&s.context_window_size),
        show(&s.five_hour.used_percentage),
        show(&s.seven_day.used_percentage),
        show(&s.version),
        s.vim
    )
}

// Unit tests cover the private helpers; the rules are tested through the
// public API in tests/it/planner.rs.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::Source;
    use serde_json::json;

    #[test]
    fn summary_marks_unknown_figures() {
        let s = Snapshot::from_json(&json!({"version": "2.1.340"}));
        assert_eq!(
            snapshot_summary(&s),
            "snapshot context=?/? five_hour=?% seven_day=?% version=2.1.340 vim=false"
        );
    }

    #[test]
    fn source_adoption_rule() {
        assert!(Source::Clear.adopts() && Source::Resume.adopts() && Source::Fork.adopts());
        assert!(!Source::Startup.adopts() && !Source::Compact.adopts());
    }
}
