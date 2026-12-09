//! Finding the real claude binary: `CLAUDE_AUTOPILOT_CLAUDE`, else the first `claude` on `PATH` that is not this program.
//!
//! Spec: specs/autopilot.md "Real binary and pass-through".

use std::path::{Path, PathBuf};

/// The real claude to run, or why there is none.
pub fn real_claude() -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("CLAUDE_AUTOPILOT_CLAUDE") {
        return Ok(PathBuf::from(p));
    }
    let me = std::env::current_exe().and_then(std::fs::canonicalize).ok();
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|dir| dir.join("claude"))
        .find(|c| is_executable(c) && std::fs::canonicalize(c).ok() != me)
        .ok_or_else(|| {
            "no claude on PATH other than claude-autopilot itself; set CLAUDE_AUTOPILOT_CLAUDE"
                .to_owned()
        })
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}
