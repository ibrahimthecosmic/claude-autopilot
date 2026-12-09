//! The accounts screen on the terminal: raw mode and the alternate screen around the core editor, keys read and lines drawn, the policy file saved atomically.
//!
//! No timers and no background work: it blocks in `poll` on the terminal
//! and the signals it handles.
//! Spec: specs/accounts.md "The accounts screen".

use std::fs::{DirBuilder, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::SystemTime;

use claude_autopilot_core::accounts_editor::{Editor, Effect, Style, parse_keys};
use claude_autopilot_core::accounts_view;
use claude_autopilot_core::policy::Policy;
use rustix::event::{PollFd, PollFlags};

use crate::accounts::{Context, cswap_list, unix_now};
use crate::term::{self, RawMode};

/// The signals the screen handles: a resize redraws, the others end it
/// with the terminal restored.
const SIGNALS: [i32; 3] = [
    signal_hook::consts::SIGWINCH,
    signal_hook::consts::SIGTERM,
    signal_hook::consts::SIGHUP,
];

/// The alternate screen and a hidden cursor while alive, raw mode with
/// them; all restored on drop (return, `?`, panic unwinding).
struct Screen {
    _raw: RawMode,
}

impl Screen {
    fn enter() -> io::Result<Self> {
        let raw = RawMode::enter()?;
        let mut out = io::stdout().lock();
        out.write_all(b"\x1b[?1049h\x1b[?25l")?;
        out.flush()?;
        Ok(Screen { _raw: raw })
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let mut out = io::stdout().lock();
        let _ = out.write_all(b"\x1b[0m\x1b[?25h\x1b[?1049l");
        let _ = out.flush();
    }
}

/// When the file was read: its modification time and size (`None`: no file).
type Stamp = Option<(SystemTime, u64)>;

fn stamp(path: &Path) -> Stamp {
    let m = std::fs::metadata(path).ok()?;
    Some((m.modified().ok()?, m.len()))
}

/// Runs the screen; the exit status.
pub fn run(ctx: &Context) -> u8 {
    let mut pipes = Vec::with_capacity(SIGNALS.len());
    for sig in SIGNALS {
        let Ok((rx, tx)) = UnixStream::pair() else {
            eprintln!("claude-autopilot accounts: no signal pipe");
            return 1;
        };
        if rx.set_nonblocking(true).is_err()
            || tx.set_nonblocking(true).is_err()
            || signal_hook::low_level::pipe::register(sig, tx).is_err()
        {
            eprintln!("claude-autopilot accounts: cannot handle signal {sig}");
            return 1;
        }
        pipes.push((sig, rx));
    }
    let screen = match Screen::enter() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("claude-autopilot accounts: the terminal: {e}");
            return 1;
        }
    };
    draw_lines(&[("reading cswap list…".to_owned(), Style::Plain)]);
    let (policy, state, rejected) = ctx.policy();
    let mut loaded = ctx.path.as_deref().and_then(stamp);
    let listed = cswap_list(&ctx.cswap);
    let status = match (&listed, rejected) {
        (Err(e), _) => format!("cswap list failed: {e}; showing the policy file's accounts"),
        (Ok(_), true) => format!("{state}; saving replaces it"),
        (Ok(_), false) => state,
    };
    let rows = accounts_view::rows(&policy, listed.as_ref().ok());
    let mut ed = Editor::new(rows, policy, ctx.base_warn, ctx.base_source, status);
    let code = loop {
        draw(&ed);
        let stdin = rustix::stdio::stdin();
        let mut fds = vec![PollFd::new(&stdin, PollFlags::IN)];
        fds.extend(pipes.iter().map(|(_, rx)| PollFd::new(rx, PollFlags::IN)));
        match rustix::event::poll(&mut fds, None) {
            Ok(_) => {}
            Err(rustix::io::Errno::INTR) => continue,
            Err(_) => break 1,
        }
        let ready: Vec<bool> = fds.iter().map(|f| !f.revents().is_empty()).collect();
        drop(fds);
        let mut end = None;
        for (i, (sig, rx)) in pipes.iter().enumerate() {
            if ready[i + 1] {
                let mut buf = [0u8; 64];
                while rustix::io::read(rx.as_fd(), &mut buf).is_ok_and(|n| n > 0) {}
                if *sig != signal_hook::consts::SIGWINCH {
                    end = Some(128 + u8::try_from(*sig).unwrap_or(0));
                }
            }
        }
        if let Some(code) = end {
            break code;
        }
        if !ready[0] {
            continue;
        }
        let mut buf = [0u8; 256];
        let n = match rustix::io::read(rustix::stdio::stdin(), &mut buf) {
            Ok(0) => break 0,
            Ok(n) => n,
            Err(rustix::io::Errno::INTR | rustix::io::Errno::AGAIN) => continue,
            Err(_) => break 1,
        };
        let mut quit = false;
        for k in parse_keys(&buf[..n]) {
            match ed.key(k) {
                Effect::None => {}
                Effect::Quit => quit = true,
                Effect::Refresh => {
                    ed.set_status("reading cswap list…".to_owned());
                    draw(&ed);
                    match cswap_list(&ctx.cswap) {
                        Ok(list) => {
                            ed.refreshed(accounts_view::rows(&ed.policy(), Some(&list)));
                            ed.set_status("refreshed".to_owned());
                        }
                        Err(e) => ed.set_status(format!("cswap list failed: {e}")),
                    }
                }
                Effect::Save { force, quit: then } => {
                    if save(ctx, &mut ed, &mut loaded, force, then) && then {
                        quit = true;
                    }
                }
            }
            if quit {
                break;
            }
        }
        if quit {
            break 0;
        }
    };
    drop(screen);
    code
}

