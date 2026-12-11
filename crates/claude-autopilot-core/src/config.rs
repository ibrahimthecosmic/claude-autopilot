//! The configuration: the values the planner works with, their defaults, and reading them from their sources in order.
//!
//! Spec: specs/autopilot.md "Configuration".

use std::time::Duration;

use crate::policy::Threshold;

/// When the context notice is raised.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandoffAt {
    /// `HANDOFF_AT=0`: never.
    Off,
    /// A number of context tokens.
    Tokens(u64),
    /// A percent of `CONTEXT_WINDOW`.
    Percent(u64),
}

/// The values the planner works with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// `IDLE_GUARD`: no typing within this long after a user key.
    pub idle_guard: Duration,
    /// `HANDOFF_AT`.
    pub handoff_at: HandoffAt,
    /// `CONTEXT_WINDOW`: the window `HANDOFF_AT` percentages refer to.
    pub context_window: u64,
    /// `QUOTA_WARN_AT`: percent of a usage window, 1–100.
    pub quota_warn_at: u8,
    /// `QUOTA_WEEKLY_WARN_AT`: percent of the 7-day window, 1–100; unset:
    /// `QUOTA_WARN_AT`.
    pub quota_weekly_warn_at: Option<u8>,
    /// `RESET_MARGIN`: wait this long past a reset.
    pub reset_margin: Duration,
    /// `CSWAP`: the cswap binary.
    pub cswap: String,
    /// `POWEROFF_DELAY`: the countdown from Idle to the poweroff.
    pub poweroff_delay: Duration,
    /// Whether poweroff requests may be accepted: `CLAUDE_AUTOPILOT_POWEROFF=1`
    /// in the environment (never the file: the opt-in is per launch, D22),
    /// or `--allow-poweroff`, which the binary adds.
    pub poweroff: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            idle_guard: Duration::from_secs(30),
            handoff_at: HandoffAt::Tokens(350_000),
            context_window: 1_000_000,
            quota_warn_at: 90,
            quota_weekly_warn_at: None,
            reset_margin: Duration::from_mins(5),
            cswap: "cswap".to_owned(),
            poweroff_delay: Duration::from_mins(1),
            poweroff: false,
        }
    }
}

impl Config {
    /// The threshold of each window before any account policy.
    #[must_use]
    pub fn threshold(&self) -> Threshold {
        Threshold {
            five_hour: self.quota_warn_at,
            seven_day: self.quota_weekly_warn_at.unwrap_or(self.quota_warn_at),
        }
    }
}

impl HandoffAt {
    /// The threshold in tokens for a window of `window` tokens, clamped to
    /// 85% of it; `None` when off.
    #[must_use]
    pub fn tokens(self, config_window: u64, window: u64) -> Option<u64> {
        let t = match self {
            HandoffAt::Off => return None,
            HandoffAt::Tokens(n) => n,
            HandoffAt::Percent(p) => config_window.saturating_mul(p) / 100,
        };
        Some(t.min(window.saturating_mul(85) / 100))
    }
}

/// The keys the wrapper reads, by name.
const KEYS: [&str; 8] = [
    "IDLE_GUARD",
    "HANDOFF_AT",
    "CONTEXT_WINDOW",
    "QUOTA_WARN_AT",
    "QUOTA_WEEKLY_WARN_AT",
    "RESET_MARGIN",
    "CSWAP",
    "POWEROFF_DELAY",
];
/// The poweroff opt-in: read from the environment only.
pub const POWEROFF_KEY: &str = "CLAUDE_AUTOPILOT_POWEROFF";
/// The keys read from a project's `.claude/aw/config`.
const AW_KEYS: [&str; 2] = ["HANDOFF_AT", "CONTEXT_WINDOW"];

/// A lookup of one environment variable.
pub type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// The sources of the configuration, highest first, as text.
#[derive(Clone, Copy, Default)]
pub struct Sources<'a> {
    /// The environment: a lookup by key.
    pub env: Option<Env<'a>>,
    /// `~/.config/claude-autopilot/config`.
    pub user_file: Option<&'a str>,
    /// The launch cwd's `.claude/aw/config`.
    pub aw_file: Option<&'a str>,
}

/// Reads the configuration from its sources; returns it and one log line
/// per key (its value and source) or per value that did not parse.
#[must_use]
pub fn read(src: &Sources<'_>) -> (Config, Vec<String>) {
    let user = src.user_file.map(assignments).unwrap_or_default();
    let aw = src.aw_file.map(assignments).unwrap_or_default();
    let mut cfg = Config::default();
    let mut log = Vec::new();
    for key in KEYS {
        let mut candidates: Vec<(&str, String)> = Vec::new();
        if let Some(v) = src.env.and_then(|env| env(key)) {
            candidates.push(("environment", v));
        }
        if let Some(v) = lookup(&user, key) {
            candidates.push(("config file", v));
        }
        if AW_KEYS.contains(&key)
            && let Some(v) = lookup(&aw, key)
        {
            candidates.push((".claude/aw/config", v));
        }
        let mut from = "default";
        for (source, value) in candidates {
            if apply(&mut cfg, key, &value) {
                from = source;
                break;
            }
            log.push(format!(
                "config {key}={value:?} from {source} does not parse: ignored"
            ));
        }
        log.push(format!("config {key}={} ({from})", show(&cfg, key)));
    }
    if lookup(&user, POWEROFF_KEY).is_some() {
        log.push(format!(
            "config {POWEROFF_KEY} in the config file: ignored, the opt-in is per launch"
        ));
    }
    match src.env.and_then(|env| env(POWEROFF_KEY)) {
        Some(v) if v == "1" => cfg.poweroff = true,
        Some(v) if !v.is_empty() => log.push(format!(
            "config {POWEROFF_KEY}={v:?} from environment does not parse: ignored"
        )),
        _ => {}
    }
    (cfg, log)
}

