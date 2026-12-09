//! Configuration: sources in order, values parsed.

use std::time::Duration;

use claude_autopilot_core::config::{Config, HandoffAt, Sources, read};

fn env_of(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
    move |k| {
        pairs
            .iter()
            .find(|(n, _)| *n == k)
            .map(|(_, v)| (*v).to_owned())
    }
}

#[test]
fn environment_then_file_then_aw_config_then_default() {
    let env = env_of(&[("IDLE_GUARD", "5s")]);
    let user = "IDLE_GUARD=10s\nHANDOFF_AT=200k\n";
    let aw = "HANDOFF_AT=\"35%\"\nCONTEXT_WINDOW=\"400000\"\nIDLE_GUARD=1s\n";
    let (cfg, log) = read(&Sources {
        env: Some(&env),
        user_file: Some(user),
        aw_file: Some(aw),
    });
    assert_eq!(
        cfg,
        Config {
            idle_guard: Duration::from_secs(5),
            handoff_at: HandoffAt::Tokens(200_000),
            context_window: 400_000,
        }
    );
    // aw's IDLE_GUARD is not one of the keys read from it.
    assert!(
        log.contains(&"config IDLE_GUARD=5s (environment)".to_owned()),
        "{log:?}"
    );
    assert!(
        log.contains(&"config HANDOFF_AT=200000 (config file)".to_owned()),
        "{log:?}"
    );
    assert!(
        log.contains(&"config CONTEXT_WINDOW=400000 (.claude/aw/config)".to_owned()),
        "{log:?}"
    );
    let (cfg, log) = read(&Sources::default());
    assert_eq!(cfg, Config::default());
    assert_eq!(log.len(), 3);
    assert!(log.iter().all(|l| l.ends_with("(default)")), "{log:?}");
}

#[test]
fn aw_config_lines_are_read_never_run() {
    // agentic-workflow's own template, abridged: comments, other keys and
    // quoted values.
    let aw = r#"# When to hand off: tokens (350k) or a percent of CONTEXT_WINDOW (35%)
HANDOFF_AT="35%"
CONTEXT_WINDOW="1000000"
GUARD="pipe tests git freeze"
"#;
    let (cfg, _) = read(&Sources {
        aw_file: Some(aw),
        ..Sources::default()
    });
    assert_eq!(cfg.handoff_at, HandoffAt::Percent(35));
    assert_eq!(
        cfg.handoff_at.tokens(cfg.context_window, 1_000_000),
        Some(350_000)
    );
    // Anything that would need a shell is skipped.
    for line in [
        "HANDOFF_AT=$(cat x)",
        "HANDOFF_AT=`id`",
        "HANDOFF_AT=${OTHER:-350k}",
        "export HANDOFF_AT=1k",
        "HANDOFF_AT=1k; rm -rf x",
    ] {
        let (cfg, _) = read(&Sources {
            aw_file: Some(line),
            ..Sources::default()
        });
        assert_eq!(cfg.handoff_at, Config::default().handoff_at, "{line}");
    }
    let (cfg, _) = read(&Sources {
        aw_file: Some("HANDOFF_AT=0 # off\n"),
        ..Sources::default()
    });
    assert_eq!(cfg.handoff_at, HandoffAt::Off);
}

#[test]
fn bad_values_fall_through() {
    let env = env_of(&[("HANDOFF_AT", "lots"), ("CONTEXT_WINDOW", "0")]);
    let (cfg, log) = read(&Sources {
        env: Some(&env),
        user_file: Some("HANDOFF_AT=120%\n"),
        aw_file: Some("HANDOFF_AT=1m\n"),
    });
    assert_eq!(cfg.handoff_at, HandoffAt::Tokens(1_000_000));
    assert_eq!(cfg.context_window, Config::default().context_window);
    assert_eq!(
        log.iter().filter(|l| l.contains("does not parse")).count(),
        3,
        "{log:?}"
    );
}
