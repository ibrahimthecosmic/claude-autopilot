//! The `request` CLI: exit codes, rejections, the pidfd taken at request time.

use std::process::Command;

use crate::harness::{client, dead_socket, fake_claude, start, test_dir};

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn request_outside_autopilot_exits_2() {
    let (out, _) = client(&["request", "cancel"], &[], b"");
    assert_eq!(out.status.code(), Some(2));
    assert!(
        text(&out.stderr).contains("not running under claude-autopilot"),
        "{out:?}"
    );
    // A usage error under a session is 2 as well.
    let (out, _) = client(
        &["request", "compact", "--frobnicate"],
        &[("CLAUDE_AUTOPILOT_SOCK", "/nonexistent.sock")],
        b"",
    );
    assert_eq!(out.status.code(), Some(2), "{out:?}");
    assert!(text(&out.stderr).contains("usage:"), "{out:?}");
}

#[test]
fn request_with_a_dead_socket_exits_3() {
    let dir = test_dir("request-dead");
    std::fs::create_dir_all(&dir).expect("temp dir is writable");
    let sock = dir.join("hung.sock");
    let _hung = dead_socket(&sock);
    let sock = sock.display().to_string();
    let (out, took) = client(
        &["request", "cancel"],
        &[("CLAUDE_AUTOPILOT_SOCK", &sock)],
        b"",
    );
    assert_eq!(out.status.code(), Some(3), "{out:?}");
    assert!(took.as_secs() < 5, "gave up after {took:?}");
    let gone = dir.join("gone.sock").display().to_string();
    let (out, _) = client(
        &["request", "cancel"],
        &[("CLAUDE_AUTOPILOT_SOCK", &gone)],
        b"",
    );
    assert_eq!(out.status.code(), Some(3), "{out:?}");
}

#[test]
fn rejected_request_exits_1_with_the_reason() {
    let fake = fake_claude("request-reject");
    let mut w = start(&fake, &[], 24, 80);
    let sock = w.sock();
    let env = [("CLAUDE_AUTOPILOT_SOCK", sock.as_str())];
    // Accepted: 0 and the wrapper's message.
    let (out, _) = client(&["request", "cancel"], &env, b"");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert_eq!(text(&out.stdout), "nothing to cancel\n");
    // Rejected by the CLI: empty instructions; a wait file in a missing directory.
    let (out, _) = client(&["request", "compact"], &env, b"  \n");
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(
        text(&out.stderr).contains("rejected: the instructions are empty"),
        "{out:?}"
    );
    let (out, _) = client(
        &[
            "request",
            "compact",
            "--then",
            "wait",
            "--wait-file",
            "/nonexistent/dir/done",
        ],
        &env,
        b"keep the task",
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(text(&out.stderr).contains("does not exist"), "{out:?}");
    // Accepted by the wrapper and visible in its status.
    let (out, _) = client(&["request", "compact"], &env, b"keep the task");
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(
        text(&out.stdout).contains("/compact will be typed"),
        "{out:?}"
    );
    let (out, _) = client(&["status"], &env, b"");
    assert!(
        text(&out.stdout).contains("request compact then continue"),
        "{out:?}"
    );
    w.expect_log("request accepted: compact then continue");
    w.send(b"exit\r");
    assert_eq!(w.exit_code().expect("wait"), 7);
}

#[test]
fn a_dead_pid_is_rejected_at_request_time() {
    let mut child = Command::new("true").spawn().expect("true runs");
    let pid = child.id().to_string();
    child.wait().expect("reaped");
    let (out, _) = client(
        &["request", "compact", "--then", "wait", "--wait-pid", &pid],
        &[("CLAUDE_AUTOPILOT_SOCK", "/nonexistent.sock")],
        b"keep the task",
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(
        text(&out.stderr).contains(&format!("pid {pid} is not running")),
        "{out:?}"
    );
}

#[test]
fn request_poweroff_without_the_opt_in_exits_1() {
    let fake = fake_claude("request-poweroff");
    let mut w = start(&fake, &[], 24, 80);
    let sock = w.sock();
    let (out, _) = client(
        &["request", "poweroff"],
        &[("CLAUDE_AUTOPILOT_SOCK", &sock)],
        b"",
    );
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(
        text(&out.stderr).contains("poweroff is not allowed in this session"),
        "{out:?}"
    );
    w.send(b"exit\r");
    assert_eq!(w.exit_code().expect("wait"), 7);
}
