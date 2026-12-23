//! The account-move dialog: after a switch the wrapper made, Claude Code's two prompts are read off the screen and answered, or left alone with a failure notice.
//!
//! Spec: specs/autopilot.md "Limits" ("The account-move dialog").

use std::time::Duration;

use super::{Action, Planner, Timer};

/// Output must stop this long before the screen is read: a frame can
/// arrive in pieces.
pub const QUIET: Duration = Duration::from_millis(300);
/// After the dialog is first seen, the held message must be submitted
/// within this long.
pub const DIALOG_CAP: Duration = Duration::from_mins(1);
/// Down presses allowed on the first dialog (its fourth option is the one).
pub const DOWNS_MAX: u8 = 3;
/// Up presses allowed on the second dialog.
pub const UPS_MAX: u8 = 1;

const DOWN: &[u8] = b"\x1b[B";
const UP: &[u8] = b"\x1b[A";
const SELECTED: char = '\u{276f}';

// Matched with every whitespace character removed: a narrow terminal
// wraps rows, and Claude Code pads them.
const FIRST_TITLE: &str = "Thissessionbelongstoanotheraccount";
const FIRST_OPTION: &str = "Continue,anddon'taskagainfor";
const SECOND_TITLE: &str = "Continuethissessionas";
const SECOND_OPTION: &str = "Continue";
const BACK_OPTION: &str = "GoBack";
const FOOTER: &str = "Entertoconfirm";

/// Which dialog the wrapper is answering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// "This session belongs to another account".
    First,
    /// "Continue this session as <B>?", after Enter on the first.
    Second,
    /// Both answered: the held message's `UserPromptSubmit` is due.
    Done,
}

/// Armed after a switch the wrapper made.
#[derive(Debug, Clone)]
pub(super) struct Armed {
    /// The account switched to.
    to: u64,
    step: Step,
    downs: u8,
    ups: u8,
    /// The selected row when the last key was written: the next key waits
    /// until the screen shows it moved.
    pressed_on: Option<String>,
    seen_at: Option<Duration>,
}

/// One dialog on the screen, rows without whitespace.
struct Found {
    /// The dialog's rows, title to footer, joined.
    text: String,
    /// The selected option's first row.
    selected: String,
}

/// The last dialog on the screen whose title row contains `title`, if its
/// footer is drawn and exactly one option is selected.
fn find(rows: &[String], title: &str) -> Option<Found> {
    let squeezed: Vec<String> = rows
        .iter()
        .map(|r| r.chars().filter(|c| !c.is_whitespace()).collect())
        .collect();
    let start = squeezed.iter().rposition(|r| r.contains(title))?;
    let len = squeezed[start..].iter().position(|r| r.contains(FOOTER))?;
    let body = &squeezed[start..=start + len];
    let mut selected = body.iter().filter(|r| r.starts_with(SELECTED));
    let one = selected.next()?;
    if selected.next().is_some() {
        return None;
    }
    Some(Found {
        text: body.concat(),
        selected: one[SELECTED.len_utf8()..].to_owned(),
    })
}

/// Whether `text` has `prefix` followed by `email` ending there.
fn names(text: &str, prefix: &str, email: &str) -> bool {
    let needle = format!("{prefix}{email}");
    text.match_indices(&needle).any(|(i, _)| {
        text[i + needle.len()..]
            .chars()
            .next()
            .is_none_or(|c| !(c.is_alphanumeric() || "._%+-@".contains(c)))
    })
}

impl Planner {
    /// Whether the wrapper wants to hear of session output: only while
    /// armed, so an idle or ordinary session costs nothing.
    #[must_use]
    pub fn reads_screen(&self) -> bool {
        self.dialog.is_some()
    }

    /// Whether the dialog is on the screen. Only armed is no reason to hold
    /// a poweroff back: a session with nothing to submit never meets it.
    pub(super) fn dialog_showing(&self) -> bool {
        self.dialog.as_ref().is_some_and(|a| a.seen_at.is_some())
    }

    /// A wrapper switched to `to`: the next submit may meet the dialog.
    pub(super) fn arm_dialog(&mut self, to: u64) {
        self.dialog = Some(Armed {
            to,
            step: Step::First,
            downs: 0,
            ups: 0,
            pressed_on: None,
            seen_at: None,
        });
    }

