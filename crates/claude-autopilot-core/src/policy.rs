//! The account policy: the policy file read (modes, ranks, thresholds per account and window), rejected whole when invalid, and written back by the accounts screen.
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

/// The thresholds of an account's two usage windows, in percent, 1–100.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Threshold {
    /// The 5-hour window's.
    pub five_hour: u8,
    /// The 7-day (weekly) window's.
    pub seven_day: u8,
}

impl Threshold {
    /// The same threshold for both windows.
    #[must_use]
    pub fn both(pct: u8) -> Self {
        Threshold {
            five_hour: pct,
            seven_day: pct,
        }
    }

    /// The threshold of window `i`: 0 the 5-hour one, 1 the 7-day one.
    #[must_use]
    pub fn window(self, i: usize) -> u8 {
        if i == 0 {
            self.five_hour
        } else {
            self.seven_day
        }
    }

    /// `90`, or `90/95` when the weekly one differs.
    #[must_use]
    pub fn text(self) -> String {
        if self.five_hour == self.seven_day {
            self.five_hour.to_string()
        } else {
            format!("{}/{}", self.five_hour, self.seven_day)
        }
    }
}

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
    /// Its own threshold (`warn=`), 1–100: both windows unless `weekly`.
    pub warn: Option<u8>,
    /// Its own 7-day threshold (`weekly=`), 1–100.
    pub weekly: Option<u8>,
}

/// The account policy: the file's entries in file order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Policy {
    /// The `default` line's `warn=`.
    pub default_warn: Option<u8>,
    /// The `default` line's `weekly=`.
    pub default_weekly: Option<u8>,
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
                let takes = "`default` takes exactly `warn=N`, `weekly=N` or both";
                if words.len() == 1 || words[1..].iter().any(|w| !w.contains('=')) {
                    return Err(bad(takes.to_owned()));
                }
                let (warn, weekly) = options(&words[1..]).map_err(bad)?;
                policy.default_warn = warn;
                policy.default_weekly = weekly;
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
            if let Some(w) = words[2..].iter().find(|w| !w.contains('=')) {
                return Err(bad(format!(
                    "more than `<email> <mode> [warn=N] [weekly=N]`: `{w}`"
                )));
            }
            let (warn, weekly) = options(&words[2..]).map_err(bad)?;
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
                weekly,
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

    /// The threshold of an account, the most specific level first: its
    /// line, the `default` line, then `base` (the configuration); within
    /// a level the 7-day window takes `weekly=` before `warn=`.
    #[must_use]
    pub fn threshold(&self, email: &str, base: Threshold) -> Threshold {
        let entry = self.entry(email);
        let warn = entry.and_then(|e| e.warn);
        let weekly = entry.and_then(|e| e.weekly.or(e.warn));
        Threshold {
            five_hour: warn.or(self.default_warn).unwrap_or(base.five_hour),
            seven_day: weekly
                .or(self.default_weekly)
                .or(self.default_warn)
                .unwrap_or(base.seven_day),
        }
    }

    /// The threshold of an account no line names: the `default` line's,
    /// else `base`.
    #[must_use]
    pub fn default_threshold(&self, base: Threshold) -> Threshold {
        Threshold {
            five_hour: self.default_warn.unwrap_or(base.five_hour),
            seven_day: self
                .default_weekly
                .or(self.default_warn)
                .unwrap_or(base.seven_day),
        }
    }

    /// The file text: the header, the `default` line if set, then the
    /// entries in order.
    #[must_use]
    pub fn render(&self) -> String {
        let mut out = String::from(HEADER);
        if self.default_warn.is_some() || self.default_weekly.is_some() {
            out.push_str("default");
            out.push_str(&options_text(self.default_warn, self.default_weekly, "="));
            out.push('\n');
        }
        for e in &self.entries {
            out.push_str(&e.email);
            out.push(' ');
            out.push_str(e.mode.word());
            out.push_str(&options_text(e.warn, e.weekly, "="));
            out.push('\n');
        }
        out
    }
}

impl fmt::Display for Policy {
    /// One line for the log: `default warn 90; rank 1 a@x; quota b@x warn 95 weekly 98; off c@x`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts = Vec::new();
        if self.default_warn.is_some() || self.default_weekly.is_some() {
            parts.push(format!(
                "default{}",
                options_text(self.default_warn, self.default_weekly, " ")
            ));
        }
        let mut rank = 0;
        for e in &self.entries {
            let what = if e.mode == Mode::Ranked {
                rank += 1;
                format!("rank {rank}")
            } else {
                e.mode.word().to_owned()
            };
            let opts = options_text(e.warn, e.weekly, " ");
            parts.push(format!("{what} {}{opts}", e.email));
        }
        if parts.is_empty() {
            write!(f, "empty (every account alike)")
        } else {
            write!(f, "{}", parts.join("; "))
        }
    }
}

