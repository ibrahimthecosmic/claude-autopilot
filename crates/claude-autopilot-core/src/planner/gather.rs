//! Gathering: before an account switch every wrapped session gets compacted, and each wrapper learns of another's switch.
//!
//! No leader: a wrapper publishes its own [`PeerState`] and acts on what
//! its peers publish.
//! Spec: specs/switching.md.

use std::time::Duration;

use serde_json::{Value, json};

use super::check::Step;
use super::notices::{Kind, Notice};
use super::{Action, Planner, Timer, TurnState};

/// How long a wanter waits for its peers.
pub const GATHER_MAX: Duration = Duration::from_mins(10);
/// A context below this many tokens is moved as it is.
pub const GATHER_CONTEXT: u64 = 100_000;
/// An idle session is asked only this long after a user key.
pub const GATHER_KEYS: Duration = Duration::from_mins(10);
/// Past this long without a turn, the prompt cache is gone.
pub const CACHE_LIFE: Duration = Duration::from_hours(1);
/// How often the peers' locks are read while gathering.
pub const GATHER_CHECK: Duration = Duration::from_secs(5);
/// The most entries read from a peer's list.
const ENTRIES_MAX: usize = 64;

/// A wrapper's wish to switch away from an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Want {
    /// The slot it wants to leave.
    pub from: u64,
    /// Since when, `CLOCK_BOOTTIME` in ms (the same for every process).
    pub since_ms: u64,
}

/// What a wrapper publishes for its peers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerState {
    /// The switch it waits to make.
    pub want: Option<Want>,
    /// Its context is small enough to move at any time.
    pub light: bool,
    /// The wants it is ready for: pid and `since_ms`.
    pub ready: Vec<(u32, u64)>,
}

impl Default for PeerState {
    fn default() -> Self {
        PeerState {
            want: None,
            light: true,
            ready: Vec::new(),
        }
    }
}

impl PeerState {
    /// The peer file's content.
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "v": 1,
            "want": self.want.map(|w| json!({"from": w.from, "since": w.since_ms})),
            "light": self.light,
            "ready": self.ready,
        })
    }

    /// Reads [`PeerState::to_json`]; `None` when anything is missing or
    /// ill-typed.
    #[must_use]
    pub fn from_json(v: &Value) -> Option<Self> {
        if v.get("v")?.as_u64()? != 1 {
            return None;
        }
        let want = match v.get("want")? {
            Value::Null => None,
            w => Some(Want {
                from: w.get("from")?.as_u64()?,
                since_ms: w.get("since")?.as_u64()?,
            }),
        };
        let list = v.get("ready")?.as_array()?;
        if list.len() > ENTRIES_MAX {
            return None;
        }
        let ready = list
            .iter()
            .map(|e| {
                let pid = u32::try_from(e.get(0)?.as_u64()?).ok()?;
                Some((pid, e.get(1)?.as_u64()?))
            })
            .collect::<Option<_>>()?;
        Some(PeerState {
            want,
            light: v.get("light")?.as_bool()?,
            ready,
        })
    }
}

/// Another live wrapper of this user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    /// Its process.
    pub pid: u32,
    /// What it published; `None`: its file does not read.
    pub state: Option<PeerState>,
}

/// A switch made by a wrapper, for the others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwitchRecord {
    /// The slot switched to.
    pub to: u64,
    /// Its email, when known.
    pub email: Option<String>,
    /// Every wrapper's switches of the last hour, `CLOCK_BOOTTIME`.
    pub times: Vec<Duration>,
}

/// The planner's view of its peers.
#[derive(Debug, Clone, Default)]
pub(super) struct Gather {
    me: u32,
    pub(super) peers: Vec<Peer>,
    published: PeerState,
    /// Asked for a handoff since a peer first wanted a switch.
    asked: bool,
    /// `request cancel` ran since then.
    left: bool,
    /// A peer wants a switch from this session's account.
    wanted: bool,
    /// The message asking an idle session, due.
    pub(super) ask: Option<String>,
    compacted_at: Option<Duration>,
    check_at: Option<Duration>,
}

