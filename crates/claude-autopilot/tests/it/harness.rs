//! Runs the wrapper on a pty the test controls, with a fake claude (a bash script) as the real binary.

use std::io::{self, BufRead, BufReader, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use rustix::event::{PollFd, PollFlags, Timespec};
use rustix::fs::{Mode, OFlags};
use rustix::pty::OpenptFlags;
use rustix::termios::Winsize;

/// The fake claude: reports its arguments, whether stdin is a terminal and
/// its controlling terminal, its window size, its control socket, and on
/// SIGWINCH the new size; echoes lines it reads, runs `run:<command>` lines
/// in bash (as hooks would run inside the session); `exit` ends it with
/// status 7, EOF with 3.
const FAKE: &str = r#"#!/usr/bin/env bash
trap 'echo "WINCH:$(stty size)"' WINCH
echo "ARGS:$*"
[ -t 0 ] && echo "TTY:yes" || echo "TTY:no"
( : < /dev/tty ) 2>/dev/null && echo "CTTY:yes" || echo "CTTY:no"
[ -t 0 ] && echo "SIZE:$(stty size)"
echo "NESTED:${CLAUDE_AUTOPILOT_ACTIVE:-}"
echo "SOCK:${CLAUDE_AUTOPILOT_SOCK:-}"
echo "STATUSLINE:${CLAUDE_AUTOPILOT_STATUSLINE:-}"
echo "READY"
# bash runs a trap only between commands, so read in short slices. A
# slice that times out mid-line leaves the bytes it read in `part` (bash
# saves partial input): keep them, or the line loses its start (`GOT:xit`).
pre=""
while :; do
  IFS= read -r -t 0.1 part; s=$?
  if [ $s -gt 128 ]; then
    pre="$pre$part"
  elif [ $s -eq 0 ]; then
    line="$pre$part"; pre=""
    echo "GOT:$line"
    [ "$line" = exit ] && exit 7
    case $line in run:*) eval "${line#run:}"; echo "RAN:$?" ;; esac
  else
    exit 3  # EOF
  fi
done
"#;

/// The test's own directory: the fake claude, and the wrapper's runtime
/// (`run/`), state (`state/`) and Claude Code user settings (`config/`)
/// directories, so no test touches the user's. The wrapper runs in it, so
/// its `.claude/` holds the project settings. Kept short: a socket path must fit in 108 bytes.
pub fn test_dir(name: &str) -> PathBuf {
    std::env::temp_dir().join(format!("ca-it-{}-{name}", std::process::id()))
}

/// Writes the fake claude into a fresh test directory; returns its path.
pub fn fake_claude(name: &str) -> PathBuf {
    let dir = test_dir(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("run")).expect("temp dir is writable");
    let path = dir.join("claude");
    std::fs::write(&path, FAKE).expect("temp dir is writable");
    let mut perm = std::fs::metadata(&path)
        .expect("just written")
        .permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perm, 0o755);
    std::fs::set_permissions(&path, perm).expect("own file");
    path
}

/// The fake `busctl`: prints `busctl.answer` in its directory (logind's
/// `CanPowerOff`), `s "yes"` without one.
const FAKE_BUSCTL: &str = r#"#!/bin/sh
here=$(dirname "$0")
echo "$*" >> "$here/busctl.calls"
if [ -f "$here/busctl.answer" ]; then cat "$here/busctl.answer"; else echo 's "yes"'; fi
"#;

/// The fake `systemctl`: records its arguments and exits 0.
const FAKE_SYSTEMCTL: &str = r#"#!/bin/sh
echo "$*" >> "$(dirname "$0")/systemctl.calls"
"#;

/// Writes the fake `busctl` and `systemctl` into `dir/bin`, which every
/// wrapper a test starts has first on `PATH`: no test may reach logind or
/// power the machine off.
fn fake_system(dir: &Path) -> PathBuf {
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).expect("temp dir is writable");
    for (name, body) in [("busctl", FAKE_BUSCTL), ("systemctl", FAKE_SYSTEMCTL)] {
        let path = bin.join(name);
        std::fs::write(&path, body).expect("temp dir is writable");
        let mut perm = std::fs::metadata(&path)
            .expect("just written")
            .permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perm, 0o755);
        std::fs::set_permissions(&path, perm).expect("own file");
    }
    bin
}

/// A wrapper running on a test-controlled pty.
pub struct Wrapped {
    pub master: OwnedFd,
    pub child: Child,
    pub output: String,
    /// The test directory (see [`test_dir`]).
    pub dir: PathBuf,
}

/// Starts the wrapper with `args`, the fake claude at `fake`, on a pty of
/// `rows` x `cols`.
pub fn start(fake: &Path, args: &[&str], rows: u16, cols: u16) -> Wrapped {
    start_with(fake, args, rows, cols, &[])
}

