//! The planner: the turn state, from hook events, snapshots, keystrokes and timers; events in, actions out.
//!
//! No I/O and no clock: `now` is an argument (`CLOCK_BOOTTIME` since an
//! arbitrary origin, as the wrapper reads it), and timers are actions the
//! wrapper arms and feeds back as [`Input::Timer`].
//! Typing and the compaction flow live in `typing`, notices in `notices`,
//! waits in `waits`, usage limits in `limits`, the account-move dialog in
//! `dialog`, the account policy in `policy`, poweroff in `poweroff`.
//! Spec: specs/autopilot.md "Turn state", "Requests (Claude → wrapper)",
//! "Planner (core, pure)"; specs/accounts.md.

mod check;
mod dialog;
mod failures;
mod gather;
mod limits;
mod notices;
mod policy;
mod poweroff;
mod typing;
mod waits;

pub use check::{CYCLE_MAX, LOCK_RETRY, LOCK_WAIT, SWITCH_MAX, SWITCH_WINDOW};
pub use dialog::{DIALOG_CAP, DOWNS_MAX, QUIET, UPS_MAX};
pub use failures::{RETRY_DELAYS, retry_message};
pub use gather::{
    CACHE_LIFE, GATHER_CHECK, GATHER_CONTEXT, GATHER_KEYS, GATHER_MAX, Peer, PeerState,
    SwitchRecord, Want,
};
pub use limits::Cswap;
pub use notices::{NOTICE_GAP, NOTICE_MAX, agent_guide};
pub use poweroff::can_power_off;
pub use typing::{
    COMPACT_CAP, COMPACT_REACTION, ENTER_DELAY, FALLBACK_INSTRUCTIONS, MESSAGE_REACTION,
    continue_message,
};
pub use waits::{WALL_CHECK, Watch, wake_message};

use std::collections::BTreeSet;
use std::fmt;
use std::time::Duration;

use serde_json::{Value, json};

use crate::config::Config;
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
    /// The time rules for typing may hold: check again.
    Type,
    /// Press Enter after typed text.
    Enter,
    /// A typed command's reaction is overdue.
    Reaction,
    /// A compaction has run too long.
    CompactCap,
    /// Read the wall clock: the wrapper answers with [`Input::Wall`].
    Wall,
    /// Try the switch lock again.
    Lock,
    /// Retry a turn that failed on a transient error.
    Retry,
    /// Session output has been quiet long enough: read the screen.
    Screen,
    /// The account-move dialog has been showing too long.
    Dialog,
    /// The poweroff countdown ends.
    Poweroff,
    /// While gathering: read the peers' locks again.
    Gather,
}

/// A user keystroke, as far as the turn state cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// Esc or Ctrl-C: interrupts a running turn.
    Interrupt,
    /// Keys ending with Enter: the input line was submitted.
    Enter,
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
    /// The wall clock, Unix seconds: the answer to [`Timer::Wall`].
    Wall(i64),
    /// A watched process exited.
    PidExited(i32),
    /// A watched path appeared.
    FileAppeared(String),
    /// A cswap command finished: its stdout, or why it failed (an exit
    /// status, a kill, too much output).
    Cswap(Cswap, Result<String, String>),
    /// The answer to [`Action::Lock`]: whether the switch lock was taken.
    Locked(bool),
    /// The session wrote to the terminal; sent only while
    /// [`Planner::reads_screen`].
    Output,
    /// The screen's rows: the answer to [`Action::ReadScreen`].
    Screen(Vec<String>),
    /// logind's `CanPowerOff`: `busctl`'s stdout, or why there is none
    /// (the answer to [`Action::AskLogind`]).
    Logind(Result<String, String>),
    /// `systemctl poweroff` finished: the answer to [`Action::PowerOff`].
    PoweredOff(Result<(), String>),
    /// The account policy file was read (at start, and on every change).
    Policy(crate::policy::PolicyRead),
    /// The other live wrappers (on every change, and the answer to
    /// [`Action::ReadPeers`]).
    Peers(Vec<Peer>),
    /// Another wrapper switched the account.
    Switched(SwitchRecord),
    /// At start: every wrapper's switches of the last hour.
    SwitchTimes(Vec<Duration>),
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
    /// Write these bytes to the session's terminal, as typed keys.
    Write(Vec<u8>),
    /// Start watching for a wait.
    Watch(Watch),
    /// Stop every watch.
    Unwatch,
    /// Run a cswap command; its result comes back as [`Input::Cswap`].
    Cswap(Cswap),
    /// Try to take the per-user switch lock without blocking; the answer
    /// comes back as [`Input::Locked`].
    Lock,
    /// Release the switch lock.
    Unlock,
    /// Read the screen; its rows come back as [`Input::Screen`].
    ReadScreen,
    /// Keep the message being handled open: its reply comes later, as
    /// [`Action::Answer`] (at most one held at a time).
    Hold,
    /// Reply to the held message.
    Answer(Reply),
    /// Ask logind whether it allows a poweroff; the answer comes back as
    /// [`Input::Logind`].
    AskLogind,
    /// Run `systemctl poweroff`; the result comes back as
    /// [`Input::PoweredOff`].
    PowerOff,
    /// Replace this wrapper's peer file.
    Publish(PeerState),
    /// Read the peers; the answer comes back as [`Input::Peers`].
    ReadPeers,
    /// Tell the peers of a switch just made.
    RecordSwitch(SwitchRecord),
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
    compacting_since: Duration,
    config: Config,
    last_hook_at: Duration,
    last_key_at: Option<Duration>,
    line_dirty: bool,
    vim_logged: bool,
    typing: Option<typing::Typing>,
    awaiting: Option<typing::Awaiting>,
    next_message: Option<String>,
    active: Option<Compact>,
    handoff_line: Option<String>,
    notices: Vec<notices::Notice>,
    context_step: Option<u64>,
    wait: Option<waits::Wait>,
    limits: limits::Limits,
    retry: failures::Retry,
    dialog: Option<dialog::Armed>,
    poweroff: poweroff::Poweroff,
    policy: policy::PolicyState,
    /// The rejection reason last raised as a failure notice.
    policy_noticed: Option<String>,
    gather: gather::Gather,
}

