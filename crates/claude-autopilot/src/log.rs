//! The log: one file per wrapper, one timestamped line per event and action, written before the action is taken (I3).
//!
//! Spec: specs/autopilot.md "Processes and channels".

use std::fs::{DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use claude_autopilot_core::utc;

/// An open log file.
pub struct Log {
    file: File,
    path: PathBuf,
    broken: bool,
}

/// `$XDG_STATE_HOME/claude-autopilot`, else `~/.local/state/claude-autopilot`.
fn dir() -> io::Result<PathBuf> {
    if let Some(base) = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from)
        && base.is_absolute()
    {
        return Ok(base.join("claude-autopilot"));
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|h| h.is_absolute())
        .ok_or_else(|| io::Error::other("neither XDG_STATE_HOME nor HOME is set"))?;
    Ok(home.join(".local/state/claude-autopilot"))
}

/// Seconds and milliseconds since the epoch, by the wall clock.
pub fn wall_now() -> (i64, u32) {
    let d = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    (
        i64::try_from(d.as_secs()).unwrap_or(i64::MAX),
        d.subsec_millis(),
    )
}

impl Log {
    /// Creates `<dir>/<UTC start>-<pid>.log` (mode 0600, its directory 0700).
    ///
    /// # Errors
    /// No state directory, or the file cannot be created.
    pub fn open() -> io::Result<Self> {
        let dir = dir()?;
        DirBuilder::new().recursive(true).mode(0o700).create(&dir)?;
        let name = format!("{}-{}.log", utc::compact(wall_now().0), std::process::id());
        let path = dir.join(name);
        let file = OpenOptions::new()
            .append(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        Ok(Log {
            file,
            path,
            broken: false,
        })
    }

    /// The log file's path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether every line so far was written. Once one fails, the wrapper
    /// takes no further action (I3: an action is logged first).
    pub fn ok(&self) -> bool {
        !self.broken
    }

    /// Writes one line, its control characters replaced by spaces (event
    /// fields come from untrusted JSON and must not forge lines).
    pub fn line(&mut self, text: &str) {
        let (secs, millis) = wall_now();
        let clean: String = text
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let line = format!("{} {clean}\n", utc::timestamp(secs, millis));
        if self.file.write_all(line.as_bytes()).is_err() {
            self.broken = true;
        }
    }
}
