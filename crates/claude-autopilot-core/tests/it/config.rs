//! Configuration: sources in order, values parsed.

use std::time::Duration;

use claude_autopilot_core::config::{Config, HandoffAt, Sources, read};
use claude_autopilot_core::policy::Threshold;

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
            ..Config::default()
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
    assert_eq!(log.len(), 8);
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

#[test]
fn limit_keys_are_read_and_bad_ones_fall_through() {
    let env = env_of(&[
        ("QUOTA_WARN_AT", "101"),
        ("RESET_MARGIN", "2m"),
        ("CSWAP", "/opt/cswap"),
    ]);
    let (cfg, log) = read(&Sources {
        env: Some(&env),
        user_file: Some("QUOTA_WARN_AT=80\nRESET_MARGIN=soon\n"),
        // Not keys of the project's file.
        aw_file: Some("QUOTA_WARN_AT=50\nCSWAP=evil\n"),
    });
    assert_eq!(cfg.quota_warn_at, 80);
    assert_eq!(cfg.reset_margin, Duration::from_mins(2));
    assert_eq!(cfg.cswap, "/opt/cswap");
    assert!(
        log.contains(&"config QUOTA_WARN_AT=80 (config file)".to_owned()),
        "{log:?}"
    );
    assert!(
        log.contains(&"config RESET_MARGIN=2m (environment)".to_owned()),
        "{log:?}"
    );
    let d = Config::default();
    assert_eq!(
        (d.quota_warn_at, d.reset_margin, d.cswap.as_str()),
        (90, Duration::from_mins(5), "cswap")
    );
}

#[test]
fn poweroff_opt_in_comes_from_the_environment_only() {
    // The file cannot allow poweroff; it can set the delay.
    let user = "CLAUDE_AUTOPILOT_POWEROFF=1\nPOWEROFF_DELAY=5m\n";
    let (cfg, log) = read(&Sources {
        user_file: Some(user),
        ..Sources::default()
    });
    assert!(!cfg.poweroff);
    assert_eq!(cfg.poweroff_delay, Duration::from_mins(5));
    assert!(
        log.iter()
            .any(|l| l.contains("CLAUDE_AUTOPILOT_POWEROFF in the config file: ignored")),
        "{log:?}"
    );
    let env = env_of(&[("CLAUDE_AUTOPILOT_POWEROFF", "1")]);
    let (cfg, _) = read(&Sources {
        env: Some(&env),
        ..Sources::default()
    });
    assert!(cfg.poweroff);
    assert_eq!(cfg.poweroff_delay, Duration::from_mins(1));
    // Anything but 1 is not an opt-in, and is logged.
    let env = env_of(&[("CLAUDE_AUTOPILOT_POWEROFF", "yes")]);
    let (cfg, log) = read(&Sources {
        env: Some(&env),
        ..Sources::default()
    });
    assert!(!cfg.poweroff);
    assert!(log.iter().any(|l| l.contains("does not parse")), "{log:?}");
}

#[test]
fn quota_weekly_warn_at_follows_quota_warn_at() {
    let (cfg, log) = read(&Sources {
        user_file: Some("QUOTA_WARN_AT=80\n"),
        ..Sources::default()
    });
    assert_eq!(cfg.quota_weekly_warn_at, None);
    assert_eq!(cfg.threshold(), Threshold::both(80), "unset: QUOTA_WARN_AT");
    assert!(
        log.contains(&"config QUOTA_WEEKLY_WARN_AT=QUOTA_WARN_AT (default)".to_owned()),
        "{log:?}"
    );
    let env = env_of(&[("QUOTA_WEEKLY_WARN_AT", "0")]);
    let (cfg, log) = read(&Sources {
        env: Some(&env),
        user_file: Some("QUOTA_WARN_AT=80\nQUOTA_WEEKLY_WARN_AT=95\n"),
        ..Sources::default()
    });
    assert_eq!(
        cfg.threshold(),
        Threshold {
            five_hour: 80,
            seven_day: 95
        },
        "a bad environment value falls through to the file"
    );
    assert!(
        log.contains(&"config QUOTA_WEEKLY_WARN_AT=95 (config file)".to_owned()),
        "{log:?}"
    );
}
