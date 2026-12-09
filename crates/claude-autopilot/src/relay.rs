//! The wrapped session's event loop: relays keys, output, resizes and signals between the user's terminal and the pty until the session exits.
//!
//! Spec: specs/autopilot.md "Real binary and pass-through".

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::Path;

use rustix::event::{PollFd, PollFlags, Timespec};
use rustix::process::{Pid, Signal, WaitOptions};

use crate::control::{self, Control};
use crate::pty::Pty;
use crate::settings;
use crate::term::{self, RawMode};

/// Set in the session's environment: a wrapper that finds it set is nested
/// inside another and execs the real claude directly. The session also gets
/// `CLAUDE_AUTOPILOT_CLAUDE`, so a nested wrapper never takes another
/// wrapper copy on `PATH` for the real binary.
pub const NESTED_MARKER: &str = "CLAUDE_AUTOPILOT_ACTIVE";

/// The signals the loop handles, each with its own self-pipe.
const SIGNALS: [i32; 5] = [
    signal_hook::consts::SIGWINCH,
    signal_hook::consts::SIGCHLD,
    signal_hook::consts::SIGTERM,
    signal_hook::consts::SIGHUP,
    signal_hook::consts::SIGINT,
];

/// Runs `program` under a pty until it exits; returns the exit status to
/// report: its code, or 128 + the signal that killed it. `allow_poweroff`:
/// the session was started with `--allow-poweroff`.
pub fn run(program: &Path, args: &[OsString], allow_poweroff: bool) -> io::Result<u8> {
    let mut pipes = Vec::with_capacity(SIGNALS.len());
    for sig in SIGNALS {
        let (rx, tx) = UnixStream::pair()?;
        rx.set_nonblocking(true)?;
        tx.set_nonblocking(true)?;
        signal_hook::low_level::pipe::register(sig, tx)?;
        pipes.push((sig, rx));
    }
    let mut control = Control::start(program, args.len(), allow_poweroff);
    let prepared = control.as_mut().and_then(|c| c.install_settings(args));
    let real = program.to_string_lossy();
    let sock = control
        .as_ref()
        .map(|c| c.sock().to_string_lossy().into_owned());
    let mut env = vec![
        (NESTED_MARKER, "1"),
        ("CLAUDE_AUTOPILOT_CLAUDE", real.as_ref()),
    ];
    let mut env_remove = Vec::new();
    match &sock {
        Some(path) => env.push((control::SOCK_VAR, path.as_str())),
        None => env_remove.push(control::SOCK_VAR),
    }
    match prepared.as_ref().and_then(|p| p.status_line.as_deref()) {
        Some(cmd) => env.push((settings::STATUSLINE_VAR, cmd)),
        None => env_remove.push(settings::STATUSLINE_VAR),
    }
    let args = prepared.as_ref().map_or(args, |p| p.args.as_slice());
    let (pty, child) = Pty::spawn(program, args, term::size(), &env, &env_remove)?;
    let status = relay(&pty, &child, &pipes, control.as_mut());
    if let (Ok(code), Some(c)) = (&status, control.as_mut()) {
        c.on_exit(*code);
    }
    status
}

/// Relays until the session exits; its exit status.
fn relay(
    pty: &Pty,
    child: &std::process::Child,
    pipes: &[(i32, UnixStream)],
    mut control: Option<&mut Control>,
) -> io::Result<u8> {
    let pid = Pid::from_child(child);
    let mut raw = Some(RawMode::enter()?);
    let mut stdin_open = true;
    let mut buf = vec![0u8; 16 * 1024];
    let stdin = rustix::stdio::stdin();
    let mut stdout = io::stdout().lock();
    rustix::io::ioctl_fionbio(&pty.master, true)?;
    if let (Some(c), Some(ws)) = (control.as_deref_mut(), term::size()) {
        c.on_resize(ws.ws_row, ws.ws_col);
    }

    let status = loop {
        let control_fds = control.as_ref().map(|c| c.poll_fds()).unwrap_or_default();
        let mut fds: Vec<PollFd<'_>> = Vec::with_capacity(2 + pipes.len() + control_fds.len());
        fds.push(PollFd::new(&pty.master, PollFlags::IN));
        for (_, rx) in pipes {
            fds.push(PollFd::new(rx, PollFlags::IN));
        }
        let stdin_at = fds.len();
        if stdin_open {
            fds.push(PollFd::new(&stdin, PollFlags::IN));
        }
        let control_at = fds.len();
        for fd in &control_fds {
            fds.push(PollFd::from_borrowed_fd(*fd, PollFlags::IN));
        }
        // Only open connections have deadlines; otherwise the loop sleeps
        // until something happens (I6).
        let timeout = control
            .as_ref()
            .and_then(|c| c.timeout())
            .and_then(|d| Timespec::try_from(d).ok());
        match rustix::event::poll(&mut fds, timeout.as_ref()) {
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => continue,
            Err(e) => return Err(e.into()),
        }
        let ready: Vec<bool> = fds.iter().map(|f| !f.revents().is_empty()).collect();
        drop(fds);
        drop(control_fds);
        if let Some(c) = control.as_deref_mut() {
            c.on_ready(&ready[control_at..]);
        }

        if ready[0] && !copy_out(&pty.master, &mut buf, &mut stdout, control.as_deref_mut())? {
            // The slave side closed: the session is gone or going.
            break wait_exit(pid)?;
        }
        if stdin_open && ready[stdin_at] {
            match rustix::io::read(stdin, &mut buf) {
                Ok(0) => stdin_open = false,
                Ok(n) => {
                    write_all(pty.master.as_fd(), &buf[..n])?;
                    if let Some(c) = control.as_deref_mut() {
                        c.on_input(&buf[..n]);
                    }
                }
                Err(rustix::io::Errno::INTR | rustix::io::Errno::AGAIN) => {}
                Err(_) => stdin_open = false,
            }
        }
        if let Some(c) = control.as_deref_mut() {
            let typed = c.take_typed();
            if !typed.is_empty() {
                write_all(pty.master.as_fd(), &typed)?;
            }
        }
        for (i, (sig, rx)) in pipes.iter().enumerate() {
            if !ready[1 + i] {
                continue;
            }
            drain(rx);
            match *sig {
                signal_hook::consts::SIGWINCH => {
                    if let (Some(ws), Some(c)) = (resize(pty), control.as_deref_mut()) {
                        c.on_resize(ws.ws_row, ws.ws_col);
                    }
                }
                signal_hook::consts::SIGCHLD => {
                    if let Some(st) = reap(pid, &mut raw, pty)? {
                        // Flush what the session wrote before it exited.
                        while copy_out(&pty.master, &mut buf, &mut stdout, None)? {}
                        drop(raw.take());
                        return Ok(st);
                    }
                }
                other => {
                    let s = Signal::from_named_raw(other).unwrap_or(Signal::TERM);
                    let _ = rustix::process::kill_process(pid, s);
                }
            }
        }
    };
    drop(raw.take());
    Ok(status)
}

