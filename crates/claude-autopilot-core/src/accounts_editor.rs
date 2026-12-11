//! The accounts screen's editor: keys parsed from terminal bytes, the edits they make to the rows, the prompts (threshold entry, unsaved changes, a file changed on disk), and the screen drawn as lines.
//!
//! Pure: the binary reads keys, draws the lines and saves the file.
//! Spec: specs/accounts.md "The accounts screen".

use crate::accounts_view::{self, Defaults, Row};
use crate::policy::{Mode, Policy, Threshold};

/// The smallest terminal the screen draws on.
pub const MIN_COLS: u16 = 50;
/// See [`MIN_COLS`].
pub const MIN_ROWS: u16 = 8;

/// A key, as far as the screen cares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// ↑, `k`.
    Up,
    /// ↓, `j`.
    Down,
    /// Shift-↑, `K`.
    MoveUp,
    /// Shift-↓, `J`.
    MoveDown,
    /// Enter.
    Enter,
    /// Esc alone.
    Esc,
    /// Backspace.
    Backspace,
    /// Ctrl-C.
    CtrlC,
    /// Any other printable character.
    Char(char),
}

/// The keys in a burst of terminal bytes. An Esc that starts a sequence
/// the screen does not know is dropped with the sequence.
#[must_use]
pub fn parse_keys(bytes: &[u8]) -> Vec<Key> {
    let mut keys = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        i += 1;
        match b {
            0x1b => {
                if bytes.get(i) != Some(&b'[') && bytes.get(i) != Some(&b'O') {
                    keys.push(Key::Esc);
                    continue;
                }
                // CSI or SS3: parameters, then one final byte.
                let start = i + 1;
                let mut j = start;
                while j < bytes.len() && !(0x40..=0x7e).contains(&bytes[j]) {
                    j += 1;
                }
                let Some(&fin) = bytes.get(j) else {
                    i = bytes.len();
                    continue;
                };
                let shift = bytes[start..j].ends_with(b";2");
                match (fin, shift) {
                    (b'A', false) => keys.push(Key::Up),
                    (b'B', false) => keys.push(Key::Down),
                    (b'A', true) => keys.push(Key::MoveUp),
                    (b'B', true) => keys.push(Key::MoveDown),
                    _ => {}
                }
                i = j + 1;
            }
            b'\r' | b'\n' => keys.push(Key::Enter),
            0x7f | 0x08 => keys.push(Key::Backspace),
            0x03 => keys.push(Key::CtrlC),
            b'k' => keys.push(Key::Up),
            b'j' => keys.push(Key::Down),
            b'K' => keys.push(Key::MoveUp),
            b'J' => keys.push(Key::MoveDown),
            0x20..=0x7e => keys.push(Key::Char(char::from(b))),
            _ => {}
        }
    }
    keys
}

/// What the binary must do after a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// Redraw only.
    None,
    /// Leave without saving.
    Quit,
    /// Read cswap again.
    Refresh,
    /// Save; `force` even if the file changed on disk; `quit` after.
    Save {
        /// Overwrite a file changed since it was read.
        force: bool,
        /// Quit once saved.
        quit: bool,
    },
}

/// What a threshold entry sets: `warn=` (both windows unless `weekly=`)
/// or `weekly=`, of a row or of the `default` line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Row(usize, Which),
    Default(Which),
}

/// Which of the two thresholds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Which {
    Warn,
    Weekly,
}

/// The prompt the status row shows, if any.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Prompt {
    None,
    Entry(Target, String),
    UnsavedQuit,
    Overwrite { quit: bool },
}

/// How a line is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// Plain.
    Plain,
    /// The header and key rows.
    Bold,
    /// The selected row.
    Selected,
    /// A row cswap does not have, or cannot be edited.
    Dim,
}

/// The screen's state.
#[derive(Debug, Clone)]
pub struct Editor {
    rows: Vec<Row>,
    sel: usize,
    /// The file's `default` line.
    default: Defaults,
    base: Threshold,
    base_source: String,
    /// The policy last read or saved (which lines it has).
    old: Policy,
    dirty: bool,
    prompt: Prompt,
    status: String,
}

