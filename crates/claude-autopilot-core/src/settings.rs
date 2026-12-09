//! The settings rule: the wrapper's `--settings` merged into the user's, the `--settings` argument found, and the user's `statusLine` resolved.
//!
//! Spec: specs/autopilot.md "Real binary and pass-through", "Hooks and status line (installed through `--settings`)".

use std::fmt;

use serde_json::{Map, Value, json};

use crate::hook;

/// The flag Claude Code reads extra settings from (a path or inline JSON).
pub const FLAG: &str = "--settings";

/// The user's `statusLine` keys the wrapper's own `statusLine` keeps: they
/// shape how Claude Code shows the line, not what prints it.
pub const KEPT_STATUS_KEYS: &[&str] = &["padding", "refreshInterval", "hideVimModeIndicator"];

/// Seconds Claude Code waits for a wrapper hook before cancelling it: a
/// backstop only, since the client gives up on the socket after 3 s.
pub const HOOK_TIMEOUT_SECS: u64 = 10;

/// Why the user's `--settings` cannot be merged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsError {
    /// `--settings` is the last argument, with no value.
    MissingValue,
    /// `--settings` appears more than once: which one Claude Code takes is
    /// not documented.
    Repeated,
    /// The value is not JSON.
    Json(String),
    /// The value is JSON but not an object.
    NotAnObject,
}

impl fmt::Display for SettingsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingValue => write!(f, "{FLAG} has no value"),
            Self::Repeated => write!(f, "{FLAG} given more than once"),
            Self::Json(e) => write!(f, "not JSON: {e}"),
            Self::NotAnObject => write!(f, "not a JSON object"),
        }
    }
}

impl std::error::Error for SettingsError {}

/// Where the user's `--settings` is in the arguments.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArgAt {
    /// Not given.
    Absent,
    /// `--settings <value>`: the flag at this index, its value next.
    Separate(usize),
    /// `--settings=<value>` at this index.
    Joined(usize),
}

impl ArgAt {
    /// The value's text, from the same arguments [`find`] was given.
    #[must_use]
    pub fn value<'a>(&self, args: &'a [String]) -> Option<&'a str> {
        match *self {
            Self::Absent => None,
            Self::Separate(i) => args.get(i + 1).map(String::as_str),
            Self::Joined(i) => args.get(i).and_then(|a| a.strip_prefix("--settings=")),
        }
    }

    /// The index range the user's `--settings` takes, to replace.
    #[must_use]
    pub fn span(&self) -> Option<std::ops::Range<usize>> {
        match *self {
            Self::Absent => None,
            Self::Separate(i) => Some(i..i + 2),
            Self::Joined(i) => Some(i..i + 1),
        }
    }
}

/// Finds the user's `--settings`. Arguments after `--` are the prompt and
/// never options.
///
/// # Errors
/// [`SettingsError::MissingValue`] or [`SettingsError::Repeated`].
pub fn find(args: &[String]) -> Result<ArgAt, SettingsError> {
    let mut found = ArgAt::Absent;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        if a == "--" {
            break;
        }
        let at = if a == FLAG {
            if i + 1 >= args.len() {
                return Err(SettingsError::MissingValue);
            }
            ArgAt::Separate(i)
        } else if a.starts_with("--settings=") {
            ArgAt::Joined(i)
        } else {
            i += 1;
            continue;
        };
        if found != ArgAt::Absent {
            return Err(SettingsError::Repeated);
        }
        found = at;
        i += if matches!(at, ArgAt::Separate(_)) {
            2
        } else {
            1
        };
    }
    Ok(found)
}

/// Whether a `--settings` value is inline JSON rather than a path: a path
/// never starts with `{`.
#[must_use]
pub fn is_inline(value: &str) -> bool {
    value.trim_start().starts_with('{')
}

/// Parses settings text (a file's or an inline value).
///
/// # Errors
/// [`SettingsError::Json`] or [`SettingsError::NotAnObject`].
pub fn parse(text: &str) -> Result<Value, SettingsError> {
    let v: Value = serde_json::from_str(text).map_err(|e| SettingsError::Json(e.to_string()))?;
    if v.is_object() {
        Ok(v)
    } else {
        Err(SettingsError::NotAnObject)
    }
}

/// The user's own status line, resolved from their settings.
#[derive(Debug, Clone, PartialEq)]
pub struct StatusLine {
    /// The command, run by `claude-autopilot statusline`.
    pub command: String,
    /// The [`KEPT_STATUS_KEYS`] it sets, for the wrapper's `statusLine`.
    pub kept: Map<String, Value>,
}

/// What resolving the user's `statusLine` found.
#[derive(Debug, Clone, PartialEq)]
pub enum Resolved {
    /// No source sets `statusLine`.
    None,
    /// The source at this index sets one, but not a command status line:
    /// nothing to run.
    Unusable(usize),
    /// The source at this index sets this one.
    Found(usize, StatusLine),
}

/// Resolves the user's `statusLine` from `sources`, highest precedence
/// first (`None` for a source that is absent or unreadable): the first
/// source that sets the key decides, as Claude Code takes a key from the
/// highest level that sets it.
#[must_use]
pub fn resolve_status_line(sources: &[Option<&Value>]) -> Resolved {
    for (i, src) in sources.iter().enumerate() {
        let Some(sl) = src.and_then(|s| s.get("statusLine")) else {
            continue;
        };
        let command = sl.get("command").and_then(Value::as_str);
        let is_command = sl.get("type").and_then(Value::as_str) == Some("command");
        return match command {
            Some(c) if is_command && !c.trim().is_empty() => {
                let kept = KEPT_STATUS_KEYS
                    .iter()
                    .filter_map(|k| sl.get(*k).map(|v| ((*k).to_owned(), v.clone())))
                    .collect();
                Resolved::Found(
                    i,
                    StatusLine {
                        command: c.to_owned(),
                        kept,
                    },
                )
            }
            _ => Resolved::Unusable(i),
        };
    }
    Resolved::None
}

