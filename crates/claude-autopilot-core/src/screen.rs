//! The screen: a grid of the session's terminal cells, fed every output byte, so text drawn by cell diffs can be read back.
//!
//! Only what a full-screen renderer such as Claude Code's uses is modelled:
//! characters, cursor moves, erases and scrolling in a region. Colours, modes and every other
//! sequence are parsed and skipped, so a byte stream never desynchronises
//! the parser; a sequence it does not model can only leave stale cells,
//! and a reader of the grid must fail safe on text it does not expect.
//!
//! Spec: specs/autopilot.md "Limits".

/// A wide character's second cell: skipped when text is read.
const SPILL: char = '\0';
/// Longer parameter strings are not a sequence anyone sends: dropped.
const MAX_PARAMS: usize = 64;

/// Where the parser is in the byte stream.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Parse {
    Ground,
    /// In a UTF-8 sequence: the bytes still needed, the code point so far.
    Utf8(u8, u32),
    Esc,
    /// `ESC (` and its kin: one more byte names a character set.
    Charset,
    /// A control sequence: parameters so far, and whether they overflowed.
    Csi(Vec<u8>, bool),
    /// A string (OSC, DCS, APC, PM, SOS) up to BEL or `ESC \`.
    Str,
    /// `ESC` inside a string: `\` ends it.
    StrEsc,
}

/// The terminal's cells and cursor.
#[derive(Debug, Clone)]
pub struct Screen {
    rows: usize,
    cols: usize,
    cells: Vec<char>,
    row: usize,
    /// May equal `cols`: the next character wraps first.
    col: usize,
    saved: (usize, usize),
    /// The scroll region, first and last row inclusive.
    top: usize,
    bottom: usize,
    parse: Parse,
}

impl Screen {
    /// A blank screen; a size of zero counts as one.
    #[must_use]
    pub fn new(rows: u16, cols: u16) -> Self {
        let (rows, cols) = (usize::from(rows.max(1)), usize::from(cols.max(1)));
        Screen {
            rows,
            cols,
            cells: vec![' '; rows * cols],
            row: 0,
            col: 0,
            saved: (0, 0),
            top: 0,
            bottom: rows - 1,
            parse: Parse::Ground,
        }
    }

    /// The terminal changed size: what fits stays, top left.
    pub fn resize(&mut self, rows: u16, cols: u16) {
        let mut next = Screen::new(rows, cols);
        for r in 0..self.rows.min(next.rows) {
            for c in 0..self.cols.min(next.cols) {
                next.cells[r * next.cols + c] = self.cells[r * self.cols + c];
            }
        }
        next.row = self.row.min(next.rows - 1);
        next.col = self.col.min(next.cols - 1);
        // A resize resets the scroll region, as terminals do.
        next.parse = std::mem::replace(&mut self.parse, Parse::Ground);
        *self = next;
    }

    /// Each row's text, trailing blanks trimmed.
    #[must_use]
    pub fn text(&self) -> Vec<String> {
        self.cells
            .chunks(self.cols)
            .map(|r| {
                let s: String = r.iter().filter(|&&c| c != SPILL).collect();
                s.trim_end().to_owned()
            })
            .collect()
    }