/// [`start`], with extra environment for the wrapper.
pub fn start_with(
    fake: &Path,
    args: &[&str],
    rows: u16,
    cols: u16,
    env: &[(&str, &str)],
) -> Wrapped {
    let dir = fake
        .parent()
        .expect("fake claude is in its test dir")
        .to_path_buf();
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
    let bin = fake_system(&dir);
    let path = std::env::var_os("PATH").unwrap_or_default();
    let mut paths = vec![bin];
    paths.extend(std::env::split_paths(&path));
    let path = std::env::join_paths(paths).expect("no ':' in the test dir");
    let child = Command::new(env!("CARGO_BIN_EXE_claude-autopilot"))
        .args(args)
        .env("CLAUDE_AUTOPILOT_CLAUDE", fake)
        .env_remove("CLAUDE_AUTOPILOT_ACTIVE")
        .env_remove("CLAUDE_AUTOPILOT")
        .env_remove("CLAUDE_AUTOPILOT_SOCK")
        .env("XDG_RUNTIME_DIR", dir.join("run"))
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("CLAUDE_CONFIG_DIR", dir.join("config"))
        .env("XDG_CONFIG_HOME", dir.join("xdg-config"))
        .env_remove("CLAUDE_AUTOPILOT_STATUSLINE")
        .env_remove("HANDOFF_AT")
        .env_remove("CONTEXT_WINDOW")
        .env_remove("IDLE_GUARD")
        .env_remove("QUOTA_WARN_AT")
        .env_remove("QUOTA_WEEKLY_WARN_AT")
        .env_remove("RESET_MARGIN")
        .env_remove("POWEROFF_DELAY")
        .env_remove("CLAUDE_AUTOPILOT_POWEROFF")
        .env("PATH", path)
        // cswap is per user: a test that ran the real one could switch the
        // user's own sessions to another account.
        .env("CSWAP", dir.join("no-cswap"))
        .current_dir(&dir)
        .envs(env.iter().copied())
        .stdin(Stdio::from(slave.try_clone().expect("dup")))
        .stdout(Stdio::from(slave.try_clone().expect("dup")))
        .stderr(Stdio::from(slave))
        .spawn()
        .expect("wrapper starts");
    Wrapped {
        master,
        child,
        output: String::new(),
        dir,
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
    /// The control socket the session got (empty when none); waits for it.
    pub fn sock(&mut self) -> String {
        self.printed("SOCK")
    }

    /// The rest of the fake's `<key>:` line; waits for the fake's start.
    pub fn printed(&mut self, key: &str) -> String {
        self.expect("READY");
        let tag = format!("{key}:");
        let start = self.output.find(&tag).expect("fake prints the key") + tag.len();
        self.output[start..]
            .split(['\r', '\n'])
            .next()
            .unwrap_or_default()
            .to_owned()
    }

    /// The wrapper's log, read now.
    pub fn log(&self) -> String {
        let dir = self.dir.join("state/claude-autopilot");
        let mut files: Vec<_> = std::fs::read_dir(&dir)
            .map(|d| d.filter_map(Result::ok).map(|e| e.path()).collect())
            .unwrap_or_default();
        assert_eq!(files.len(), 1, "one log in {}: {files:?}", dir.display());
        std::fs::read_to_string(files.remove(0)).expect("log readable")
    }

    /// Polls the log until it contains `needle`; panics after 10 s.
    pub fn expect_log(&self, needle: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let log = self.log();
            if log.contains(needle) {
                return log;
            }
            assert!(
                Instant::now() < deadline,
                "log never contained {needle:?}:\n{log}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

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
                // What it wrote just before exiting is still in the pty:
                // a test asserting on its last output needs it.
                let _ = rustix::io::ioctl_fionbio(&self.master, true);
                let mut buf = [0u8; 4096];
                while let Ok(n) = rustix::io::read(&self.master, &mut buf) {
                    if n == 0 {
                        break;
                    }
                    self.output.push_str(&String::from_utf8_lossy(&buf[..n]));
                }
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

/// Sends one message line to the socket at `sock`; the reply line.
pub fn ask(sock: &str, line: &str) -> String {
    let mut stream = std::os::unix::net::UnixStream::connect(sock).expect("connect");
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("timeout");
    stream.write_all(line.as_bytes()).expect("send");
    let mut reply = String::new();
    BufReader::new(stream)
        .read_line(&mut reply)
        .expect("reply line");
    reply
}

/// Runs this binary as a client, not on a terminal: `args`, `input` on
/// stdin, the session's variables removed and then `env` added. Its output
/// and how long it ran.
pub fn client(
    args: &[&str],
    env: &[(&str, &str)],
    input: &[u8],
) -> (std::process::Output, Duration) {
    let began = Instant::now();
    let mut child = Command::new(env!("CARGO_BIN_EXE_claude-autopilot"))
        .args(args)
        .env_remove("CLAUDE_AUTOPILOT_SOCK")
        .env_remove("CLAUDE_AUTOPILOT_STATUSLINE")
        .env_remove("CLAUDE_AUTOPILOT_ACTIVE")
        .env_remove("CLAUDE_AUTOPILOT")
        .env_remove("QUOTA_WARN_AT")
        .env_remove("QUOTA_WEEKLY_WARN_AT")
        // `accounts` reads the policy file and runs cswap: never the user's.
        .env("XDG_CONFIG_HOME", "/nonexistent/claude-autopilot-test")
        .env("CSWAP", "/nonexistent/claude-autopilot-test/cswap")
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("client starts");
    let mut stdin = child.stdin.take().expect("piped");
    let input = input.to_vec();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let out = child.wait_with_output().expect("client runs");
    let _ = writer.join();
    (out, began.elapsed())
}

/// A socket at `path` that accepts connections into its backlog and never
/// answers: a hung wrapper.
pub fn dead_socket(path: &Path) -> std::os::unix::net::UnixListener {
    let _ = std::fs::remove_file(path);
    std::os::unix::net::UnixListener::bind(path).expect("bind")
}