impl Editor {
    /// An editor over `rows` from `old`; `base` is the configuration's
    /// threshold and `base_source` where it came from; `status` the
    /// first status line.
    #[must_use]
    pub fn new(
        rows: Vec<Row>,
        old: Policy,
        base: Threshold,
        base_source: &str,
        status: String,
    ) -> Self {
        Editor {
            rows,
            sel: 0,
            default: Defaults::of(&old),
            base,
            base_source: base_source.to_owned(),
            old,
            dirty: false,
            prompt: Prompt::None,
            status,
        }
    }

    /// The rows.
    #[must_use]
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// Whether there are unsaved changes.
    #[must_use]
    pub fn dirty(&self) -> bool {
        self.dirty
    }

    /// The policy the screen shows, to save.
    #[must_use]
    pub fn policy(&self) -> Policy {
        accounts_view::to_policy(self.default, &self.rows, &self.old)
    }

    /// Sets the status row.
    pub fn set_status(&mut self, text: String) {
        self.status = text;
    }

    /// New rows from a refresh; the selection stays on the same email.
    pub fn refreshed(&mut self, rows: Vec<Row>) {
        let email = self.rows.get(self.sel).and_then(|r| r.email.clone());
        self.rows = rows;
        self.sel = email
            .and_then(|e| {
                self.rows
                    .iter()
                    .position(|r| r.email.as_deref() == Some(&e))
            })
            .unwrap_or(0)
            .min(self.rows.len().saturating_sub(1));
    }

    /// The file changed on disk since it was read: ask before saving.
    pub fn ask_overwrite(&mut self, quit: bool) {
        self.prompt = Prompt::Overwrite { quit };
        self.say(
            "the policy file changed on disk since it was read: s overwrite, any other key back",
        );
    }

    /// The file was saved as `policy`.
    pub fn saved(&mut self, policy: Policy) {
        self.old = policy;
        self.dirty = false;
        let all_off = self.rows.iter().any(Row::in_cswap)
            && self
                .rows
                .iter()
                .filter(|r| r.in_cswap())
                .all(|r| r.mode == Mode::Off);
        self.say(if all_off {
            "saved; warning: every account is off, so the wrapper will never switch"
        } else {
            "saved; running sessions apply it at their next account check"
        });
    }

    fn say(&mut self, text: &str) {
        text.clone_into(&mut self.status);
    }

    fn default_shown(&self) -> Threshold {
        self.default.resolve(self.base)
    }

    /// Takes one key.
    pub fn key(&mut self, k: Key) -> Effect {
        if k == Key::CtrlC {
            return Effect::Quit;
        }
        match std::mem::replace(&mut self.prompt, Prompt::None) {
            Prompt::None => self.normal(k),
            Prompt::Entry(target, buf) => self.entry(target, buf, k),
            Prompt::UnsavedQuit => match k {
                Key::Char('s') => Effect::Save {
                    force: false,
                    quit: true,
                },
                Key::Char('q') => Effect::Quit,
                _ => {
                    self.status.clear();
                    Effect::None
                }
            },
            Prompt::Overwrite { quit } => {
                if k == Key::Char('s') {
                    Effect::Save { force: true, quit }
                } else {
                    self.say("not saved");
                    Effect::None
                }
            }
        }
    }

