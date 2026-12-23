//! Notices for Claude and what each hook prints: the agent guide, pending notices as context, a `Stop` blocked with one.
//!
//! Spec: specs/autopilot.md "Notices (wrapper → Claude)", "Hooks and status line".

use std::fmt::Write as _;
use std::time::Duration;

use serde_json::json;

use super::{Action, Planner, TurnState};
use crate::hook::{Hook, HookKind, Source};
use crate::protocol::Reply;
use crate::snapshot::Snapshot;

/// The shortest gap between two deliveries of one notice.
pub const NOTICE_GAP: Duration = Duration::from_mins(2);
/// How many times a notice that asks for something is delivered at most.
pub const NOTICE_MAX: u8 = 3;

/// What `SessionStart` prints, every time, for a session whose poweroff is
/// `allowed` or not.
#[must_use]
pub fn agent_guide(allowed: bool) -> String {
    let poweroff = if allowed {
        "Poweroff is allowed in this session: if the user asked for it, run `claude-autopilot \
         request poweroff` once the work is done, and the machine powers off after your last \
         turn."
    } else {
        "Poweroff is not allowed in this session."
    };
    format!(
        "This session runs under claude-autopilot, which types for you when nobody is at the \
         keyboard. To compact: write your handoff, then run `claude-autopilot request compact \
         --file <instructions>` (or the instructions on stdin, at most 10,000 characters); the \
         wrapper types /compact, hands Claude Code your instructions, then types a continue \
         message. To wait for a long process with a small context, add `--then wait` and \
         `--wait-pid <pid>` or `--wait-file <path>`. {poweroff} `claude-autopilot status` shows \
         the wrapper's state."
    )
}

/// Which notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// The context passed `HANDOFF_AT`.
    Context,
    /// A usage window passed `QUOTA_WARN_AT`.
    Quota,
    /// Another session is about to switch the account.
    Switch,
    /// Something the wrapper did failed.
    Failure,
}

/// A notice waiting for delivery.
#[derive(Debug, Clone)]
pub(super) struct Notice {
    pub(super) kind: Kind,
    pub(super) text: String,
    delivered: u8,
    last: Option<Duration>,
}

impl Notice {
    pub(super) fn new(kind: Kind, text: String) -> Self {
        Notice {
            kind,
            text,
            delivered: 0,
            last: None,
        }
    }

    fn cap(&self) -> u8 {
        match self.kind {
            Kind::Context | Kind::Quota => NOTICE_MAX,
            // A failure asks for nothing: once is enough.
            Kind::Failure | Kind::Switch => 1,
        }
    }

    fn due(&self, now: Duration) -> bool {
        self.delivered < self.cap()
            && self
                .last
                .is_none_or(|l| now.saturating_sub(l) >= NOTICE_GAP)
    }
}

fn thousands(n: u64) -> String {
    format!("{}k", n / 1000)
}

impl Planner {
    /// Raises, re-raises or clears the context notice from a snapshot.
    pub(super) fn check_context(&mut self, s: &Snapshot, out: &mut Vec<Action>) {
        let (Some(&tokens), Some(&window)) =
            (s.context_tokens.known(), s.context_window_size.known())
        else {
            return;
        };
        let Some(threshold) = self
            .config
            .handoff_at
            .tokens(self.config.context_window, window)
        else {
            return;
        };
        if tokens < threshold {
            if self.context_step.take().is_some() {
                self.clear_notice(Kind::Context, "the context is below the threshold", out);
            }
            return;
        }
        let step = (tokens - threshold) / (window / 10).max(1);
        if self.context_step.is_some_and(|s| s >= step) {
            return;
        }
        self.context_step = Some(step);
        let text = format!(
            "Autopilot: the context is at {} tokens ({}% of the window), past the handoff \
             threshold ({}). Stop starting new work; finish or park the current step, write the \
             handoff, then run claude-autopilot request compact --file <instructions>.",
            thousands(tokens),
            tokens.saturating_mul(100) / window.max(1),
            thousands(threshold)
        );
        out.push(Action::Log(format!("notice raised: {text}")));
        self.notices.retain(|n| n.kind != Kind::Context);
        self.notices.push(Notice::new(Kind::Context, text));
    }

    /// Drops the notice of `kind`, logged.
    pub(super) fn clear_notice(&mut self, kind: Kind, why: &str, out: &mut Vec<Action>) {
        let before = self.notices.len();
        self.notices.retain(|n| n.kind != kind);
        if self.notices.len() != before {
            out.push(Action::Log(format!("notice cleared: {why}")));
        }
    }

    /// Notices are held while a compaction is asked for or running.
    fn held(&self) -> bool {
        self.pending.is_some() || self.active.is_some() || self.state == TurnState::Compacting
    }

    /// The notices due now, joined, counted as delivered.
    fn deliver(&mut self, now: Duration, out: &mut Vec<Action>) -> Option<String> {
        if self.held() {
            return None;
        }
        let mut texts = Vec::new();
        for n in &mut self.notices {
            if n.due(now) {
                n.delivered += 1;
                n.last = Some(now);
                texts.push(n.text.clone());
            }
        }
        self.notices
            .retain(|n| n.kind != Kind::Failure || n.delivered < n.cap());
        if texts.is_empty() {
            return None;
        }
        let text = texts.join("\n\n");
        out.push(Action::Log(format!("notice delivered: {text}")));
        Some(text)
    }

    /// Whether this `Stop` is blocked with the due notices (the turn goes
    /// on, so the state stays Busy).
    pub(super) fn block_stop(
        &mut self,
        stop_hook_active: bool,
        now: Duration,
        out: &mut Vec<Action>,
    ) -> bool {
        if stop_hook_active {
            return false;
        }
        let Some(text) = self.deliver(now, out) else {
            return false;
        };
        let v = json!({"decision": "block", "reason": text});
        out.push(Action::Reply(Reply::Print(v.to_string())));
        true
    }

    /// What `SessionStart`, `UserPromptSubmit` and `PostToolUse` of the main
    /// thread print.
    pub(super) fn hook_output(&mut self, h: &Hook, now: Duration, out: &mut Vec<Action>) {
        match &h.kind {
            HookKind::SessionStart { source } => {
                let mut text = agent_guide(self.config.poweroff);
                if *source == Source::Compact
                    && let Some(handoff) = self.handoff_line.take()
                {
                    let _ = write!(text, "\n\nCompacted by autopilot; read {handoff} first.");
                }
                out.push(Action::Reply(Reply::Print(text)));
            }
            HookKind::UserPromptSubmit { .. } | HookKind::PostToolUse => {
                let mut texts = Vec::new();
                // Held for a switch, it stays due: a request drops it, and
                // without one the task goes on after the switch.
                if !self.held_for_switch()
                    && let Some(m) = self.take_due_message()
                {
                    out.push(Action::Log(format!(
                        "a turn is running: given to it as context, not typed: {m}"
                    )));
                    let first = if matches!(h.kind, HookKind::PostToolUse) {
                        "This came during your turn: finish what you are doing first."
                    } else {
                        "If the user's message asks for something else, that comes first."
                    };
                    texts.push(format!("{m} {first}"));
                }
                texts.extend(self.deliver(now, out));
                if !texts.is_empty() {
                    let text = texts.join("\n\n");
                    let v = json!({"hookSpecificOutput": {
                        "hookEventName": h.kind.name(),
                        "additionalContext": text,
                    }});
                    out.push(Action::Reply(Reply::Print(v.to_string())));
                }
            }
            _ => {}
        }
    }
}
