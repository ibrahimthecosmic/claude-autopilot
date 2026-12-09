//! The session leader: the process the wrapper starts on the pty, which runs the real claude in a foreground process group of its own so that Ctrl-Z stops it.
//!
//! A process group whose parent is in another session is orphaned, and
//! Linux discards SIGTSTP for it: the wrapper's direct child could never be
//! suspended. The leader is claude's parent inside the pty's session, so
//! claude's group is not orphaned. When claude stops, the leader stops
//! itself (SIGSTOP works on any group), the wrapper sees that and suspends,
//! and on resume each continues the one below it.
//!
//! Spec: specs/autopilot.md "Real binary and pass-through".

use std::ffi::OsString;
use std::io::Read;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::Command;

use rustix::event::{PollFd, PollFlags};
use rustix::process::{Pid, Signal, WaitOptions};

use crate::relay;

/// The `argv[0]` the wrapper gives this binary to run it as the leader. An
/// argument would collide with claude's own (`claude <prompt>`); a name in
/// `argv[0]` cannot come from a user's command line.
pub const ARG0: &str = "claude-autopilot-leader";

/// The signals the leader handles: the child's state, and those the
/// wrapper forwards to the session.
const SIGNALS: [i32; 4] = [
    signal_hook::consts::SIGCHLD,
    signal_hook::consts::SIGHUP,
    signal_hook::consts::SIGTERM,
    signal_hook::consts::SIGINT,
];

/// Whether this process was started as the leader.
pub fn is_leader() -> bool {
    std::env::args_os().next().is_some_and(|a| a == ARG0)
}

/// Runs `argv[1]` with the rest as its arguments until it exits; the exit
/// status to report, as the wrapper reports a session's (`relay::exit_code`).
pub fn run() -> u8 {
    let mut args = std::env::args_os().skip(1);
    let Some(program) = args.next() else {
        eprintln!("claude-autopilot: the leader needs a program");
        return 127;
    };
    let rest: Vec<OsString> = args.collect();
    match lead(&program, &rest) {
        Ok(code) => code,
        Err(e) => {
            eprintln!(
                "claude-autopilot: cannot run {}: {e}",
                program.to_string_lossy()
            );
            126
        }
    }
}

fn lead(program: &OsString, args: &[OsString]) -> std::io::Result<u8> {
    let mut pipes = Vec::with_capacity(SIGNALS.len());
    for sig in SIGNALS {
        let (rx, tx) = UnixStream::pair()?;
        rx.set_nonblocking(true)?;
        tx.set_nonblocking(true)?;
        signal_hook::low_level::pipe::register(sig, tx)?;
        pipes.push((sig, rx));
    }
    let child = Command::new(program).args(args).process_group(0).spawn()?;
    let pid = Pid::from_child(&child);
    // The leader's own group holds the terminal until here (TIOCSCTTY gave
    // it), so this call needs no SIGTTOU handling. Claude may touch the
    // terminal before it lands; it then stops with SIGTTIN or SIGTTOU, and
    // `reap` only continues it, the terminal being its group's by then.
    let _ = rustix::termios::tcsetpgrp(rustix::stdio::stdin(), pid);
    loop {
        let mut fds: Vec<PollFd<'_>> = pipes
            .iter()
            .map(|(_, rx)| PollFd::new(rx, PollFlags::IN))
            .collect();
        match rustix::event::poll(&mut fds, None) {
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            Err(e) => return Err(e.into()),
        }
        let ready: Vec<bool> = fds.iter().map(|f| !f.revents().is_empty()).collect();
        drop(fds);
        for (i, (sig, rx)) in pipes.iter().enumerate() {
            if !ready[i] {
                continue;
            }
            drain(rx);
            if *sig == signal_hook::consts::SIGCHLD {
                if let Some(code) = reap(pid)? {
                    return Ok(code);
                }
            } else {
                let s = Signal::from_named_raw(*sig).unwrap_or(Signal::TERM);
                let _ = rustix::process::kill_process(pid, s);
            }
        }
    }
}

/// Handles a `SIGCHLD`: claude exited (its status), or stopped.
fn reap(pid: Pid) -> std::io::Result<Option<u8>> {
    loop {
        let Some((_, st)) =
            rustix::process::waitpid(Some(pid), WaitOptions::NOHANG | WaitOptions::UNTRACED)?
        else {
            return Ok(None);
        };
        if let Some(sig) = st.stopping_signal() {
            // SIGTTIN and SIGTTOU are no suspend: claude touched the
            // terminal before it was foreground.
            if sig != Signal::TTIN.as_raw() && sig != Signal::TTOU.as_raw() {
                // Returns once the wrapper continues this process.
                let _ = rustix::process::kill_process(rustix::process::getpid(), Signal::STOP);
            }
            let _ = rustix::process::kill_process_group(pid, Signal::CONT);
            continue;
        }
        if let Some(code) = relay::exit_code(st) {
            return Ok(Some(code));
        }
    }
}

fn drain(rx: &UnixStream) {
    let mut sink = [0u8; 64];
    while matches!((&*rx).read(&mut sink), Ok(n) if n > 0) {}
}
