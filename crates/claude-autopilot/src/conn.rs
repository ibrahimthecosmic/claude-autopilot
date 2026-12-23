//! The control socket's connections: listening on the socket, and reading one message line and its descriptors from a client.
//!
//! Spec: specs/autopilot.md "Processes and channels".

use std::io::{self, IoSliceMut};
use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::time::Duration;

use claude_autopilot_core::protocol::MAX_LINE;
use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags};

/// One client's connection.
pub struct Conn {
    pub stream: UnixStream,
    pub buf: Vec<u8>,
    pub deadline: Duration,
    /// Descriptors that came with the message (a `--wait-pid` pidfd).
    pub fds: Vec<OwnedFd>,
}

/// What reading a connection gave.
pub enum ReadOutcome {
    /// Nothing complete yet.
    Pending,
    /// One message line.
    Line(Vec<u8>),
    /// Closed before sending anything.
    Closed,
    /// Longer than [`MAX_LINE`].
    TooLong,
}

/// Listens on `path`, mode 0600. A file of that name can only be a dead
/// process's leftover (the name is this process's pid), so it is removed.
pub fn bind(path: &Path) -> io::Result<UnixListener> {
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// Reads what has arrived on `c`, without blocking.
pub fn read_conn(c: &mut Conn) -> ReadOutcome {
    let mut chunk = [0u8; 8192];
    let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
    loop {
        if let Some(nl) = c.buf.iter().position(|&b| b == b'\n') {
            c.buf.truncate(nl);
            return ReadOutcome::Line(std::mem::take(&mut c.buf));
        }
        if c.buf.len() > MAX_LINE {
            return ReadOutcome::TooLong;
        }
        let mut cmsg = RecvAncillaryBuffer::new(&mut space);
        let got = rustix::net::recvmsg(
            &c.stream,
            &mut [IoSliceMut::new(&mut chunk)],
            &mut cmsg,
            RecvFlags::CMSG_CLOEXEC,
        );
        for msg in cmsg.drain() {
            if let RecvAncillaryMessage::ScmRights(fds) = msg {
                c.fds.extend(fds);
            }
        }
        match got.map(|r| r.bytes) {
            Ok(0) if c.buf.is_empty() => return ReadOutcome::Closed,
            // A client may end its message by closing instead of a newline.
            Ok(0) => return ReadOutcome::Line(std::mem::take(&mut c.buf)),
            Ok(n) => c.buf.extend_from_slice(&chunk[..n]),
            Err(rustix::io::Errno::INTR) => {}
            Err(_) => return ReadOutcome::Pending,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stale_socket_file_is_replaced() {
        let d = std::env::temp_dir().join(format!("ca-control-{}", std::process::id()));
        std::fs::create_dir_all(&d).expect("temp dir");
        let path = d.join("1.sock");
        std::fs::write(&path, b"left by a dead process").expect("stale file");
        let l = bind(&path).expect("binds over the stale file");
        let meta = std::fs::metadata(&path).expect("socket exists");
        assert_eq!(meta.permissions().mode() & 0o777, 0o600);
        drop(l);
        let _ = std::fs::remove_dir_all(&d);
    }
}
