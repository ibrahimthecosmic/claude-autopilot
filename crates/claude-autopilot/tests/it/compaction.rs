//! Compaction end to end: a fake claude, the wrapper typing and the hooks answering.
//!
//! The test plays Claude Code: it runs the wrapper's hooks in the fake as
//! Claude Code would, in reaction to what the wrapper types.

use std::process::{Child, Command};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::harness::client;
use crate::session::Session;

/// Short enough that typing is not held long after the test's own keys.
pub const ENV: [(&str, &str); 1] = [("IDLE_GUARD", "1s")];

/// Starts a session and ends its first turn, so the wrapper is Idle.
pub fn idle_session(name: &str, env: &[(&str, &str)]) -> Session {
    let mut s = Session::start_with(name, None, env);
    s.hook(
        "SessionStart",
        &json!({"session_id": "s1", "source": "startup"}),
    );
    turn(&mut s, "start the task");
    wait_state(&s, "Idle");
    s
}

/// One turn of Claude's: the prompt submitted, then the stop.
pub fn turn(s: &mut Session, prompt: &str) {
    s.hook(
        "UserPromptSubmit",
        &json!({"session_id": "s1", "prompt": prompt}),
    );
    s.hook(
        "Stop",
        &json!({"session_id": "s1", "stop_hook_active": false}),
    );
}

pub fn wait_state(s: &Session, want: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while s.state() != want {
        assert!(Instant::now() < deadline, "never {want}: {}", s.status());
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// Sends a compact request from a client in the session; asserts it was accepted.
pub fn request(s: &Session, args: &[&str], instructions: &str) {
    let mut all = vec!["request", "compact"];
    all.extend_from_slice(args);
    let (out, _) = client(
        &all,
        &[("CLAUDE_AUTOPILOT_SOCK", s.sock.as_str())],
        instructions.as_bytes(),
    );
    assert_eq!(out.status.code(), Some(0), "{out:?}");
}

/// Plays Claude Code's side of the compaction the wrapper typed: waits for
/// `/compact`, runs `PreCompact` (whose output must be `instructions`),
/// then `PostCompact` and `SessionStart(compact)`.
pub fn compaction(s: &mut Session, instructions: &str) {
    s.w.expect("GOT:/compact");
    s.hook(
        "PreCompact",
        &json!({"session_id": "s1", "trigger": "manual", "custom_instructions": null}),
    );
    assert!(s.w.output.contains(instructions), "{}", s.w.output);
    s.hook(
        "PostCompact",
        &json!({"session_id": "s1", "trigger": "manual"}),
    );
    s.hook(
        "SessionStart",
        &json!({"session_id": "s1", "source": "compact"}),
    );
}

/// How often the fake read `line`.
pub fn got(s: &Session, line: &str) -> usize {
    s.w.output.matches(&format!("GOT:{line}")).count()
}

/// Lets the wrapper run past every settle and guard, reading its output.
pub fn quiet(s: &mut Session, secs: u64) {
    let mark = format!("QUIET{secs}");
    std::thread::sleep(Duration::from_secs(secs));
    // A line of the test's own, so the output read covers the quiet time.
    s.w.send(format!("run:echo \"Q\"\"UIET{secs}\"\r").as_bytes());
    s.w.expect(&mark);
}

#[test]
fn requested_compaction_end_to_end() {
    let mut s = idle_session("e2e-compact", &ENV);
    let handoff = s.w.dir.join("handoff.md");
    std::fs::write(&handoff, "# Handoff\n").expect("test dir");
    let handoff = handoff.display().to_string();
    let instructions = "Keep: the KEEPMARK task";
    request(&s, &["--handoff", &handoff], instructions);

    compaction(&mut s, instructions);
    let cont = format!("Autopilot: compaction done. Read {handoff} and continue the task.");
    s.w.expect(&format!("GOT:{cont}"));
    // Claude Code reacts to the typed message with a turn.
    turn(&mut s, &cont);
    wait_state(&s, "Idle");
    quiet(&mut s, 5);
    assert_eq!(got(&s, "/compact"), 1, "{}", s.w.output);
    assert_eq!(got(&s, &cont), 1, "{}", s.w.output);
    let log = s.w.log();
    assert!(log.contains("typing \"/compact\""), "{log}");
    assert!(!log.contains("no reaction"), "{log}");
    s.exit();
}

/// Kills and reaps the child when the test ends, however it ends.
struct Reaped(Child);

impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn then_wait_woken_by_a_pid_exit() {
    let mut s = idle_session("e2e-wait-pid", &ENV);
    let mut sleeper = Reaped(Command::new("sleep").arg("60").spawn().expect("sleep runs"));
    let pid = sleeper.0.id().to_string();
    let instructions = "Keep: the WAITMARK task";
    request(
        &s,
        &["--then", "wait", "--wait-pid", &pid, "--timeout", "10m"],
        instructions,
    );

    compaction(&mut s, instructions);
    wait_state(&s, "Waiting");
    quiet(&mut s, 5);
    // Nothing is typed while the process runs.
    assert_eq!(got(&s, "Autopilot:"), 0, "{}", s.w.output);

    sleeper.0.kill().expect("kill sleep");
    sleeper.0.wait().expect("reaped");
    let wake = format!("Autopilot: pid {pid} exited. Continue the task.");
    s.w.expect(&format!("GOT:{wake}"));
    turn(&mut s, &wake);
    wait_state(&s, "Idle");
    quiet(&mut s, 5);
    assert_eq!(got(&s, "Autopilot:"), 1, "{}", s.w.output);
    s.w.expect_log(&format!("wait fired: pid {pid} exited"));
    s.exit();
}

#[test]
fn context_notice_reaches_the_session() {
    let mut env = ENV.to_vec();
    env.push(("HANDOFF_AT", "2k"));
    let mut s = idle_session("e2e-notice", &env);
    let cmd = s.settings["statusLine"]["command"]
        .as_str()
        .expect("the wrapper's status line")
        .to_owned();
    s.run(
        &cmd,
        &json!({
            "session_id": "s1", "version": "2.1.0",
            "context_window": {
                "context_window_size": 200_000,
                "current_usage": {"input_tokens": 1000, "cache_read_input_tokens": 2000,
                                  "cache_creation_input_tokens": 300, "output_tokens": 50}
            }
        }),
    );
    s.w.expect_log("notice raised");
    // The next prompt carries it to Claude, as additional context.
    s.hook(
        "UserPromptSubmit",
        &json!({"session_id": "s1", "prompt": "go on"}),
    );
    s.w.expect("additionalContext");
    s.w.expect("past the handoff threshold (2k)");
    s.w.expect_log("notice delivered");
    s.exit();
}
