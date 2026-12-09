//! The snapshot: the figures the wrapper uses from the status line JSON, each validated on its own.
//!
//! Spec: specs/autopilot.md "Hooks and status line".

use serde_json::{Value, json};

use crate::field::{self, Field};

/// One usage window (`five_hour` or `seven_day`) of the current account.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    /// Percent of the window used, 0–100.
    pub used_percentage: Field<f64>,
    /// When the window resets, Unix epoch seconds.
    pub resets_at: Field<i64>,
}

/// The figures of one status line JSON.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// The session the status line belongs to.
    pub session_id: Field<String>,
    /// The current prompt's id; absent until the first prompt.
    pub prompt_id: Field<String>,
    /// Claude Code's version.
    pub version: Field<String>,
    /// Context tokens of the last request: input + cache read + cache
    /// creation. `Null` before the first request and right after a
    /// compaction.
    pub context_tokens: Field<u64>,
    /// The session's context window, in tokens.
    pub context_window_size: Field<u64>,
    /// The 5-hour window.
    pub five_hour: Window,
    /// The weekly window.
    pub seven_day: Window,
    /// Whether Vim mode is on (Claude Code sends a `vim` key only then).
    pub vim: bool,
}

/// Names of the fields, in the order [`Snapshot::bad_fields`] reports them.
const FIELDS: [&str; 9] = [
    "session_id",
    "prompt_id",
    "version",
    "context_window.current_usage",
    "context_window.context_window_size",
    "rate_limits.five_hour.used_percentage",
    "rate_limits.five_hour.resets_at",
    "rate_limits.seven_day.used_percentage",
    "rate_limits.seven_day.resets_at",
];

impl Snapshot {
    /// Reads a status line JSON. Never fails: whatever cannot be read is
    /// unknown.
    #[must_use]
    pub fn from_json(v: &Value) -> Self {
        Snapshot {
            session_id: field::string(v, &["session_id"]),
            prompt_id: field::string(v, &["prompt_id"]),
            version: field::string(v, &["version"]),
            context_tokens: context_tokens(v),
            context_window_size: field::uint(v, &["context_window", "context_window_size"]),
            five_hour: window(v, "five_hour"),
            seven_day: window(v, "seven_day"),
            vim: v.get("vim").is_some_and(|x| !x.is_null()),
        }
    }

    /// The fields that were missing or ill-typed, by their JSON path.
    #[must_use]
    pub fn bad_fields(&self) -> Vec<&'static str> {
        let bad = [
            self.session_id.is_bad(),
            self.prompt_id.is_bad(),
            self.version.is_bad(),
            self.context_tokens.is_bad(),
            self.context_window_size.is_bad(),
            self.five_hour.used_percentage.is_bad(),
            self.five_hour.resets_at.is_bad(),
            self.seven_day.used_percentage.is_bad(),
            self.seven_day.resets_at.is_bad(),
        ];
        FIELDS
            .iter()
            .zip(bad)
            .filter_map(|(name, b)| b.then_some(*name))
            .collect()
    }

    /// The figures, as `status` shows them: unknown is `null`.
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "claude_version": self.version.known(),
            "context_tokens": self.context_tokens.known(),
            "context_window_size": self.context_window_size.known(),
            "five_hour": window_json(&self.five_hour),
            "seven_day": window_json(&self.seven_day),
            "vim": self.vim,
        })
    }
}

fn window_json(w: &Window) -> Value {
    json!({
        "used_percentage": w.used_percentage.known(),
        "resets_at": w.resets_at.known(),
    })
}

fn window(v: &Value, name: &str) -> Window {
    Window {
        used_percentage: field::number(v, &["rate_limits", name, "used_percentage"]),
        resets_at: field::epoch_seconds(v, &["rate_limits", name, "resets_at"]),
    }
}

/// The tokens the next request starts from: the last request's input, read
/// from cache and written to cache. Output tokens are left out: they enter
/// the context as the next request's input.
fn context_tokens(v: &Value) -> Field<u64> {
    let base = ["context_window", "current_usage"];
    let mut sum: u64 = 0;
    for part in [
        "input_tokens",
        "cache_read_input_tokens",
        "cache_creation_input_tokens",
    ] {
        match field::uint(v, &[base[0], base[1], part]) {
            Field::Known(n) => sum = sum.saturating_add(n),
            Field::Null => return Field::Null,
            Field::Bad => return Field::Bad,
        }
    }
    Field::Known(sum)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The documented example (code.claude.com/docs/en/statusline), cut to
    /// the fields read here plus a few that are not.
    fn sample() -> Value {
        json!({
            "session_id": "abc123",
            "prompt_id": "550e8400-e29b-41d4-a716-446655440000",
            "version": "2.1.340",
            "model": {"id": "claude-opus-5-5", "display_name": "Opus"},
            "context_window": {
                "total_input_tokens": 15500,
                "context_window_size": 200_000,
                "used_percentage": 8,
                "current_usage": {
                    "input_tokens": 8500,
                    "output_tokens": 1200,
                    "cache_creation_input_tokens": 5000,
                    "cache_read_input_tokens": 2000
                }
            },
            "rate_limits": {
                "five_hour": {"used_percentage": 23.5, "resets_at": 1_738_425_600},
                "seven_day": {"used_percentage": 41.2, "resets_at": 1_738_857_600}
            }
        })
    }

    #[test]
    fn reads_the_documented_example() {
        let s = Snapshot::from_json(&sample());
        assert_eq!(s.session_id, Field::Known("abc123".into()));
        assert_eq!(s.context_tokens, Field::Known(15_500));
        assert_eq!(s.context_window_size, Field::Known(200_000));
        assert_eq!(s.five_hour.used_percentage, Field::Known(23.5));
        assert_eq!(s.seven_day.resets_at, Field::Known(1_738_857_600));
        assert!(!s.vim);
        assert!(s.bad_fields().is_empty());
    }

    #[test]
    fn null_usage_after_compaction_is_null_not_bad() {
        let mut v = sample();
        v["context_window"]["current_usage"] = Value::Null;
        let s = Snapshot::from_json(&v);
        assert_eq!(s.context_tokens, Field::Null);
        assert!(s.bad_fields().is_empty());
    }

    #[test]
    fn vim_key_means_vim_mode() {
        let mut v = sample();
        v["vim"] = json!({"mode": "NORMAL"});
        assert!(Snapshot::from_json(&v).vim);
    }

    #[test]
    fn not_an_object_is_all_bad() {
        let s = Snapshot::from_json(&json!([1, 2]));
        assert_eq!(s.bad_fields().len(), FIELDS.len());
    }

    #[test]
    fn status_json_shows_unknown_as_null() {
        let mut v = sample();
        v["rate_limits"] = Value::Null;
        let j = Snapshot::from_json(&v).to_json();
        assert_eq!(j["five_hour"]["used_percentage"], Value::Null);
        assert_eq!(j["context_tokens"], json!(15_500));
    }
}
