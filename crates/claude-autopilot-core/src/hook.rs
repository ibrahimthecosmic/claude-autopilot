//! Hook events: trimming Claude Code's hook JSON to the fields the wrapper uses, and reading them back.
//!
//! The client (`claude-autopilot hook <event>`) trims; the wrapper reads.
//! Both sides use Claude Code's field names, so [`Hook::from_json`] reads
//! the trimmed form and the raw form alike.
//! Spec: specs/autopilot.md "Processes and channels", "Hooks and status line".

use std::fmt::{self, Write as _};

use serde_json::{Map, Value};

/// The hook events the wrapper installs, by Claude Code's name: the one
/// list of them (the `--settings` file is built from it).
pub const EVENTS: &[&str] = &[
    "SessionStart",
    "UserPromptSubmit",
    "PreToolUse",
    "PostToolUse",
    "Stop",
    "StopFailure",
    "Notification",
    "PreCompact",
    "PostCompact",
];

/// Bytes of a `prompt` kept; its full length travels beside it.
pub const PROMPT_CUT: usize = 4096;
/// Bytes kept of any other string field.
const STRING_CUT: usize = 4096;
/// Bytes of `custom_instructions` kept: more than Claude Code's 10,000
/// character cap on compaction instructions needs in the common case, and
/// well inside one protocol line.
const INSTRUCTIONS_CUT: usize = 16 * 1024;
/// Entries of `background_tasks` and `session_crons` kept.
const LIST_CUT: usize = 32;

/// How a session started (`SessionStart.source`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// A new process.
    Startup,
    /// `--resume`, `--continue` or `/resume`.
    Resume,
    /// `/clear`.
    Clear,
    /// After a compaction.
    Compact,
    /// A forked conversation.
    Fork,
    /// A source this version does not know.
    Other(String),
}

impl Source {
    fn parse(s: &str) -> Self {
        match s {
            "startup" => Source::Startup,
            "resume" => Source::Resume,
            "clear" => Source::Clear,
            "compact" => Source::Compact,
            "fork" => Source::Fork,
            other => Source::Other(other.to_owned()),
        }
    }

    /// Whether this source starts another conversation in the same process,
    /// so the wrapper adopts its session id.
    #[must_use]
    pub fn adopts(&self) -> bool {
        matches!(self, Source::Resume | Source::Clear | Source::Fork)
    }
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Source::Startup => "startup",
            Source::Resume => "resume",
            Source::Clear => "clear",
            Source::Compact => "compact",
            Source::Fork => "fork",
            Source::Other(s) => s,
        })
    }
}

/// What one hook event says, by event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookKind {
    /// A session (re)started.
    SessionStart {
        /// How.
        source: Source,
    },
    /// A turn started.
    UserPromptSubmit {
        /// The prompt, cut to [`PROMPT_CUT`] bytes.
        prompt: String,
        /// The prompt's full length in bytes.
        prompt_len: usize,
    },
    /// A tool is about to run.
    PreToolUse,
    /// A tool ran.
    PostToolUse,
    /// The turn may have ended.
    Stop {
        /// A `Stop` hook already continued this turn.
        stop_hook_active: bool,
        /// Background tasks still in flight.
        background_tasks: usize,
        /// Scheduled prompts of the session.
        session_crons: usize,
    },
    /// The turn ended on an API error.
    StopFailure {
        /// The error kind (`rate_limit`, `server_error`, …).
        error: String,
    },
    /// Claude Code notified the user.
    Notification {
        /// `idle_prompt`, `permission_prompt`, …
        notification_type: String,
    },
    /// A compaction is starting.
    PreCompact {
        /// `manual` or `auto`.
        trigger: String,
        /// The user's own `/compact` arguments, if any.
        custom_instructions: Option<String>,
    },
    /// A compaction finished.
    PostCompact,
}

impl HookKind {
    /// Claude Code's name of the event.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            HookKind::SessionStart { .. } => "SessionStart",
            HookKind::UserPromptSubmit { .. } => "UserPromptSubmit",
            HookKind::PreToolUse => "PreToolUse",
            HookKind::PostToolUse => "PostToolUse",
            HookKind::Stop { .. } => "Stop",
            HookKind::StopFailure { .. } => "StopFailure",
            HookKind::Notification { .. } => "Notification",
            HookKind::PreCompact { .. } => "PreCompact",
            HookKind::PostCompact => "PostCompact",
        }
    }
}

/// One hook event, as the wrapper sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hook {
    /// What happened.
    pub kind: HookKind,
    /// The session it belongs to.
    pub session_id: String,
    /// Set for a subagent's event: it never changes the turn state.
    pub agent_id: Option<String>,
    /// The session's working directory.
    pub cwd: Option<String>,
    /// The session's transcript file.
    pub transcript_path: Option<String>,
}

/// Why a hook event could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HookError {
    /// A required field is missing or ill-typed.
    Field(&'static str),
    /// An event name the wrapper does not install.
    UnknownEvent(String),
}

