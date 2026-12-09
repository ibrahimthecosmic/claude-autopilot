//! Classifying the user's terminal input: interrupt keys (Esc, Ctrl-C), other keys, and bytes that are not keys at all (focus and mouse reports, terminal replies).
//!
//! Spec: specs/autopilot.md "Typing" (what counts as a key), "Turn state".

/// What one chunk of terminal input holds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Keys {
    /// An Esc on its own or a Ctrl-C: interrupts a running turn.
    pub interrupt: bool,
    /// Any other key or paste.
    pub other: bool,
    /// The last key of the read is Enter (`\r`): the input line was
    /// submitted, so it is clean.
    pub enter_last: bool,
}

const ESC: u8 = 0x1b;
const CTRL_C: u8 = 0x03;

/// Classifies one read of terminal input.
///
/// An Esc is a key on its own when nothing follows it in the same read,
/// or another Esc does (Esc Esc). A sequence split across two reads is
/// misread; terminals send each report in one write, so this is rare, and
/// the cost is one Settling period.
#[must_use]
pub fn classify(input: &[u8]) -> Keys {
    let mut k = Keys::default();
    let mut i = 0;
    while i < input.len() {
        match input[i] {
            CTRL_C => {
                k.interrupt = true;
                k.enter_last = false;
                i += 1;
            }
            ESC => match input.get(i + 1) {
                None | Some(&ESC) => {
                    k.interrupt = true;
                    k.enter_last = false;
                    i += 1;
                }
                Some(b'[') => {
                    let (len, key) = csi(&input[i..]);
                    k.other |= key;
                    k.enter_last &= !key;
                    i += len;
                }
                Some(b']' | b'P' | b'_' | b'^') => {
                    // OSC, DCS, APC, PM: only terminals send these (replies).
                    i += string_sequence(&input[i..]);
                }
                Some(_) => {
                    // SS3 (`ESC O x`: F1–F4, keypad) or Alt+key.
                    k.other = true;
                    k.enter_last = false;
                    i += 2 + usize::from(input[i + 1] == b'O' && i + 2 < input.len());
                }
            },
            b => {
                k.other = true;
                k.enter_last = b == b'\r';
                i += 1;
            }
        }
    }
    k
}

/// One CSI sequence at the start of `s` (`ESC [` …): its length, and whether
/// it is a key (cursor keys, function keys, bracketed paste) rather than a
/// report.
fn csi(s: &[u8]) -> (usize, bool) {
    // X10 mouse report: ESC [ M and three raw bytes.
    if s.get(2) == Some(&b'M') {
        return (s.len().min(6), false);
    }
    let mut j = 2;
    while j < s.len() && (0x20..=0x3f).contains(&s[j]) {
        j += 1;
    }
    let Some(&fin) = s.get(j) else {
        // Unterminated: treat what arrived as a key, never as an interrupt.
        return (s.len(), true);
    };
    let params = &s[2..j];
    let report = match fin {
        // Focus in / out.
        b'I' | b'O' => params.is_empty(),
        // SGR mouse press / release.
        b'M' | b'm' => params.first() == Some(&b'<'),
        // Cursor position report (CSI row ; col R). Shift-F3 can look alike
        // (CSI 1 ; 2 R): counting it as no key only delays the guard.
        b'R' => params.contains(&b';'),
        // Device attributes, mode reports, window reports.
        b'c' => matches!(params.first(), Some(b'?' | b'>' | b'=')),
        b'y' => params.ends_with(b"$"),
        b't' => true,
        _ => false,
    };
    (j + 1, !report)
}

/// An OSC/DCS-style string at the start of `s`, up to BEL or `ESC \`: its
/// length (all of `s` when unterminated).
fn string_sequence(s: &[u8]) -> usize {
    let mut j = 2;
    while j < s.len() {
        match s[j] {
            0x07 => return j + 1,
            ESC if s.get(j + 1) == Some(&b'\\') => return j + 2,
            _ => j += 1,
        }
    }
    s.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(interrupt: bool, other: bool) -> Keys {
        Keys {
            interrupt,
            other,
            enter_last: false,
        }
    }

    #[test]
    fn interrupts() {
        assert_eq!(classify(b"\x03"), k(true, false));
        assert_eq!(classify(b"\x1b"), k(true, false));
        assert_eq!(classify(b"\x1b\x1b"), k(true, false));
    }

    #[test]
    fn keys() {
        assert_eq!(classify(b"hello"), k(false, true));
        assert_eq!(classify(b"\x1b[A"), k(false, true)); // up
        assert_eq!(classify(b"\x1b[15~"), k(false, true)); // F5
        assert_eq!(classify(b"\x1bOP"), k(false, true)); // F1
        assert_eq!(classify(b"\x1bx"), k(false, true)); // Alt-x
        assert_eq!(classify(b"\x1b[200~text\x1b[201~"), k(false, true)); // paste
    }

    #[test]
    fn enter_last_only_when_nothing_follows_it() {
        assert!(classify(b"hello\r").enter_last);
        assert!(classify(b"\r\x1b[O").enter_last); // a report after it is no key
        assert!(!classify(b"\rx").enter_last);
        assert!(!classify(b"\r\x1b[A").enter_last);
        assert!(!classify(b"\r\x03").enter_last);
    }

    #[test]
    fn reports_are_not_keys() {
        for r in [
            &b"\x1b[I"[..],
            b"\x1b[O",
            b"\x1b[<0;10;5M",
            b"\x1b[<0;10;5m",
            b"\x1b[M !!",
            b"\x1b[12;40R",
            b"\x1b[?62;22c",
            b"\x1b[>1;10;0c",
            b"\x1b]11;rgb:0000/0000/0000\x07",
            b"\x1b]11;rgb:0000/0000/0000\x1b\\",
            b"\x1bP>|xterm(388)\x1b\\",
        ] {
            assert_eq!(classify(r), Keys::default(), "{r:?}");
        }
    }

    #[test]
    fn mixed() {
        assert_eq!(classify(b"\x1b[Ia\x1b[O"), k(false, true));
        assert_eq!(classify(b"\x1b[I\x03"), k(true, false));
    }
}
