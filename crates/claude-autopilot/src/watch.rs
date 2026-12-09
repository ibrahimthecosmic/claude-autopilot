//! The armed wait's watches: the pidfd of a `--wait-pid` process and an inotify watch for a `--wait-file` path.
//!
//! Both are plain descriptors polled by the relay with the rest, so a wait
//! costs no CPU until it fires (I6).
//! Spec: specs/autopilot.md "Requests", "Compaction" (step 5).

use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};

use rustix::fs::inotify;

/// What a watch saw.
#[derive(Debug, PartialEq, Eq)]
pub enum Fired {
    /// The watched process exited.
    Pid(i32),
    /// The watched path exists.
    File(String),
}

/// A `--wait-file` watch: inotify on the parent directory.
struct FileWatch {
    path: String,
    inotify: OwnedFd,
}

/// The watches of the armed wait.
#[derive(Default)]
pub struct Watches {
    pid: Option<(i32, OwnedFd)>,
    file: Option<FileWatch>,
}

impl Watches {
    /// Watches the process behind `pidfd` (readable once it exits).
    pub fn pid(&mut self, pid: i32, pidfd: OwnedFd) {
        self.pid = Some((pid, pidfd));
    }

    /// Watches for `path` to appear. `Ok(true)`: it exists already.
    pub fn file(&mut self, path: &str) -> Result<bool, String> {
        let p = Path::new(path);
        if p.exists() {
            return Ok(true);
        }
        let parent = p
            .parent()
            .map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
        let fd = inotify::init(inotify::CreateFlags::NONBLOCK | inotify::CreateFlags::CLOEXEC)
            .map_err(|e| format!("inotify: {e}"))?;
        inotify::add_watch(
            &fd,
            parent.as_os_str(),
            inotify::WatchFlags::CREATE | inotify::WatchFlags::MOVED_TO,
        )
        .map_err(|e| format!("cannot watch {}: {e}", parent.display()))?;
        // It may have appeared between the first look and the watch.
        if p.exists() {
            return Ok(true);
        }
        self.file = Some(FileWatch {
            path: path.to_owned(),
            inotify: fd,
        });
        Ok(false)
    }

    /// Drops every watch.
    pub fn clear(&mut self) {
        self.pid = None;
        self.file = None;
    }

    /// The descriptors to poll, in the order [`Self::on_ready`] expects.
    pub fn poll_fds(&self) -> Vec<BorrowedFd<'_>> {
        let mut v = Vec::new();
        if let Some((_, fd)) = &self.pid {
            v.push(fd.as_fd());
        }
        if let Some(f) = &self.file {
            v.push(f.inotify.as_fd());
        }
        v
    }

    /// Handles what `poll` reported for [`Self::poll_fds`].
    pub fn on_ready(&mut self, ready: &[bool]) -> Vec<Fired> {
        let mut it = ready.iter().copied();
        let mut fired = Vec::new();
        if let Some((pid, _)) = &self.pid
            && it.next().unwrap_or(false)
        {
            fired.push(Fired::Pid(*pid));
            self.pid = None;
        }
        if let Some(f) = &self.file
            && it.next().unwrap_or(false)
        {
            drain(&f.inotify);
            // Any entry created or moved into the directory wakes the
            // check; existence, not the event's name, decides, so a path
            // with `..` or a symlinked parent still matches.
            if Path::new(&f.path).exists() {
                fired.push(Fired::File(f.path.clone()));
                self.file = None;
            }
        }
        fired
    }
}

/// Reads every queued inotify event, so the descriptor stops polling ready.
fn drain(fd: &OwnedFd) {
    let mut buf = [MaybeUninit::<u8>::uninit(); 4096];
    let mut r = inotify::Reader::new(fd, &mut buf);
    while r.next().is_ok() {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ca-watch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("temp dir");
        d
    }

    fn ready_all(w: &Watches) -> Vec<bool> {
        let fds = w.poll_fds();
        let mut pfds: Vec<_> = fds
            .iter()
            .map(|f| rustix::event::PollFd::new(f, rustix::event::PollFlags::IN))
            .collect();
        let t = rustix::event::Timespec {
            tv_sec: 2,
            tv_nsec: 0,
        };
        rustix::event::poll(&mut pfds, Some(&t)).expect("poll");
        pfds.iter().map(|p| !p.revents().is_empty()).collect()
    }

    #[test]
    fn an_existing_file_fires_at_once() {
        let d = dir("exists");
        let f = d.join("done");
        std::fs::write(&f, b"").expect("file");
        let mut w = Watches::default();
        assert_eq!(w.file(f.to_str().expect("utf-8")), Ok(true));
        assert!(w.poll_fds().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_file_renamed_into_place_fires() {
        let d = dir("rename");
        let f = d.join("done");
        let path = f.to_str().expect("utf-8").to_owned();
        let mut w = Watches::default();
        assert_eq!(w.file(&path), Ok(false));
        // Another file in the directory does not fire.
        std::fs::write(d.join("other"), b"").expect("other");
        assert!(w.on_ready(&ready_all(&w)).is_empty());
        std::fs::write(d.join("tmp"), b"").expect("tmp");
        std::fs::rename(d.join("tmp"), &f).expect("rename");
        assert_eq!(w.on_ready(&ready_all(&w)), vec![Fired::File(path)]);
        assert!(w.poll_fds().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_pidfd_fires_when_its_process_exits() {
        let mut child = std::process::Command::new("true")
            .spawn()
            .expect("spawn true");
        let pid = i32::try_from(child.id()).expect("pid fits");
        let fd = rustix::process::pidfd_open(
            rustix::process::Pid::from_raw(pid).expect("nonzero"),
            rustix::process::PidfdFlags::empty(),
        )
        .expect("pidfd");
        let mut w = Watches::default();
        w.pid(pid, fd);
        assert_eq!(w.on_ready(&ready_all(&w)), vec![Fired::Pid(pid)]);
        child.wait().expect("reaped");
    }
}