impl fmt::Display for HookError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HookError::Field(name) => write!(f, "hook field `{name}` missing or ill-typed"),
            HookError::UnknownEvent(name) => write!(f, "unknown hook event `{name}`"),
        }
    }
}

impl std::error::Error for HookError {}

impl Hook {
    /// Reads a hook event, raw or trimmed.
    ///
    /// # Errors
    /// A missing event name or session id, a missing field the event needs,
    /// or an event the wrapper does not install.
    pub fn from_json(v: &Value) -> Result<Self, HookError> {
        let name = str_field(v, "hook_event_name").ok_or(HookError::Field("hook_event_name"))?;
        let session_id = str_field(v, "session_id").ok_or(HookError::Field("session_id"))?;
        let kind = match name {
            "SessionStart" => HookKind::SessionStart {
                source: Source::parse(str_field(v, "source").ok_or(HookError::Field("source"))?),
            },
            "UserPromptSubmit" => {
                let prompt = str_field(v, "prompt").ok_or(HookError::Field("prompt"))?;
                let prompt_len = match v.get("prompt_len") {
                    None => prompt.len(),
                    Some(n) => n
                        .as_u64()
                        .and_then(|n| usize::try_from(n).ok())
                        .ok_or(HookError::Field("prompt_len"))?,
                };
                HookKind::UserPromptSubmit {
                    prompt: cut(prompt, PROMPT_CUT).to_owned(),
                    prompt_len,
                }
            }
            "PreToolUse" => HookKind::PreToolUse,
            "PostToolUse" => HookKind::PostToolUse,
            "Stop" => HookKind::Stop {
                stop_hook_active: v
                    .get("stop_hook_active")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                // Absent when Claude Code's task registry is unreachable:
                // nothing known to be in flight.
                background_tasks: list_len(v, "background_tasks"),
                session_crons: list_len(v, "session_crons"),
            },
            "StopFailure" => HookKind::StopFailure {
                error: str_field(v, "error").unwrap_or("unknown").to_owned(),
            },
            "Notification" => HookKind::Notification {
                notification_type: str_field(v, "notification_type")
                    .ok_or(HookError::Field("notification_type"))?
                    .to_owned(),
            },
            "PreCompact" => HookKind::PreCompact {
                trigger: str_field(v, "trigger")
                    .ok_or(HookError::Field("trigger"))?
                    .to_owned(),
                custom_instructions: str_field(v, "custom_instructions")
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            },
            "PostCompact" => HookKind::PostCompact,
            other => return Err(HookError::UnknownEvent(other.to_owned())),
        };
        Ok(Hook {
            kind,
            session_id: session_id.to_owned(),
            agent_id: str_field(v, "agent_id").map(str::to_owned),
            cwd: str_field(v, "cwd").map(str::to_owned),
            transcript_path: str_field(v, "transcript_path").map(str::to_owned),
        })
    }

    /// One log line's worth: the event and what it says.
    #[must_use]
    pub fn summary(&self) -> String {
        let mut s = format!("hook {}", self.kind.name());
        // Writing to a String cannot fail.
        if let Some(a) = &self.agent_id {
            let _ = write!(s, " agent={a}");
        }
        let _ = match &self.kind {
            HookKind::SessionStart { source } => write!(s, " source={source}"),
            HookKind::UserPromptSubmit { prompt_len, .. } => write!(s, " prompt_len={prompt_len}"),
            HookKind::Stop {
                stop_hook_active,
                background_tasks,
                session_crons,
            } => write!(
                s,
                " stop_hook_active={stop_hook_active} background_tasks={background_tasks} session_crons={session_crons}"
            ),
            HookKind::StopFailure { error } => write!(s, " error={error}"),
            HookKind::Notification { notification_type } => write!(s, " type={notification_type}"),
            HookKind::PreCompact {
                trigger,
                custom_instructions,
            } => write!(
                s,
                " trigger={trigger} custom_instructions={}",
                custom_instructions.as_ref().map_or(0, String::len)
            ),
            HookKind::PreToolUse | HookKind::PostToolUse | HookKind::PostCompact => Ok(()),
        };
        s
    }
}