    /// Ends the watch; `why` for the log when it was showing.
    pub(super) fn disarm_dialog(&mut self, why: &str, out: &mut Vec<Action>) {
        if let Some(a) = self.dialog.take()
            && a.seen_at.is_some()
        {
            out.push(Action::Log(format!(
                "account-move dialog: no longer answering ({why})"
            )));
        }
    }

    /// Session output arrived: read the screen once it is quiet.
    pub(super) fn on_output(&mut self, now: Duration, out: &mut Vec<Action>) {
        if self.dialog.is_some() {
            out.push(Action::SetTimer(Timer::Screen, now + QUIET));
        }
    }

    /// The quiet timer fired.
    pub(super) fn on_screen_timer(&self, out: &mut Vec<Action>) {
        if self.dialog.is_some() {
            out.push(Action::ReadScreen);
        }
    }

    /// The dialog cap fired.
    pub(super) fn on_dialog_timer(&mut self, now: Duration, out: &mut Vec<Action>) {
        if self
            .dialog
            .as_ref()
            .and_then(|a| a.seen_at)
            .is_some_and(|t| now >= t + DIALOG_CAP)
        {
            self.dialog_failure("the held message was not submitted within 60 s", out);
        }
    }

    fn dialog_failure(&mut self, why: &str, out: &mut Vec<Action>) {
        self.dialog = None;
        self.fail(
            &format!("account-move dialog: {why}; nothing more is typed"),
            out,
        );
    }

    /// The screen's rows, read on [`Action::ReadScreen`].
    pub(super) fn on_screen(&mut self, rows: &[String], now: Duration, out: &mut Vec<Action>) {
        let Some(a) = self.dialog.as_ref() else {
            return;
        };
        let (step, to) = (a.step, a.to);
        let title = match step {
            Step::First => FIRST_TITLE,
            Step::Second => SECOND_TITLE,
            Step::Done => return,
        };
        let Some(found) = find(rows, title) else {
            return;
        };
        if a.pressed_on.as_ref() == Some(&found.selected) {
            // The last key's redraw is not on the screen yet.
            return;
        }
        if a.seen_at.is_none() {
            out.push(Action::Log("account-move dialog shown".into()));
            out.push(Action::SetTimer(Timer::Dialog, now + DIALOG_CAP));
            if let Some(a) = self.dialog.as_mut() {
                a.seen_at = Some(now);
            }
        }
        let Some(new) = self.limits.emails.get(&to).cloned() else {
            self.dialog_failure(&format!("cswap gave no email for account {to}"), out);
            return;
        };
        let matches = match step {
            Step::First => self
                .limits
                .seen
                .iter()
                .filter_map(|n| self.limits.emails.get(n))
                .any(|old| names(&found.text, FIRST_OPTION, &format!("{old}\u{2192}{new}"))),
            _ => names(&found.text, SECOND_TITLE, &new),
        };
        if !matches {
            self.dialog_failure(
                &format!("it does not name this session's accounts and account {to}"),
                out,
            );
            return;
        }
        let Some(a) = self.dialog.as_mut() else {
            return;
        };
        let (key, what): (&[u8], &str) = match step {
            Step::First if found.selected.starts_with(FIRST_OPTION) => {
                a.step = Step::Second;
                (b"\r", "Enter on \"Continue, and don't ask again\"")
            }
            Step::First if a.downs < DOWNS_MAX => {
                a.downs += 1;
                (DOWN, "Down")
            }
            Step::Second if found.selected == SECOND_OPTION => {
                a.step = Step::Done;
                (b"\r", "Enter on \"Continue\"")
            }
            Step::Second if found.selected == BACK_OPTION && a.ups < UPS_MAX => {
                a.ups += 1;
                (UP, "Up")
            }
            _ => {
                self.dialog_failure("the selection did not reach the option to continue", out);
                return;
            }
        };
        a.pressed_on = Some(found.selected);
        out.push(Action::Log(format!("account-move dialog: {what}")));
        out.push(Action::Write(key.to_vec()));
        self.extend_reaction(now, out);
    }
}
