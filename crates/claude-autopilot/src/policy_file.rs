//! The policy file on disk: its path, reading it (bounded), and an inotify watch that follows its directory into existence and out again.
//!
//! The watch is one descriptor polled with the rest, so an unchanged file
//! costs nothing (I6).
//! Spec: specs/accounts.md "The policy file", "Reading it in the wrapper".

use std::io::{self, Read};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};

use claude_autopilot_core::policy::{MAX_BYTES, Policy, PolicyRead};
use rustix::fs::inotify::{self, ReadFlags, WatchFlags};

/// The file's name in its directory.
const NAME: &str = "accounts";

/// The policy file's path.
#[must_use]
pub fn path() -> Option<PathBuf> {
    crate::config_file::config_dir().map(|d| d.join(NAME))
}

/// Reads the policy file: missing, valid, or rejected with the reason.
#[must_use]
pub fn read(path: &Path) -> PolicyRead {
    match read_bytes(path) {
        Ok(None) => PolicyRead::Missing,
        Ok(Some(bytes)) => match Policy::read(&bytes) {
            Ok(p) => PolicyRead::Valid(p),
            Err(e) => PolicyRead::Rejected(e.to_string()),
        },
        Err(e) => PolicyRead::Rejected(format!("unreadable: {e}")),
    }
}