/// Trims a raw hook JSON to the fields the wrapper reads, so one protocol
/// line stays small whatever the tool's input or output was. `event` (the
/// hook's command-line argument) names the event when the JSON does not.
#[must_use]
pub fn trim(raw: &Value, event: &str) -> Value {
    let mut out = Map::new();
    let name = str_field(raw, "hook_event_name").unwrap_or(event);
    out.insert("hook_event_name".into(), cut(name, STRING_CUT).into());
    for key in [
        "session_id",
        "agent_id",
        "cwd",
        "transcript_path",
        "source",
        "error",
        "notification_type",
        "trigger",
    ] {
        if let Some(s) = str_field(raw, key) {
            out.insert(key.into(), cut(s, STRING_CUT).into());
        }
    }
    if let Some(p) = str_field(raw, "prompt") {
        out.insert("prompt".into(), cut(p, PROMPT_CUT).into());
        out.insert("prompt_len".into(), p.len().into());
    }
    if let Some(c) = str_field(raw, "custom_instructions") {
        out.insert(
            "custom_instructions".into(),
            cut(c, INSTRUCTIONS_CUT).into(),
        );
    }
    if let Some(b) = raw.get("stop_hook_active").and_then(Value::as_bool) {
        out.insert("stop_hook_active".into(), b.into());
    }
    for (key, keep) in [
        ("background_tasks", &["id", "type", "status"][..]),
        ("session_crons", &["id", "recurring"][..]),
    ] {
        if let Some(list) = raw.get(key).and_then(Value::as_array) {
            let entries = list
                .iter()
                .take(LIST_CUT)
                .map(|e| {
                    let mut m = Map::new();
                    for k in keep {
                        if let Some(x) = e.get(*k).filter(|x| !x.is_object() && !x.is_array()) {
                            let x = match x {
                                Value::String(s) => cut(s, STRING_CUT).into(),
                                other => other.clone(),
                            };
                            m.insert((*k).into(), x);
                        }
                    }
                    Value::Object(m)
                })
                .collect();
            out.insert(key.into(), Value::Array(entries));
        }
    }
    Value::Object(out)
}

fn str_field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn list_len(v: &Value, key: &str) -> usize {
    v.get(key).and_then(Value::as_array).map_or(0, Vec::len)
}

/// `s` cut to at most `max` bytes, on a character boundary.
fn cut(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn trim_drops_tool_payloads_and_keeps_what_is_read() {
        let raw = json!({
            "hook_event_name": "PostToolUse",
            "session_id": "s1",
            "cwd": "/w",
            "tool_name": "Bash",
            "tool_input": {"command": "x".repeat(100_000)},
            "tool_response": "y".repeat(100_000),
        });
        let t = trim(&raw, "PostToolUse");
        assert!(t.get("tool_input").is_none() && t.get("tool_response").is_none());
        assert!(serde_json::to_string(&t).expect("serializable").len() < 200);
        let h = Hook::from_json(&t).expect("trimmed form reads");
        assert_eq!(h.kind, HookKind::PostToolUse);
        assert_eq!(h.cwd.as_deref(), Some("/w"));
    }

    #[test]
    fn prompt_is_cut_and_its_length_kept() {
        let long = "é".repeat(PROMPT_CUT); // two bytes each
        let raw = json!({"hook_event_name": "UserPromptSubmit", "session_id": "s", "prompt": long});
        let h = Hook::from_json(&trim(&raw, "UserPromptSubmit")).expect("reads");
        let HookKind::UserPromptSubmit { prompt, prompt_len } = h.kind else {
            panic!("kind")
        };
        assert_eq!(prompt_len, 2 * PROMPT_CUT);
        assert_eq!(prompt.len(), PROMPT_CUT);
    }

    #[test]
    fn raw_form_reads_too() {
        let raw = json!({
            "hook_event_name": "Stop", "session_id": "s", "stop_hook_active": false,
            "background_tasks": [{"id": "b1", "status": "running", "command": "sleep 99"}],
            "session_crons": [],
        });
        let h = Hook::from_json(&raw).expect("reads");
        assert_eq!(
            h.kind,
            HookKind::Stop {
                stop_hook_active: false,
                background_tasks: 1,
                session_crons: 0
            }
        );
        let t = trim(&raw, "Stop");
        assert_eq!(
            t["background_tasks"][0],
            json!({"id": "b1", "status": "running"})
        );
    }

    #[test]
    fn event_name_falls_back_to_the_argument() {
        let raw = json!({"session_id": "s", "source": "clear"});
        let h = Hook::from_json(&trim(&raw, "SessionStart")).expect("reads");
        assert_eq!(
            h.kind,
            HookKind::SessionStart {
                source: Source::Clear
            }
        );
    }

    #[test]
    fn missing_session_and_unknown_events_are_errors() {
        assert_eq!(
            Hook::from_json(&json!({"hook_event_name": "Stop"})),
            Err(HookError::Field("session_id"))
        );
        assert_eq!(
            Hook::from_json(&json!({"hook_event_name": "Nope", "session_id": "s"})),
            Err(HookError::UnknownEvent("Nope".into()))
        );
    }

    #[test]
    fn subagent_id_is_kept() {
        let raw = json!({"hook_event_name": "PreToolUse", "session_id": "s", "agent_id": "a7"});
        let h = Hook::from_json(&trim(&raw, "PreToolUse")).expect("reads");
        assert_eq!(h.agent_id.as_deref(), Some("a7"));
    }

    #[test]
    fn every_installed_event_reads() {
        for name in EVENTS {
            let raw = json!({
                "hook_event_name": name, "session_id": "s", "source": "startup",
                "prompt": "p", "notification_type": "idle_prompt", "trigger": "auto",
            });
            assert_eq!(Hook::from_json(&raw).expect("reads").kind.name(), *name);
        }
    }
}
