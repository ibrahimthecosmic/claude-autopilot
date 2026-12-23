//! Typing into the session and the compaction flow: when the planner may type, what, and what a typed command must cause.
//!
//! Spec: specs/autopilot.md "Typing", "Compaction".

use std::time::Duration;

use super::{Action, Compaction, Planner, SETTLE, Timer, TurnState};
use crate::protocol::Reply;
use crate::request::Then;

/// Between the typed text and its Enter (D11: an Enter in the same write
/// is taken as part of a paste).
pub const ENTER_DELAY: Duration = Duration::from_millis(500);
/// A typed `/compact` must get its `PreCompact` within this long.
pub const COMPACT_REACTION: Duration = Duration::from_mins(1);
/// A typed message must get its `UserPromptSubmit` within this long.
pub const MESSAGE_REACTION: Duration = Duration::from_secs(30);
/// A compaction running longer than this has failed.
pub const COMPACT_CAP: Duration = Duration::from_mins(10);
/// Clears the input line (D11): never Ctrl-C (a second one exits) or Esc
/// Esc (opens rewind).
const CTRL_U: u8 = 0x15;

/// What the wrapper uses when Claude Code compacts on its own and no
/// request is pending.
pub const FALLBACK_INSTRUCTIONS: &str = "Keep: the task and its goal; every request and \
    decision of the user, in their words; the handoff file's path if one exists, and that it \
    is authoritative; the next step. Drop: tool output, file contents, finished investigations.";

/// What is being typed or awaited.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum What {
    /// `/compact`, for the request in `active` once submitted.
    Compact,
    /// A message; its `UserPromptSubmit` prompt must equal it.
    Message(String),
}

impl What {
    fn text(&self) -> &str {
        match self {
            What::Compact => "/compact",
            What::Message(m) => m,
        }
    }
}

/// Text written, its Enter not yet.
#[derive(Debug, Clone)]
pub(super) struct Typing {
    what: What,
    at: Duration,
}

/// Enter written, the reaction not yet seen.
#[derive(Debug, Clone)]
pub(super) struct Awaiting {
    what: What,
    until: Duration,
}

/// The continue message after a compaction.
#[must_use]
pub fn continue_message(handoff: Option<&str>) -> String {
    match handoff {
        Some(h) => format!("Autopilot: compaction done. Read {h} and continue the task."),
        None => "Autopilot: compaction done. Continue the task.".into(),
    }
}

/// Typed text is one line: control characters and newlines become spaces.
fn one_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

impl Planner {
    /// Types the next thing due when every typing rule holds; otherwise arms
    /// a re-check for when the time rules will (I2).
    pub(super) fn try_type(&mut self, now: Duration, out: &mut Vec<Action>) {
        if self.typing.is_some()
            || self.awaiting.is_some()
            || self.state != TurnState::Idle
            || self.limits_hold()
        {
            return;
        }
        let due = self
            .next_message
            .as_ref()
            .filter(|_| !self.held_for_switch());
        let what = if let Some(m) = self.gather.ask.as_ref().or(due) {
            What::Message(m.clone())
        } else if self.pending.is_some() {
            What::Compact
        } else {
            return;
        };
        let mut ready = self.last_hook_at + SETTLE;
        if let Some(k) = self.last_key_at {
            ready = ready.max(k + self.config.idle_guard);
        }
        if now < ready {
            out.push(Action::SetTimer(Timer::Type, ready));
            return;
        }
        if self.snapshot.as_ref().is_some_and(|s| s.vim) {
            if !self.vim_logged {
                self.vim_logged = true;
                out.push(Action::Log(format!(
                    "Vim mode is on: not typing {:?} until it is off",
                    what.text()
                )));
            }
            return;
        }
        self.vim_logged = false;
        let text = one_line(what.text());
        if self.line_dirty {
            out.push(Action::Log("clearing the input line (Ctrl-U)".into()));
            out.push(Action::Write(vec![CTRL_U]));
        }
        out.push(Action::Log(format!("typing {text:?}")));
        out.push(Action::Write(text.into_bytes()));
        self.typing = Some(Typing { what, at: now });
        out.push(Action::SetTimer(Timer::Enter, now + ENTER_DELAY));
    }