/// Quotes `s` for a POSIX shell: hook commands run through one, and the
/// wrapper's path may hold spaces or quotes.
#[must_use]
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// What the wrapper's settings name.
#[derive(Debug, Clone, Copy)]
pub struct Wrapper<'a> {
    /// The wrapper's canonical executable path.
    pub exe: &'a str,
    /// The runtime directory, allowed to the sandbox.
    pub runtime_dir: &'a str,
}

/// The settings file the session gets: `user` (the user's `--settings`, or
/// an empty object) with the wrapper's keys merged in. The user's keys are
/// kept, except: each hook event gets the wrapper's hook appended to the
/// user's groups; `statusLine` is the wrapper's, with the user's
/// [`KEPT_STATUS_KEYS`]; `autoContinueAtUsageLimit` is `false`; the
/// runtime directory is appended to `sandbox.network.allowUnixSockets`.
/// A user value of the wrong type under those keys is replaced.
#[must_use]
pub fn merged(w: &Wrapper<'_>, user: Option<Value>, status: Option<&StatusLine>) -> Value {
    let mut root = match user {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };
    let exe = shell_quote(w.exe);

    let hooks = object_at(&mut root, "hooks");
    for event in hook::EVENTS {
        let groups = array_at(hooks, event);
        groups.push(json!({
            "hooks": [{
                "type": "command",
                "command": format!("{exe} hook {event}"),
                "timeout": HOOK_TIMEOUT_SECS,
            }]
        }));
    }

    let mut sl = Map::new();
    sl.insert("type".into(), "command".into());
    sl.insert("command".into(), format!("{exe} statusline").into());
    if let Some(s) = status {
        for (k, v) in &s.kept {
            sl.insert(k.clone(), v.clone());
        }
    }
    root.insert("statusLine".into(), Value::Object(sl));

    root.insert("autoContinueAtUsageLimit".into(), false.into());

    let network = object_at(object_at(&mut root, "sandbox"), "network");
    let sockets = array_at(network, "allowUnixSockets");
    if !sockets.iter().any(|v| v.as_str() == Some(w.runtime_dir)) {
        sockets.push(w.runtime_dir.into());
    }
    Value::Object(root)
}

/// The object under `key`, created (or replacing a non-object).
fn object_at<'a>(m: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    let v = m
        .entry(key)
        .and_modify(|v| {
            if !v.is_object() {
                *v = Value::Object(Map::new());
            }
        })
        .or_insert_with(|| Value::Object(Map::new()));
    v.as_object_mut().expect("made an object just above")
}

/// The array under `key`, created (or replacing a non-array).
fn array_at<'a>(m: &'a mut Map<String, Value>, key: &str) -> &'a mut Vec<Value> {
    let v = m
        .entry(key)
        .and_modify(|v| {
            if !v.is_array() {
                *v = Value::Array(Vec::new());
            }
        })
        .or_insert_with(|| Value::Array(Vec::new()));
    v.as_array_mut().expect("made an array just above")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn finds_both_forms_and_stops_at_the_separator() {
        let a = args(&["--model", "opus", "--settings", "s.json", "hi"]);
        let at = find(&a).expect("one");
        assert_eq!(at, ArgAt::Separate(2));
        assert_eq!(at.value(&a), Some("s.json"));
        assert_eq!(at.span(), Some(2..4));

        let a = args(&["--settings={\"a\":1}"]);
        let at = find(&a).expect("one");
        assert_eq!(at, ArgAt::Joined(0));
        assert_eq!(at.value(&a), Some("{\"a\":1}"));

        let a = args(&["--", "--settings", "x"]);
        assert_eq!(find(&a), Ok(ArgAt::Absent));
        assert_eq!(find(&args(&[])), Ok(ArgAt::Absent));
    }

    #[test]
    fn missing_or_repeated_value_is_refused() {
        assert_eq!(
            find(&args(&["--settings"])),
            Err(SettingsError::MissingValue)
        );
        assert_eq!(
            find(&args(&["--settings", "a", "--settings=b"])),
            Err(SettingsError::Repeated)
        );
    }

    #[test]
    fn inline_or_path() {
        assert!(is_inline(" {\"a\":1}"));
        assert!(!is_inline("./settings.json"));
        assert_eq!(parse("[1]"), Err(SettingsError::NotAnObject));
        assert!(matches!(parse("{"), Err(SettingsError::Json(_))));
    }

    #[test]
    fn quotes_for_a_shell() {
        assert_eq!(shell_quote("/a b/c"), "'/a b/c'");
        assert_eq!(shell_quote("/it's"), r"'/it'\''s'");
    }

    #[test]
    fn a_status_line_that_is_not_a_command_is_unusable() {
        let s = json!({"statusLine": {"type": "command"}});
        assert_eq!(resolve_status_line(&[Some(&s)]), Resolved::Unusable(0));
        let s = json!({"statusLine": "echo hi"});
        assert_eq!(
            resolve_status_line(&[None, Some(&s)]),
            Resolved::Unusable(1)
        );
        assert_eq!(resolve_status_line(&[None]), Resolved::None);
    }
}
