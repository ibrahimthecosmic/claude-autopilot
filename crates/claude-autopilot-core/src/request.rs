//! Requests from Claude: `request compact` and `cancel` parsed from the command line, checked, and carried on the control socket.
//!
//! The CLI parses and reads the instructions; the wrapper checks again on
//! receipt (any process of the user can connect), so [`Compact::check`] is
//! the one rule both apply.
//! Spec: specs/autopilot.md "Requests (Claude → wrapper)".

use std::fmt::{self, Write as _};
use std::time::Duration;

use serde_json::{Value, json};

/// Claude Code's cap on compaction instructions, in characters.
pub const MAX_INSTRUCTIONS: usize = 10_000;
/// How long a wait lasts without `--timeout`.
pub const DEFAULT_WAIT_TIMEOUT: Duration = Duration::from_hours(12);
/// The handoff the continue message names when `--handoff` is not given and
/// this file exists at request time (relative to the CLI's cwd).
pub const DEFAULT_HANDOFF: &str = ".tmp/handoff.md";

/// What follows a requested compaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Then {
    /// Type the continue message.
    Continue,
    /// Type nothing; wake on the wait condition.
    Wait,
    /// Type nothing, wait for nothing: the session had no task running.
    Stop,
}

impl Then {
    fn name(self) -> &'static str {
        match self {
            Then::Continue => "continue",
            Then::Wait => "wait",
            Then::Stop => "stop",
        }
    }
}

/// A compact request as the wrapper receives it: paths absolute,
/// instructions read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compact {
    /// What `PreCompact` prints.
    pub instructions: String,
    /// What follows.
    pub then: Then,
    /// Wake when this process exits (its pidfd travels beside the message).
    pub wait_pid: Option<i32>,
    /// Wake when this path exists.
    pub wait_file: Option<String>,
    /// Wake after this long at most.
    pub timeout: Duration,
    /// The handoff file the continue and wake messages name.
    pub handoff: Option<String>,
}

impl Compact {
    /// Why the wrapper refuses this request, if it does.
    ///
    /// # Errors
    /// Empty or too long instructions; a wait condition without `--then wait`.
    pub fn check(&self) -> Result<(), String> {
        let chars = self.instructions.chars().count();
        if self.instructions.trim().is_empty() {
            return Err("the instructions are empty".into());
        }
        if chars > MAX_INSTRUCTIONS {
            return Err(format!(
                "the instructions are {chars} characters; Claude Code takes at most {MAX_INSTRUCTIONS}"
            ));
        }
        if self.then != Then::Wait && (self.wait_pid.is_some() || self.wait_file.is_some()) {
            return Err("--wait-pid and --wait-file need --then wait".into());
        }
        Ok(())
    }

    /// The request's fields as JSON (the message adds `"request"`).
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "request": "compact",
            "instructions": self.instructions,
            "then": self.then.name(),
            "wait_pid": self.wait_pid,
            "wait_file": self.wait_file,
            "timeout_secs": self.timeout.as_secs(),
            "handoff": self.handoff,
        })
    }

    /// Reads the fields [`Compact::to_json`] writes; `None` when one is
    /// missing or ill-typed.
    #[must_use]
    pub fn from_json(v: &Value) -> Option<Self> {
        let opt_str = |k: &str| match v.get(k) {
            None | Some(Value::Null) => Some(None),
            Some(Value::String(s)) => Some(Some(s.clone())),
            Some(_) => None,
        };
        let then = match v.get("then")?.as_str()? {
            "continue" => Then::Continue,
            "wait" => Then::Wait,
            "stop" => Then::Stop,
            _ => return None,
        };
        let wait_pid = match v.get("wait_pid") {
            None | Some(Value::Null) => None,
            Some(n) => Some(i32::try_from(n.as_i64()?).ok()?),
        };
        Some(Compact {
            instructions: v.get("instructions")?.as_str()?.to_owned(),
            then,
            wait_pid,
            wait_file: opt_str("wait_file")?,
            timeout: Duration::from_secs(v.get("timeout_secs")?.as_u64()?),
            handoff: opt_str("handoff")?,
        })
    }

    /// One line for the log and `status`.
    #[must_use]
    pub fn summary(&self) -> String {
        let mut s = format!(
            "compact then {} ({} characters of instructions",
            self.then.name(),
            self.instructions.chars().count()
        );
        if let Some(p) = self.wait_pid {
            let _ = write!(s, ", wait for pid {p}");
        }
        if let Some(f) = &self.wait_file {
            let _ = write!(s, ", wait for {f}");
        }
        if self.then == Then::Wait {
            let _ = write!(s, ", timeout {}", duration_text(self.timeout));
        }
        if let Some(h) = &self.handoff {
            let _ = write!(s, ", handoff {h}");
        }
        s.push(')');
        s
    }
}