fn ms(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

impl Planner {
    /// This wrapper's pid, by which its peers name it.
    pub fn set_pid(&mut self, pid: u32) {
        self.gather.me = pid;
    }

    /// The want of an account check that starts now; `None`: switch without
    /// gathering.
    pub(super) fn new_want(&self, now: Duration) -> Option<Want> {
        if self.gather.peers.is_empty() || self.limits.rate_limited {
            return None;
        }
        Some(Want {
            from: self.limits.account?,
            since_ms: ms(now),
        })
    }

    /// Whether due messages wait for a peer's switch.
    pub(super) fn held_for_switch(&self) -> bool {
        self.gather.wanted && !self.gather.left
    }

    /// Whether every peer can be moved now, nobody asked.
    pub(super) fn peers_light(&self) -> bool {
        self.gather
            .peers
            .iter()
            .all(|p| p.state.as_ref().is_some_and(|s| s.light))
    }

    /// A compaction ended.
    pub(super) fn gather_compacted(&mut self, now: Duration) {
        self.gather.compacted_at = Some(now);
    }

    /// `request cancel`: leaves the gathering; says so if there was one.
    pub(super) fn cancel_gather(&mut self, out: &mut Vec<Action>) -> Option<String> {
        let own = self
            .limits
            .check
            .as_ref()
            .is_some_and(|c| c.step == Step::Gathering);
        if own {
            self.end_check(None, out);
            return Some("the account switch waiting for the other sessions".into());
        }
        if !self.held_for_switch() {
            return None;
        }
        self.gather.left = true;
        Some("this session's part in another session's account switch".into())
    }

    /// The recheck timer.
    pub(super) fn on_gather_timer(&mut self, out: &mut Vec<Action>) {
        self.gather.check_at = None;
        if self.gather.wanted || self.own_want().is_some() {
            out.push(Action::ReadPeers);
        }
    }

    fn own_want(&self) -> Option<Want> {
        self.limits.check.as_ref().and_then(|c| c.want)
    }

    fn light(&self) -> bool {
        self.snapshot
            .as_ref()
            .and_then(|s| s.context_tokens.known())
            .is_none_or(|&t| t < GATHER_CONTEXT)
    }

    fn ready_for(&self, w: Want, now: Duration) -> bool {
        self.gather.left
            || self.own_want().is_some()
            || self.light()
            || self.gather.compacted_at.is_some_and(|c| ms(c) > w.since_ms)
            || (self.state == TurnState::Idle
                && now.saturating_sub(self.last_hook_at) >= CACHE_LIFE)
    }

    /// Runs after every input: what this session is ready for, whom to ask,
    /// whether its own switch may go on, and what to publish.
    pub(super) fn gather_tick(&mut self, now: Duration, out: &mut Vec<Action>) {
        let account = self.limits.account;
        let wants: Vec<(u32, Want)> = self
            .gather
            .peers
            .iter()
            .filter_map(|p| Some((p.pid, p.state.as_ref()?.want?)))
            .filter(|(_, w)| account.is_none_or(|a| a == w.from))
            .collect();
        if wants.is_empty() == self.gather.wanted {
            self.gather.wanted = !wants.is_empty();
            self.gather.asked = false;
            self.gather.left = false;
            out.push(Action::Log(
                if self.gather.wanted {
                    "another session is about to switch the account: typing nothing until it has"
                } else {
                    "no other session waits to switch the account"
                }
                .into(),
            ));
        }
        let ready: Vec<(u32, u64)> = wants
            .iter()
            .filter(|(_, w)| self.ready_for(*w, now))
            .map(|(pid, w)| (*pid, w.since_ms))
            .take(ENTRIES_MAX)
            .collect();
        self.ask(ready.len() < wants.len(), now, out);

        let own = self.own_want();
        self.go_on(own, now, out);
        if (own.is_some() || self.gather.wanted) && self.gather.check_at.is_none() {
            let at = now + GATHER_CHECK;
            self.gather.check_at = Some(at);
            out.push(Action::SetTimer(Timer::Gather, at));
        }
        let state = PeerState {
            want: own,
            light: self.light(),
            ready,
        };
        if state != self.gather.published {
            self.gather.published = state.clone();
            out.push(Action::Publish(state));
        }
    }

    /// Asks this session, once, for a handoff and a compaction.
    fn ask(&mut self, needed: bool, now: Duration, out: &mut Vec<Action>) {
        let keys = self
            .last_key_at
            .is_some_and(|k| now.saturating_sub(k) < GATHER_KEYS);
        if self.gather.ask.is_some() && self.typing.is_none() && (!needed || keys) {
            self.gather.ask = None;
            self.gather.asked = false;
        }
        if !needed {
            self.clear_notice(Kind::Switch, "ready for the account switch", out);
            return;
        }
        if self.gather.asked || self.pending.is_some() || self.active.is_some() {
            return;
        }
        let run = "claude-autopilot request compact";
        let why = "Autopilot: another session is about to switch the account for all sessions.";
        match self.state {
            TurnState::Busy => {
                let text = format!(
                    "{why} Park the current step, write the handoff, then run {run} --file \
                     <instructions>; you continue after the switch."
                );
                out.push(Action::Log(format!("notice raised: {text}")));
                self.notices.push(Notice::new(Kind::Switch, text));
                self.gather.asked = true;
            }
            TurnState::Idle
                if !keys
                    && self.typing.is_none()
                    && self.awaiting.is_none()
                    && !self.limits_hold() =>
            {
                let then = if self.next_message.is_some() {
                    " --file <instructions>; you continue after the switch."
                } else if self.wait.is_some() {
                    " --file <instructions> --then wait, with the wait condition you are \
                     waiting for now."
                } else {
                    " --then stop --file <instructions>."
                };
                self.gather.ask = Some(format!(
                    "{why} Start no new work: write the handoff, then run {run}{then}"
                ));
                self.gather.asked = true;
            }
            _ => {}
        }
    }

    /// A gathering check goes on once every peer is ready or time is up.
    fn go_on(&mut self, own: Option<Want>, now: Duration, out: &mut Vec<Action>) {
        let (Some(w), Some(c)) = (own, self.limits.check.as_ref()) else {
            return;
        };
        if c.step != Step::Gathering {
            return;
        }
        let me = (self.gather.me, w.since_ms);
        let late: Vec<String> = self
            .gather
            .peers
            .iter()
            .filter(|p| !p.state.as_ref().is_some_and(|s| s.ready.contains(&me)))
            .map(|p| p.pid.to_string())
            .collect();
        let why = if late.is_empty() {
            "every session is ready".to_owned()
        } else if self.limits.rate_limited {
            "the usage limit was hit".to_owned()
        } else if ms(now) >= w.since_ms.saturating_add(ms(GATHER_MAX)) {
            format!("not ready after 10 min: {}", late.join(", "))
        } else {
            return;
        };
        out.push(Action::Log(format!("gathering over: {why}")));
        self.lock_for_check(now, out);
    }

    /// Another wrapper switched the account.
    pub(super) fn on_switched(&mut self, r: SwitchRecord, out: &mut Vec<Action>) {
        self.limits.switches = r.times;
        if let (Some(n), Some(e)) = (self.limits.account, self.limits.email.clone()) {
            self.limits.emails.insert(n, e);
        }
        if let Some(e) = r.email {
            self.limits.emails.insert(r.to, e);
        }
        if self
            .limits
            .check
            .as_ref()
            .is_some_and(|c| matches!(c.step, Step::Gathering | Step::Locking))
        {
            out.push(Action::Log(
                "account check over: another session switched".into(),
            ));
            self.end_check(None, out);
        }
        if self.limits.account != Some(r.to) {
            out.push(Action::Log(format!(
                "account switched to {} by another session's wrapper",
                r.to
            )));
            self.switched_to(r.to, out);
        }
        self.arm_dialog(r.to);
    }
}
