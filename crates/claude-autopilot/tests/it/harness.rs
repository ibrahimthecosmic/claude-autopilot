//! Runs the wrapper on a pty the test controls, with a fake claude (a bash script) as the real binary.

use std::io;
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec};
use rustix::fs::{Mode, OFlags};
use rustix::pty::OpenptFlags;
use rustix::termios::Winsize;

/// The fake claude: reports its arguments, whether stdin is a terminal and
/// its controlling terminal, its window size, and on SIGWINCH the new size;
/// echoes lines it reads; `exit` ends it with status 7, EOF with 3.
const FAKE: &str = r#"#!/usr/bin/env bash
trap 'echo "WINCH:$(stty size)"' WINCH
echo "ARGS:$*"
[ -t 0 ] && echo "TTY:yes" || echo "TTY:no"
( : < /dev/tty ) 2>/dev/null && echo "CTTY:yes" || echo "CTTY:no"
[ -t 0 ] && echo "SIZE:$(stty size)"
echo "NESTED:${CLAUDE_AUTOPILOT_ACTIVE:-}"
echo "READY"
# bash runs a trap only between commands, so read in short slices; the
# terminal is in canonical mode, so a slice never splits a line.
while :; do
  read -r -t 0.1 line; s=$?
  if [ $s -eq 0 ]; then
    echo "GOT:$line"
    [ "$line" = exit ] && exit 7
  elif [ $s -lt 128 ]; then
    exit 3  # EOF
  fi
done
"#;

/// Writes the fake claude into a fresh directory; returns its path.
pub fn fake_claude(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("claude-autopilot-it-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir is writable");
    let path = dir.join("claude");
    std::fs::write(&path, FAKE).expect("temp dir is writable");
    let mut perm = std::fs::metadata(&path)
        .expect("just written")
        .permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perm, 0o755);
    std::fs::set_permissions(&path, perm).expect("own file");
    path
}

/// A wrapper running on a test-controlled pty.
pub struct Wrapped {
    pub master: OwnedFd,
    pub child: Child,
    pub output: String,
}

/// Starts the wrapper with `args`, the fake claude at `fake`, on a pty of
/// `rows` x `cols`.
pub fn start(fake: &Path, args: &[&str], rows: u16, cols: u16) -> Wrapped {
    let master =
        rustix::pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC)
            .expect("openpt");
    rustix::pty::grantpt(&master).expect("grantpt");
    rustix::pty::unlockpt(&master).expect("unlockpt");
    let name = rustix::pty::ptsname(&master, Vec::new()).expect("ptsname");
    let slave = rustix::fs::open(
        name.as_c_str(),
        OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .expect("open slave");
    set_size(&master, rows, cols);
    let child = Command::new(env!("CARGO_BIN_EXE_claude-autopilot"))
        .args(args)
        .env("CLAUDE_AUTOPILOT_CLAUDE", fake)
        .env_remove("CLAUDE_AUTOPILOT_ACTIVE")
        .env_remove("CLAUDE_AUTOPILOT")
        .stdin(Stdio::from(slave.try_clone().expect("dup")))
        .stdout(Stdio::from(slave.try_clone().expect("dup")))
        .stderr(Stdio::from(slave))
        .spawn()
        .expect("wrapper starts");
    Wrapped {
        master,
        child,
        output: String::new(),
    }
}

pub fn set_size(master: &impl AsFd, rows: u16, cols: u16) {
    let ws = Winsize {
        ws_row: rows,
        ws_col: cols,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    rustix::termios::tcsetwinsize(master, ws).expect("set size");
}

impl Drop for Wrapped {
    /// A failed test must not leave the wrapper and its session running.
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Wrapped {
    /// Reads output until it contains `needle`; panics after 10 s.
    pub fn expect(&mut self, needle: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !self.output.contains(needle) {
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(
                !left.is_zero(),
                "timed out waiting for {needle:?}; output so far:\n{}",
                self.output
            );
            let ts =
                Timespec::try_from(left.min(Duration::from_millis(200))).expect("small duration");
            let mut fds = [PollFd::new(&self.master, PollFlags::IN)];
            if rustix::event::poll(&mut fds, Some(&ts)).unwrap_or(0) == 0 {
                continue;
            }
            let mut buf = [0u8; 4096];
            match rustix::io::read(&self.master, &mut buf) {
                Ok(n) if n > 0 => self.output.push_str(&String::from_utf8_lossy(&buf[..n])),
                _ => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }

    pub fn send(&self, bytes: &[u8]) {
        rustix::io::write(&self.master, bytes).expect("write to pty");
    }

    pub fn signal(&self, sig: rustix::process::Signal) {
        let pid = rustix::process::Pid::from_child(&self.child);
        rustix::process::kill_process(pid, sig).expect("signal the wrapper");
    }

    /// Waits for the wrapper to exit; its exit code. Panics after 10 s.
    pub fn exit_code(&mut self) -> io::Result<i32> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(st) = self.child.try_wait()? {
                return Ok(st.code().unwrap_or(-1));
            }
            assert!(
                Instant::now() < deadline,
                "wrapper did not exit; output:\n{}",
                self.output
            );
            // Keep the pty drained so the wrapper never blocks on output.
            let mut buf = [0u8; 4096];
            let _ = rustix::io::ioctl_fionbio(&self.master, true);
            if let Ok(n) = rustix::io::read(&self.master, &mut buf) {
                self.output.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}