    fn normal(&mut self, k: Key) -> Effect {
        self.status.clear();
        let n = self.rows.len();
        match k {
            Key::Up => self.sel = self.sel.saturating_sub(1),
            Key::Down => self.sel = (self.sel + 1).min(n.saturating_sub(1)),
            Key::MoveUp => self.move_ranked(false),
            Key::MoveDown => self.move_ranked(true),
            Key::Char('p') => self.toggle_ranked(),
            Key::Char('x') => self.toggle_off(),
            Key::Char(c @ ('t' | 'w')) => {
                let which = if c == 't' { Which::Warn } else { Which::Weekly };
                if let Some(r) = self.editable() {
                    let v = if which == Which::Warn {
                        r.warn
                    } else {
                        r.weekly
                    };
                    let buf = v.map(|w| w.to_string()).unwrap_or_default();
                    self.prompt = Prompt::Entry(Target::Row(self.sel, which), buf);
                }
            }
            Key::Char(c @ ('T' | 'W')) => {
                let which = if c == 'T' { Which::Warn } else { Which::Weekly };
                let v = if which == Which::Warn {
                    self.default.warn
                } else {
                    self.default.weekly
                };
                let buf = v.map(|w| w.to_string()).unwrap_or_default();
                self.prompt = Prompt::Entry(Target::Default(which), buf);
            }
            Key::Char('d') => {
                if self.rows.get(self.sel).is_some_and(|r| !r.in_cswap()) {
                    self.rows.remove(self.sel);
                    self.sel = self.sel.min(self.rows.len().saturating_sub(1));
                    self.dirty = true;
                } else {
                    self.say("d deletes only a row cswap does not have");
                }
            }
            Key::Char('r') => return Effect::Refresh,
            Key::Char('s') => {
                return Effect::Save {
                    force: false,
                    quit: false,
                };
            }
            Key::Char('q') | Key::Esc => {
                if !self.dirty {
                    return Effect::Quit;
                }
                self.prompt = Prompt::UnsavedQuit;
                self.say("unsaved changes: s save, q discard, any other key back");
            }
            _ => {}
        }
        Effect::None
    }

    /// The selected row when it can be edited; else a status saying why.
    fn editable(&mut self) -> Option<&Row> {
        if self.rows.get(self.sel).is_some_and(Row::editable) {
            self.rows.get(self.sel)
        } else {
            self.say("this account has no email: the policy cannot name it");
            None
        }
    }

    fn move_ranked(&mut self, down: bool) {
        let i = self.sel;
        if self.rows.get(i).is_none_or(|r| r.mode != Mode::Ranked) {
            self.say("only ranked accounts move (p ranks one)");
            return;
        }
        let j = if down { i + 1 } else { i.wrapping_sub(1) };
        if self.rows.get(j).is_some_and(|r| r.mode == Mode::Ranked) {
            self.rows.swap(i, j);
            self.sel = j;
            self.dirty = true;
        }
    }

    /// Moves row `i` to `to` (an index in the rows without it); selects it.
    fn relocate(&mut self, i: usize, to: usize) {
        let r = self.rows.remove(i);
        let to = to.min(self.rows.len());
        self.rows.insert(to, r);
        self.sel = to;
        self.dirty = true;
    }

    fn count(&self, mode: Mode) -> usize {
        self.rows.iter().filter(|r| r.mode == mode).count()
    }

    fn toggle_ranked(&mut self) {
        let i = self.sel;
        let Some(mode) = self.editable().map(|r| r.mode) else {
            return;
        };
        match mode {
            Mode::Quota => {
                self.rows[i].mode = Mode::Ranked;
                // Last rank: after the other ranked rows.
                let to = self.count(Mode::Ranked) - 1;
                self.relocate(i, to);
            }
            Mode::Ranked => {
                self.rows[i].mode = Mode::Quota;
                // First of the unranked.
                let to = self.count(Mode::Ranked);
                self.relocate(i, to);
            }
            Mode::Off => self.say("x includes an off account first"),
        }
    }

    fn toggle_off(&mut self) {
        let i = self.sel;
        let Some(mode) = self.editable().map(|r| r.mode) else {
            return;
        };
        if mode == Mode::Off {
            self.rows[i].mode = Mode::Quota;
            // Last of the quota rows, before the off ones.
            let to = self.count(Mode::Ranked) + self.count(Mode::Quota) - 1;
            self.relocate(i, to);
        } else {
            self.rows[i].mode = Mode::Off;
            // First of the off rows.
            let to = self.count(Mode::Ranked) + self.count(Mode::Quota);
            self.relocate(i, to);
        }
    }

