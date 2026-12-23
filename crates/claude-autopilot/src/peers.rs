//! The peer files: what this wrapper publishes for the user's other wrappers, which of them are live, and the switch record.
//!
//! A peer is live while it holds the `flock` on its lock file, so a crash
//! needs no clean-up. Files are replaced by `rename`: a reader never sees
//! half of one.
//! Spec: specs/switching.md "Peer files".

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use claude_autopilot_core::planner::{Peer, PeerState, SwitchRecord};
use rustix::fs::FlockOperation;
use rustix::fs::inotify::{self, WatchFlags};
use serde_json::{Value, json};

/// The most peers read.
const PEERS_MAX: usize = 64;
/// The largest file read.
const BYTES_MAX: u64 = 64 * 1024;
/// The switch record's name.
const RECORD: &str = "switch.json";

/// This wrapper's place among the user's wrappers.
pub struct Peers {
    dir: PathBuf,
    pid: u32,
    /// Held for the wrapper's whole life.
    _lock: File,
    inotify: OwnedFd,
    /// The last switch record seen or written.
    seq: u64,
}

impl Peers {
    /// Joins the wrappers in `runtime`'s `peers/`.
    ///
    /// # Errors
    /// The directory, the files or the watch cannot be set up.
    pub fn join(runtime: &Path, pid: u32) -> Result<Self, String> {
        let dir = runtime.join("peers");
        crate::runtime::ensure(&dir)?;
        let fail = |what: &str, e: io::Error| format!("{what} in {}: {e}", dir.display());
        let inotify = inotify::init(inotify::CreateFlags::NONBLOCK | inotify::CreateFlags::CLOEXEC)
            .map_err(|e| fail("inotify", e.into()))?;
        inotify::add_watch(
            &inotify,
            dir.as_os_str(),
            WatchFlags::MOVED_TO | WatchFlags::DELETE | WatchFlags::ONLYDIR,
        )
        .map_err(|e| fail("watch", e.into()))?;
        replace(
            &dir,
            pid,
            &format!("{pid}.json"),
            &PeerState::default().to_json(),
        )
        .map_err(|e| fail("peer file", e))?;
        // Locked before it has its name: a peer that finds it unlocked
        // takes it for a dead wrapper's and removes it.
        let tmp = dir.join(format!(".{pid}.lock"));
        let lock = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&tmp)
            .map_err(|e| fail("lock file", e))?;
        rustix::fs::flock(&lock, FlockOperation::NonBlockingLockExclusive)
            .map_err(|e| fail("lock", e.into()))?;
        std::fs::rename(&tmp, dir.join(format!("{pid}.lock"))).map_err(|e| fail("lock file", e))?;
        Ok(Peers {
            dir,
            pid,
            _lock: lock,
            inotify,
            seq: 0,
        })
    }

    /// The descriptor to poll.
    pub fn poll_fd(&self) -> BorrowedFd<'_> {
        self.inotify.as_fd()
    }

    /// Reads the queued events: whether another wrapper's file changed.
    pub fn on_ready(&self) -> bool {
        let own = format!("{}.", self.pid);
        let mut buf = [MaybeUninit::<u8>::uninit(); 4096];
        let mut r = inotify::Reader::new(&self.inotify, &mut buf);
        let mut changed = false;
        while let Ok(e) = r.next() {
            changed |= !e
                .file_name()
                .is_some_and(|n| n.to_bytes().starts_with(own.as_bytes()));
        }
        changed
    }

    /// The other live wrappers; the files of dead ones are removed.
    pub fn read(&self) -> Vec<Peer> {
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut pids: Vec<u32> = entries
            .filter_map(|e| {
                let name = e.ok()?.file_name();
                name.to_str()?.strip_suffix(".lock")?.parse().ok()
            })
            .filter(|p| *p != self.pid)
            .collect();
        pids.sort_unstable();
        pids.retain(|pid| self.live(*pid));
        pids.truncate(PEERS_MAX);
        pids.into_iter()
            .map(|pid| Peer {
                pid,
                state: read_json(&self.dir.join(format!("{pid}.json")))
                    .and_then(|v| PeerState::from_json(&v)),
            })
            .collect()
    }

    fn live(&self, pid: u32) -> bool {
        let path = self.dir.join(format!("{pid}.lock"));
        let Ok(f) = File::open(&path) else {
            return false;
        };
        // Shared, so that two wrappers looking at once do not take each
        // other for the owner.
        if rustix::fs::flock(&f, FlockOperation::NonBlockingLockShared).is_err() {
            return true;
        }
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(self.dir.join(format!("{pid}.json")));
        false
    }

    /// Replaces this wrapper's file.
    ///
    /// # Errors
    /// It cannot be written.
    pub fn publish(&self, state: &PeerState) -> io::Result<()> {
        replace(
            &self.dir,
            self.pid,
            &format!("{}.json", self.pid),
            &state.to_json(),
        )
    }

    /// Writes the switch record; the caller holds the switch lock.
    ///
    /// # Errors
    /// It cannot be written.
    pub fn record(&mut self, r: &SwitchRecord) -> io::Result<()> {
        let last = read_json(&self.dir.join(RECORD))
            .and_then(|v| v["seq"].as_u64())
            .unwrap_or(0);
        let seq = last.max(self.seq) + 1;
        let times: Vec<u64> = r
            .times
            .iter()
            .map(|t| u64::try_from(t.as_millis()).unwrap_or(u64::MAX))
            .collect();
        let v = json!({"v": 1, "seq": seq, "to": r.to, "email": r.email, "by": self.pid,
            "times": times});
        replace(&self.dir, self.pid, RECORD, &v)?;
        self.seq = seq;
        Ok(())
    }

    /// The switch record, if it is new since the last call. Times after
    /// `now` are another boot's: dropped.
    pub fn new_record(&mut self, now: Duration) -> Option<SwitchRecord> {
        let v = read_json(&self.dir.join(RECORD))?;
        let seq = v["seq"].as_u64()?;
        if v["v"] != 1 || seq == self.seq {
            return None;
        }
        self.seq = seq;
        Some(SwitchRecord {
            to: v["to"].as_u64()?,
            email: v["email"].as_str().map(str::to_owned),
            times: v["times"]
                .as_array()?
                .iter()
                .filter_map(|t| t.as_u64().map(Duration::from_millis))
                .filter(|t| *t <= now)
                .take(PEERS_MAX)
                .collect(),
        })
    }
}

