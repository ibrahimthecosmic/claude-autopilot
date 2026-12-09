//! The client subcommands: `hook`, `statusline` and `status` talk to a wrapper over its control socket (`request` lives in its own module).
//!
//! A client never blocks Claude Code: it gives up on the socket after
//! [`DEADLINE`] and then does nothing, silently.
//! Spec: specs/autopilot.md "Hooks and status line (installed through `--settings`)", "Requests (Claude → wrapper)".

use std::ffi::OsString;
use std::fs::File;
use std::io::IoSlice;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::mem::MaybeUninit;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use claude_autopilot_core::protocol::{self, MAX_LINE, Reply, Request};
use claude_autopilot_core::{hook, status as report};
use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags};
use serde_json::Value;

use crate::control::SOCK_VAR;
use crate::runtime;
use crate::settings::STATUSLINE_VAR;

/// How long a client waits for the wrapper, in all.
pub const DEADLINE: Duration = Duration::from_secs(3);

/// The status line's helper: sends the snapshot while the user's command
/// runs in the status line's place.
const SEND_FLAG: &str = "--send";

/// Why an exchange with a wrapper failed.
pub(crate) enum Failure {
    /// The connection was refused: no wrapper listens (a crashed one's file).
    Connect(io::Error),
    /// No reply within the deadline.
    NoReply,
    /// The exchange broke after connecting, or the reply is not one.
    Broken(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Connect(e) => write!(f, "cannot connect: {e}"),
            Self::NoReply => write!(f, "no reply"),
            Self::Broken(e) => write!(f, "{e}"),
        }
    }
}

/// Runs the client subcommand `args[0]`; the exit status.
pub fn run(args: &[OsString]) -> u8 {
    let a: Vec<String> = args
        .iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    let arg = |i: usize| a.get(i).map(String::as_str);
    match (arg(0), arg(1), arg(2)) {
        (Some("hook"), Some(event), None) if !event.is_empty() => hook(event),
        (Some("statusline"), None, None) => statusline(),
        (Some("statusline"), Some(SEND_FLAG), None) => {
            send_snapshot(&read_stdin());
            0
        }
        (Some("status"), None, None) => status(false),
        (Some("status"), Some("--json"), None) => status(true),
        (Some("request"), ..) => crate::request::run(&a[1..]),
        (Some("accounts"), ..) => crate::accounts::run(&a[1..]),
        _ => usage(),
    }
}

fn usage() -> u8 {
    eprintln!(
        "usage: claude-autopilot hook <event>   (Claude Code's hook JSON on stdin)\n       \
         claude-autopilot statusline     (Claude Code's status line JSON on stdin)\n       \
         claude-autopilot status [--json]\n       \
         claude-autopilot request compact|cancel|poweroff …\n       \
         claude-autopilot accounts [--list]"
    );
    2
}

pub(crate) fn stdin_is_tty() -> bool {
    rustix::termios::isatty(rustix::stdio::stdin())
}

/// All of stdin; what cannot be read counts as empty.
fn read_stdin() -> Vec<u8> {
    let mut buf = Vec::new();
    if io::stdin().lock().read_to_end(&mut buf).is_err() {
        buf.clear();
    }
    buf
}