/// Copies available session output to the terminal, and to the control
/// channel's screen; false once the slave side is closed (EIO on Linux).
fn copy_out(
    master: &impl AsFd,
    buf: &mut [u8],
    out: &mut impl Write,
    mut control: Option<&mut Control>,
) -> io::Result<bool> {
    loop {
        match rustix::io::read(master, &mut *buf) {
            Ok(0) | Err(rustix::io::Errno::IO) => return Ok(false),
            Ok(n) => {
                out.write_all(&buf[..n])?;
                out.flush()?;
                if let Some(c) = control.as_deref_mut() {
                    c.on_output(&buf[..n]);
                }
            }
            Err(rustix::io::Errno::AGAIN) => return Ok(true),
            Err(rustix::io::Errno::INTR) => {}
            Err(e) => return Err(e.into()),
        }
    }
}

/// Writes all of `data` to a non-blocking fd, waiting for room when full.
fn write_all(fd: BorrowedFd<'_>, mut data: &[u8]) -> io::Result<()> {
    while !data.is_empty() {
        match rustix::io::write(fd, data) {
            Ok(n) => data = &data[n..],
            Err(rustix::io::Errno::AGAIN) => {
                let mut p = [PollFd::new(&fd, PollFlags::OUT)];
                let _ = rustix::event::poll(&mut p, None);
            }
            Err(rustix::io::Errno::INTR) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

fn drain(rx: &UnixStream) {
    let mut sink = [0u8; 64];
    while matches!((&*rx).read(&mut sink), Ok(n) if n > 0) {}
}

/// Gives the pty the terminal's current size; the kernel then sends the
/// session `SIGWINCH`.
fn resize(pty: &Pty) -> Option<rustix::termios::Winsize> {
    let ws = term::size()?;
    let _ = rustix::termios::tcsetwinsize(&pty.master, ws);
    Some(ws)
}

/// Handles a `SIGCHLD`: the session exited (its status), or stopped (Ctrl-Z
/// inside Claude Code stopped claude, then its leader: hand the terminal
/// back to the shell by stopping ourselves, and resume both on `fg`).
fn reap(pid: Pid, raw: &mut Option<RawMode>, pty: &Pty) -> io::Result<Option<u8>> {
    loop {
        let Some((_, st)) =
            rustix::process::waitpid(Some(pid), WaitOptions::NOHANG | WaitOptions::UNTRACED)?
        else {
            return Ok(None);
        };
        if st.stopped() {
            drop(raw.take());
            // Stops this process until the shell's `fg` sends SIGCONT.
            let _ = rustix::process::kill_process(rustix::process::getpid(), Signal::STOP);
            *raw = Some(RawMode::enter()?);
            resize(pty);
            let _ = rustix::process::kill_process_group(pid, Signal::CONT);
            continue;
        }
        if let Some(code) = exit_code(st) {
            return Ok(Some(code));
        }
    }
}

/// Blocks until the session has exited; its exit status.
fn wait_exit(pid: Pid) -> io::Result<u8> {
    loop {
        if let Some((_, st)) = rustix::process::waitpid(Some(pid), WaitOptions::empty())?
            && let Some(code) = exit_code(st)
        {
            return Ok(code);
        }
    }
}

/// The status to report for a process that ended: its code, or 128 + the
/// signal that killed it.
pub(crate) fn exit_code(st: rustix::process::WaitStatus) -> Option<u8> {
    if let Some(code) = st.exit_status() {
        return Some(u8::try_from(code & 0xff).unwrap_or(1));
    }
    st.terminating_signal()
        .map(|sig| u8::try_from(128 + (sig & 0x7f)).unwrap_or(1))
}