/// `KEY=value`, `KEY="value"` and `KEY='value'` lines; everything else
/// (comments, commands, expansions) is skipped, never run.
fn assignments(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        if k.is_empty()
            || !k
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        {
            continue;
        }
        let v = strip_comment(v.trim());
        let v = match v.as_bytes() {
            [q @ (b'"' | b'\''), .., last] if last == q && v.len() >= 2 => &v[1..v.len() - 1],
            _ => v,
        };
        if v.contains(['$', '`', '"', '\'', ' ', ';', '(']) {
            continue;
        }
        out.push((k.to_owned(), v.to_owned()));
    }
    out
}

/// A trailing ` # comment` outside quotes.
fn strip_comment(v: &str) -> &str {
    if v.starts_with(['"', '\'']) {
        return v;
    }
    v.split_once(" #").map_or(v, |(a, _)| a.trim_end())
}

/// The last assignment of `key` (as the shell would leave it).
fn lookup(pairs: &[(String, String)], key: &str) -> Option<String> {
    pairs
        .iter()
        .rev()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.clone())
}

fn apply(cfg: &mut Config, key: &str, value: &str) -> bool {
    match key {
        "IDLE_GUARD" => crate::request::duration(value)
            .map(|d| cfg.idle_guard = d)
            .is_some(),
        "HANDOFF_AT" => handoff_at(value).map(|h| cfg.handoff_at = h).is_some(),
        "CONTEXT_WINDOW" => tokens(value)
            .filter(|&n| n > 0)
            .map(|n| cfg.context_window = n)
            .is_some(),
        "QUOTA_WARN_AT" => percent(value).map(|p| cfg.quota_warn_at = p).is_some(),
        "QUOTA_WEEKLY_WARN_AT" => percent(value)
            .map(|p| cfg.quota_weekly_warn_at = Some(p))
            .is_some(),
        "RESET_MARGIN" => crate::request::duration(value)
            .map(|d| cfg.reset_margin = d)
            .is_some(),
        "CSWAP" => (!value.is_empty())
            .then(|| value.clone_into(&mut cfg.cswap))
            .is_some(),
        "POWEROFF_DELAY" => crate::request::duration(value)
            .map(|d| cfg.poweroff_delay = d)
            .is_some(),
        _ => false,
    }
}

fn show(cfg: &Config, key: &str) -> String {
    match key {
        "IDLE_GUARD" => crate::request::duration_text(cfg.idle_guard),
        "HANDOFF_AT" => match cfg.handoff_at {
            HandoffAt::Off => "0".into(),
            HandoffAt::Tokens(n) => n.to_string(),
            HandoffAt::Percent(p) => format!("{p}%"),
        },
        "CONTEXT_WINDOW" => cfg.context_window.to_string(),
        "QUOTA_WARN_AT" => cfg.quota_warn_at.to_string(),
        "QUOTA_WEEKLY_WARN_AT" => cfg
            .quota_weekly_warn_at
            .map_or_else(|| "QUOTA_WARN_AT".to_owned(), |p| p.to_string()),
        "RESET_MARGIN" => crate::request::duration_text(cfg.reset_margin),
        "CSWAP" => cfg.cswap.clone(),
        "POWEROFF_DELAY" => crate::request::duration_text(cfg.poweroff_delay),
        _ => String::new(),
    }
}

/// A whole percent, 1–100.
fn percent(value: &str) -> Option<u8> {
    digits(value)
        .filter(|p| (1..=100).contains(p))
        .and_then(|p| u8::try_from(p).ok())
}

/// `HANDOFF_AT`: tokens (`350000`, `350k`, `1m`), a percent (`35%`), or `0`.
fn handoff_at(v: &str) -> Option<HandoffAt> {
    if let Some(p) = v.strip_suffix('%') {
        let p: u64 = digits(p)?;
        return (p <= 100).then_some(if p == 0 {
            HandoffAt::Off
        } else {
            HandoffAt::Percent(p)
        });
    }
    Some(match tokens(v)? {
        0 => HandoffAt::Off,
        n => HandoffAt::Tokens(n),
    })
}

/// Tokens: a number, optionally with `k` or `m`.
fn tokens(v: &str) -> Option<u64> {
    let (num, mul) = match v.as_bytes().last()? {
        b'k' | b'K' => (&v[..v.len() - 1], 1_000),
        b'm' | b'M' => (&v[..v.len() - 1], 1_000_000),
        _ => (v, 1),
    };
    digits(num)?.checked_mul(mul)
}

fn digits(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}