/// The session's control socket, if this runs under a wrapper.
pub(crate) fn session_sock() -> Option<PathBuf> {
    std::env::var_os(SOCK_VAR)
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

/// `hook <event>`: sends the event and prints what the wrapper's reply
/// says to (the agent guide, notices, instructions); exits 0 whatever
/// happens.
fn hook(event: &str) -> u8 {
    if stdin_is_tty() {
        return usage();
    }
    // Read it all even with nowhere to send it: Claude Code writes the
    // whole event, and a closed pipe would be an error on its side.
    let input = read_stdin();
    let Some(sock) = session_sock() else {
        return 0;
    };
    let Ok(raw) = serde_json::from_slice::<Value>(&input) else {
        return 0;
    };
    let line = protocol::hook_line(&hook::trim(&raw, event));
    if line.len() <= MAX_LINE
        && let Ok(Reply::Print(text)) = finish(&start(sock, line), Instant::now() + DEADLINE)
    {
        let mut out = io::stdout().lock();
        let _ = out.write_all(text.as_bytes());
        let _ = out.flush();
    }
    0
}

/// Sends status line JSON as a snapshot, within [`DEADLINE`]; silent.
fn send_snapshot(input: &[u8]) {
    let Some(sock) = session_sock() else { return };
    let Ok(raw) = serde_json::from_slice::<Value>(input) else {
        return;
    };
    let line = protocol::snapshot_line(&raw);
    if line.len() <= MAX_LINE {
        let _ = finish(&start(sock, line), Instant::now() + DEADLINE);
    }
}

/// `statusline`: the snapshot goes to a helper, then this process becomes
/// the user's command, its stdin holding the same bytes. So the command's
/// output, exit status and signals are exactly its own, and nothing waits
/// on the wrapper.
fn statusline() -> u8 {
    if stdin_is_tty() {
        return usage();
    }
    let input = read_stdin();
    let Some(cmd) = std::env::var_os(STATUSLINE_VAR).filter(|c| !c.is_empty()) else {
        send_snapshot(&input);
        return 0;
    };
    spawn_sender(&input);
    let Ok(stdin) = stdin_holding(&input) else {
        return 0;
    };
    // Returns only when the shell cannot start: print nothing.
    let _ = Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .stdin(Stdio::from(stdin))
        .exec();
    0
}

/// Starts `claude-autopilot statusline --send` with `input` on its stdin
/// and its output discarded (it must not hold Claude Code's pipe open).
/// Best effort: without it the status line still prints.
fn spawn_sender(input: &[u8]) {
    if session_sock().is_none() || input.len() > MAX_LINE {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Ok(mut child) = Command::new(exe)
        .args(["statusline", SEND_FLAG])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return;
    };
    if let Some(mut pipe) = child.stdin.take() {
        // Never block here: a pipe with less room than the input loses the
        // snapshot, not the status line.
        if rustix::io::ioctl_fionbio(&pipe, true).is_ok() {
            let _ = pipe.write_all(input);
        }
    }
}

/// A descriptor to read `bytes` from: a pipe when they fit in it at once,
/// else a memory file.
fn stdin_holding(bytes: &[u8]) -> io::Result<OwnedFd> {
    let (reader, mut writer) = io::pipe()?;
    rustix::io::ioctl_fionbio(&writer, true)?;
    if matches!(writer.write(bytes), Ok(n) if n == bytes.len()) {
        return Ok(reader.into());
    }
    let fd = rustix::fs::memfd_create("statusline", rustix::fs::MemfdFlags::CLOEXEC)?;
    let mut f = File::from(fd);
    f.write_all(bytes)?;
    f.seek(SeekFrom::Start(0))?;
    Ok(f.into())
}

/// `status [--json]`: the session's wrapper under a session, else every
/// wrapper in the runtime directory.
fn status(json: bool) -> u8 {
    let line = protocol::request_line(&Request::Status);
    if let Some(sock) = session_sock() {
        return match finish(&start(sock.clone(), line), Instant::now() + DEADLINE) {
            Ok(Reply::Status(v)) => {
                print_status(&v, json);
                0
            }
            Ok(Reply::Error(e)) => {
                eprintln!("claude-autopilot status: {e}");
                3
            }
            Ok(Reply::Ok | Reply::Accepted(_) | Reply::Print(_)) => {
                eprintln!(
                    "claude-autopilot status: {}: no status in the reply",
                    sock.display()
                );
                3
            }
            Err(e) => {
                eprintln!("claude-autopilot status: {}: {e}", sock.display());
                3
            }
        };
    }
    let dir = runtime::dir();
    if !dir.exists() {
        eprintln!("claude-autopilot status: no session running");
        return 2;
    }
    if let Err(reason) = runtime::check(&dir) {
        eprintln!("claude-autopilot status: runtime directory refused: {reason}");
        return 2;
    }
    let socks = sockets(&dir);
    let deadline = Instant::now() + DEADLINE;
    let pending: Vec<_> = socks
        .into_iter()
        .map(|(pid, path)| (pid, start(path, line.clone())))
        .collect();
    let mut answered = 0;
    for (pid, rx) in pending {
        match finish(&rx, deadline) {
            Ok(Reply::Status(v)) => {
                if answered > 0 && !json {
                    println!();
                }
                print_status(&v, json);
                answered += 1;
            }
            // A crashed wrapper's file: nobody listens.
            Err(Failure::Connect(e))
                if matches!(
                    e.kind(),
                    io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                ) => {}
            Err(e) => note(json, &format!("pid {pid}: {e}")),
            Ok(Reply::Error(e)) => note(json, &format!("pid {pid}: {e}")),
            Ok(Reply::Ok | Reply::Accepted(_) | Reply::Print(_)) => {
                note(json, &format!("pid {pid}: no status in the reply"));
            }
        }
    }
    if answered == 0 {
        eprintln!("claude-autopilot status: no session answered");
        return 2;
    }
    0
}

/// A line about a wrapper that did not answer: with the blocks, or on
/// stderr under `--json` (stdout stays one reply per line).
fn note(json: bool, text: &str) {
    if json {
        eprintln!("{text}");
    } else {
        println!("{text}");
    }
}

fn print_status(v: &Value, json: bool) {
    if json {
        println!("{v}");
    } else {
        print!("{}", report::render(v));
    }
}

/// The `<pid>.sock` files in `dir`, by pid.
fn sockets(dir: &Path) -> Vec<(u32, PathBuf)> {
    let mut v: Vec<(u32, PathBuf)> = std::fs::read_dir(dir)
        .map(|d| {
            d.filter_map(Result::ok)
                .filter_map(|e| {
                    let name = e.file_name().into_string().ok()?;
                    let pid = name.strip_suffix(".sock")?.parse().ok()?;
                    Some((pid, e.path()))
                })
                .collect()
        })
        .unwrap_or_default();
    v.sort_unstable();
    v
}

/// Starts one exchange with the wrapper at `sock` on its own thread: a
/// wrapper that never answers costs the deadline, never a hang.
fn start(sock: PathBuf, line: String) -> Receiver<Result<Reply, Failure>> {
    start_with_fd(sock, line, None)
}

/// [`start`], passing `fd` with the message (`SCM_RIGHTS`).
pub(crate) fn start_with_fd(
    sock: PathBuf,
    line: String,
    fd: Option<OwnedFd>,
) -> Receiver<Result<Reply, Failure>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(talk(&sock, &line, fd.as_ref()));
    });
    rx
}