    /// Output from the session, in any chunking.
    pub fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.byte(b);
        }
    }

    fn byte(&mut self, b: u8) {
        match std::mem::replace(&mut self.parse, Parse::Ground) {
            Parse::Ground => self.ground(b),
            Parse::Utf8(need, acc) => {
                if b & 0xC0 == 0x80 {
                    let acc = (acc << 6) | u32::from(b & 0x3F);
                    if need == 1 {
                        self.print(char::from_u32(acc).unwrap_or('\u{FFFD}'));
                    } else {
                        self.parse = Parse::Utf8(need - 1, acc);
                    }
                } else {
                    self.print('\u{FFFD}');
                    self.ground(b);
                }
            }
            Parse::Esc => self.escape(b),
            Parse::Charset => {}
            Parse::Csi(mut params, over) => {
                if (0x40..=0x7E).contains(&b) {
                    if !over {
                        self.csi(&params, b);
                    }
                } else if b == 0x1B {
                    self.parse = Parse::Esc;
                } else if b == 0x18 || b == 0x1A {
                    // CAN and SUB abort the sequence.
                } else {
                    let over = over || params.len() >= MAX_PARAMS;
                    if !over {
                        params.push(b);
                    }
                    self.parse = Parse::Csi(params, over);
                }
            }
            Parse::Str => {
                self.parse = match b {
                    0x07 | 0x18 | 0x1A => Parse::Ground,
                    0x1B => Parse::StrEsc,
                    _ => Parse::Str,
                };
            }
            Parse::StrEsc => {
                if b != b'\\' {
                    self.escape(b);
                }
            }
        }
    }

    fn ground(&mut self, b: u8) {
        match b {
            0x1B => self.parse = Parse::Esc,
            b'\r' => self.col = 0,
            b'\n' | 0x0B | 0x0C => self.line_feed(),
            0x08 => self.col = self.col.min(self.cols - 1).saturating_sub(1),
            b'\t' => self.col = ((self.col / 8 + 1) * 8).min(self.cols - 1),
            0x00..=0x1F | 0x7F => {}
            0x20..=0x7E => self.print(char::from(b)),
            0xC2..=0xDF => self.parse = Parse::Utf8(1, u32::from(b & 0x1F)),
            0xE0..=0xEF => self.parse = Parse::Utf8(2, u32::from(b & 0x0F)),
            0xF0..=0xF4 => self.parse = Parse::Utf8(3, u32::from(b & 0x07)),
            _ => self.print('\u{FFFD}'),
        }
    }

    fn escape(&mut self, b: u8) {
        match b {
            b'[' => self.parse = Parse::Csi(Vec::new(), false),
            b']' | b'P' | b'_' | b'^' | b'X' => self.parse = Parse::Str,
            b'(' | b')' | b'*' | b'+' | b'#' | b'%' => self.parse = Parse::Charset,
            b'7' => self.saved = (self.row, self.col),
            b'8' => (self.row, self.col) = self.saved,
            b'D' => self.line_feed(),
            b'E' => {
                self.col = 0;
                self.line_feed();
            }
            b'M' => self.reverse_index(),
            b'c' => *self = Screen::new(self.rows_u16(), self.cols_u16()),
            _ => {}
        }
    }

    fn rows_u16(&self) -> u16 {
        u16::try_from(self.rows).unwrap_or(u16::MAX)
    }

    fn cols_u16(&self) -> u16 {
        u16::try_from(self.cols).unwrap_or(u16::MAX)
    }

    fn csi(&mut self, params: &[u8], f: u8) {
        if let Some(&p) = params.first()
            && matches!(p, b'?' | b'<' | b'>' | b'=')
        {
            // Private modes: of these, only the alternate screen moves cells.
            if p == b'?' && matches!(f, b'h' | b'l') {
                let alt = params[1..]
                    .split(|&c| c == b';')
                    .any(|m| matches!(m, b"1049" | b"1047" | b"47"));
                if alt {
                    self.cells.fill(' ');
                    if f == b'h' {
                        self.saved = (self.row, self.col);
                    }
                }
            }
            return;
        }
        if params.iter().any(|&c| !(c.is_ascii_digit() || c == b';')) {
            return;
        }
        let args: Vec<usize> = params
            .split(|&c| c == b';')
            .map(|a| {
                std::str::from_utf8(a)
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0)
            })
            .collect();
        let arg = |i: usize| args.get(i).copied().unwrap_or(0);
        let n = arg(0).max(1);
        let (last_row, last_col) = (self.rows - 1, self.cols - 1);
        match f {
            b'H' | b'f' => {
                self.row = (arg(0).max(1) - 1).min(last_row);
                self.col = (arg(1).max(1) - 1).min(last_col);
            }
            b'G' | b'`' => self.col = (n - 1).min(last_col),
            b'd' => self.row = (n - 1).min(last_row),
            b'A' => self.row = self.row.saturating_sub(n),
            b'B' | b'e' => self.row = (self.row + n).min(last_row),
            b'C' | b'a' => self.col = (self.col + n).min(last_col),
            b'D' => self.col = self.col.min(last_col).saturating_sub(n),
            b'E' => {
                self.row = (self.row + n).min(last_row);
                self.col = 0;
            }
            b'F' => {
                self.row = self.row.saturating_sub(n);
                self.col = 0;
            }
            b'K' => {
                let col = self.col.min(last_col);
                let (from, to) = match arg(0) {
                    0 => (col, self.cols),
                    1 => (0, col + 1),
                    _ => (0, self.cols),
                };
                self.blank(self.row, from, to);
            }
            b'J' => {
                let at = self.row * self.cols + self.col.min(last_col);
                match arg(0) {
                    0 => self.cells[at..].fill(' '),
                    1 => self.cells[..=at].fill(' '),
                    _ => self.cells.fill(' '),
                }
            }
            b'X' => {
                let col = self.col.min(last_col);
                self.blank(self.row, col, (col + n).min(self.cols));
            }
            b'r' => {
                let top = arg(0).max(1) - 1;
                let bottom = if arg(1) == 0 { last_row } else { arg(1) - 1 };
                if top < bottom && bottom <= last_row {
                    (self.top, self.bottom) = (top, bottom);
                } else if params.is_empty() {
                    (self.top, self.bottom) = (0, last_row);
                }
                self.row = 0;
                self.col = 0;
            }
            b'S' => self.scroll_up(self.top, n),
            b'T' => self.scroll_down(self.top, n),
            b'L' if (self.top..=self.bottom).contains(&self.row) => {
                self.scroll_down(self.row, n);
            }
            b'M' if (self.top..=self.bottom).contains(&self.row) => {
                self.scroll_up(self.row, n);
            }
            _ => {}
        }
    }

    fn blank(&mut self, row: usize, from: usize, to: usize) {
        let base = row * self.cols;
        self.cells[base + from..base + to].fill(' ');
    }

    fn line_feed(&mut self) {
        if self.row == self.bottom {
            self.scroll_up(self.top, 1);
        } else if self.row + 1 < self.rows {
            self.row += 1;
        }
    }

    fn reverse_index(&mut self) {
        if self.row == self.top {
            self.scroll_down(self.top, 1);
        } else if self.row > 0 {
            self.row -= 1;
        }
    }

    /// Rows `from..=bottom` move up `n`; blank rows come in at the bottom.
    fn scroll_up(&mut self, from: usize, n: usize) {
        let (start, end) = (from * self.cols, (self.bottom + 1) * self.cols);
        let n = (n * self.cols).min(end - start);
        self.cells[start..end].rotate_left(n);
        self.cells[end - n..end].fill(' ');
    }

    /// Rows `from..=bottom` move down `n`; blank rows come in at `from`.
    fn scroll_down(&mut self, from: usize, n: usize) {
        let (start, end) = (from * self.cols, (self.bottom + 1) * self.cols);
        let n = (n * self.cols).min(end - start);
        self.cells[start..end].rotate_right(n);
        self.cells[start..start + n].fill(' ');
    }

    fn print(&mut self, c: char) {
        let w = width(c);
        if w == 0 {
            return;
        }
        if self.col + w > self.cols {
            self.col = 0;
            self.line_feed();
        }
        let at = self.row * self.cols + self.col;
        self.cells[at] = c;
        if w == 2 {
            self.cells[at + 1] = SPILL;
        }
        self.col += w;
    }
}