impl Drop for Peers {
    fn drop(&mut self) {
        // The lock last: its removal tells the peers.
        let _ = std::fs::remove_file(self.dir.join(format!("{}.json", self.pid)));
        let _ = std::fs::remove_file(self.dir.join(format!("{}.lock", self.pid)));
    }
}

/// Writes `v` as `dir/name` through a temporary file of this process.
fn replace(dir: &Path, pid: u32, name: &str, v: &Value) -> io::Result<()> {
    let tmp = dir.join(format!(".{pid}.tmp"));
    let mut f = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)?;
    f.write_all(v.to_string().as_bytes())?;
    std::fs::rename(tmp, dir.join(name))
}

/// A JSON file of at most [`BYTES_MAX`]; a longer one is cut and so does
/// not parse.
fn read_json(path: &Path) -> Option<Value> {
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(BYTES_MAX)
        .read_to_end(&mut bytes)
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runtime(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("ca-peers-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).expect("temp dir");
        d
    }

    #[test]
    fn peers_see_each_other_until_one_leaves() {
        let d = runtime("see");
        let a = Peers::join(&d, 1).expect("joins");
        assert!(a.read().is_empty());
        let b = Peers::join(&d, 2).expect("joins");
        assert!(a.on_ready());
        let state = PeerState {
            light: false,
            ..PeerState::default()
        };
        b.publish(&state).expect("writes");
        assert_eq!(
            a.read(),
            [Peer {
                pid: 2,
                state: Some(state)
            }]
        );
        a.on_ready();
        a.publish(&PeerState::default()).expect("writes");
        assert!(!a.on_ready(), "its own file is no news");
        std::fs::write(d.join("peers/2.json"), "{").expect("writes");
        assert_eq!(a.read()[0].state, None);
        drop(b);
        assert!(a.on_ready());
        assert!(a.read().is_empty());
    }

    #[test]
    fn a_dead_peers_files_are_removed() {
        let d = runtime("dead");
        let a = Peers::join(&d, 1).expect("joins");
        std::fs::write(d.join("peers/3.lock"), "").expect("writes");
        std::fs::write(d.join("peers/3.json"), "{}").expect("writes");
        assert!(a.read().is_empty());
        assert!(!d.join("peers/3.lock").exists() && !d.join("peers/3.json").exists());
    }

    #[test]
    fn a_record_is_new_once_and_not_to_its_writer() {
        let d = runtime("record");
        let mut a = Peers::join(&d, 1).expect("joins");
        let mut b = Peers::join(&d, 2).expect("joins");
        let now = Duration::from_secs(100);
        assert_eq!(b.new_record(now), None);
        let r = SwitchRecord {
            to: 2,
            email: Some("b@x".into()),
            times: vec![Duration::from_secs(90), Duration::from_secs(500)],
        };
        a.record(&r).expect("writes");
        assert_eq!(a.new_record(now), None);
        let got = b.new_record(now).expect("new");
        assert_eq!((got.to, got.email.as_deref()), (2, Some("b@x")));
        assert_eq!(
            got.times,
            [Duration::from_secs(90)],
            "none from another boot"
        );
        assert_eq!(b.new_record(now), None);
    }
}