/// Where the CLI takes the instructions from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstructionsFrom {
    /// `--file`, made absolute.
    File(String),
    /// Standard input.
    Stdin,
}

/// `request compact` as parsed, before the CLI reads the instructions and
/// looks for the default handoff.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompactArgs {
    /// `--then`.
    pub then: Then,
    /// `--wait-pid`.
    pub wait_pid: Option<i32>,
    /// `--wait-file`, made absolute.
    pub wait_file: Option<String>,
    /// `--timeout`, else [`DEFAULT_WAIT_TIMEOUT`].
    pub timeout: Duration,
    /// `--handoff`, made absolute; `None`: the CLI looks for [`DEFAULT_HANDOFF`].
    pub handoff: Option<String>,
    /// Where the instructions are.
    pub from: InstructionsFrom,
}

impl CompactArgs {
    /// The request, once the CLI has the instructions and the handoff.
    #[must_use]
    pub fn into_compact(self, instructions: String, handoff: Option<String>) -> Compact {
        Compact {
            instructions,
            then: self.then,
            wait_pid: self.wait_pid,
            wait_file: self.wait_file,
            timeout: self.timeout,
            handoff: self.handoff.or(handoff),
        }
    }
}

/// A `request` command line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// `request compact …`.
    Compact(CompactArgs),
    /// `request cancel`.
    Cancel,
    /// `request poweroff`.
    Poweroff,
}

/// A command line that is not a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageError(pub String);

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for UsageError {}

/// Parses the arguments after `request`. `cwd` makes relative paths
/// absolute; `stdin_is_tty` refuses a compact with nowhere to read from.
///
/// # Errors
/// An unknown request or option, a missing or bad value, an option given
/// twice, or no instructions to read.
pub fn parse(args: &[String], cwd: &str, stdin_is_tty: bool) -> Result<Command, UsageError> {
    let usage = |m: String| Err(UsageError(m));
    let Some((name, rest)) = args.split_first() else {
        return usage("which request: compact, cancel or poweroff".into());
    };
    match name.as_str() {
        "cancel" | "poweroff" if !rest.is_empty() => usage(format!("{name} takes no arguments")),
        "cancel" => Ok(Command::Cancel),
        "poweroff" => Ok(Command::Poweroff),
        "compact" => parse_compact(rest, cwd, stdin_is_tty).map(Command::Compact),
        other => usage(format!(
            "unknown request {other:?}: compact, cancel or poweroff"
        )),
    }
}