/// Cells a character takes: 0 for combining marks and other zero-width
/// characters, 2 for East Asian wide ones and pictographs, else 1.
fn width(c: char) -> usize {
    let u = u32::from(c);
    if u < 0x300 {
        return 1;
    }
    match u {
        0x300..=0x36F | 0x200B..=0x200F | 0x20D0..=0x20FF | 0xFE00..=0xFE0F | 0xE0100..=0xE01EF => {
            0
        }
        0x1100..=0x115F
        | 0x2E80..=0x303E
        | 0x3041..=0x33FF
        | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF
        | 0xA000..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE4F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x1F300..=0x1F64F
        | 0x1F900..=0x1F9FF
        | 0x20000..=0x3FFFD => 2,
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen(bytes: &[u8]) -> Screen {
        let mut s = Screen::new(6, 40);
        s.feed(bytes);
        s
    }

    #[test]
    fn a_diffed_redraw_keeps_unchanged_cells() {
        // A frame, then a redraw that writes only the cells that changed,
        // as Claude Code's renderer does: `o` at column 7 is skipped.
        let mut s =
            screen("\x1b[H\r\x1b[1BCopy to x\r\x1b[1B  \u{276f} Continue, and\x1b[K".as_bytes());
        s.feed(b"\x1b[H\r\x1b[2C\x1b[1B\xe2\x9d\xaf\r\x1b[1B    C\x1b[7Gntinue, and");
        let t = s.text();
        assert_eq!(t[1], "Co\u{276f}y to x");
        assert_eq!(t[2], "    Continue, and");
    }

    #[test]
    fn a_sequence_split_across_chunks_is_parsed() {
        let mut s = Screen::new(3, 20);
        for b in b"ab\x1b[2;5Hc\xe2\x86\x92d\x1b]0;title\x07e" {
            s.feed(&[*b]);
        }
        assert_eq!(
            s.text()[..2],
            ["ab".to_owned(), "    c\u{2192}de".to_owned()]
        );
    }

    #[test]
    fn wide_characters_take_two_cells() {
        let s = screen("\u{4e2d}x\r\n\u{1F600}y\u{301}".as_bytes());
        let t = s.text();
        assert_eq!(t[0], "\u{4e2d}x");
        assert_eq!(s.cells[2], 'x');
        assert_eq!(t[1], "\u{1F600}y");
        assert_eq!(s.cells[40 + 2], 'y');
    }

    #[test]
    fn the_alternate_screen_is_cleared() {
        let mut s = screen(b"shell prompt");
        s.feed(b"\x1b[?1049h\x1b[Hdialog");
        assert_eq!(s.text()[0], "dialog");
        s.feed(b"\x1b[?1049l");
        assert!(s.text().iter().all(String::is_empty));
    }

    #[test]
    fn erases_and_moves() {
        let mut s = screen(b"abcdef\x1b[3G\x1b[K\r\n12345\x1b[2D\x1b[1X");
        assert_eq!(s.text()[..2], ["ab".to_owned(), "123 5".to_owned()]);
        s.feed(b"\x1b[2J\x1b[3;2Hz\x1b[Aw");
        assert_eq!(
            s.text()[..3],
            [String::new(), "  w".to_owned(), " z".to_owned()]
        );
    }

    #[test]
    fn long_lines_wrap_and_the_bottom_scrolls() {
        let mut s = Screen::new(2, 4);
        s.feed(b"abcdefgh");
        assert_eq!(s.text(), ["abcd", "efgh"]);
        s.feed(b"i");
        assert_eq!(s.text(), ["efgh", "i"]);
    }

    #[test]
    fn a_scroll_region_scrolls_only_its_rows() {
        // As Claude Code scrolls its transcript above a fixed footer.
        let mut s = Screen::new(5, 10);
        s.feed(b"head\r\none\r\ntwo\r\nthree\r\nfoot");
        s.feed(b"\x1b[2;4r\x1b[1S\x1b[r\x1b[4;1Hfour");
        assert_eq!(s.text(), ["head", "two", "three", "four", "foot"]);
        s.feed(b"\x1b[2;4r\x1b[4;1H\nfive\x1b[2;1H\x1bMzero\x1b[r");
        assert_eq!(s.text(), ["head", "zero", "three", "four", "foot"]);
        s.feed(b"\x1b[2;4r\x1b[3;1H\x1b[1L\x1b[r");
        assert_eq!(s.text(), ["head", "zero", "", "three", "foot"]);
        s.feed(b"\x1b[2;4r\x1b[2;1H\x1b[2M\x1b[r");
        assert_eq!(s.text(), ["head", "three", "", "", "foot"]);
    }

    #[test]
    fn resize_keeps_the_top_left() {
        let mut s = screen(b"hello\r\nworld");
        s.resize(1, 3);
        assert_eq!(s.text(), ["hel"]);
        s.feed(b"\x1b[5;9Hx");
        assert_eq!(s.text(), ["hex"]);
    }
}
