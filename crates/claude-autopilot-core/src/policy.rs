//! The account policy: the policy file read (modes, ranks, thresholds per account), rejected whole when invalid, and written back by the accounts screen.
//!
//! Spec: specs/accounts.md "The policy file".

use std::fmt;

/// The most bytes a policy file may have.
pub const MAX_BYTES: usize = 64 * 1024;
/// The most account lines a policy file may have.
pub const MAX_ACCOUNTS: usize = 64;

/// The first line the accounts screen writes.
pub const HEADER: &str = "# claude-autopilot account policy: edit with `claude-autopilot accounts`\n\
     # (saving from the screen rewrites this file; other comments are not kept)\n";

/// What reading the policy file gave: what the wrapper tells the planner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyRead {
    /// No file (or it was deleted): no policy.
    Missing,
    /// A valid file.
    Valid(Policy),
    /// An invalid or unreadable file, and why.
    Rejected(String),
}

/// How the wrapper may use an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Used in the order of the `ranked` lines.
    Ranked,
    /// Unranked: picked by quota left.
    Quota,
    /// Excluded: never switched to.
    Off,
}

impl Mode {
    /// The word the file uses.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Mode::Ranked => "ranked",
            Mode::Quota => "quota",
            Mode::Off => "off",
        }
    }

    fn parse(word: &str) -> Option<Self> {
        match word {
            "ranked" => Some(Mode::Ranked),
            "quota" => Some(Mode::Quota),
            "off" => Some(Mode::Off),
            _ => None,
        }
    }
}

/// One account line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The email as written (matched ignoring ASCII case).
    pub email: String,
    /// Its mode.
    pub mode: Mode,
    /// Its own threshold, 1–100.
    pub warn: Option<u8>,
}

/// The account policy: the file's entries in file order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Policy {
    /// The `default warn=` line's threshold.
    pub default_warn: Option<u8>,
    /// The account lines, in file order (the order of `ranked` ones is
    /// the rank).
    pub entries: Vec<Entry>,
}

/// Why a policy file was rejected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PolicyError {
    /// Over [`MAX_BYTES`].
    TooLarge,
    /// Not UTF-8.
    NotUtf8,
    /// Over [`MAX_ACCOUNTS`] account lines.
    TooManyAccounts,
    /// A line that is not one of the forms.
    Line {
        /// Its number, from 1.
        line: usize,
        /// What is wrong with it.
        what: String,
    },
}

impl fmt::Display for PolicyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PolicyError::TooLarge => write!(f, "the file is over {MAX_BYTES} bytes"),
            PolicyError::NotUtf8 => write!(f, "the file is not UTF-8"),
            PolicyError::TooManyAccounts => {
                write!(f, "the file has over {MAX_ACCOUNTS} account lines")
            }
            PolicyError::Line { line, what } => write!(f, "line {line}: {what}"),
        }
    }
}

impl std::error::Error for PolicyError {}

impl Policy {
    /// Reads a policy file.
    ///
    /// # Errors
    /// Any invalid line, or a bound passed: the whole file is rejected,
    /// since dropping one line (an `off` one) would change what may be
    /// used.
    pub fn read(bytes: &[u8]) -> Result<Self, PolicyError> {
        if bytes.len() > MAX_BYTES {
            return Err(PolicyError::TooLarge);
        }
        let text = std::str::from_utf8(bytes).map_err(|_| PolicyError::NotUtf8)?;
        let mut policy = Policy::default();
        let mut default_line = None;
        for (i, raw) in text.lines().enumerate() {
            let line = i + 1;
            let bad = |what: String| PolicyError::Line { line, what };
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let words: Vec<&str> = trimmed
                .split([' ', '\t'])
                .filter(|w| !w.is_empty())
                .collect();
            if words[0] == "default" {
                if let Some(first) = default_line {
                    return Err(bad(format!(
                        "a second `default` line (the first is line {first})"
                    )));
                }
                let [_, warn] = words[..] else {
                    return Err(bad("`default` takes exactly `warn=N`".to_owned()));
                };
                policy.default_warn = Some(warn_value(warn).map_err(bad)?);
                default_line = Some(line);
                continue;
            }
            let email = words[0];
            if !email.contains('@') {
                return Err(bad(format!("`{email}` is neither `default` nor an email")));
            }
            let Some(mode) = words.get(1).copied() else {
                return Err(bad(format!("`{email}` has no mode (ranked, quota or off)")));
            };
            let mode = Mode::parse(mode)
                .ok_or_else(|| bad(format!("unknown mode `{mode}` (ranked, quota or off)")))?;
            let warn = match words[2..] {
                [] => None,
                [w] => Some(warn_value(w).map_err(bad)?),
                _ => return Err(bad("more than `<email> <mode> [warn=N]`".to_owned())),
            };
            if policy.entry(email).is_some() {
                return Err(bad(format!("`{email}` is named twice")));
            }
            if policy.entries.len() == MAX_ACCOUNTS {
                return Err(PolicyError::TooManyAccounts);
            }
            policy.entries.push(Entry {
                email: email.to_owned(),
                mode,
                warn,
            });
        }
        Ok(policy)
    }