/// The options set, ` warn<sep>90 weekly<sep>95`: `=` for the file, a
/// space for the log.
fn options_text(warn: Option<u8>, weekly: Option<u8>, sep: &str) -> String {
    [("warn", warn), ("weekly", weekly)]
        .iter()
        .filter_map(|(k, v)| v.map(|v| format!(" {k}{sep}{v}")))
        .collect()
}

/// Reads `warn=N` and `weekly=N`, in either order, each at most once.
fn options(words: &[&str]) -> Result<(Option<u8>, Option<u8>), String> {
    let (mut warn, mut weekly) = (None, None);
    for w in words {
        let (slot, n) = if let Some(n) = w.strip_prefix("warn=") {
            (&mut warn, n)
        } else if let Some(n) = w.strip_prefix("weekly=") {
            (&mut weekly, n)
        } else {
            return Err(format!("`{w}` is not `warn=N` or `weekly=N`"));
        };
        if slot.is_some() {
            let key = w.split('=').next().unwrap_or_default();
            return Err(format!("`{key}=` is given twice"));
        }
        *slot = Some(percent(w, n)?);
    }
    Ok((warn, weekly))
}

/// N of `word` (`warn=N`, `weekly=N`), a whole number 1–100.
fn percent(word: &str, n: &str) -> Result<u8, String> {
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
        let base = Threshold::both(80);
        assert_eq!(
            p.threshold("bob@example.com", base),
            Threshold::both(98),
            "own warn first"
        );
        assert_eq!(
            p.threshold("alice@example.com", base),
            Threshold::both(90),
            "then the default line"
        );
        assert_eq!(p.threshold("dave@example.com", base), Threshold::both(100));
        let no_default = Policy::read(b"alice@example.com ranked\n").expect("valid");
        assert_eq!(
            no_default.threshold("alice@example.com", base),
            base,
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
    fn weekly_threshold_forms_read() {
        let p = Policy::read(
            b"default weekly=95\n\
              a@x ranked weekly=70\n\
              b@x quota weekly=99 warn=80\n\
              c@x quota warn=85\n\
              d@x off\n",
        )
        .expect("valid");
        assert_eq!((p.default_warn, p.default_weekly), (None, Some(95)));
        let base = Threshold {
            five_hour: 90,
            seven_day: 97,
        };
        let t = |e: &str| p.threshold(e, base);
        let th = |five_hour, seven_day| Threshold {
            five_hour,
            seven_day,
        };
        assert_eq!(t("a@x"), th(90, 70), "own weekly; 5-hour from the base");
        assert_eq!(t("b@x"), th(80, 99), "either order");
        assert_eq!(t("c@x"), th(85, 85), "an account's warn covers both");
        assert_eq!(t("d@x"), th(90, 95), "then the default line's weekly");
        assert_eq!(p.default_threshold(base), th(90, 95));
        assert_eq!(
            Policy::default().threshold("a@x", base),
            base,
            "no file: the configuration's"
        );
        let both = Policy::read(b"default warn=80 weekly=90\ne@x quota\n").expect("valid");
        assert_eq!(both.threshold("e@x", base), th(80, 90));
        let warn_only = Policy::read(b"default warn=80\n").expect("valid");
        assert_eq!(
            warn_only.default_threshold(base),
            th(80, 80),
            "the default line's warn before QUOTA_WEEKLY_WARN_AT"
        );
        assert_eq!(Policy::read(p.render().as_bytes()).expect("valid"), p);
        assert_eq!(
            p.to_string(),
            "default weekly 95; rank 1 a@x weekly 70; quota b@x warn 80 weekly 99; \
             quota c@x warn 85; off d@x"
        );
        assert_eq!(th(90, 90).text(), "90");
        assert_eq!(th(90, 95).text(), "90/95");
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
            (b"a@x ranked weekly=0\n", "`weekly=0`: N must be 1–100"),
            (
                b"a@x ranked weekly=95 weekly=96\n",
                "`weekly=` is given twice",
            ),
            (b"a@x ranked warn=9 warn=9\n", "`warn=` is given twice"),
            (b"a@x ranked warn=9 weekly=9 x\n", "more than"),
            (b"default weekly=101\n", "N must be 1–100"),
            (b"default weekly=90 weekly=91\n", "`weekly=` is given twice"),
            (b"default week=90\n", "is not `warn=N` or `weekly=N`"),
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
