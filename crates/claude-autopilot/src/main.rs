//! The `claude-autopilot` binary: runs the real claude, wrapped under a pty or exec'd directly, or one of its client subcommands.
//!
//! Spec: specs/autopilot.md "Real binary and pass-through".

mod accounts;
mod accounts_screen;
mod client;
mod config_file;
mod conn;
mod control;
mod cswap;
mod leader;
mod locate;
mod log;
mod peers;
mod policy_file;
mod pty;
mod relay;
mod request;
mod runtime;
mod settings;
mod term;
mod watch;

use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::process::{Command, ExitCode};

use claude_autopilot_core::launch::{self, Invocation, Launch};

fn main() -> ExitCode {
    if leader::is_leader() {
        return ExitCode::from(leader::run());
    }
    let mut args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let lossy: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let switch = std::env::var("CLAUDE_AUTOPILOT").ok();
    let inv = Invocation {
        args: &lossy,
        stdin_tty: rustix::termios::isatty(rustix::stdio::stdin()),
        stdout_tty: rustix::termios::isatty(rustix::stdio::stdout()),
        switch: switch.as_deref(),
        nested: std::env::var_os(relay::NESTED_MARKER).is_some(),
    };
    let how = launch::decide(&inv);
    // Clients never need the real claude (hooks run where it may not be on
    // `PATH`).
    if how == Launch::Client {
        return ExitCode::from(client::run(&args));
    }
    // The wrapper's own flag: claude would refuse it.
    let allow_poweroff = launch::take_allow_poweroff(&mut args);
    let real = match locate::real_claude() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("claude-autopilot: {e}");
            return ExitCode::from(127);
        }
    };
    match how {
        Launch::Direct | Launch::Client => {
            let err = Command::new(&real).args(&args).exec();
            eprintln!("claude-autopilot: cannot run {}: {err}", real.display());
            ExitCode::from(126)
        }
        Launch::Wrapped => match relay::run(&real, &args, allow_poweroff) {
            Ok(code) => ExitCode::from(code),
            Err(e) => {
                eprintln!("claude-autopilot: {e}");
                ExitCode::from(1)
            }
        },
    }
}