/// The file's bytes, at most one past [`MAX_BYTES`] (enough to reject it);
/// `None` when it does not exist.
fn read_bytes(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let f = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut bytes = Vec::new();
    f.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

/// Where the watch is.
enum Target {
    /// The file's directory: events about the file.
    Dir(i32),
    /// An existing ancestor of the missing directory: waiting for the next
    /// level to appear.
    Ancestor(PathBuf, i32),
    /// No watch could be set.
    None,
}

/// An inotify watch on the policy file's directory.
pub struct PolicyWatch {
    file: PathBuf,
    fd: OwnedFd,
    target: Target,
}

impl PolicyWatch {
    /// Watches `file`'s directory, or its nearest existing ancestor.
    ///
    /// # Errors
    /// No inotify instance (the limit of instances reached).
    pub fn new(file: &Path) -> Result<Self, String> {
        let fd = inotify::init(inotify::CreateFlags::NONBLOCK | inotify::CreateFlags::CLOEXEC)
            .map_err(|e| format!("inotify: {e}"))?;
        let mut w = PolicyWatch {
            file: file.to_path_buf(),
            fd,
            target: Target::None,
        };
        w.arm()?;
        Ok(w)
    }

    /// What is watched, for the log.
    #[must_use]
    pub fn describe(&self) -> String {
        match &self.target {
            Target::Dir(_) => format!("watching {}", self.dir().display()),
            Target::Ancestor(a, _) => format!(
                "{} does not exist yet; watching {}",
                self.dir().display(),
                a.display()
            ),
            Target::None => "not watched".to_owned(),
        }
    }

    fn dir(&self) -> &Path {
        self.file.parent().unwrap_or_else(|| Path::new("/"))
    }

    /// Sets the watch on the directory if it exists, else on its nearest
    /// existing ancestor.
    fn arm(&mut self) -> Result<(), String> {
        match std::mem::replace(&mut self.target, Target::None) {
            Target::Dir(wd) | Target::Ancestor(_, wd) => {
                // Gone already when the directory was removed: no matter.
                let _ = inotify::remove_watch(&self.fd, wd);
            }
            Target::None => {}
        }
        let dir = self.dir().to_path_buf();
        if dir.is_dir() {
            let flags = WatchFlags::CLOSE_WRITE
                | WatchFlags::MOVED_TO
                | WatchFlags::MOVED_FROM
                | WatchFlags::DELETE
                | WatchFlags::DELETE_SELF
                | WatchFlags::MOVE_SELF
                | WatchFlags::ONLYDIR;
            let wd = inotify::add_watch(&self.fd, dir.as_os_str(), flags)
                .map_err(|e| format!("cannot watch {}: {e}", dir.display()))?;
            self.target = Target::Dir(wd);
            return Ok(());
        }
        let mut a = dir.as_path();
        while !a.is_dir() {
            a = a.parent().unwrap_or_else(|| Path::new("/"));
            if a == Path::new("/") {
                break;
            }
        }
        let flags = WatchFlags::CREATE
            | WatchFlags::MOVED_TO
            | WatchFlags::DELETE_SELF
            | WatchFlags::MOVE_SELF
            | WatchFlags::ONLYDIR;
        let wd = inotify::add_watch(&self.fd, a.as_os_str(), flags)
            .map_err(|e| format!("cannot watch {}: {e}", a.display()))?;
        self.target = Target::Ancestor(a.to_path_buf(), wd);
        Ok(())
    }

    /// The descriptor to poll.
    #[must_use]
    pub fn poll_fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }

    /// Reads the queued events: whether the file may have changed (the
    /// caller reads it again and compares). A failed re-arm is returned
    /// for the log; the file is still read again.
    pub fn on_ready(&mut self) -> (bool, Option<String>) {
        let mut changed = false;
        let mut rearm = false;
        let mut buf = [MaybeUninit::<u8>::uninit(); 4096];
        let mut r = inotify::Reader::new(&self.fd, &mut buf);
        while let Ok(e) = r.next() {
            let flags = e.events();
            if flags.intersects(ReadFlags::DELETE_SELF | ReadFlags::MOVE_SELF | ReadFlags::IGNORED)
            {
                // The watched directory went away: follow it from above.
                rearm = true;
                changed = true;
                continue;
            }
            let ours = e
                .file_name()
                .is_some_and(|n| n.to_bytes() == NAME.as_bytes());
            match &self.target {
                Target::Dir(_) => {
                    if ours {
                        changed = true;
                    }
                }
                Target::Ancestor(..) => {
                    // A level below the ancestor appeared: move down.
                    rearm = true;
                    changed = true;
                }
                Target::None => {}
            }
        }
        let err = if rearm { self.arm().err() } else { None };
        (changed, err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ca-policy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("temp dir");
        d
    }

    fn ready(w: &PolicyWatch) -> bool {
        let mut pfds = [rustix::event::PollFd::new(
            &w.fd,
            rustix::event::PollFlags::IN,
        )];
        let t = rustix::event::Timespec {
            tv_sec: 0,
            tv_nsec: 200_000_000,
        };
        rustix::event::poll(&mut pfds, Some(&t)).expect("poll") > 0
    }

    /// Polls and reads: whether the watch reports a change.
    fn changed(w: &mut PolicyWatch) -> bool {
        ready(w) && {
            let (c, err) = w.on_ready();
            assert_eq!(err, None);
            c
        }
    }

    #[test]
    fn reads_missing_valid_rejected_and_too_large() {
        let d = scratch("read");
        let f = d.join(NAME);
        assert_eq!(read(&f), PolicyRead::Missing);
        std::fs::write(&f, "a@x ranked\n").expect("write");
        assert!(matches!(read(&f), PolicyRead::Valid(_)));
        std::fs::write(&f, "nonsense\n").expect("write");
        assert!(matches!(read(&f), PolicyRead::Rejected(r) if r.starts_with("line 1")));
        std::fs::write(&f, vec![b'#'; MAX_BYTES + 10]).expect("write");
        assert!(matches!(read(&f), PolicyRead::Rejected(r) if r.contains("over")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_watch_sees_writes_renames_and_deletes_of_the_file_only() {
        let d = scratch("watch");
        let f = d.join(NAME);
        let mut w = PolicyWatch::new(&f).expect("watch");
        assert!(w.describe().starts_with("watching"));
        std::fs::write(d.join("other"), "x").expect("other");
        assert!(!changed(&mut w), "another file is not a change");
        std::fs::write(d.join(".accounts.tmp"), "a@x ranked\n").expect("tmp");
        std::fs::rename(d.join(".accounts.tmp"), &f).expect("rename");
        assert!(changed(&mut w), "renamed into place");
        std::fs::write(&f, "a@x off\n").expect("in place");
        assert!(changed(&mut w), "written in place");
        std::fs::remove_file(&f).expect("delete");
        assert!(changed(&mut w), "deleted");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_watch_follows_the_directory_into_existence_and_out() {
        let base = scratch("follow");
        let f = base.join("xdg/claude-autopilot").join(NAME);
        let mut w = PolicyWatch::new(&f).expect("watch");
        assert!(
            w.describe().contains("does not exist yet"),
            "{}",
            w.describe()
        );
        std::fs::create_dir(base.join("xdg")).expect("xdg");
        assert!(changed(&mut w));
        std::fs::create_dir(base.join("xdg/claude-autopilot")).expect("dir");
        assert!(changed(&mut w));
        assert!(w.describe().starts_with("watching"), "{}", w.describe());
        std::fs::write(&f, "a@x ranked\n").expect("write");
        assert!(changed(&mut w));
        // The directory removed: back to watching from above.
        std::fs::remove_dir_all(base.join("xdg/claude-autopilot")).expect("rm");
        assert!(changed(&mut w));
        assert!(
            w.describe().contains("does not exist yet"),
            "{}",
            w.describe()
        );
        std::fs::create_dir_all(base.join("xdg/claude-autopilot")).expect("again");
        assert!(changed(&mut w));
        std::fs::write(&f, "a@x off\n").expect("write");
        assert!(changed(&mut w));
        let _ = std::fs::remove_dir_all(&base);
    }
}
