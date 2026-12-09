//! End to end: a fake claude runs the wrapper's hook and status line commands as Claude Code would, and the wrapper's turn state and status follow.

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::harness::{Wrapped, ask, fake_claude, start_with};

/// A wrapped fake claude, and the settings file the wrapper gave it.
pub struct Session {
    pub w: Wrapped,
    pub sock: String,
    pub settings: Value,
    runs: usize,
}

impl Session {
    fn start(name: &str, project_settings: Option<&str>) -> Self {
        Self::start_with(name, project_settings, &[])
    }

    /// [`Self::start`], with extra environment for the wrapper.
    pub fn start_with(name: &str, project_settings: Option<&str>, env: &[(&str, &str)]) -> Self {
        Self::start_args(name, project_settings, &[], env)
    }

    /// [`Self::start_with`], with arguments for the wrapper.
    pub fn start_args(
        name: &str,
        project_settings: Option<&str>,
        args: &[&str],
        env: &[(&str, &str)],
    ) -> Self {
        let fake = fake_claude(name);
        if let Some(body) = project_settings {
            let dir = fake.parent().expect("test dir").join(".claude");
            std::fs::create_dir_all(&dir).expect("test dir");
            std::fs::write(dir.join("settings.json"), body).expect("test dir");
        }
        let mut w = start_with(&fake, args, 24, 80, env);
        let sock = w.sock();
        let args = w.printed("ARGS");
        let rest = args
            .strip_prefix("--settings ")
            .expect("the wrapper's settings come first");
        let path = rest.split(' ').next().expect("a path");
        let settings =
            serde_json::from_str(&std::fs::read_to_string(path).expect("readable")).expect("JSON");
        Session {
            w,
            sock,
            settings,
            runs: 0,
        }
    }

    /// Runs `command` in the fake with `input` on its stdin, as Claude Code
    /// runs a hook or the status line, and waits until it has finished.
    pub fn run(&mut self, command: &str, input: &Value) {
        self.runs += 1;
        let file = self.w.dir.join(format!("in-{}.json", self.runs));
        std::fs::write(&file, input.to_string()).expect("test dir");
        // The quotes keep the pty's echo of the line from matching.
        let n = self.runs;
        self.w.send(
            format!(
                "run:{command} < '{}'; echo \"D\"\"ONE{n}\"\r",
                file.display()
            )
            .as_bytes(),
        );
        self.w.expect(&format!("DONE{n}"));
    }

    /// Runs the wrapper's hook for `event`, as its settings name it.
    pub fn hook(&mut self, event: &str, input: &Value) {
        let groups = self.settings["hooks"][event]
            .as_array()
            .expect("a hook for every event");
        let cmd = groups.last().expect("the wrapper's group")["hooks"][0]["command"]
            .as_str()
            .expect("a command")
            .to_owned();
        let mut input = input.clone();
        input["hook_event_name"] = event.into();
        self.run(&cmd, &input);
    }

    pub fn status(&self) -> Value {
        let reply = ask(&self.sock, "{\"request\":\"status\"}\n");
        let v: Value = serde_json::from_str(&reply).expect("reply is JSON");
        assert_eq!(v["ok"], true, "{reply}");
        v["status"].clone()
    }

    pub fn state(&self) -> String {
        self.status()["state"]
            .as_str()
            .expect("state is text")
            .to_owned()
    }

    pub fn exit(mut self) {
        self.w.send(b"exit\r");
        assert_eq!(self.w.exit_code().expect("wait"), 7);
    }
}

#[test]
fn hooks_drive_the_turn_state_to_idle() {
    let mut s = Session::start("e2e-turn", None);
    assert_eq!(s.state(), "Starting");

    s.hook(
        "SessionStart",
        &json!({"session_id": "s1", "source": "startup"}),
    );
    s.w.expect_log("session s1 adopted");
    s.hook(
        "UserPromptSubmit",
        &json!({"session_id": "s1", "prompt": "fix the bug"}),
    );
    assert_eq!(s.state(), "Busy");
    s.hook(
        "PreToolUse",
        &json!({"session_id": "s1", "tool_name": "Bash", "tool_input": {"command": "ls"}}),
    );
    s.hook(
        "Stop",
        &json!({"session_id": "s1", "stop_hook_active": false}),
    );
    let stopped = Instant::now();
    assert_eq!(s.state(), "Settling");

    // A subagent's tool call and another session's prompt change nothing.
    s.hook(
        "PostToolUse",
        &json!({"session_id": "s1", "agent_id": "a1", "tool_name": "Read"}),
    );
    s.hook(
        "UserPromptSubmit",
        &json!({"session_id": "s2", "prompt": "nested claude -p"}),
    );
    assert_eq!(s.state(), "Settling");

    let deadline = Instant::now() + Duration::from_secs(6);
    while s.state() != "Idle" {
        assert!(Instant::now() < deadline, "never Idle: {}", s.status());
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(
        stopped.elapsed() >= Duration::from_millis(2_900),
        "Idle only after the 3 s settle: {:?}",
        stopped.elapsed()
    );
    s.w.expect_log("events of another session s2 dropped");
    s.exit();
}

#[test]
fn status_shows_the_last_snapshot() {
    let mut s = Session::start(
        "e2e-snap",
        Some(r#"{"statusLine": {"type": "command", "command": "echo USER LINE"}}"#),
    );
    s.hook(
        "SessionStart",
        &json!({"session_id": "s1", "source": "startup"}),
    );
    let snapshot = |pct: f64| {
        json!({
            "session_id": "s1", "version": "2.1.0",
            "context_window": {
                "context_window_size": 200_000,
                "current_usage": {"input_tokens": 1000, "cache_read_input_tokens": 2000,
                                  "cache_creation_input_tokens": 300, "output_tokens": 50}
            },
            "rate_limits": {
                "five_hour": {"used_percentage": pct, "resets_at": 1_765_303_200},
                "seven_day": {"used_percentage": 3, "resets_at": 1_765_800_000}
            }
        })
    };
    let cmd = s.settings["statusLine"]["command"]
        .as_str()
        .expect("the wrapper's status line")
        .to_owned();
    s.run(&cmd, &snapshot(10.0));
    s.run(&cmd, &snapshot(12.4));
    // The user's own status line printed through the wrapper's.
    assert!(s.w.output.contains("USER LINE"), "{}", s.w.output);

    // The snapshot is sent by a helper, so it may land just after the line.
    let deadline = Instant::now() + Duration::from_secs(5);
    let snap = loop {
        let st = s.status();
        if st["snapshot"]["five_hour"]["used_percentage"] == 12.4 {
            break st["snapshot"].clone();
        }
        assert!(Instant::now() < deadline, "snapshot never arrived: {st}");
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(snap["context_tokens"], 3300);
    assert_eq!(snap["context_window_size"], 200_000);
    assert_eq!(snap["claude_version"], "2.1.0");
    assert_eq!(snap["seven_day"]["resets_at"], 1_765_800_000);

    // And `status` inside the session prints it for people.
    let exe = env!("CARGO_BIN_EXE_claude-autopilot");
    s.w.send(format!("run:'{exe}' status\r").as_bytes());
    s.w.expect("context 3300 of 200000 tokens");
    s.w.expect("5-hour window 12%");
    s.exit();
}
