//! The session's settings file: the wrapper's `--settings`, the user's own merged in, the user's status line passed on.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use serde_json::Value;

use crate::harness::{Wrapped, fake_claude, start};

fn settings_path(w: &Wrapped) -> PathBuf {
    w.dir.join(format!(
        "run/claude-autopilot/{}.settings.json",
        w.child.id()
    ))
}

fn write(path: PathBuf, body: &str) {
    std::fs::create_dir_all(path.parent().expect("has a parent")).expect("test dir");
    std::fs::write(path, body).expect("test dir");
}

#[test]
fn user_settings_are_merged_and_the_status_line_passed_on() {
    let fake = fake_claude("set-merge");
    let dir = fake.parent().expect("test dir").to_path_buf();
    write(
        dir.join(".claude/settings.json"),
        r#"{"statusLine": {"type": "command", "command": "echo project"}}"#,
    );
    write(
        dir.join("config/settings.json"),
        r#"{"statusLine": {"type": "command", "command": "echo user"}}"#,
    );
    let user = r#"{"model": "haiku", "statusLine": {"type": "command", "command": "echo flag", "padding": 3}}"#;
    let mut w = start(&fake, &["--resume", "--settings", user, "go"], 24, 80);

    let path = settings_path(&w);
    assert_eq!(
        w.printed("ARGS"),
        format!("--settings {} --resume go", path.display())
    );
    assert_eq!(w.printed("STATUSLINE"), "echo flag");
    let meta = std::fs::metadata(&path).expect("settings file exists");
    assert_eq!(meta.permissions().mode() & 0o777, 0o600);
    let s: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("readable")).expect("JSON");
    assert_eq!(s["model"], "haiku");
    assert_eq!(s["statusLine"]["padding"], 3);
    let exe = std::fs::canonicalize(env!("CARGO_BIN_EXE_claude-autopilot")).expect("exists");
    assert_eq!(
        s["statusLine"]["command"],
        format!("'{}' statusline", exe.display())
    );
    assert_eq!(
        s["hooks"]["Stop"][0]["hooks"][0]["command"],
        format!("'{}' hook Stop", exe.display())
    );
    assert_eq!(s["autoContinueAtUsageLimit"], false);
    assert_eq!(
        s["sandbox"]["network"]["allowUnixSockets"][0],
        dir.join("run/claude-autopilot").display().to_string()
    );
    w.expect_log("status line from --settings");

    w.send(b"exit\r");
    assert_eq!(w.exit_code().expect("wait"), 7);
    assert!(!path.exists(), "settings file removed on exit");
}

#[test]
fn status_line_comes_from_the_project_without_a_flag() {
    let fake = fake_claude("set-project");
    let dir = fake.parent().expect("test dir").to_path_buf();
    write(
        dir.join(".claude/settings.json"),
        r#"{"statusLine": {"type": "command", "command": "echo project"}}"#,
    );
    write(dir.join("config/settings.json"), "{ not json");
    let mut w = start(&fake, &[], 24, 80);
    assert_eq!(w.printed("STATUSLINE"), "echo project");
    w.expect_log("config/settings.json: not JSON");
}

#[test]
fn unreadable_user_settings_leave_the_arguments_unchanged() {
    let fake = fake_claude("set-bad");
    let mut w = start(&fake, &["--settings", "missing.json"], 24, 80);
    assert_eq!(w.printed("ARGS"), "--settings missing.json");
    assert_eq!(w.printed("STATUSLINE"), "");
    w.expect_log("wrapper settings not installed");
    assert!(!settings_path(&w).exists());
}
