//! The `request` client: Claude's `claude-autopilot request compact|cancel|poweroff`, sent to the session's wrapper, with a pidfd for `--wait-pid`.
//!
//! Exits 0 accepted, 1 rejected, 2 not under autopilot (or a usage
//! error), 3 the wrapper cannot be reached.
//! Spec: specs/autopilot.md "Requests (Claude → wrapper)".

use std::fs;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::time::Instant;

use claude_autopilot_core::protocol::{self, MAX_LINE, Reply, Request};
use claude_autopilot_core::request::{self as rules, Command, DEFAULT_HANDOFF, InstructionsFrom};
use rustix::process::{Pid, PidfdFlags};

use crate::client::{self, DEADLINE};

/// Runs `request <args…>`; the exit status.
pub fn run(args: &[String]) -> u8 {
    let Some(sock) = client::session_sock() else {
        eprintln!("claude-autopilot request: not running under claude-autopilot");
        return 2;
    };
    let cwd = match std::env::current_dir() {
        Ok(d) => d.to_string_lossy().into_owned(),
        Err(e) => return reject(&format!("no working directory: {e}")),
    };
    let cmd = match rules::parse(args, &cwd, client::stdin_is_tty()) {
        Ok(c) => c,
        Err(e) => {
            eprintln!(
                "claude-autopilot request: {e}\n\
                 usage: claude-autopilot request compact [--then continue|wait|stop] [--wait-pid N] \
                 [--wait-file PATH] [--timeout DUR] [--handoff PATH] (--file F | stdin)\n       \
                 claude-autopilot request cancel\n       \
                 claude-autopilot request poweroff"
            );
            return 2;
        }
    };
    let (request, pidfd) = match cmd {
        Command::Cancel => (Request::Cancel, None),
        Command::Poweroff => (Request::Poweroff, None),
        Command::Compact(args) => {
            let instructions = match &args.from {
                InstructionsFrom::File(f) => match fs::read_to_string(f) {
                    Ok(t) => t,
                    Err(e) => return reject(&format!("cannot read {f}: {e}")),
                },
                InstructionsFrom::Stdin => match std::io::read_to_string(std::io::stdin()) {
                    Ok(t) => t,
                    Err(e) => {
                        return reject(&format!("cannot read the instructions on stdin: {e}"));
                    }
                },
            };
            let pidfd = match args.wait_pid.map(open_pidfd).transpose() {
                Ok(fd) => fd,
                Err(why) => return reject(&why),
            };
            if let Some(f) = &args.wait_file
                && let Err(why) = parent_exists(f)
            {
                return reject(&why);
            }
            let found = rules::absolute(&cwd, DEFAULT_HANDOFF);
            let handoff = Path::new(&found).is_file().then_some(found);
            let c = args.into_compact(instructions, handoff);
            if let Err(why) = c.check() {
                return reject(&why);
            }
            (Request::Compact(c), pidfd)
        }
    };
    let line = protocol::request_line(&request);
    if line.len() > MAX_LINE {
        return reject("the request is too long for one message");
    }
    match client::finish(
        &client::start_with_fd(sock.clone(), line, pidfd),
        Instant::now() + DEADLINE,
    ) {
        Ok(Reply::Accepted(m)) => {
            println!("{m}");
            0
        }
        Ok(Reply::Error(e)) => reject(&e),
        Ok(other) => {
            eprintln!("claude-autopilot request: unexpected reply {other:?}");
            3
        }
        Err(e) => {
            eprintln!("claude-autopilot request: {}: {e}", sock.display());
            3
        }
    }
}

fn reject(why: &str) -> u8 {
    eprintln!("claude-autopilot request: rejected: {why}");
    1
}

/// A pidfd for `pid`, taken now so that pid reuse cannot fool the wait.
fn open_pidfd(pid: i32) -> Result<OwnedFd, String> {
    let p = Pid::from_raw(pid).ok_or_else(|| format!("{pid} is not a process id"))?;
    rustix::process::pidfd_open(p, PidfdFlags::empty()).map_err(|e| match e {
        rustix::io::Errno::SRCH => format!("pid {pid} is not running"),
        e => format!("cannot watch pid {pid}: {e}"),
    })
}

/// A wait file's directory must exist: that is what is watched.
pub fn parent_exists(path: &str) -> Result<(), String> {
    match Path::new(path).parent() {
        Some(dir) if dir.is_dir() => Ok(()),
        _ => Err(format!("the directory of {path} does not exist")),
    }
}