    fn entry(&mut self, target: Target, mut buf: String, k: Key) -> Effect {
        match k {
            Key::Char(c) if c.is_ascii_digit() && buf.len() < 3 => buf.push(c),
            Key::Backspace => {
                buf.pop();
            }
            Key::Esc => {
                self.status.clear();
                return Effect::None;
            }
            Key::Enter => {
                let value = buf.parse::<u8>().ok().filter(|p| (1..=100).contains(p));
                if value.is_none() && !buf.is_empty() {
                    self.say("a threshold is a whole number 1–100");
                    self.prompt = Prompt::Entry(target, buf);
                    return Effect::None;
                }
                match target {
                    Target::Row(i, which) => {
                        if let Some(r) = self.rows.get_mut(i) {
                            match which {
                                Which::Warn => r.warn = value,
                                Which::Weekly => r.weekly = value,
                            }
                        }
                    }
                    Target::Default(Which::Warn) => self.default.warn = value,
                    Target::Default(Which::Weekly) => self.default.weekly = value,
                }
                self.dirty = true;
                self.status.clear();
                return Effect::None;
            }
            _ => {}
        }
        self.prompt = Prompt::Entry(target, buf);
        Effect::None
    }

    /// The screen as `rows` lines of at most `cols` characters each.
    #[must_use]
    pub fn render(&self, rows: u16, cols: u16, now: i64) -> Vec<(String, Style)> {
        let fit = |s: &str| -> String { cut(s, usize::from(cols)) };
        if cols < MIN_COLS || rows < MIN_ROWS {
            return vec![(fit("terminal too small"), Style::Plain)];
        }
        let default = self.default_shown();
        let mut out = vec![(
            fit(&format!(
                "claude-autopilot accounts   {}{}",
                self.default.text(self.base, &self.base_source),
                if self.dirty { "   [modified]" } else { "" }
            )),
            Style::Bold,
        )];
        // Fixed columns and the gaps between them: mode 6, slot 4, two
        // windows 13 each, warn 8 (`100/100*`), the active mark 2.
        let fixed = 6 + 1 + 4 + 2 + 1 + 13 + 1 + 13 + 1 + 8 + 2;
        let email_w = usize::from(cols).saturating_sub(fixed).max(8);
        out.push((
            fit(&format!(
                "{:<6} {:>4}  {:<email_w$} {:<13} {:<13} {:>8}",
                "rank", "slot", "email", "5-hour", "7-day", "warn"
            )),
            Style::Bold,
        ));
        let body = usize::from(rows) - 4;
        let first = self.sel.saturating_sub(body.saturating_sub(1));
        for i in first..self.rows.len().min(first + body) {
            let r = &self.rows[i];
            let slot = r.slot.map_or_else(|| "-".to_owned(), |s| s.to_string());
            let email = cut(r.email.as_deref().unwrap_or("(no email)"), email_w);
            let mut line = format!(
                "{:<6} {:>4}  {:<email_w$} {:<13} {:<13} {:>8}{}",
                accounts_view::mode_text(&self.rows, i),
                slot,
                email,
                accounts_view::window(&r.five_hour, now),
                accounts_view::window(&r.seven_day, now),
                accounts_view::threshold_text(r, default),
                if r.active { " ●" } else { "" }
            );
            if !r.in_cswap() {
                line.push_str("  not in cswap");
            }
            let style = if i == self.sel {
                Style::Selected
            } else if !r.in_cswap() || !r.editable() {
                Style::Dim
            } else {
                Style::Plain
            };
            out.push((fit(&line), style));
        }
        while out.len() < usize::from(rows) - 2 {
            out.push((String::new(), Style::Plain));
        }
        let status = match &self.prompt {
            Prompt::Entry(Target::Row(i, which), buf) => format!(
                "{} for {} (1–100, empty: {}; Enter sets, Esc cancels): {buf}",
                match which {
                    Which::Warn => "threshold",
                    Which::Weekly => "weekly threshold",
                },
                self.rows
                    .get(*i)
                    .and_then(|r| r.email.as_deref())
                    .unwrap_or("?"),
                match which {
                    Which::Warn => "the default",
                    Which::Weekly => "its threshold, else the default",
                }
            ),
            Prompt::Entry(Target::Default(Which::Warn), buf) => format!(
                "default threshold (1–100, empty: QUOTA_WARN_AT {}; Enter sets, Esc cancels): {buf}",
                self.base.five_hour
            ),
            Prompt::Entry(Target::Default(Which::Weekly), buf) => format!(
                "default weekly threshold (1–100, empty: the default threshold, else \
                 QUOTA_WEEKLY_WARN_AT {}; Enter sets, Esc cancels): {buf}",
                self.base.seven_day
            ),
            _ => self.status.clone(),
        };
        out.push((fit(&status), Style::Plain));
        out.push((
            fit(
                "↑↓ select  K/J move  p rank  x off  t/w threshold/weekly  T/W default  d delete  \
                 r refresh  s save  q quit",
            ),
            Style::Bold,
        ));
        out
    }
}