impl Default for Planner {
    fn default() -> Self {
        Self::new()
    }
}

impl Planner {
    /// A planner for a session that has not started yet, with the default
    /// configuration.
    #[must_use]
    pub fn new() -> Self {
        Self::with_config(Config::default())
    }

    /// A planner for a session that has not started yet.
    #[must_use]
    pub fn with_config(config: Config) -> Self {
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
            compacting_since: Duration::ZERO,
            config,
            last_hook_at: Duration::ZERO,
            last_key_at: None,
            line_dirty: false,
            vim_logged: false,
            typing: None,
            awaiting: None,
            next_message: None,
            active: None,
            handoff_line: None,
            notices: Vec::new(),
            context_step: None,
            wait: None,
            limits: limits::Limits::default(),
            retry: failures::Retry::default(),
            dialog: None,
            poweroff: poweroff::Poweroff::None,
            policy: policy::PolicyState::None,
            policy_noticed: None,
            gather: gather::Gather::default(),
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

    /// Failure notices not yet delivered.
    #[must_use]
    pub fn failures(&self) -> Vec<&str> {
        self.notices
            .iter()
            .filter(|n| n.kind == notices::Kind::Failure)
            .map(|n| n.text.as_str())
            .collect()
    }

    /// Takes one input at `now` and returns what to do, in order.
    pub fn on_event(&mut self, input: Input, now: Duration) -> Vec<Action> {
        let mut out = Vec::new();
        match input {
            Input::Hook(h) => self.on_hook(&h, now, &mut out),
            Input::Snapshot(s) => self.on_snapshot(s, now, &mut out),
            Input::Key(k) => {
                self.last_key_at = Some(now);
                self.disarm_dialog("a key from the user", &mut out);
                self.poweroff_key(&mut out);
                // An interrupt too: Claude Code puts the text it cancelled
                // (a `/compact`, a prompt) back on the input line.
                self.line_dirty = k != Key::Enter;
                match k {
                    Key::Interrupt if self.state == TurnState::Busy => {
                        self.settle(now, "interrupt key", &mut out);
                    }
                    Key::Interrupt | Key::Enter | Key::Other => {}
                }
            }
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
            Input::Timer(Timer::Enter) => self.on_enter(now, &mut out),
            Input::Timer(Timer::Reaction) => self.on_reaction_deadline(now, &mut out),
            Input::Timer(Timer::CompactCap) => self.on_compact_cap(now, &mut out),
            // Type only re-checks (below); the wrapper answers Wall with
            // the wall clock instead.
            Input::Timer(Timer::Type | Timer::Wall) => {}
            Input::Wall(wall) => {
                self.switch_back_wall(wall, now, &mut out);
                self.on_wall(wall, now, &mut out);
            }
            Input::PidExited(pid) => self.on_pid_exit(pid, &mut out),
            Input::FileAppeared(path) => self.on_file(&path, &mut out),
            Input::Cswap(cmd, result) => self.on_cswap(cmd, result, now, &mut out),
            Input::Locked(taken) => self.on_locked(taken, now, &mut out),
            Input::Timer(Timer::Lock) => self.on_lock_timer(&mut out),
            Input::Timer(Timer::Retry) => self.on_retry_timer(now, &mut out),
            Input::Output => self.on_output(now, &mut out),
            Input::Timer(Timer::Screen) => self.on_screen_timer(&mut out),
            Input::Timer(Timer::Dialog) => self.on_dialog_timer(now, &mut out),
            Input::Screen(rows) => self.on_screen(&rows, now, &mut out),
            Input::Timer(Timer::Poweroff) => self.on_poweroff_timer(now, &mut out),
            Input::Logind(result) => self.on_logind(&result, now, &mut out),
            Input::PoweredOff(result) => self.on_powered_off(result, &mut out),
            Input::Policy(read) => self.on_policy(read, &mut out),
            Input::Peers(peers) => self.gather.peers = peers,
            Input::Switched(r) => self.on_switched(r, &mut out),
            Input::SwitchTimes(t) => self.limits.switches = t,
            Input::Timer(Timer::Gather) => self.on_gather_timer(&mut out),
        }
        self.gather_tick(now, &mut out);
        self.try_type(now, &mut out);
        self.poweroff_tick(now, &mut out);
        out
    }

    /// The state for `status`: unknown is `null`.
    #[must_use]
    pub fn status_json(&self) -> Value {
        let state = if self.state == TurnState::Idle
            && (self.wait.is_some()
                || self.limit_wait_until().is_some()
                || self.held_for_switch()
                || self.limits_hold()
                || self.poweroff_counting())
        {
            "Waiting".to_owned()
        } else {
            self.state.to_string()
        };
        json!({
            "state": state,
            "session_id": self.session_id,
            "account": self.limits.account,
            "policy": self.policy_json(),
            "snapshot": self.snapshot.as_ref().map(Snapshot::to_json),
            "background_tasks": self.background_tasks,
            "session_crons": self.session_crons,
            "request": self.pending.as_ref().map(Compact::summary),
            "wait": self.wait_summary(),
            "limit_wait": self.limit_wait_until(),
            "notices": self.notices.iter().map(|n| n.text.as_str()).collect::<Vec<_>>(),
        })
    }

    fn on_request(&mut self, r: Request, out: &mut Vec<Action>) {
        let reply = match r {
            Request::Status => Reply::Status(self.status_json()),
            Request::Compact(c) => self.on_compact(c, out),
            Request::Cancel => {
                let mut gone = Vec::new();
                if let Some(old) = self.pending.take() {
                    gone.push(old.summary());
                }
                if let Some(w) = self.disarm_wait(out) {
                    gone.push(w);
                }
                if let Some(w) = self.cancel_limit_wait() {
                    gone.push(w);
                }
                if let Some(g) = self.cancel_gather(out) {
                    gone.push(g);
                }
                if let Some(m) = self.take_due_message() {
                    gone.push(format!("the message {m:?}"));
                }
                if let Some(p) = self.drop_poweroff(out) {
                    gone.push(p);
                }
                if gone.is_empty() {
                    out.push(Action::Log("cancel with nothing pending".into()));
                    Reply::Accepted("nothing to cancel".into())
                } else {
                    let what = gone.join(", ");
                    out.push(Action::Log(format!("cancelled: {what}")));
                    Reply::Accepted(format!("cancelled {what}"))
                }
            }
            // Replies itself: the reply may wait for logind.
            Request::Poweroff => return self.on_poweroff_request(out),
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
        self.clear_notice(notices::Kind::Context, "the compact request arrived", out);
        self.clear_notice(notices::Kind::Quota, "the compact request arrived", out);
        self.clear_notice(notices::Kind::Switch, "the compact request arrived", out);
        let mut msg = String::new();
        if let Some(old) = self.pending.replace(c) {
            out.push(Action::Log(format!("request replaced: {}", old.summary())));
            msg.push_str("replaced the pending compact request; ");
        }
        if let Some(w) = self.disarm_wait(out) {
            out.push(Action::Log(format!("the new request cancels {w}")));
            msg.push_str("cancelled ");
            msg.push_str(&w);
            msg.push_str("; ");
        }
        if let Some(m) = self.take_due_message() {
            out.push(Action::Log(format!(
                "the new request drops the message {m:?}"
            )));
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
                let dropped = self.drop_pending(out);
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
        self.last_hook_at = now;
        if h.agent_id.is_some() {
            // A subagent's tool calls say nothing about the main turn.
            return;
        }
        match &h.kind {
            HookKind::UserPromptSubmit { prompt, .. } => {
                self.line_dirty = false;
                self.disarm_dialog("a message was submitted", out);
                self.on_prompt(prompt, out);
                if self.state == TurnState::Compacting {
                    self.prompt_while_compacting(out);
                }
            }
            HookKind::SessionStart {
                source: Source::Clear,
            } => self.line_dirty = false,
            HookKind::PreCompact {
                trigger,
                custom_instructions,
            } => {
                self.on_precompact(trigger, custom_instructions.as_deref(), now, out);
                return;
            }
            _ => {}
        }
        if self.state == TurnState::Compacting {
            self.while_compacting(h, now, out);
        } else {
            self.turn_state(h, now, out);
        }
        self.hook_output(h, now, out);
    }

    /// The turn state from one main-thread hook event outside a compaction.
    fn turn_state(&mut self, h: &Hook, now: Duration, out: &mut Vec<Action>) {
        match &h.kind {
            HookKind::PreCompact { .. } => {}
            HookKind::UserPromptSubmit { .. } | HookKind::PreToolUse | HookKind::PostToolUse => {
                self.busy(now, h.kind.name(), out);
            }
            HookKind::Stop {
                background_tasks,
                session_crons,
                stop_hook_active,
            } => {
                self.background_tasks = *background_tasks;
                self.session_crons = *session_crons;
                if background_tasks + session_crons > 0 {
                    out.push(Action::Log(format!(
                        "turn ended with work in flight: {background_tasks} background tasks, {session_crons} session crons"
                    )));
                }
                self.limits_turn_ended(true, out);
                self.turn_completed_retry();
                if self.block_stop(*stop_hook_active, now, out) {
                    self.busy(now, "Stop blocked with a notice", out);
                } else {
                    self.settle(now, "Stop", out);
                }
            }
            HookKind::StopFailure { error } => {
                self.limits_turn_ended(false, out);
                self.on_failure(error, now, out);
                self.settle(now, "StopFailure", out);
            }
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

    /// Only the end of the compaction, or a failure, changes the state
    /// while it runs.
    fn while_compacting(&mut self, h: &Hook, now: Duration, out: &mut Vec<Action>) {
        match &h.kind {
            HookKind::PostCompact
            | HookKind::SessionStart {
                source: Source::Compact,
            } => {
                let why = format!("{} ends the compaction", h.kind.name());
                self.end_compaction(&why, now, out);
            }
            HookKind::StopFailure { error } if error == "rate_limit" => {
                self.rate_limit_while_compacting(now, out);
            }
            HookKind::StopFailure { error } => {
                self.fail_compaction(&format!("StopFailure {error}"), out);
            }
            _ => {}
        }
    }

    /// Drops the pending request and everything typed or due for this
    /// conversation; says what went.
    fn drop_pending(&mut self, out: &mut Vec<Action>) -> String {
        let mut gone = Vec::new();
        if let Some(c) = self.pending.take() {
            gone.push(c.summary());
        }
        if let Some(c) = self.active.take() {
            gone.push(c.summary());
        }
        if let Some(m) = self.next_message.take() {
            gone.push(format!("the message {m:?}"));
        }
        if let Some(w) = self.disarm_wait(out) {
            gone.push(w);
        }
        if let Some(p) = self.drop_poweroff(out) {
            gone.push(p);
        }
        self.typing = None;
        self.gather.ask = None;
        self.awaiting = None;
        self.compaction = None;
        self.notices.clear();
        self.context_step = None;
        self.retry = failures::Retry::default();
        if gone.is_empty() {
            "nothing pending to drop".into()
        } else {
            format!("dropped {}", gone.join(", "))
        }
    }

    /// Logs a failure and queues its notice.
    fn fail(&mut self, what: &str, out: &mut Vec<Action>) {
        out.push(Action::Log(format!("failure: {what}")));
        self.notices.push(notices::Notice::new(
            notices::Kind::Failure,
            format!("Autopilot: {what}; the wrapper has stopped acting on it."),
        ));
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
        self.check_context(&s, out);
        self.check_quota(&s, out);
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
        if to == TurnState::Idle {
            self.poweroff_idle();
        }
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