/// Saves the editor's policy; true when saved.
fn save(ctx: &Context, ed: &mut Editor, loaded: &mut Stamp, force: bool, quit: bool) -> bool {
    let Some(path) = ctx.path.as_deref() else {
        ed.set_status("no HOME or XDG_CONFIG_HOME: nowhere to save".to_owned());
        return false;
    };
    if !force && stamp(path) != *loaded {
        ed.ask_overwrite(quit);
        return false;
    }
    let was_link = std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
    let policy: Policy = ed.policy();
    match write_atomic(path, policy.render().as_bytes()) {
        Ok(()) => {
            *loaded = stamp(path);
            ed.saved(policy);
            if was_link {
                ed.set_status(format!(
                    "saved; {} was a symlink and is now a file",
                    path.display()
                ));
            }
            true
        }
        Err(e) => {
            ed.set_status(format!("not saved: {e}"));
            false
        }
    }
}

/// Writes `bytes` to a temporary file beside `path` (0600, synced) and
/// renames it over `path`, so a reader never sees half a file; the
/// directory is created 0700 when missing.
fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let tmp = dir.join(format!(".accounts.{}.tmp", std::process::id()));
    let result = (|| {
        let mut f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

fn draw(ed: &Editor) {
    let (rows, cols) = term::size().map_or((24, 80), |w| (w.ws_row, w.ws_col));
    draw_lines(&ed.render(rows, cols, unix_now()));
}

fn draw_lines(lines: &[(String, Style)]) {
    let mut out = Vec::new();
    out.extend_from_slice(b"\x1b[H");
    for (i, (text, style)) in lines.iter().enumerate() {
        let on: &[u8] = match style {
            Style::Plain => b"",
            Style::Bold => b"\x1b[1m",
            Style::Selected => b"\x1b[7m",
            Style::Dim => b"\x1b[2m",
        };
        out.extend_from_slice(on);
        out.extend_from_slice(text.as_bytes());
        out.extend_from_slice(b"\x1b[0m\x1b[K");
        if i + 1 < lines.len() {
            out.extend_from_slice(b"\r\n");
        }
    }
    out.extend_from_slice(b"\x1b[J");
    let mut stdout = io::stdout().lock();
    let _ = stdout.write_all(&out);
    let _ = stdout.flush();
}