/// `s` cut to `n` characters, the last one `…` when cut.
fn cut(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(n.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cswap::{Account, List, Usage};

    fn editor() -> Editor {
        let p = Policy::read(b"a@x ranked\nb@x ranked\nw@x off\n").expect("valid");
        let acct = |n: u64, e: Option<&str>| Account {
            number: n,
            email: e.map(str::to_owned),
            usage_ok: true,
            five_hour: Usage {
                pct: Some(10.0),
                resets_at: Some(1_797_108_000),
            },
            seven_day: Usage::default(),
        };
        let l = List {
            active: 1,
            accounts: vec![
                acct(1, Some("a@x")),
                acct(2, Some("b@x")),
                acct(3, Some("c@x")),
                acct(4, Some("w@x")),
                acct(5, None),
            ],
        };
        let rows = accounts_view::rows(&p, Some(&l));
        Editor::new(rows, p, Threshold::both(90), "built-in", String::new())
    }

    fn keys(e: &mut Editor, bytes: &[u8]) -> Vec<Effect> {
        parse_keys(bytes).into_iter().map(|k| e.key(k)).collect()
    }

    fn order(e: &Editor) -> Vec<String> {
        e.rows()
            .iter()
            .enumerate()
            .map(|(i, r)| {
                format!(
                    "{} {}",
                    accounts_view::mode_text(e.rows(), i),
                    r.email.as_deref().unwrap_or("-")
                )
            })
            .collect()
    }

    #[test]
    fn keys_parse_from_terminal_bytes() {
        assert_eq!(
            parse_keys(b"\x1b[A\x1b[B\x1b[1;2A\x1b[1;2B\x1bOA"),
            [Key::Up, Key::Down, Key::MoveUp, Key::MoveDown, Key::Up]
        );
        assert_eq!(
            parse_keys(b"kjKJ\r\x7f\x03"),
            [
                Key::Up,
                Key::Down,
                Key::MoveUp,
                Key::MoveDown,
                Key::Enter,
                Key::Backspace,
                Key::CtrlC
            ]
        );
        assert_eq!(parse_keys(b"\x1b"), [Key::Esc]);
        assert_eq!(parse_keys(b"\x1bx"), [Key::Esc, Key::Char('x')]);
        // An unknown sequence is dropped whole; a cut one too.
        assert_eq!(parse_keys(b"\x1b[5~p\x1b[1;"), [Key::Char('p')]);
    }

    #[test]
    fn edits_reorder_rank_exclude_and_set_thresholds() {
        let mut e = editor();
        assert_eq!(
            order(&e),
            ["1 a@x", "2 b@x", "quota c@x", "quota -", "off w@x"]
        );
        // b up to rank 1.
        keys(&mut e, b"jK");
        assert_eq!(order(&e)[..2], ["1 b@x", "2 a@x"]);
        // c ranked (last rank), then off, then included again.
        keys(&mut e, b"jjp");
        assert_eq!(order(&e)[..3], ["1 b@x", "2 a@x", "3 c@x"]);
        keys(&mut e, b"x");
        assert_eq!(
            order(&e),
            ["1 b@x", "2 a@x", "quota -", "off c@x", "off w@x"]
        );
        keys(&mut e, b"x");
        assert_eq!(
            order(&e),
            ["1 b@x", "2 a@x", "quota -", "quota c@x", "off w@x"]
        );
        // The row without an email cannot be edited.
        keys(&mut e, b"kp");
        assert!(e.render(24, 100, 0)[22].0.contains("no email"));
        // A threshold for a@x, a bad one refused, then the default.
        keys(&mut e, b"kt95\r");
        assert_eq!(e.rows()[1].warn, Some(95));
        keys(&mut e, b"t200\r");
        assert!(e.render(24, 100, 0)[22].0.contains("1–100"));
        keys(&mut e, b"\x7f\x7f\x7f\r");
        assert_eq!(e.rows()[1].warn, None, "empty clears");
        keys(&mut e, b"T85\r");
        assert_eq!(
            e.policy().to_string(),
            "default warn 85; rank 1 b@x; rank 2 a@x; off w@x"
        );
        // Esc cancels an entry.
        keys(&mut e, b"t7\x1b");
        assert_eq!(e.rows()[1].warn, None);
    }

    #[test]
    fn weekly_thresholds_are_set_apart() {
        let mut e = editor();
        // a@x: weekly 97 alone, then warn 80 beside it; the default weekly.
        keys(&mut e, b"w97\r");
        assert_eq!((e.rows()[0].warn, e.rows()[0].weekly), (None, Some(97)));
        assert!(
            e.render(24, 100, 0)[2].0.contains("90/97"),
            "{:?}",
            e.render(24, 100, 0)
        );
        keys(&mut e, b"t80\r");
        assert!(e.render(24, 100, 0)[2].0.contains("80/97"));
        keys(&mut e, b"W95\r");
        assert_eq!(
            e.policy().to_string(),
            "default weekly 95; rank 1 a@x warn 80 weekly 97; rank 2 b@x; off w@x"
        );
        let top = &e.render(24, 100, 0)[0].0;
        assert!(
            top.contains("default threshold 90%, weekly 95% (policy file)"),
            "{top}"
        );
        // b@x has nothing of its own: the default's, starred.
        assert!(e.render(24, 100, 0)[3].0.contains("90/95*"));
        // The entry prompt names the weekly threshold; empty clears it.
        keys(&mut e, b"w");
        assert!(
            e.render(24, 100, 0)[22]
                .0
                .starts_with("weekly threshold for a@x")
        );
        keys(&mut e, b"\x7f\x7f\r");
        assert_eq!(e.rows()[0].weekly, None);
        keys(&mut e, b"W\x7f\x7f\r");
        assert_eq!(e.policy().default_weekly, None);
    }

    #[test]
    fn quitting_with_changes_asks_and_saving_reports() {
        let mut e = editor();
        assert_eq!(keys(&mut e, b"q"), [Effect::Quit]);
        let mut e = editor();
        assert_eq!(keys(&mut e, b"jK"), [Effect::None, Effect::None]);
        assert!(e.dirty());
        assert_eq!(keys(&mut e, b"q"), [Effect::None]);
        assert!(e.render(24, 100, 0)[22].0.starts_with("unsaved changes"));
        assert_eq!(keys(&mut e, b"z"), [Effect::None], "any other key: back");
        assert_eq!(
            keys(&mut e, b"qs"),
            [
                Effect::None,
                Effect::Save {
                    force: false,
                    quit: true
                }
            ]
        );
        assert_eq!(
            keys(&mut e, b"\x03"),
            [Effect::Quit],
            "Ctrl-C quits unsaved"
        );
        e.ask_overwrite(false);
        assert_eq!(
            keys(&mut e, b"s"),
            [Effect::Save {
                force: true,
                quit: false
            }]
        );
        let p = e.policy();
        e.saved(p);
        assert!(!e.dirty());
        assert!(e.render(24, 100, 0)[22].0.starts_with("saved"));
        assert_eq!(keys(&mut e, b"r"), [Effect::Refresh]);
    }

    #[test]
    fn render_fits_the_terminal() {
        let e = editor();
        let lines = e.render(10, 60, 0);
        assert_eq!(lines.len(), 10);
        assert!(
            lines.iter().all(|(l, _)| l.chars().count() <= 60),
            "{lines:?}"
        );
        assert_eq!(lines[2].1, Style::Selected);
        assert!(lines[2].0.contains('●'), "the active account");
        assert_eq!(
            e.render(7, 80, 0),
            [("terminal too small".to_owned(), Style::Plain)]
        );
        assert_eq!(e.render(24, 49, 0).len(), 1);
        // A long list scrolls to keep the selection in view.
        let mut e = editor();
        keys(&mut e, b"jjjj");
        let lines = e.render(8, 60, 0);
        assert!(
            lines
                .iter()
                .any(|(l, s)| *s == Style::Selected && l.contains("w@x"))
        );
    }
}
