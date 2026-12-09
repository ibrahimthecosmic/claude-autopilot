//! The settings rule: the wrapper's `--settings` merged into the user's, and the user's `statusLine` resolved.

use claude_autopilot_core::hook::EVENTS;
use claude_autopilot_core::settings::{
    HOOK_TIMEOUT_SECS, Resolved, StatusLine, Wrapper, merged, resolve_status_line,
};
use serde_json::{Value, json};

const W: Wrapper<'static> = Wrapper {
    exe: "/opt/my tools/claude-autopilot",
    runtime_dir: "/run/user/1000/claude-autopilot",
};

fn status(command: &str, kept: &Value) -> StatusLine {
    StatusLine {
        command: command.to_owned(),
        kept: kept.as_object().expect("test gives an object").clone(),
    }
}

#[test]
fn wrapper_keys_win_and_user_keys_are_kept() {
    let user = json!({
        "model": "opus",
        "permissions": {"allow": ["Bash(ls)"]},
        "autoContinueAtUsageLimit": true,
        "statusLine": {"type": "command", "command": "mine", "padding": 2},
        "hooks": {
            "Stop": [{"hooks": [{"type": "command", "command": "notify-send done"}]}],
            "PreToolUse": [{"matcher": "Bash", "hooks": [{"type": "command", "command": "guard"}]}]
        },
        "sandbox": {"enabled": true, "network": {"allowUnixSockets": ["/var/run/docker.sock"]}}
    });
    let s = status("mine", &json!({"padding": 2, "refreshInterval": 5}));
    let out = merged(&W, Some(user), Some(&s));

    // The user's own keys stay.
    assert_eq!(out["model"], "opus");
    assert_eq!(out["permissions"], json!({"allow": ["Bash(ls)"]}));
    assert_eq!(out["sandbox"]["enabled"], true);

    // Every event gets the wrapper's hook, after the user's groups.
    let exe = "'/opt/my tools/claude-autopilot'";
    for event in EVENTS {
        let groups = out["hooks"][*event].as_array().expect("an array per event");
        let last = groups.last().expect("the wrapper's group");
        assert!(last.get("matcher").is_none(), "{event}: matches everything");
        assert_eq!(
            last["hooks"],
            json!([{"type": "command", "command": format!("{exe} hook {event}"),
                    "timeout": HOOK_TIMEOUT_SECS}]),
            "{event}"
        );
    }
    assert_eq!(
        out["hooks"]["Stop"][0]["hooks"][0]["command"],
        "notify-send done"
    );
    assert_eq!(out["hooks"]["PreToolUse"][0]["matcher"], "Bash");
    assert_eq!(out["hooks"]["Stop"].as_array().map(Vec::len), Some(2));

    // The wrapper's keys win.
    assert_eq!(
        out["statusLine"],
        json!({"type": "command", "command": format!("{exe} statusline"),
               "padding": 2, "refreshInterval": 5})
    );
    assert_eq!(out["autoContinueAtUsageLimit"], false);
    assert_eq!(
        out["sandbox"]["network"]["allowUnixSockets"],
        json!(["/var/run/docker.sock", "/run/user/1000/claude-autopilot"])
    );

    // Without user settings: only the wrapper's keys.
    let bare = merged(&W, None, None);
    let mut keys: Vec<&str> = bare
        .as_object()
        .expect("an object")
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        ["autoContinueAtUsageLimit", "hooks", "sandbox", "statusLine"]
    );
    assert_eq!(
        bare["statusLine"],
        json!({"type": "command", "command": format!("{exe} statusline")})
    );
    // The runtime directory is listed once, even when the user has it.
    let again = merged(&W, Some(bare), None);
    assert_eq!(
        again["sandbox"]["network"]["allowUnixSockets"],
        json!(["/run/user/1000/claude-autopilot"])
    );
}

#[test]
fn user_status_line_resolved_local_then_project_then_user() {
    let line = |c: &str| json!({"statusLine": {"type": "command", "command": c}});
    let flag = line("from-flag");
    let local = line("from-local");
    let project = json!({"statusLine": {"type": "command", "command": "from-project",
                         "padding": 1, "hideVimModeIndicator": true, "other": 3}});
    let user = line("from-user");
    let unrelated = json!({"model": "opus"});

    let found = |r: Resolved| match r {
        Resolved::Found(i, s) => (i, s),
        other => panic!("expected a status line, got {other:?}"),
    };

    // Highest first: the user's --settings, local, project, user.
    let all = [Some(&flag), Some(&local), Some(&project), Some(&user)];
    assert_eq!(found(resolve_status_line(&all)).1.command, "from-flag");
    let no_flag = [Some(&unrelated), Some(&local), Some(&project), Some(&user)];
    assert_eq!(
        found(resolve_status_line(&no_flag)),
        (1, status("from-local", &json!({})))
    );
    let (i, s) = found(resolve_status_line(&[
        None,
        None,
        Some(&project),
        Some(&user),
    ]));
    assert_eq!(i, 2);
    assert_eq!(
        s,
        status(
            "from-project",
            &json!({"padding": 1, "hideVimModeIndicator": true})
        )
    );
    assert_eq!(
        found(resolve_status_line(&[
            None,
            Some(&unrelated),
            None,
            Some(&user)
        ]))
        .1
        .command,
        "from-user"
    );
    assert_eq!(
        resolve_status_line(&[None, Some(&unrelated), None, None]),
        Resolved::None
    );
}
