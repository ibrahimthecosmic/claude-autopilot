//! The control protocol: one JSON line from a client, one JSON line back; `event` and `request` kept apart.
//!
//! Spec: specs/autopilot.md "Processes and channels".

use std::fmt;

use serde_json::{Value, json};

use crate::hook::{Hook, HookError};
use crate::snapshot::Snapshot;

/// The longest message line, in bytes, newline included. Clients send only
/// the fields the wrapper reads (see [`crate::hook::trim`]); a longer line
/// is refused, which bounds the wrapper's memory (I6).
pub const MAX_LINE: usize = 64 * 1024;

/// A message from a client to the wrapper.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// From a hook or the status line.
    Event(Event),
    /// From Claude (or a person) through a client subcommand.
    Request(Request),
}

/// What hooks and the status line report.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// A hook event.
    Hook(Hook),
    /// A status line JSON.
    Snapshot(Snapshot),
}

/// What a client asks the wrapper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// The state, the last snapshot's figures and the log path; changes nothing.
    Status,
}

/// Why a message line was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolError {
    /// Longer than [`MAX_LINE`].
    TooLong,
    /// Not JSON.
    Json(String),
    /// JSON, but no message this wrapper knows.
    Unknown,
    /// A hook event that could not be read.
    Hook(HookError),
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProtocolError::TooLong => write!(f, "message longer than {MAX_LINE} bytes"),
            ProtocolError::Json(e) => write!(f, "message is not JSON: {e}"),
            ProtocolError::Unknown => f.write_str("unknown message"),
            ProtocolError::Hook(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for ProtocolError {}

impl Message {
    /// Reads one message line (with or without its newline).
    ///
    /// # Errors
    /// A line too long, not JSON, of no known family or kind, or a hook
    /// event that cannot be read.
    pub fn parse(line: &[u8]) -> Result<Self, ProtocolError> {
        if line.len() > MAX_LINE {
            return Err(ProtocolError::TooLong);
        }
        let v: Value =
            serde_json::from_slice(line).map_err(|e| ProtocolError::Json(e.to_string()))?;
        match (v.get("event").and_then(Value::as_str), v.get("request")) {
            (Some("hook"), None) => {
                let hook = v.get("hook").ok_or(ProtocolError::Unknown)?;
                Hook::from_json(hook)
                    .map(|h| Message::Event(Event::Hook(h)))
                    .map_err(ProtocolError::Hook)
            }
            (Some("snapshot"), None) => {
                let snap = v.get("snapshot").ok_or(ProtocolError::Unknown)?;
                Ok(Message::Event(Event::Snapshot(Snapshot::from_json(snap))))
            }
            (None, Some(r)) => match r.as_str() {
                Some("status") => Ok(Message::Request(Request::Status)),
                _ => Err(ProtocolError::Unknown),
            },
            _ => Err(ProtocolError::Unknown),
        }
    }
}

/// The line a hook client sends: `trimmed` is [`crate::hook::trim`]'s output.
#[must_use]
pub fn hook_line(trimmed: &Value) -> String {
    line(&json!({"event": "hook", "hook": trimmed}))
}

/// The line the status line client sends: the status line JSON as received.
#[must_use]
pub fn snapshot_line(raw: &Value) -> String {
    line(&json!({"event": "snapshot", "snapshot": raw}))
}

/// The line a client sends for a request.
#[must_use]
pub fn request_line(r: Request) -> String {
    let name = match r {
        Request::Status => "status",
    };
    line(&json!({ "request": name }))
}

/// The wrapper's answer to one message.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// Received; nothing to print.
    Ok,
    /// The answer to `status`.
    Status(Value),
    /// Refused, with the reason.
    Error(String),
}

impl Reply {
    /// The reply as one line.
    #[must_use]
    pub fn to_line(&self) -> String {
        line(&match self {
            Reply::Ok => json!({"ok": true}),
            Reply::Status(s) => json!({"ok": true, "status": s}),
            Reply::Error(e) => json!({"ok": false, "error": e}),
        })
    }

    /// Reads a reply line.
    ///
    /// # Errors
    /// Not JSON, or not a reply.
    pub fn parse(line: &[u8]) -> Result<Self, ProtocolError> {
        if line.len() > MAX_LINE {
            return Err(ProtocolError::TooLong);
        }
        let v: Value =
            serde_json::from_slice(line).map_err(|e| ProtocolError::Json(e.to_string()))?;
        match v.get("ok").and_then(Value::as_bool) {
            Some(true) => Ok(v
                .get("status")
                .map_or(Reply::Ok, |s| Reply::Status(s.clone()))),
            Some(false) => Ok(Reply::Error(
                v.get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("refused")
                    .to_owned(),
            )),
            None => Err(ProtocolError::Unknown),
        }
    }
}

fn line(v: &Value) -> String {
    let mut s = v.to_string();
    s.push('\n');
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hook::{self, HookKind};

    #[test]
    fn hook_and_snapshot_lines_round_trip() {
        let raw = json!({"hook_event_name": "Stop", "session_id": "s", "stop_hook_active": true});
        let m = Message::parse(hook_line(&hook::trim(&raw, "Stop")).as_bytes()).expect("parses");
        let Message::Event(Event::Hook(h)) = m else {
            panic!("not a hook: {m:?}")
        };
        assert!(matches!(
            h.kind,
            HookKind::Stop {
                stop_hook_active: true,
                ..
            }
        ));

        let m =
            Message::parse(snapshot_line(&json!({"session_id": "s"})).as_bytes()).expect("parses");
        assert!(matches!(m, Message::Event(Event::Snapshot(_))));
    }

    #[test]
    fn families_are_kept_apart() {
        // A request that also claims to be an event is neither.
        let both = br#"{"event":"hook","request":"status"}"#;
        assert_eq!(Message::parse(both), Err(ProtocolError::Unknown));
        assert_eq!(
            Message::parse(request_line(Request::Status).as_bytes()),
            Ok(Message::Request(Request::Status))
        );
        assert_eq!(
            Message::parse(br#"{"request":"poweroff"}"#),
            Err(ProtocolError::Unknown)
        );
    }

    #[test]
    fn long_and_broken_lines_are_refused() {
        let long = vec![b' '; MAX_LINE + 1];
        assert_eq!(Message::parse(&long), Err(ProtocolError::TooLong));
        assert!(matches!(
            Message::parse(b"{not json"),
            Err(ProtocolError::Json(_))
        ));
    }

    #[test]
    fn replies_round_trip() {
        for r in [
            Reply::Ok,
            Reply::Status(json!({"state": "Idle"})),
            Reply::Error("no".into()),
        ] {
            assert_eq!(Reply::parse(r.to_line().as_bytes()), Ok(r));
        }
    }
}
