//! Child processes of the loop (cswap, and `busctl` and `systemctl` for poweroff), and the per-user switch lock.
//!
//! A child's stdout and its pidfd are polled with the rest, so a slow
//! cswap (`list` fetches every account's usage) never stalls the relay
//! (I6). The lock is a non-blocking `flock`: the planner retries it.
//! Spec: specs/autopilot.md "Limits", "Poweroff", "Processes and channels"

use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::Duration;

use claude_autopilot_core::planner::Cswap;
use rustix::fs::{FlockOperation, OFlags};
use rustix::process::{Pid, PidfdFlags};

/// The most a child may print.
pub const MAX_OUTPUT: usize = 1 << 20;

/// What a child is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Job {
    /// A cswap command.
    Cswap(Cswap),
    /// logind's `CanPowerOff`, through `busctl`.
    Logind,
    /// `systemctl poweroff`.
    PowerOff,
}

/// `busctl`'s arguments for logind's `CanPowerOff`.
const CAN_POWER_OFF: [&str; 5] = [
    "call",
    "org.freedesktop.login1",
    "/org/freedesktop/login1",
    "org.freedesktop.login1.Manager",
    "CanPowerOff",
];

impl Job {
    /// The program and its arguments; `cswap` is the configured binary.
    #[must_use]
    pub fn command(self, cswap: &str) -> (String, Vec<String>) {
        let own = |v: &[&str]| v.iter().map(|s| (*s).to_owned()).collect();
        match self {
            Job::Cswap(c) => (cswap.to_owned(), c.args()),
            Job::Logind => ("busctl".to_owned(), own(&CAN_POWER_OFF)),
            Job::PowerOff => ("systemctl".to_owned(), own(&["poweroff"])),
        }
    }

    /// Its name in log lines and failures.
    #[must_use]
    pub fn name(self) -> String {
        match self {
            Job::Cswap(c) => format!("cswap {}", c.args()[0]),
            Job::Logind => "busctl".to_owned(),
            Job::PowerOff => "systemctl poweroff".to_owned(),
        }
    }

    /// How long it may run.
    #[must_use]
    pub fn time_limit(self) -> Duration {
        match self {
            // Offline: it reads a local file.
            Job::Cswap(Cswap::Status) => Duration::from_secs(10),
            Job::Cswap(Cswap::List | Cswap::Switch(_)) => Duration::from_mins(1),
            // The `request poweroff` reply waits for it, within the
            // client's 3 s deadline.
            Job::Logind => Duration::from_secs(2),
            Job::PowerOff => Duration::from_secs(30),
        }
    }
}

/// A running child.
pub struct Running {
    job: Job,
    /// The command as logged: the program and its first argument.
    name: String,
    child: Child,
    stdout: Option<ChildStdout>,
    pidfd: Option<OwnedFd>,
    out: Vec<u8>,
    deadline: Duration,
    limit: Duration,
}

/// What a finished command gives the planner.
pub type Done = (Job, Result<String, String>);

