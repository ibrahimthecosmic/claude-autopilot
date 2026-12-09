//! The pseudo-terminal: opening a pair and spawning the session with the slave as its controlling terminal.
//!
//! The one `unsafe` block of the workspace lives here (D7): `pre_exec`.
//! Spec: specs/autopilot.md "Real binary and pass-through".

use std::ffi::OsString;
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use rustix::fs::{Mode, OFlags};
use rustix::pty::OpenptFlags;
use rustix::termios::Winsize;

/// The master side of a pty whose slave is the session's terminal.
pub struct Pty {
    /// Read the session's output here; write its input here.
    pub master: OwnedFd,
}

impl Pty {
    /// Starts `program` with `args` on a new pty of `size`, under this
    /// binary as its session leader (`leader`) in a new session whose
    /// controlling terminal is the pty: job control, Ctrl-Z, `SIGWINCH` on
    /// resize and `/dev/tty` work as on a real terminal.
    pub fn spawn(
        program: &Path,
        args: &[OsString],
        size: Option<Winsize>,
        env: &[(&str, &str)],
        env_remove: &[&str],
    ) -> io::Result<(Self, Child)> {
        let master =
            rustix::pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC)?;
        rustix::pty::grantpt(&master)?;
        rustix::pty::unlockpt(&master)?;
        let name = rustix::pty::ptsname(&master, Vec::new())?;
        let slave = rustix::fs::open(
            name.as_c_str(),
            OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
            Mode::empty(),
        )?;
        if let Some(ws) = size {
            rustix::termios::tcsetwinsize(&slave, ws)?;
        }
        // /proc/self/exe, not a path: it still runs this binary if an
        // upgrade replaced the file during the session.
        let mut cmd = Command::new("/proc/self/exe");
        cmd.arg0(crate::leader::ARG0).arg(program);
        for key in env_remove {
            cmd.env_remove(key);
        }
        cmd.args(args)
            .envs(env.iter().copied())
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave));
        #[allow(unsafe_code)]
        // SAFETY: the closure runs in the child between fork and exec, where
        // only async-signal-safe work is allowed. It makes two raw system
        // calls through rustix (setsid, then ioctl TIOCSCTTY on fd 0, which
        // std has already pointed at the slave), allocates nothing, takes no
        // lock and touches no shared state. Errors become io::Error through
        // from_raw_os_error, which does not allocate.
        unsafe {
            cmd.pre_exec(|| {
                rustix::process::setsid().map_err(io::Error::from)?;
                rustix::process::ioctl_tiocsctty(rustix::stdio::stdin())
                    .map_err(io::Error::from)?;
                Ok(())
            });
        }
        let child = cmd.spawn()?;
        Ok((Self { master }, child))
    }
}
