//! `claude-autopilot accounts`: the account policy shown with cswap's accounts, as a list (`--list`) or on the full-screen editor.
//!
//! Spec: specs/accounts.md "The accounts screen".

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use claude_autopilot_core::accounts_view::{self, Defaults};
use claude_autopilot_core::cswap::{self, List};
use claude_autopilot_core::policy::{Policy, PolicyRead, Threshold};

use crate::config_file;
use crate::policy_file;

/// How long `cswap list` may take (it fetches every account's usage).
const LIST_TIME: Duration = Duration::from_mins(1);
/// The most output read from `cswap list`.
const LIST_MAX: u64 = 1024 * 1024;

/// Runs `accounts [--list]`; the exit status.
pub fn run(args: &[String]) -> u8 {
    match args {
        [flag] if flag == "--list" => list(),
        [] => {
            if !(rustix::termios::isatty(rustix::stdio::stdin())
                && rustix::termios::isatty(rustix::stdio::stdout()))
            {
                eprintln!("claude-autopilot accounts: the screen needs a terminal; use --list");
                return 2;
            }
            crate::accounts_screen::run(&Context::load())
        }
        _ => {
            eprintln!("usage: claude-autopilot accounts [--list]");
            2
        }
    }
}

/// What both views start from.
pub struct Context {
    /// The policy file's path; `None` without a home.
    pub path: Option<PathBuf>,
    /// The cswap binary.
    pub cswap: String,
    /// The configuration's threshold (`QUOTA_WARN_AT`,
    /// `QUOTA_WEEKLY_WARN_AT`).
    pub base: Threshold,
    /// Where it came from: `QUOTA_WARN_AT, environment`, … or `built-in`.
    pub base_source: String,
}

impl Context {
    /// The configuration (quietly: no log) and the policy file's path.
    pub fn load() -> Self {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let (cfg, _lines) = config_file::read(&cwd);
        let file = config_file::config_dir()
            .map(|d| d.join("config"))
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_default();
        let sources: Vec<String> = ["QUOTA_WARN_AT", "QUOTA_WEEKLY_WARN_AT"]
            .into_iter()
            .filter_map(|key| {
                let prefix = format!("{key}=");
                if std::env::var_os(key).is_some() {
                    Some(format!("{key}, environment"))
                } else if file.lines().any(|l| l.trim_start().starts_with(&prefix)) {
                    Some(format!("{key}, config file"))
                } else {
                    None
                }
            })
            .collect();
        let base_source = if sources.is_empty() {
            "built-in".to_owned()
        } else {
            sources.join("; ")
        };
        Context {
            path: policy_file::path(),
            cswap: cfg.cswap.clone(),
            base: cfg.threshold(),
            base_source,
        }
    }

    /// Reads the policy file: the policy (empty when missing or rejected)
    /// and a line about its state; the bool says it was rejected.
    pub fn policy(&self) -> (Policy, String, bool) {
        let Some(path) = &self.path else {
            return (
                Policy::default(),
                "policy file: none (no HOME or XDG_CONFIG_HOME)".to_owned(),
                false,
            );
        };
        match policy_file::read(path) {
            PolicyRead::Missing => (
                Policy::default(),
                format!("policy file {}: none", path.display()),
                false,
            ),
            PolicyRead::Valid(p) => (p, format!("policy file {}: valid", path.display()), false),
            PolicyRead::Rejected(why) => (
                Policy::default(),
                format!("policy file {}: rejected: {why}", path.display()),
                true,
            ),
        }
    }
}

/// `accounts --list`: exit 1 when cswap failed or the file is invalid.
fn list() -> u8 {
    let ctx = Context::load();
    let (policy, state, rejected) = ctx.policy();
    let mut notes = vec![state];
    let listed = cswap_list(&ctx.cswap);
    if let Err(e) = &listed {
        notes.push(format!("cswap list failed: {e}"));
    }
    let defaults = Defaults::of(&policy);
    let default = defaults.resolve(ctx.base);
    notes.push(defaults.text(ctx.base, &ctx.base_source));
    let rows = accounts_view::rows(&policy, listed.as_ref().ok());
    print!(
        "{}",
        accounts_view::list_text(&rows, default, unix_now(), &notes)
    );
    u8::from(rejected || listed.is_err())
}

/// Now, Unix seconds.
pub fn unix_now() -> i64 {
    rustix::time::clock_gettime(rustix::time::ClockId::Realtime).tv_sec
}

/// Runs `cswap list --json` with its time and output bounds.
pub fn cswap_list(bin: &str) -> Result<List, String> {
    let text = run_bounded(Path::new(bin), &["list", "--json"])?;
    cswap::read_list(&text)
}

fn run_bounded(bin: &Path, args: &[&str]) -> Result<String, String> {
    let mut child = Command::new(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot run {}: {e}", bin.display()))?;
    let out = child.stdout.take().expect("stdout was piped");
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let r = out.take(LIST_MAX + 1).read_to_end(&mut buf);
        r.map(|_| buf)
    });
    let deadline = Instant::now() + LIST_TIME;
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("no answer within {} s", LIST_TIME.as_secs()));
            }
            Err(e) => return Err(format!("wait: {e}")),
        }
    };
    let buf = reader
        .join()
        .map_err(|_| "the output reader panicked".to_owned())?
        .map_err(|e| format!("read: {e}"))?;
    if !status.success() {
        return Err(format!("exit {status}"));
    }
    if buf.len() as u64 > LIST_MAX {
        return Err("more than 1 MiB of output".to_owned());
    }
    String::from_utf8(buf).map_err(|_| "output is not UTF-8".to_owned())
}
