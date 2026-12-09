//! The user's configuration directory, and the configuration read from the environment, its `config` file and the project's `.claude/aw/config`.
//!
//! Spec: specs/autopilot.md "Configuration".

use std::io;
use std::path::{Path, PathBuf};

use claude_autopilot_core::config::{self, Config};

use crate::log::Log;

/// `$XDG_CONFIG_HOME/claude-autopilot` (`~/.config` when unset or empty).
#[must_use]
pub fn config_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .filter(|d| !d.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .map(|d| d.join("claude-autopilot"))
}

/// The configuration from the environment, the user's config file and
/// the project's `.claude/aw/config` under `cwd`, and the lines that say
/// where each value came from.
pub fn read(cwd: &Path) -> (Config, Vec<String>) {
    let user_path = config_dir().map(|d| d.join("config"));
    let mut lines = Vec::new();
    let mut read = |path: Option<PathBuf>| -> Option<String> {
        let path = path?;
        match std::fs::read_to_string(&path) {
            Ok(text) => Some(text),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => {
                lines.push(format!("config {} unreadable: {e}", path.display()));
                None
            }
        }
    };
    let user = read(user_path);
    let aw = read(Some(cwd.join(".claude/aw/config")));
    let env = |k: &str| std::env::var(k).ok();
    let (cfg, more) = config::read(&config::Sources {
        env: Some(&env),
        user_file: user.as_deref(),
        aw_file: aw.as_deref(),
    });
    lines.extend(more);
    (cfg, lines)
}

/// [`read`], each line logged.
pub fn load(cwd: &Path, log: &mut Log) -> Config {
    let (cfg, lines) = read(cwd);
    for l in lines {
        log.line(&l);
    }
    cfg
}
