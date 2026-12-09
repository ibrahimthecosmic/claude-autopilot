//! Status line pass-through: the user's own status line runs on the same JSON and its output is unchanged.

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixListener;
use std::time::Duration;

use serde_json::Value;

use crate::harness::{client, dead_socket, test_dir};

const SNAPSHOT: &str = r#"{"session_id":"s1","model":{"display_name":"Opus"},"rate_limits":{"five_hour":{"used_percentage":12,"resets_at":1765303200}}}"#;

fn sock_path(name: &str) -> String {
    let dir = test_dir(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir.join("w.sock").display().to_string()
}

#[test]
fn user_status_line_output_passes_through_unchanged() {
    let sock = sock_path("sl-pass");
    let listener = UnixListener::bind(&sock).expect("bind");
    let got = std::thread::spawn(move || {
        let (s, _) = listener.accept().expect("the snapshot arrives");
        let mut line = String::new();
        BufReader::new(&s).read_line(&mut line).expect("a line");
        (&s).write_all(b"{\"ok\":true}\n").expect("reply");
        line
    });
    // Output, stderr and exit status are the command's own, and it reads
    // the same bytes Claude Code sent.
    let cmd = r"printf 'line one\n'; cat; printf 'to stderr' >&2; exit 4";
    let (out, _) = client(
        &["statusline"],
        &[
            ("CLAUDE_AUTOPILOT_SOCK", &sock),
            ("CLAUDE_AUTOPILOT_STATUSLINE", cmd),
        ],
        SNAPSHOT.as_bytes(),
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("line one\n{SNAPSHOT}")
    );
    assert_eq!(String::from_utf8_lossy(&out.stderr), "to stderr");
    assert_eq!(out.status.code(), Some(4));

    let line = got.join().expect("listener thread");
    let v: Value = serde_json::from_str(&line).expect("JSON line");
    assert_eq!(v["event"], "snapshot");
    assert_eq!(v["snapshot"]["session_id"], "s1");
    assert_eq!(
        v["snapshot"]["rate_limits"]["five_hour"]["used_percentage"],
        12
    );
}

#[test]
fn no_user_status_line_prints_nothing() {
    let (out, _) = client(&["statusline"], &[], SNAPSHOT.as_bytes());
    assert!(out.stdout.is_empty(), "{:?}", out.stdout);
    assert!(out.stderr.is_empty(), "{:?}", out.stderr);
    assert_eq!(out.status.code(), Some(0));

    // A command whose shell cannot start: nothing either (no `sh` on PATH).
    let (out, _) = client(
        &["statusline"],
        &[
            ("CLAUDE_AUTOPILOT_STATUSLINE", "echo hi"),
            ("PATH", "/nonexistent"),
        ],
        SNAPSHOT.as_bytes(),
    );
    assert!(out.stdout.is_empty(), "{:?}", out.stdout);
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn status_line_is_not_delayed_by_a_slow_wrapper() {
    let sock = sock_path("sl-slow");
    let _hung = dead_socket(std::path::Path::new(&sock));
    let (out, took) = client(
        &["statusline"],
        &[
            ("CLAUDE_AUTOPILOT_SOCK", &sock),
            ("CLAUDE_AUTOPILOT_STATUSLINE", "echo hi"),
        ],
        SNAPSHOT.as_bytes(),
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "hi\n");
    assert_eq!(out.status.code(), Some(0));
    assert!(took < Duration::from_secs(1), "took {took:?}");
}