    /// The entry naming `email`, ignoring ASCII case.
    #[must_use]
    pub fn entry(&self, email: &str) -> Option<&Entry> {
        self.entries
            .iter()
            .find(|e| e.email.eq_ignore_ascii_case(email))
    }

    /// The mode of an account: an account no line names is `quota`.
    #[must_use]
    pub fn mode(&self, email: &str) -> Mode {
        self.entry(email).map_or(Mode::Quota, |e| e.mode)
    }

    /// The rank of a `ranked` account, from 1; `None` for any other.
    #[must_use]
    pub fn rank(&self, email: &str) -> Option<usize> {
        self.entries
            .iter()
            .filter(|e| e.mode == Mode::Ranked)
            .position(|e| e.email.eq_ignore_ascii_case(email))
            .map(|p| p + 1)
    }

    /// Whether any account is ranked.
    #[must_use]
    pub fn any_ranked(&self) -> bool {
        self.entries.iter().any(|e| e.mode == Mode::Ranked)
    }

    /// The threshold of an account: its own, else the file's default,
    /// else `base` (`QUOTA_WARN_AT`).
    #[must_use]
    pub fn threshold(&self, email: &str, base: u8) -> u8 {
        self.entry(email)
            .and_then(|e| e.warn)
            .or(self.default_warn)
            .unwrap_or(base)
    }

    /// The file text: the header, the `default` line if set, then the
    /// entries in order.
    #[must_use]
    pub fn render(&self) -> String {
        let mut out = String::from(HEADER);
        if let Some(w) = self.default_warn {
            out.push_str("default warn=");
            out.push_str(&w.to_string());
            out.push('\n');
        }
        for e in &self.entries {
            out.push_str(&e.email);
            out.push(' ');
            out.push_str(e.mode.word());
            if let Some(w) = e.warn {
                out.push_str(" warn=");
                out.push_str(&w.to_string());
            }
            out.push('\n');
        }
        out
    }
}

impl fmt::Display for Policy {
    /// One line for the log: `default warn 90; rank 1 a@x; quota b@x warn 95; off c@x`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts = Vec::new();
        if let Some(w) = self.default_warn {
            parts.push(format!("default warn {w}"));
        }
        let mut rank = 0;
        for e in &self.entries {
            let what = if e.mode == Mode::Ranked {
                rank += 1;
                format!("rank {rank}")
            } else {
                e.mode.word().to_owned()
            };
            let warn = e.warn.map(|w| format!(" warn {w}")).unwrap_or_default();
            parts.push(format!("{what} {}{warn}", e.email));
        }
        if parts.is_empty() {
            write!(f, "empty (every account alike)")
        } else {
            write!(f, "{}", parts.join("; "))
        }
    }
}