    /// The Enter after typed text, unless a user key came in between.
    pub(super) fn on_enter(&mut self, now: Duration, out: &mut Vec<Action>) {
        let Some(t) = self.typing.take_if(|t| now >= t.at + ENTER_DELAY) else {
            return;
        };
        if self.last_key_at.is_some_and(|k| k >= t.at) {
            // Nothing was submitted: the text stays due and the line is
            // dirty, so the next attempt clears it first.
            out.push(Action::Log(format!(
                "a key arrived while typing {:?}: not submitted",
                t.what.text()
            )));
            self.line_dirty = true;
            return;
        }
        out.push(Action::Log("pressing Enter".into()));
        out.push(Action::Write(b"\r".to_vec()));
        self.line_dirty = false;
        let until = match &t.what {
            What::Compact => {
                self.active = self.pending.take();
                self.start_compaction(false, now, "/compact typed", out);
                now + COMPACT_REACTION
            }
            What::Message(m) => {
                if self.gather.ask.as_ref() == Some(m) {
                    self.gather.ask = None;
                } else {
                    self.next_message = None;
                }
                now + MESSAGE_REACTION
            }
        };
        out.push(Action::SetTimer(Timer::Reaction, until));
        self.awaiting = Some(Awaiting {
            what: t.what,
            until,
        });
    }

    /// A key answered the account-move dialog: the typed message's
    /// reaction deadline starts again.
    pub(super) fn extend_reaction(&mut self, now: Duration, out: &mut Vec<Action>) {
        if let Some(a) = &mut self.awaiting
            && matches!(a.what, What::Message(_))
        {
            a.until = now + MESSAGE_REACTION;
            out.push(Action::SetTimer(Timer::Reaction, a.until));
        }
    }

    /// A typed command that got no reaction in time: logged, noticed,
    /// dropped, never typed again (D16).
    pub(super) fn on_reaction_deadline(&mut self, now: Duration, out: &mut Vec<Action>) {
        let Some(a) = self.awaiting.take_if(|a| now >= a.until) else {
            return;
        };
        match a.what {
            What::Compact => {
                self.active = None;
                self.compaction = None;
                self.fail(
                    "the typed /compact got no reaction within 60 s; the request is dropped",
                    out,
                );
                self.go(TurnState::Idle, "no PreCompact", out);
            }
            What::Message(m) => {
                self.fail(
                    &format!("the typed message {m:?} got no reaction within 30 s"),
                    out,
                );
            }
        }
    }

    /// A `UserPromptSubmit`: the receipt of a typed message.
    pub(super) fn on_prompt(&mut self, prompt: &str, out: &mut Vec<Action>) {
        if let Some(a) = self
            .awaiting
            .take_if(|a| matches!(a.what, What::Message(_)))
            && let What::Message(m) = a.what
            && one_line(&m) != prompt
        {
            self.fail(
                &format!("the typed message arrived as {prompt:?}, not {m:?}"),
                out,
            );
        }
    }

    /// Enters Compacting; the cap starts now.
    pub(super) fn start_compaction(
        &mut self,
        auto: bool,
        now: Duration,
        why: &str,
        out: &mut Vec<Action>,
    ) {
        if self.state == TurnState::Compacting {
            return;
        }
        self.compaction = Some(Compaction {
            auto,
            from: self.state,
        });
        self.go(TurnState::Compacting, why, out);
        out.push(Action::SetTimer(Timer::CompactCap, now + COMPACT_CAP));
        self.compacting_since = now;
    }

