//! The launch rule: whether an invocation runs one of this binary's client subcommands, runs wrapped under the pty or execs the real claude directly.
//!
//! Spec: specs/autopilot.md "Real binary and pass-through".

/// How to start the real claude for one invocation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launch {
    /// Run claude under the wrapper's pty (an interactive session).
    Wrapped,
    /// Replace this process with the real claude: nothing to drive.
    Direct,
    /// Run one of this binary's client subcommands ([`CLIENT_SUBCOMMANDS`]).
    Client,
}

/// What the launch rule looks at, gathered by the caller.
#[derive(Debug, Clone, Copy)]
pub struct Invocation<'a> {
    /// The arguments after the program name.
    pub args: &'a [String],
    /// Whether standard input is a terminal.
    pub stdin_tty: bool,
    /// Whether standard output is a terminal.
    pub stdout_tty: bool,
    /// The value of `CLAUDE_AUTOPILOT`, if set.
    pub switch: Option<&'a str>,
    /// Whether this process runs inside a wrapped session already (the
    /// outer wrapper's marker is set): wrapping again would nest.
    pub nested: bool,
}

/// Claude Code subcommands: short, non-interactive commands with nothing to
/// drive. The one list of them (spec "Real binary and pass-through").
pub const SUBCOMMANDS: &[&str] = &[
    "mcp",
    "config",
    "update",
    "upgrade",
    "doctor",
    "install",
    "setup-token",
    "plugin",
    "plugins",
    "migrate-installer",
];

/// This binary's own subcommands: as a first argument they win over a
/// one-word prompt, inside a session too (hooks run there), D13.
/// `accounts` talks to no wrapper but is one of them all the same.
pub const CLIENT_SUBCOMMANDS: &[&str] = &["hook", "statusline", "status", "request", "accounts"];

/// The wrapper's own flag: allows poweroff requests for this session. It
/// is removed before claude starts (Claude Code has no such flag).
pub const ALLOW_POWEROFF: &str = "--allow-poweroff";

/// Removes every [`ALLOW_POWEROFF`] from `args`; true when there was one.
pub fn take_allow_poweroff<T: AsRef<std::ffi::OsStr>>(args: &mut Vec<T>) -> bool {
    let before = args.len();
    args.retain(|a| a.as_ref() != ALLOW_POWEROFF);
    args.len() != before
}

/// Flags that make a run non-interactive or print and exit.
const DIRECT_FLAGS: &[&str] = &["-p", "--print", "-v", "--version", "-h", "--help"];

/// Decides how to launch: [`Launch::Direct`] whenever the user switched
/// the wrapper off; [`Launch::Client`] for a first argument in
/// [`CLIENT_SUBCOMMANDS`]; [`Launch::Direct`] for anything that is not an
/// interactive session on a terminal or runs inside a wrapped session
/// already; [`Launch::Wrapped`] otherwise.
#[must_use]
pub fn decide(inv: &Invocation<'_>) -> Launch {
    if inv.switch.is_some_and(|v| v.eq_ignore_ascii_case("off")) {
        return Launch::Direct;
    }
    if inv
        .args
        .first()
        .is_some_and(|a| CLIENT_SUBCOMMANDS.contains(&a.as_str()))
    {
        return Launch::Client;
    }
    if inv.nested {
        return Launch::Direct;
    }
    if !inv.stdin_tty || !inv.stdout_tty {
        return Launch::Direct;
    }
    if inv.args.iter().any(|a| DIRECT_FLAGS.contains(&a.as_str())) {
        return Launch::Direct;
    }
    // Only the first argument can be a subcommand: a later bare word is a
    // flag's value or the prompt (`claude "update the docs"` is a session).
    if inv
        .args
        .first()
        .is_some_and(|a| SUBCOMMANDS.contains(&a.as_str()))
    {
        return Launch::Direct;
    }
    Launch::Wrapped
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    fn tty(a: &[String]) -> Invocation<'_> {
        Invocation {
            args: a,
            stdin_tty: true,
            stdout_tty: true,
            switch: None,
            nested: false,
        }
    }

    #[test]
    fn interactive_session_is_wrapped() {
        let a = args(&["--model", "opus", "fix the bug"]);
        assert_eq!(decide(&tty(&a)), Launch::Wrapped);
        assert_eq!(decide(&tty(&[])), Launch::Wrapped);
    }

    #[test]
    fn print_version_help_are_direct() {
        for f in ["-p", "--print", "-v", "--version", "-h", "--help"] {
            let a = args(&["--model", "opus", f]);
            assert_eq!(decide(&tty(&a)), Launch::Direct, "{f}");
        }
    }

    #[test]
    fn subcommand_only_as_first_argument() {
        assert_eq!(decide(&tty(&args(&["mcp", "list"]))), Launch::Direct);
        assert_eq!(decide(&tty(&args(&["update"]))), Launch::Direct);
        // A prompt that happens to be a subcommand's name, after a flag.
        assert_eq!(
            decide(&tty(&args(&["--resume", "update"]))),
            Launch::Wrapped
        );
    }

    #[test]
    fn not_a_terminal_is_direct() {
        let a = args(&[]);
        let mut inv = tty(&a);
        inv.stdin_tty = false;
        assert_eq!(decide(&inv), Launch::Direct);
        let mut inv = tty(&a);
        inv.stdout_tty = false;
        assert_eq!(decide(&inv), Launch::Direct);
    }

    #[test]
    fn nested_is_direct() {
        let a = args(&[]);
        let mut inv = tty(&a);
        inv.nested = true;
        assert_eq!(decide(&inv), Launch::Direct);
    }

    #[test]
    fn client_subcommands_win_except_when_switched_off() {
        for c in CLIENT_SUBCOMMANDS {
            let a = args(&[c, "x"]);
            let mut inv = tty(&a);
            assert_eq!(decide(&inv), Launch::Client, "{c}");
            // Hooks run inside the session, without a terminal.
            inv.nested = true;
            inv.stdin_tty = false;
            assert_eq!(decide(&inv), Launch::Client, "{c} nested");
            inv.switch = Some("off");
            assert_eq!(decide(&inv), Launch::Direct, "{c} off");
        }
        // Only as the first argument: later it is a prompt or a value.
        assert_eq!(
            decide(&tty(&args(&["--resume", "status"]))),
            Launch::Wrapped
        );
    }

    #[test]
    fn switched_off_is_direct() {
        let a = args(&[]);
        let mut inv = tty(&a);
        inv.switch = Some("OFF");
        assert_eq!(decide(&inv), Launch::Direct);
        inv.switch = Some("on");
        assert_eq!(decide(&inv), Launch::Wrapped);
    }
}
