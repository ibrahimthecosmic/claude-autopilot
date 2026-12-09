//! The user's terminal: raw mode for the session, restored on every exit path, and its window size.
//!
//! Spec: specs/autopilot.md "Real binary and pass-through".

use std::io;
use std::os::fd::BorrowedFd;

use rustix::termios::{self, OptionalActions, Termios, Winsize};

/// Raw mode on standard input while alive; the saved settings come back on
/// drop, which runs on return and on panic unwinding.
pub struct RawMode {
    saved: Termios,
}

impl RawMode {
    /// Puts standard input into raw mode: every key, Ctrl-C included, goes
    /// to the session as a byte, and the session's own terminal decides.
    pub fn enter() -> io::Result<Self> {
        let fd = stdin();
        let saved = termios::tcgetattr(fd)?;
        let mut raw = saved.clone();
        raw.make_raw();
        // Drain, not Flush: keys typed before this (ahead of the session's
        // start, or just after `fg`) belong to the session.
        termios::tcsetattr(fd, OptionalActions::Drain, &raw)?;
        Ok(Self { saved })
    }
}

impl Drop for RawMode {
    fn drop(&mut self) {
        // Flush: raw input still unread (a terminal's reply to the session's
        // query) would otherwise reach the shell as typed text. Nothing
        // useful to do if this fails: the process is ending or stopping.
        let _ = termios::tcsetattr(stdin(), OptionalActions::Flush, &self.saved);
    }
}

/// The user's terminal size, if standard input is a terminal.
pub fn size() -> Option<Winsize> {
    termios::tcgetwinsize(stdin()).ok()
}

fn stdin() -> BorrowedFd<'static> {
    rustix::stdio::stdin()
}