fn parse_compact(
    args: &[String],
    cwd: &str,
    stdin_is_tty: bool,
) -> Result<CompactArgs, UsageError> {
    let mut then = None;
    let mut wait_pid = None;
    let mut wait_file = None;
    let mut timeout = None;
    let mut handoff = None;
    let mut file = None;
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        let (opt, inline) = match arg.split_once('=') {
            Some((o, v)) if o.starts_with("--") => (o, Some(v.to_owned())),
            _ => (arg.as_str(), None),
        };
        let mut value = || {
            inline
                .clone()
                .or_else(|| it.next().cloned())
                .ok_or_else(|| UsageError(format!("{opt} needs a value")))
        };
        let once = |slot: bool| {
            if slot {
                Err(UsageError(format!("{opt} given twice")))
            } else {
                Ok(())
            }
        };
        match opt {
            "--then" => {
                once(then.is_some())?;
                then = Some(match value()?.as_str() {
                    "continue" => Then::Continue,
                    "wait" => Then::Wait,
                    "stop" => Then::Stop,
                    v => return Err(UsageError(format!("--then {v:?}: continue, wait or stop"))),
                });
            }
            "--wait-pid" => {
                once(wait_pid.is_some())?;
                let v = value()?;
                match v.parse::<i32>() {
                    Ok(n) if n > 0 => wait_pid = Some(n),
                    _ => return Err(UsageError(format!("--wait-pid {v:?}: not a process id"))),
                }
            }
            "--wait-file" => {
                once(wait_file.is_some())?;
                wait_file = Some(absolute(cwd, &value()?));
            }
            "--timeout" => {
                once(timeout.is_some())?;
                let v = value()?;
                timeout = Some(duration(&v).filter(|d| !d.is_zero()).ok_or_else(|| {
                    UsageError(format!("--timeout {v:?}: a duration such as 90m or 12h"))
                })?);
            }
            "--handoff" => {
                once(handoff.is_some())?;
                handoff = Some(absolute(cwd, &value()?));
            }
            "--file" => {
                once(file.is_some())?;
                file = Some(absolute(cwd, &value()?));
            }
            other => return Err(UsageError(format!("unknown option {other:?}"))),
        }
    }
    let then = then.unwrap_or(Then::Continue);
    if then != Then::Wait && (wait_pid.is_some() || wait_file.is_some()) {
        return Err(UsageError(
            "--wait-pid and --wait-file need --then wait".into(),
        ));
    }
    let from = match file {
        Some(f) => InstructionsFrom::File(f),
        None if stdin_is_tty => {
            return Err(UsageError(
                "no instructions: give --file, or pipe them on stdin".into(),
            ));
        }
        None => InstructionsFrom::Stdin,
    };
    Ok(CompactArgs {
        then,
        wait_pid,
        wait_file,
        timeout: timeout.unwrap_or(DEFAULT_WAIT_TIMEOUT),
        handoff,
        from,
    })
}

/// `p` made absolute against `cwd` (no normalisation: the path stays as
/// the user wrote it, prefixed).
#[must_use]
pub fn absolute(cwd: &str, p: &str) -> String {
    if p.starts_with('/') {
        p.to_owned()
    } else {
        format!("{}/{p}", cwd.trim_end_matches('/'))
    }
}

/// A duration: a number with `s`, `m` or `h`, or a plain number of seconds.
#[must_use]
pub fn duration(s: &str) -> Option<Duration> {
    let s = s.trim();
    let (num, unit) = match s.char_indices().last()? {
        (i, 's') => (&s[..i], 1),
        (i, 'm') => (&s[..i], 60),
        (i, 'h') => (&s[..i], 3600),
        _ => (s, 1),
    };
    if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    num.parse::<u64>()
        .ok()?
        .checked_mul(unit)
        .map(Duration::from_secs)
}

/// A duration as the shortest exact text [`duration`] reads back.
#[must_use]
pub fn duration_text(d: Duration) -> String {
    let s = d.as_secs();
    if s != 0 && s.is_multiple_of(3600) {
        format!("{}h", s / 3600)
    } else if s != 0 && s.is_multiple_of(60) {
        format!("{}m", s / 60)
    } else {
        format!("{s}s")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_read_and_print_back() {
        assert_eq!(duration("90"), Some(Duration::from_secs(90)));
        assert_eq!(duration("30s"), Some(Duration::from_secs(30)));
        assert_eq!(duration("5m"), Some(Duration::from_mins(5)));
        assert_eq!(duration("12h"), Some(Duration::from_hours(12)));
        for bad in ["", "h", "-5m", "1.5h", "5d", "m5"] {
            assert_eq!(duration(bad), None, "{bad:?}");
        }
        for d in [90, 300, 43_200, 0] {
            let d = Duration::from_secs(d);
            assert_eq!(duration(&duration_text(d)), Some(d));
        }
    }

    #[test]
    fn compact_round_trips_as_json() {
        let c = Compact {
            instructions: "keep\nthe task".into(),
            then: Then::Wait,
            wait_pid: Some(42),
            wait_file: Some("/w/done".into()),
            timeout: Duration::from_mins(1),
            handoff: None,
        };
        assert_eq!(Compact::from_json(&c.to_json()), Some(c));
        assert_eq!(Compact::from_json(&json!({"then": "later"})), None);
    }
}
