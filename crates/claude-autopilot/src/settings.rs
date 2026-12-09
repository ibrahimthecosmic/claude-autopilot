//! The session's settings file: reads the user's settings sources, writes the wrapper's merged `--settings` into the runtime directory and rewrites the session's arguments.
//!
//! Spec: specs/autopilot.md "Real binary and pass-through", "Hooks and status line (installed through `--settings`)".

use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use claude_autopilot_core::settings::{self, ArgAt, Resolved, StatusLine, Wrapper};
use serde_json::Value;

use crate::log::Log;

/// Environment variable carrying the user's status line command into the
/// session, for `claude-autopilot statusline`.
pub const STATUSLINE_VAR: &str = "CLAUDE_AUTOPILOT_STATUSLINE";

/// What the session runs with.
pub struct Prepared {
    /// The session's arguments: the wrapper's `--settings` first, then the
    /// user's arguments without their own `--settings`.
    pub args: Vec<OsString>,
    /// The user's status line command, if any.
    pub status_line: Option<String>,
    /// The settings file written, removed when the wrapper exits.
    pub file: PathBuf,
}

/// Claude Code's user settings directory: `CLAUDE_CONFIG_DIR`, else
/// `~/.claude`.
fn config_dir() -> Option<PathBuf> {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".claude")))
        .filter(|p| p.is_absolute())
}

/// Reads one settings file: `None` when it does not exist; unreadable or
/// not a JSON object is logged and counts as absent.
fn read_source(path: &Path, log: &mut Log) -> Option<Value> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(e) => {
            log.line(&format!(
                "settings {}: unreadable ({e}); skipped",
                path.display()
            ));
            return None;
        }
    };
    match settings::parse(&text) {
        Ok(v) => Some(v),
        Err(e) => {
            log.line(&format!("settings {}: {e}; skipped", path.display()));
            None
        }
    }
}

/// The user's `--settings` value: inline JSON, or a file (relative to the
/// launch cwd, which the session shares).
fn read_user_flag(value: &OsString) -> Result<Value, String> {
    let text = value.to_string_lossy();
    if settings::is_inline(&text) {
        return settings::parse(&text).map_err(|e| format!("inline: {e}"));
    }
    let path = Path::new(value);
    let body = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    settings::parse(&body).map_err(|e| format!("{}: {e}", path.display()))
}

/// Builds and writes the session's settings file in `dir`. `None` leaves
/// the session's arguments as the user gave them (the reason is logged):
/// Claude Code then reports a bad `--settings` itself, and no hook or
/// status line reaches the wrapper.
pub fn prepare(args: &[OsString], dir: &Path, log: &mut Log) -> Option<Prepared> {
    let lossy: Vec<String> = args
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let at = match settings::find(&lossy) {
        Ok(at) => at,
        Err(e) => {
            log.line(&format!(
                "user --settings: {e}; wrapper settings not installed"
            ));
            return None;
        }
    };
    let user = match at {
        ArgAt::Absent => Ok(None),
        ArgAt::Separate(i) => read_user_flag(&args[i + 1]).map(Some),
        ArgAt::Joined(_) => read_user_flag(&OsString::from(
            at.value(&lossy).expect("find saw the joined form there"),
        ))
        .map(Some),
    };
    let user = match user {
        Ok(u) => u,
        Err(e) => {
            log.line(&format!(
                "user --settings {e}; wrapper settings not installed"
            ));
            return None;
        }
    };
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => {
            log.line(&format!(
                "own path unknown ({e}); wrapper settings not installed"
            ));
            return None;
        }
    };
    let (Some(exe), Some(dir_str)) = (exe.to_str(), dir.to_str()) else {
        log.line("own path or runtime directory is not UTF-8; wrapper settings not installed");
        return None;
    };

    let status = user_status_line(user.as_ref(), log);

    let merged = settings::merged(
        &Wrapper {
            exe,
            runtime_dir: dir_str,
        },
        user,
        status.as_ref(),
    );
    let file = dir.join(format!("{}.settings.json", std::process::id()));
    if let Err(e) = write_private(&file, &merged) {
        log.line(&format!(
            "cannot write {}: {e}; wrapper settings not installed",
            file.display()
        ));
        return None;
    }
    log.line(&format!("wrapper settings {}", file.display()));

    let mut out: Vec<OsString> = vec![settings::FLAG.into(), file.clone().into()];
    let skip = at.span().unwrap_or(0..0);
    out.extend(
        args.iter()
            .enumerate()
            .filter(|(i, _)| !skip.contains(i))
            .map(|(_, a)| a.clone()),
    );
    Some(Prepared {
        args: out,
        status_line: status.map(|s| s.command),
        file,
    })
}

/// The user's status line, from their `--settings` and then the files
/// Claude Code reads (spec "Hooks and status line"); the outcome is logged.
fn user_status_line(user: Option<&Value>, log: &mut Log) -> Option<StatusLine> {
    let cwd = std::env::current_dir().unwrap_or_default();
    let mut labels = vec!["--settings".to_owned()];
    let mut sources = vec![user.cloned()];
    let mut paths = vec![
        cwd.join(".claude/settings.local.json"),
        cwd.join(".claude/settings.json"),
    ];
    paths.extend(config_dir().map(|d| d.join("settings.json")));
    for p in paths {
        sources.push(read_source(&p, log));
        labels.push(p.display().to_string());
    }
    let refs: Vec<Option<&Value>> = sources.iter().map(Option::as_ref).collect();
    match settings::resolve_status_line(&refs) {
        Resolved::Found(i, s) => {
            log.line(&format!("status line from {}", labels[i]));
            Some(s)
        }
        Resolved::Unusable(i) => {
            log.line(&format!(
                "status line in {} is not a command one; none run",
                labels[i]
            ));
            None
        }
        Resolved::None => {
            log.line("status line: none");
            None
        }
    }
}

/// Writes `v` to `path`, mode 0600 (it may hold the user's own settings).
fn write_private(path: &Path, v: &Value) -> io::Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(v.to_string().as_bytes())?;
    f.write_all(b"\n")
}
