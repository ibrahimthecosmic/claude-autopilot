//! The runtime directory: where control sockets live; created 0700, and refused when it has another owner or mode.
//!
//! Spec: specs/autopilot.md "Processes and channels".

use std::fs::DirBuilder;
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};

/// `$XDG_RUNTIME_DIR/claude-autopilot`, else `/tmp/claude-autopilot-<uid>`.
#[must_use]
pub fn dir() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) {
        Some(base) if base.is_absolute() => base.join("claude-autopilot"),
        _ => PathBuf::from(format!(
            "/tmp/claude-autopilot-{}",
            rustix::process::getuid().as_raw()
        )),
    }
}

/// Creates `path` (mode 0700) unless it exists, then checks it: a real
/// directory (not a link), owned by this user, mode exactly 0700. Anything
/// else is refused, since another user could then reach or replace the
/// sockets in it.
///
/// # Errors
/// The reason, for the log.
pub fn ensure(path: &Path) -> Result<(), String> {
    match DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(format!("cannot create {}: {e}", path.display())),
    }
    check(path)
}

/// The checks of [`ensure`], on a directory that must exist already: for
/// clients, which never create it.
///
/// # Errors
/// The reason, for the user.
pub fn check(path: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(path)
        .map_err(|e| format!("cannot inspect {}: {e}", path.display()))?;
    let uid = rustix::process::getuid().as_raw();
    if !meta.file_type().is_dir() {
        return Err(format!("{} is not a directory", path.display()));
    }
    if meta.uid() != uid {
        return Err(format!(
            "{} is owned by uid {}, not {uid}",
            path.display(),
            meta.uid()
        ));
    }
    let mode = meta.mode() & 0o7777;
    if mode != 0o700 {
        return Err(format!("{} has mode {mode:o}, not 700", path.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ca-runtime-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("temp dir");
        d
    }

    #[test]
    fn creates_then_accepts_its_own() {
        let d = scratch("own").join("claude-autopilot");
        ensure(&d).expect("created");
        assert_eq!(
            std::fs::metadata(&d).expect("exists").permissions().mode() & 0o777,
            0o700
        );
        ensure(&d).expect("accepted again");
    }

    #[test]
    fn refuses_another_mode_and_a_link() {
        let base = scratch("mode");
        let d = base.join("claude-autopilot");
        std::fs::create_dir(&d).expect("dir");
        std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        assert!(ensure(&d).expect_err("refused").contains("mode 755"));

        let link = base.join("link");
        std::os::unix::fs::symlink(&d, &link).expect("symlink");
        assert!(
            ensure(&link)
                .expect_err("refused")
                .contains("not a directory")
        );
    }
}
