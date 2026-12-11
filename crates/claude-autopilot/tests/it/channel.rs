//! Channels: the runtime directory, the control socket, the log and the client subcommands reaching (or failing to reach) a wrapper.

use std::io::Read;
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::harness::{ask, client, dead_socket, fake_claude, start, start_with, test_dir};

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
        "config IDLE_GUARD=30s (default)".to_owned(),
        "config HANDOFF_AT=350000 (default)".to_owned(),
        "config CONTEXT_WINDOW=1000000 (default)".to_owned(),
        "config QUOTA_WARN_AT=90 (default)".to_owned(),
        "config QUOTA_WEEKLY_WARN_AT=QUOTA_WARN_AT (default)".to_owned(),
        "config RESET_MARGIN=5m (default)".to_owned(),
        "config CSWAP=".to_owned(),
        "config POWEROFF_DELAY=1m (default)".to_owned(),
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

const STOP: &[u8] = br#"{"hook_event_name":"Stop","session_id":"s1","stop_hook_active":false}"#;

#[test]
fn hook_without_a_socket_prints_nothing_and_exits_0() {
    let (out, took) = client(&["hook", "Stop"], &[], STOP);
    assert!(out.stdout.is_empty(), "{:?}", out.stdout);
    assert!(out.stderr.is_empty(), "{:?}", out.stderr);
    assert_eq!(out.status.code(), Some(0));
    assert!(took < Duration::from_secs(1), "took {took:?}");
    // A socket nobody listens on (a crashed wrapper's file): the same.
    let dir = test_dir("hook-gone");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let gone = dir.join("1.sock").display().to_string();
    let (out, _) = client(&["hook", "Stop"], &[("CLAUDE_AUTOPILOT_SOCK", &gone)], STOP);
    assert!(out.stdout.is_empty() && out.stderr.is_empty());
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn hook_with_a_dead_socket_gives_up_within_3s() {
    let dir = test_dir("hook-dead");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    let sock = dir.join("1.sock");
    let _hung = dead_socket(&sock);
    let sock = sock.display().to_string();
    let (out, took) = client(&["hook", "Stop"], &[("CLAUDE_AUTOPILOT_SOCK", &sock)], STOP);
    assert!(out.stdout.is_empty(), "{:?}", out.stdout);
    assert_eq!(out.status.code(), Some(0));
    assert!(
        took >= Duration::from_millis(2_900) && took < Duration::from_millis(3_900),
        "took {took:?}"
    );
}

#[test]
fn client_subcommands_run_inside_a_session() {
    let fake = fake_claude("inside");
    let mut w = start(&fake, &[], 24, 80);
    let _ = w.sock();
    let exe = env!("CARGO_BIN_EXE_claude-autopilot");
    // `status` inside the session asks its own wrapper, never a nested claude.
    w.send(format!("run:'{exe}' status --json\r").as_bytes());
    w.expect("RAN:");
    assert!(w.output.contains("\"state\":\"Starting\""), "{}", w.output);
    assert!(w.output.contains("RAN:0"), "{}", w.output);
    // A hook with a terminal on stdin prints its usage instead of waiting.
    w.send(format!("run:'{exe}' hook Stop\r").as_bytes());
    w.expect("RAN:2");
    assert!(
        w.output.contains("usage: claude-autopilot hook"),
        "{}",
        w.output
    );
    w.send(b"exit\r");
    assert_eq!(w.exit_code().expect("wait"), 7);
}

#[test]
fn status_outside_a_session_asks_every_wrapper() {
    let fake = fake_claude("status-all");
    let mut w = start(&fake, &[], 24, 80);
    let _ = w.sock();
    let pid = w.child.id();
    let rt = w.dir.join("run/claude-autopilot");
    // A crashed wrapper's file is skipped; a hung one is reported.
    std::fs::write(rt.join("1.sock"), b"").expect("stale file");
    let _hung = dead_socket(&rt.join("2.sock"));
    let run = w.dir.join("run").display().to_string();
    let env = [("XDG_RUNTIME_DIR", run.as_str())];

    let (out, took) = client(&["status"], &env, b"");
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(text.contains(&format!("pid {pid}  cwd ")), "{text}");
    assert!(text.contains("state Starting"), "{text}");
    assert!(text.contains("pid 2: no reply"), "{text}");
    assert!(!text.contains("pid 1:"), "{text}");
    assert!(
        took < Duration::from_secs(4),
        "one deadline for all: {took:?}"
    );

    let (out, _) = client(&["status", "--json"], &env, b"");
    let lines: Vec<Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).expect("one JSON reply per line"))
        .collect();
    assert_eq!(lines.len(), 1);
    assert_eq!(lines[0]["pid"], pid);

    let none = w.dir.join("none").display().to_string();
    let (out, _) = client(&["status"], &[("XDG_RUNTIME_DIR", none.as_str())], b"");
    assert_eq!(out.status.code(), Some(2));
    w.send(b"exit\r");
    assert_eq!(w.exit_code().expect("wait"), 7);
}
