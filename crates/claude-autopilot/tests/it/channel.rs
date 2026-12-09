//! Channels: the runtime directory, the control socket, the log and the client subcommands reaching (or failing to reach) a wrapper.

use std::io::Read;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::harness::{ask, fake_claude, start, start_with};

fn status(sock: &str) -> Value {
    let reply = ask(sock, "{\"request\":\"status\"}\n");
    let v: Value = serde_json::from_str(&reply).expect("reply is JSON");
    assert_eq!(v["ok"], Value::Bool(true), "{reply}");
    v["status"].clone()
}

#[test]
fn runtime_dir_with_another_mode_runs_plain_pass_through() {
    let fake = fake_claude("mode");
    let rt = fake.parent().expect("dir").join("run/claude-autopilot");
    std::fs::create_dir(&rt).expect("runtime dir");
    std::fs::set_permissions(&rt, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    // An inherited socket variable must not reach the session either.
    let mut w = start_with(&fake, &[], 24, 80, &[("CLAUDE_AUTOPILOT_SOCK", "/bogus")]);
    assert_eq!(w.sock(), "");
    w.expect_log("runtime directory refused");
    assert!(w.log().contains("mode 755"));
    w.send(b"exit\r");
    assert_eq!(w.exit_code().expect("wait"), 7, "the session still runs");
}

#[test]
fn socket_path_is_exported_with_mode_0600() {
    let fake = fake_claude("export");
    let mut w = start(&fake, &[], 24, 80);
    let sock = w.sock();
    let pid = w.child.id();
    let expected = w.dir.join(format!("run/claude-autopilot/{pid}.sock"));
    assert_eq!(sock, expected.display().to_string());
    let meta = std::fs::metadata(&sock).expect("socket exists");
    assert!(meta.file_type().is_socket());
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    let dir_mode = std::fs::metadata(expected.parent().expect("dir"))
        .expect("dir")
        .permissions()
        .mode();
    assert_eq!(dir_mode & 0o777, 0o700);

    let st = status(&sock);
    assert_eq!(st["state"], "Starting");
    assert_eq!(st["pid"], pid);
    w.send(b"exit\r");
    assert_eq!(w.exit_code().expect("wait"), 7);
}

#[test]
fn socket_is_removed_on_exit() {
    let fake = fake_claude("removed");
    let mut w = start(&fake, &[], 24, 80);
    let sock = w.sock();
    assert!(std::path::Path::new(&sock).exists());
    w.send(b"exit\r");
    assert_eq!(w.exit_code().expect("wait"), 7);
    assert!(!std::path::Path::new(&sock).exists(), "{sock} left behind");
    assert!(w.log().contains("session exited with status 7"));
}

#[test]
fn silent_client_is_dropped_after_the_deadline() {
    let fake = fake_claude("silent");
    let mut w = start(&fake, &[], 24, 80);
    let sock = w.sock();
    let mut silent = UnixStream::connect(&sock).expect("connect");
    silent
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("timeout");
    let t0 = Instant::now();
    // The wrapper keeps serving others meanwhile.
    assert_eq!(status(&sock)["state"], "Starting");
    let mut buf = [0u8; 16];
    let n = silent.read(&mut buf).expect("closed, not timed out");
    let waited = t0.elapsed();
    assert_eq!(n, 0, "closed without a reply");
    assert!(
        waited >= Duration::from_millis(900) && waited < Duration::from_secs(3),
        "dropped after {waited:?}"
    );
    w.expect_log("sent no message within 1 s");
    w.send(b"exit\r");
    assert_eq!(w.exit_code().expect("wait"), 7);
}

#[test]
fn log_starts_with_the_header_lines() {
    let fake = fake_claude("header");
    let mut w = start(&fake, &["--model", "opus"], 24, 80);
    let sock = w.sock();
    let log = w.expect_log("control socket");
    let lines: Vec<&str> = log.lines().collect();
    let pid = w.child.id();
    let want = [
        format!("claude-autopilot {} pid {pid}", env!("CARGO_PKG_VERSION")),
        format!("real claude {} with 2 arguments", fake.display()),
        "cwd ".to_owned(),
        "settings: built-in defaults".to_owned(),
        "poweroff: not allowed".to_owned(),
        format!("control socket {sock}"),
    ];
    for (line, want) in lines.iter().zip(&want) {
        // `2026-12-09T14:30:05.123Z ` then the text.
        let (ts, text) = line.split_once(' ').expect("timestamped");
        assert!(ts.len() == 24 && ts.ends_with('Z'), "{line}");
        assert!(text.starts_with(want.as_str()), "{line:?} vs {want:?}");
    }
    let log_path = status(&sock)["log"].as_str().expect("log path").to_owned();
    assert!(log_path.starts_with(&w.dir.join("state").display().to_string()));
    w.send(b"exit\r");
    assert_eq!(w.exit_code().expect("wait"), 7);
}