    /// `PreCompact`: which compaction this is, and the instructions to print.
    pub(super) fn on_precompact(
        &mut self,
        trigger: &str,
        custom: Option<&str>,
        now: Duration,
        out: &mut Vec<Action>,
    ) {
        let receipt = self.awaiting.take_if(|a| a.what == What::Compact).is_some();
        if self.state == TurnState::Compacting && !receipt {
            // The one before was cancelled: the cap counts from this one.
            self.compacting_since = now;
            out.push(Action::SetTimer(Timer::CompactCap, now + COMPACT_CAP));
        }
        if trigger == "auto" {
            self.start_compaction(true, now, "PreCompact auto", out);
            let instructions = if let Some(c) = self.pending.take() {
                out.push(Action::Log(format!(
                    "automatic compaction takes the pending request, no continue: {}",
                    c.summary()
                )));
                c.instructions
            } else {
                out.push(Action::Log(
                    "automatic compaction: fallback instructions".into(),
                ));
                FALLBACK_INSTRUCTIONS.into()
            };
            out.push(Action::Reply(Reply::Print(instructions)));
            return;
        }
        self.start_compaction(false, now, &format!("PreCompact {trigger}"), out);
        if custom.is_some() {
            // A request already typed is not typed again (I3); one still
            // pending waits for the next idle.
            if let Some(c) = self.active.take() {
                out.push(Action::Log(format!(
                    "the user's own instructions replace {}",
                    c.summary()
                )));
            }
            out.push(Action::Log(
                "the user's compaction: their instructions; a pending request stays".into(),
            ));
            return;
        }
        // A bare `/compact`, whoever typed it, carries out the request:
        // without its instructions the wrapper would compact a second time.
        if self.active.is_none() {
            self.active = self.pending.take();
        }
        if let Some(c) = &self.active {
            out.push(Action::Log("printing the request's instructions".into()));
            out.push(Action::Reply(Reply::Print(c.instructions.clone())));
        } else {
            out.push(Action::Log(
                "the user's compaction, no request: nothing to print".into(),
            ));
        }
    }

    /// `PostCompact` or `SessionStart(compact)`, whichever came first.
    pub(super) fn end_compaction(&mut self, why: &str, now: Duration, out: &mut Vec<Action>) {
        let c = self.compaction.take().unwrap_or(Compaction {
            auto: false,
            from: TurnState::Idle,
        });
        self.context_step = None;
        self.gather_compacted(now);
        self.clear_notice(super::notices::Kind::Switch, "compacted", out);
        self.clear_notice(super::notices::Kind::Context, "compacted", out);
        self.clear_notice(super::notices::Kind::Quota, "compacted", out);
        // The status line's next `prompt_id` is the `/compact`'s own,
        // reported after the compaction ends: no turn, so it counts as a
        // first one.
        self.last_prompt_id = None;
        if let Some(req) = self.active.take() {
            self.handoff_line.clone_from(&req.handoff);
            match req.then {
                Then::Continue => {
                    self.next_message = Some(continue_message(req.handoff.as_deref()));
                }
                Then::Wait => self.arm_wait(req, now, out),
                Then::Stop => {}
            }
            // Holds what was just queued until it is done (D4: compact on
            // the old account, then switch).
            self.account_check("after the compaction", now, out);
        }
        if c.auto && c.from == TurnState::Busy {
            self.go(TurnState::Busy, why, out);
        } else {
            self.settle(now, why, out);
        }
    }

    /// The cap passed, or a `StopFailure` arrived: the compaction failed.
    pub(super) fn fail_compaction(&mut self, why: &str, out: &mut Vec<Action>) {
        self.compaction = None;
        self.awaiting = None;
        let dropped = self
            .active
            .take()
            .map_or(String::new(), |c| format!("; dropped {}", c.summary()));
        self.fail(&format!("the compaction failed ({why}){dropped}"), out);
        self.go(TurnState::Idle, "compaction failed", out);
    }

    /// A prompt was submitted while Compacting. Claude Code runs none during
    /// a compaction and reports a cancelled one with no event, so this one
    /// was cancelled; before its `PreCompact`, the prompt only came first.
    pub(super) fn prompt_while_compacting(&mut self, out: &mut Vec<Action>) {
        if self.awaiting.is_some() {
            return;
        }
        if self.active.is_some() {
            self.fail_compaction("cancelled before it ended", out);
        } else {
            self.compaction = None;
            self.go(TurnState::Idle, "compaction cancelled", out);
        }
    }

    /// The due message, unless it is being typed. For whatever makes typing
    /// it later stale: a turn that can take it, a new request, a cancel.
    pub(super) fn take_due_message(&mut self) -> Option<String> {
        if self.typing.is_some() {
            return None;
        }
        self.next_message.take()
    }

    /// The compaction cap timer.
    pub(super) fn on_compact_cap(&mut self, now: Duration, out: &mut Vec<Action>) {
        if self.state == TurnState::Compacting && now >= self.compacting_since + COMPACT_CAP {
            self.fail_compaction("no end after 10 min", out);
        }
    }
}