/// The exchange's result, or [`Failure::NoReply`] once `deadline` passes.
pub(crate) fn finish(
    rx: &Receiver<Result<Reply, Failure>>,
    deadline: Instant,
) -> Result<Reply, Failure> {
    rx.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        .unwrap_or(Err(Failure::NoReply))
}

/// One message line out (with `fd` on its first bytes), one reply line back.
fn talk(sock: &Path, line: &str, fd: Option<&OwnedFd>) -> Result<Reply, Failure> {
    let mut s = UnixStream::connect(sock).map_err(Failure::Connect)?;
    let mut bytes = line.as_bytes();
    if let Some(fd) = fd {
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut cmsg = SendAncillaryBuffer::new(&mut space);
        let fds = [fd.as_fd()];
        cmsg.push(SendAncillaryMessage::ScmRights(&fds));
        let n = rustix::net::sendmsg(&s, &[IoSlice::new(bytes)], &mut cmsg, SendFlags::empty())
            .map_err(|e| Failure::Broken(format!("send: {e}")))?;
        bytes = &bytes[n..];
    }
    s.write_all(bytes)
        .map_err(|e| Failure::Broken(format!("send: {e}")))?;
    let mut reply = Vec::new();
    BufReader::new(s.take(MAX_LINE as u64 + 1))
        .read_until(b'\n', &mut reply)
        .map_err(|e| Failure::Broken(format!("reply: {e}")))?;
    if reply.last() == Some(&b'\n') {
        reply.pop();
    }
    Reply::parse(&reply).map_err(|e| Failure::Broken(format!("reply: {e}")))
}
