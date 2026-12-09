//! Poweroff end to end: a session with the opt-in, fake `busctl` and `systemctl` first on `PATH`.
//!
//! Spec: specs/autopilot.md "Poweroff".

use std::time::{Duration, Instant};

use serde_json::json;

use crate::compaction::{idle_session, turn, wait_state};
use crate::harness::client;
use crate::session::Session;

fn request_poweroff(s: &Session) -> std::process::Output {
    client(
        &["request", "poweroff"],
        &[("CLAUDE_AUTOPILOT_SOCK", s.sock.as_str())],
        b"",
    )
    .0
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

#[test]
fn request_poweroff_reports_loginds_answer() {
    let s = idle_session("poweroff-answer", &[("CLAUDE_AUTOPILOT_POWEROFF", "1")]);
    let bin = s.w.dir.join("bin");
    std::fs::write(bin.join("busctl.answer"), "s \"challenge\"\n").expect("write");
    let out = request_poweroff(&s);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(
        text(&out.stderr).contains("CanPowerOff is challenge"),
        "{out:?}"
    );
    std::fs::remove_file(bin.join("busctl.answer")).expect("remove");
    let out = request_poweroff(&s);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    assert!(text(&out.stdout).contains("logind: yes"), "{out:?}");
    // logind was asked through busctl, once per request.
    let calls = std::fs::read_to_string(bin.join("busctl.calls")).expect("busctl ran");
    assert_eq!(
        calls.lines().collect::<Vec<_>>(),
        ["call org.freedesktop.login1 /org/freedesktop/login1 org.freedesktop.login1.Manager CanPowerOff";
            2]
    );
    let log = s.w.log();
    assert!(
        log.contains("poweroff: allowed (CLAUDE_AUTOPILOT_POWEROFF=1)"),
        "{log}"
    );
    assert!(log.contains("logind CanPowerOff: challenge"), "{log}");
    assert!(log.contains("logind CanPowerOff: yes"), "{log}");
    let status = s.status();
    assert!(
        status["poweroff"]
            .as_str()
            .is_some_and(|p| p.starts_with("pending")),
        "{status}"
    );
    assert!(!bin.join("systemctl.calls").exists());
    s.exit();
}

#[test]
fn poweroff_runs_systemctl_after_the_delay() {
    let s = idle_session("poweroff-run", &[("POWEROFF_DELAY", "1s")]);
    // Without the opt-in, nothing; the flag form is tested below.
    let out = request_poweroff(&s);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    s.exit();

    let mut s = Session::start_args(
        "poweroff-flag",
        None,
        &["--allow-poweroff", "--model", "opus"],
        &[("POWEROFF_DELAY", "1s"), ("IDLE_GUARD", "1s")],
    );
    // The fake claude never saw the wrapper's own flag.
    let args = s.w.printed("ARGS");
    assert!(args.ends_with(" --model opus"), "{args}");
    assert!(!args.contains("--allow-poweroff"), "{args}");
    s.hook(
        "SessionStart",
        &json!({"session_id": "s1", "source": "startup"}),
    );
    s.hook(
        "UserPromptSubmit",
        &json!({"session_id": "s1", "prompt": "power off when done"}),
    );
    let out = request_poweroff(&s);
    assert_eq!(out.status.code(), Some(0), "{out:?}");
    s.hook(
        "Stop",
        &json!({"session_id": "s1", "stop_hook_active": false}),
    );
    let calls = s.w.dir.join("bin/systemctl.calls");
    let deadline = Instant::now() + Duration::from_secs(15);
    while !calls.exists() {
        assert!(Instant::now() < deadline, "no poweroff: {}", s.w.log());
        std::thread::sleep(Duration::from_millis(100));
    }
    assert_eq!(std::fs::read_to_string(&calls).expect("read"), "poweroff\n");
    let log = s.w.expect_log("systemctl poweroff accepted");
    assert!(
        log.contains("poweroff: allowed (--allow-poweroff)"),
        "{log}"
    );
    let at = |needle: &str| {
        log.find(needle)
            .unwrap_or_else(|| panic!("{needle}: {log}"))
    };
    assert!(at("poweroff countdown: 1s") < at("powering off: systemctl poweroff"));
    assert!(at("powering off: systemctl poweroff") < at("running systemctl poweroff"));
    assert_eq!(s.status()["poweroff"], json!("started"));
    // One poweroff: later turns run no other.
    turn(&mut s, "more");
    wait_state(&s, "Idle");
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(std::fs::read_to_string(&calls).expect("read"), "poweroff\n");
    s.exit();
}