/// Reads `warn=N`, N a whole number 1–100.
fn warn_value(word: &str) -> Result<u8, String> {
    let n = word
        .strip_prefix("warn=")
        .ok_or_else(|| format!("`{word}` is not `warn=N`"))?;
    if n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("`{word}`: N must be a whole number 1–100"));
    }
    n.parse::<u8>()
        .ok()
        .filter(|p| (1..=100).contains(p))
        .ok_or_else(|| format!("`{word}`: N must be 1–100"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# a comment\n\
        \n\
        default warn=90\n\
        alice@example.com ranked\n\
        \t  bob@example.com\tranked   warn=98  \n\
        carol@example.com quota\n\
        work@example.com off\n\
        dave@example.com ranked warn=100\n";

    #[test]
    fn valid_forms_read() {
        let p = Policy::read(SAMPLE.as_bytes()).expect("sample is valid");
        assert_eq!(p.default_warn, Some(90));
        assert_eq!(p.entries.len(), 5);
        assert_eq!(p.rank("alice@example.com"), Some(1));
        assert_eq!(p.rank("BOB@Example.com"), Some(2), "case ignored");
        assert_eq!(
            p.rank("dave@example.com"),
            Some(3),
            "rank counts ranked lines only"
        );
        assert_eq!(p.rank("carol@example.com"), None);
        assert_eq!(p.mode("work@example.com"), Mode::Off);
        assert_eq!(
            p.mode("stranger@example.com"),
            Mode::Quota,
            "unnamed is quota"
        );
        assert_eq!(p.threshold("bob@example.com", 80), 98, "own warn first");
        assert_eq!(
            p.threshold("alice@example.com", 80),
            90,
            "then the default line"
        );
        assert_eq!(p.threshold("dave@example.com", 80), 100);
        let no_default = Policy::read(b"alice@example.com ranked\n").expect("valid");
        assert_eq!(
            no_default.threshold("alice@example.com", 80),
            80,
            "then QUOTA_WARN_AT"
        );
        assert!(p.any_ranked());
        assert_eq!(
            Policy::read(b"").expect("empty is valid"),
            Policy::default()
        );
        assert_eq!(
            Policy::read(b"# only comments\n   \n").expect("valid"),
            Policy::default()
        );
    }

    #[test]
    fn each_invalid_form_rejects_the_file() {
        let cases: &[(&[u8], &str)] = &[
            (
                b"alice@example.com ranked\nnonsense\n",
                "line 2: `nonsense` is neither",
            ),
            (
                b"alice@example.com\n",
                "line 1: `alice@example.com` has no mode",
            ),
            (
                b"alice@example.com sometimes\n",
                "line 1: unknown mode `sometimes`",
            ),
            (
                b"alice@example.com ranked warn=0\n",
                "line 1: `warn=0`: N must be 1–100",
            ),
            (
                b"alice@example.com ranked warn=101\n",
                "line 1: `warn=101`: N must be 1–100",
            ),
            (
                b"alice@example.com ranked warn=9x\n",
                "N must be a whole number",
            ),
            (
                b"alice@example.com ranked warn=\n",
                "N must be a whole number",
            ),
            (
                b"alice@example.com ranked limit=9\n",
                "`limit=9` is not `warn=N`",
            ),
            (b"alice@example.com ranked warn=9 x\n", "more than"),
            (b"a@x ranked\nA@X off\n", "line 2: `A@X` is named twice"),
            (
                b"default warn=90\ndefault warn=80\n",
                "line 2: a second `default` line",
            ),
            (b"default\n", "`default` takes exactly"),
            (b"default warn=90 x\n", "`default` takes exactly"),
            (b"default warn=200\n", "N must be 1–100"),
            (b"alice@example.com ranked # note\n", "more than"),
            (b"\xff\xfe\n", "not UTF-8"),
        ];
        for (text, want) in cases {
            let err = Policy::read(text).expect_err(&String::from_utf8_lossy(text));
            let msg = err.to_string();
            assert!(msg.contains(want), "{text:?}: {msg:?} lacks {want:?}");
        }
        let big = vec![b'#'; MAX_BYTES + 1];
        assert_eq!(Policy::read(&big), Err(PolicyError::TooLarge));
        let many = (0..=MAX_ACCOUNTS)
            .map(|i| format!("a{i}@x quota\n"))
            .collect::<Vec<_>>()
            .concat();
        assert_eq!(
            Policy::read(many.as_bytes()),
            Err(PolicyError::TooManyAccounts)
        );
        let at_bound = (0..MAX_ACCOUNTS)
            .map(|i| format!("a{i}@x quota\n"))
            .collect::<Vec<_>>()
            .concat();
        assert!(
            Policy::read(at_bound.as_bytes()).is_ok(),
            "the bound itself is allowed"
        );
    }

    #[test]
    fn render_reads_back_the_same_policy() {
        let p = Policy::read(SAMPLE.as_bytes()).expect("valid");
        let text = p.render();
        assert!(text.starts_with(HEADER));
        assert_eq!(Policy::read(text.as_bytes()).expect("rendered is valid"), p);
        assert_eq!(Policy::default().render(), HEADER);
    }
}