impl Running {
    /// Starts `job` (`cswap` names the cswap binary); it must finish by
    /// `now + limit`.
    ///
    /// # Errors
    /// Why it did not start, for the planner's failure.
    pub fn start(job: Job, cswap: &str, now: Duration, limit: Duration) -> Result<Self, String> {
        let (bin, args) = job.command(cswap);
        let name = job.name();
        let mut child = Command::new(&bin)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("{bin} did not start: {e}"))?;
        let stdout = child.stdout.take().expect("stdout was piped");
        let set = rustix::fs::fcntl_getfl(&stdout)
            .and_then(|fl| rustix::fs::fcntl_setfl(&stdout, fl | OFlags::NONBLOCK));
        let pid = i32::try_from(child.id()).ok().and_then(Pid::from_raw);
        let pidfd = pid.map(|p| rustix::process::pidfd_open(p, PidfdFlags::empty()));
        match (set, pidfd) {
            (Ok(()), Some(Ok(pidfd))) => Ok(Running {
                job,
                name,
                child,
                stdout: Some(stdout),
                pidfd: Some(pidfd),
                out: Vec::new(),
                deadline: now + limit,
                limit,
            }),
            (set, pidfd) => {
                let _ = child.kill();
                let _ = child.wait();
                Err(format!(
                    "cannot watch {bin}: {}",
                    set.err()
                        .or(pidfd.and_then(Result::err))
                        .map_or_else(|| "no pid".to_owned(), |e| e.to_string())
                ))
            }
        }
    }

    /// When it is killed.
    pub fn deadline(&self) -> Duration {
        self.deadline
    }

    /// Its stdout while open, then its pidfd until it exits.
    pub fn poll_fds(&self) -> Vec<BorrowedFd<'_>> {
        let mut v = Vec::new();
        if let Some(s) = &self.stdout {
            v.push(s.as_fd());
        }
        if let Some(p) = &self.pidfd {
            v.push(p.as_fd());
        }
        v
    }

    /// Reads what is ready; `Some` once the command has finished (or
    /// failed, or passed its deadline at `now`).
    pub fn on_ready(&mut self, now: Duration) -> Option<Done> {
        if let Some(why) = self.read() {
            return Some(self.fail(why));
        }
        if self.pidfd.is_some() {
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    self.pidfd = None;
                    if !status.success() {
                        let why = format!("{} exited with {status}", self.name);
                        return Some(self.fail(why));
                    }
                }
                Ok(None) => {}
                Err(e) => return Some(self.fail(format!("cannot wait for {}: {e}", self.name))),
            }
        }
        if self.stdout.is_none() && self.pidfd.is_none() {
            let text = String::from_utf8_lossy(&self.out).into_owned();
            return Some((self.job, Ok(text)));
        }
        if now >= self.deadline {
            let why = format!("{} ran over {} s: killed", self.name, self.limit.as_secs());
            return Some(self.fail(why));
        }
        None
    }

    /// Drains stdout; a reason when it is too much or unreadable.
    fn read(&mut self) -> Option<String> {
        let s = self.stdout.as_mut()?;
        let mut buf = [0u8; 8192];
        loop {
            match s.read(&mut buf) {
                Ok(0) => {
                    self.stdout = None;
                    return None;
                }
                Ok(n) => {
                    self.out.extend_from_slice(&buf[..n]);
                    if self.out.len() > MAX_OUTPUT {
                        return Some(format!("{} printed over {MAX_OUTPUT} bytes", self.name));
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return None,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Some(format!("cannot read the output of {}: {e}", self.name)),
            }
        }
    }

    fn fail(&mut self, why: String) -> Done {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.stdout = None;
        self.pidfd = None;
        (self.job, Err(why))
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if self.pidfd.is_some() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

/// The per-user switch lock, `<runtime dir>/switch.lock`.
pub struct SwitchLock {
    path: PathBuf,
    held: Option<File>,
}

impl SwitchLock {
    /// The lock file in `dir`.
    pub fn new(dir: &Path) -> Self {
        SwitchLock {
            path: dir.join("switch.lock"),
            held: None,
        }
    }

    /// Takes the lock without blocking; `Ok(false)` when another holds it.
    ///
    /// # Errors
    /// The file cannot be opened or locked.
    pub fn try_take(&mut self) -> io::Result<bool> {
        if self.held.is_some() {
            return Ok(true);
        }
        let f = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .mode(0o600)
            .open(&self.path)?;
        match rustix::fs::flock(&f, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => {
                self.held = Some(f);
                Ok(true)
            }
            Err(rustix::io::Errno::WOULDBLOCK) => Ok(false),
            Err(e) => Err(e.into()),
        }
    }

    /// Releases it (closing the file releases the `flock`).
    pub fn release(&mut self) {
        self.held = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(bin: &str, limit: Duration) -> Done {
        let start = Duration::from_secs(1000);
        let mut r = Running::start(Job::Cswap(Cswap::Status), bin, start, limit).expect("starts");
        let mut now = start;
        loop {
            let borrowed = r.poll_fds();
            let mut fds: Vec<rustix::event::PollFd<'_>> = borrowed
                .iter()
                .map(|fd| rustix::event::PollFd::new(fd, rustix::event::PollFlags::IN))
                .collect();
            let t = rustix::time::Timespec {
                tv_sec: 0,
                tv_nsec: 50_000_000,
            };
            let _ = rustix::event::poll(&mut fds, Some(&t));
            drop(fds);
            drop(borrowed);
            now += Duration::from_millis(50);
            if let Some(d) = r.on_ready(now) {
                return d;
            }
        }
    }

    fn script(name: &str, body: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ca-cswap-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let p = dir.join("cswap");
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).expect("write");
        std::fs::set_permissions(&p, std::os::unix::fs::PermissionsExt::from_mode(0o755))
            .expect("chmod");
        p
    }

    #[test]
    fn output_and_exit_status() {
        let ok = script("ok", r#"echo "{\"args\":\"$*\"}""#);
        let (cmd, r) = run(ok.to_str().expect("utf-8"), Duration::from_secs(5));
        assert_eq!(cmd, Job::Cswap(Cswap::Status));
        assert_eq!(r, Ok("{\"args\":\"status --json --offline\"}\n".to_owned()));
        let bad = script("bad", "echo partial; exit 3");
        let (_, r) = run(bad.to_str().expect("utf-8"), Duration::from_secs(5));
        assert!(
            r.as_ref().is_err_and(|e| e.contains("exit status: 3")),
            "{r:?}"
        );
        let missing = Running::start(
            Job::Cswap(Cswap::List),
            "/nonexistent/cswap",
            Duration::ZERO,
            Duration::from_secs(1),
        );
        assert!(missing.is_err());
    }

    #[test]
    fn a_child_over_its_time_is_killed() {
        let slow = script("slow", "exec sleep 30");
        let (_, r) = run(slow.to_str().expect("utf-8"), Duration::from_millis(200));
        assert!(r.as_ref().is_err_and(|e| e.contains("ran over")), "{r:?}");
        let loud = script("loud", "exec yes");
        let (_, r) = run(loud.to_str().expect("utf-8"), Duration::from_secs(10));
        assert!(r.as_ref().is_err_and(|e| e.contains("bytes")), "{r:?}");
    }

    #[test]
    fn a_held_switch_lock_is_not_taken() {
        let dir = std::env::temp_dir().join(format!("ca-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let mut a = SwitchLock::new(&dir);
        let mut b = SwitchLock::new(&dir);
        assert!(a.try_take().expect("a"));
        assert!(!b.try_take().expect("b"), "held by a");
        a.release();
        // A flock belongs to the open file, which a child forked by a
        // concurrent test shares until its exec closes it (CLOEXEC): give
        // such a child a moment, as a second wrapper's retry would.
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while !b.try_take().expect("b again") {
            assert!(
                std::time::Instant::now() < deadline,
                "released, yet still held after 2 s"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
