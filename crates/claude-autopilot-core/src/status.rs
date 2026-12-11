//! The status report: a wrapper's `status` reply as text for people.
//!
//! Spec: specs/autopilot.md "Requests (Claude → wrapper)".

use std::fmt::Write;

use serde_json::Value;

use crate::utc;

/// One block of text for one wrapper's status reply. Figures the reply
/// lacks print as "unknown"; nothing here fails.
#[must_use]
pub fn render(v: &Value) -> String {
    let mut out = String::new();
    let snap = v.get("snapshot").filter(|s| s.is_object());
    let fig = |path: &[&str]| -> Option<&Value> {
        let mut cur = snap?;
        for p in path {
            cur = cur.get(*p)?;
        }
        Some(cur).filter(|c| !c.is_null())
    };
    let _ = writeln!(
        out,
        "pid {}  cwd {}",
        text(v.get("pid")),
        text(v.get("cwd"))
    );
    let _ = writeln!(
        out,
        "state {}  session {}",
        text(v.get("state")),
        text(v.get("session_id"))
    );
    let _ = writeln!(
        out,
        "context {} of {} tokens",
        text(fig(&["context_tokens"])),
        text(fig(&["context_window_size"]))
    );
    for (label, key) in [("5-hour", "five_hour"), ("7-day", "seven_day")] {
        let pct = fig(&[key, "used_percentage"])
            .and_then(Value::as_f64)
            .map_or_else(|| "unknown".to_owned(), |p| format!("{p:.0}%"));
        let reset = fig(&[key, "resets_at"])
            .and_then(Value::as_i64)
            .map_or_else(|| "unknown".to_owned(), |s| utc::timestamp(s, 0));
        let _ = writeln!(out, "{label} window {pct}, resets {reset}");
    }
    if let Some(p) = v.get("policy").filter(|p| p.is_object()) {
        let cur = &p["current"];
        let rank = cur
            .get("rank")
            .and_then(Value::as_u64)
            .map_or_else(String::new, |r| format!(" rank {r}"));
        let weekly = cur
            .get("weekly_threshold")
            .filter(|w| Some(*w) != cur.get("threshold"))
            .map_or_else(String::new, |w| format!(", weekly {}%", text(Some(w))));
        let _ = writeln!(
            out,
            "account {} {}  mode {}{rank}  threshold {}%{weekly}",
            text(v.get("account")),
            text(cur.get("email")),
            text(cur.get("mode")),
            text(cur.get("threshold"))
        );
        let rejected = p
            .get("rejected")
            .and_then(Value::as_str)
            .map_or_else(String::new, |r| format!(" (file rejected: {r})"));
        let _ = writeln!(out, "account policy {}{rejected}", text(p.get("state")));
    }
    let _ = writeln!(
        out,
        "claude {}  background tasks {}  crons {}",
        text(fig(&["claude_version"])),
        text(v.get("background_tasks")),
        text(v.get("session_crons"))
    );
    let request = v.get("request").and_then(Value::as_str).unwrap_or("none");
    let _ = writeln!(out, "request {request}");
    if let Some(p) = v.get("poweroff").and_then(Value::as_str) {
        let _ = writeln!(out, "poweroff {p}");
    }
    let _ = writeln!(out, "log {}", text(v.get("log")));
    out
}

/// A value as plain text: strings unquoted, absent or null as "unknown".
fn text(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => "unknown".to_owned(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn known_and_unknown_figures() {
        let v = json!({
            "pid": 42, "cwd": "/w", "state": "Idle", "session_id": "s1",
            "log": "/l.log", "background_tasks": 0, "session_crons": 1,
            "snapshot": {
                "claude_version": "2.1.0", "context_tokens": 1200,
                "context_window_size": null,
                "five_hour": {"used_percentage": 41.6, "resets_at": 1_765_303_200},
                "seven_day": {"used_percentage": null, "resets_at": null}
            }
        });
        assert_eq!(
            render(&v),
            "pid 42  cwd /w\n\
             state Idle  session s1\n\
             context 1200 of unknown tokens\n\
             5-hour window 42%, resets 2025-12-09T18:00:00.000Z\n\
             7-day window unknown, resets unknown\n\
             claude 2.1.0  background tasks 0  crons 1\n\
             request none\n\
             log /l.log\n"
        );
        let policy = |weekly: u64| {
            render(
                &json!({"account": 2, "policy": {"state": "valid", "current": {
                "email": "a@x", "mode": "ranked", "rank": 1,
                "threshold": 90, "weekly_threshold": weekly}}}),
            )
        };
        assert!(
            policy(90).contains("account 2 a@x  mode ranked rank 1  threshold 90%\n"),
            "{}",
            policy(90)
        );
        assert!(
            policy(95).contains("  threshold 90%, weekly 95%\n"),
            "{}",
            policy(95)
        );
        let bare = render(&json!({"state": "Starting", "snapshot": null}));
        assert!(bare.contains("state Starting  session unknown\n"), "{bare}");
        assert!(
            bare.contains("context unknown of unknown tokens\n"),
            "{bare}"
        );
    }
}
