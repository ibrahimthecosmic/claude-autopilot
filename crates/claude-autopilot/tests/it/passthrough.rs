//! Pass-through (I1): the session sees a terminal, its arguments, its size and resizes; keys reach it; its exit status comes back.

use std::process::Command;
use std::time::{Duration, Instant};

use rustix::process::{Pid, Signal, WaitOptions};

use crate::harness::{fake_claude, set_size, start};

#[test]
fn session_gets_args_a_controlling_terminal_and_the_size() {
    let fake = fake_claude("args");
    let mut w = start(&fake, &["--model", "opus", "fix the bug"], 33, 101);
    // The wrapper adds its settings file first; the user's arguments follow
    // unchanged.
    let settings = w.dir.join(format!(
        "run/claude-autopilot/{}.settings.json",
        w.child.id()
    ));
    assert_eq!(
        w.printed("ARGS"),
        format!("--settings {} --model opus fix the bug", settings.display())
    );
    assert!(w.output.contains("TTY:yes"), "{}", w.output);
    assert!(w.output.contains("CTTY:yes"), "{}", w.output);
    assert!(w.output.contains("SIZE:33 101"), "{}", w.output);
    assert!(w.output.contains("NESTED:1"), "{}", w.output);
    w.send(b"exit\r");
    w.expect("GOT:exit");
    assert_eq!(w.exit_code().expect("wait"), 7);
}

#[test]
fn keys_reach_the_session_in_raw_mode() {
    let fake = fake_claude("keys");
    let mut w = start(&fake, &[], 24, 80);
    w.expect("READY");
    w.send(b"hello world\r");
    w.expect("GOT:hello world");
    w.send(b"exit\r");
    assert_eq!(w.exit_code().expect("wait"), 7);
}

#[test]
fn resize_reaches_the_session() {
    let fake = fake_claude("resize");
    let mut w = start(&fake, &[], 24, 80);
    w.expect("READY");
    set_size(&w.master, 50, 132);
    // The test's pty is not the wrapper's controlling terminal, so the
    // kernel sends no SIGWINCH: send it as a terminal emulator would.
    w.signal(Signal::WINCH);
    w.expect("WINCH:50 132");
    w.send(b"exit\r");
    assert_eq!(w.exit_code().expect("wait"), 7);
}

#[test]
fn sigterm_is_forwarded_and_reported_as_128_plus_signal() {
    let fake = fake_claude("term");
    let mut w = start(&fake, &[], 24, 80);
    w.expect("READY");
    w.signal(Signal::TERM);
    assert_eq!(w.exit_code().expect("wait"), 128 + 15);
}

#[test]
fn not_a_terminal_execs_the_real_claude_directly() {
    let fake = fake_claude("direct");
    let out = Command::new(env!("CARGO_BIN_EXE_claude-autopilot"))
        .arg("-p")
        .arg("hi")
        .env("CLAUDE_AUTOPILOT_CLAUDE", &fake)
        .env_remove("CLAUDE_AUTOPILOT_ACTIVE")
        .output()
        .expect("runs");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("ARGS:-p hi"), "{text}");
    assert!(text.contains("TTY:no"), "{text}");
    // Exec'd, not wrapped: no marker, and the fake's own EOF status.
    assert!(text.contains("NESTED:\n"), "{text}");
    assert_eq!(out.status.code(), Some(3));
}

#[test]
fn ctrl_z_suspends_the_session_and_fg_resumes_it() {
    // The fake reads a cooked terminal, so Ctrl-Z makes the kernel send its
    // group SIGTSTP: the same stop real Claude Code raises on itself.
    let fake = fake_claude("suspend");
    let mut w = start(&fake, &[], 24, 80);
    w.expect("READY");
    w.send(b"\x1a");
    let pid = Pid::from_child(&w.child);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let st = rustix::process::waitpid(Some(pid), WaitOptions::NOHANG | WaitOptions::UNTRACED)
            .expect("the wrapper is this test's child");
        if st.is_some_and(|(_, st)| st.stopped()) {
            break;
        }
        assert!(Instant::now() < deadline, "Ctrl-Z did not stop the wrapper");
        std::thread::sleep(Duration::from_millis(20));
    }
    // What a shell's `fg` sends.
    w.signal(Signal::CONT);
    // At once: keys typed right after `fg`, before raw mode is back, still
    // reach the session.
    w.send(b"after\r");
    w.expect("GOT:after");
    w.send(b"exit\r");
    assert_eq!(w.exit_code().expect("wait"), 7);
}
