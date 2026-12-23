// SPDX-License-Identifier: MPL-2.0

//! Drawing a text screen, with no terminal of its own: a frame is lines of
//! styled text, each cut or padded to the width, drawn with ANSI escapes,
//! and keys are read from the bytes a terminal sends. Programs bring their
//! own terminal, so this serves `ouro console` on a developer's
//! computer and the node's console alike.

/// How a run of text looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Plain,
    Dim,
    Bold,
    /// A name to pick out, such as a program's.
    Accent,
    Good,
    Warn,
    Bad,
    /// What is selected or changed just now: reverse video.
    Selected,
}

impl Style {
    fn escape(self) -> &'static str {
        match self {
            Style::Plain => "\x1b[0m",
            Style::Dim => "\x1b[0;2m",
            Style::Bold => "\x1b[0;1m",
            Style::Accent => "\x1b[0;36m",
            Style::Good => "\x1b[0;32m",
            Style::Warn => "\x1b[0;33m",
            Style::Bad => "\x1b[0;31m",
            Style::Selected => "\x1b[0;7m",
        }
    }
}

/// One line of a frame: runs of text, each with its style.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Line(Vec<(Style, String)>);

impl Line {
    /// A line of plain text.
    pub fn new(text: impl Into<String>) -> Self {
        Self(vec![(Style::Plain, text.into())])
    }

    /// A line lit whole, in reverse video.
    pub fn lit(text: impl Into<String>) -> Self {
        Self(vec![(Style::Selected, text.into())])
    }

    /// A line of one run.
    pub fn of(style: Style, text: &str) -> Self {
        Self(vec![(style, text.to_owned())])
    }

    pub fn push(&mut self, style: Style, text: &str) {
        self.0.push((style, text.to_owned()));
    }

    /// `other`'s runs after this line's.
    pub fn extend(&mut self, other: Line) {
        self.0.extend(other.0);
    }

    /// The same line greyed out, as what may no longer hold: every run dim
    /// but a selection, which stays selected.
    pub fn dimmed(&self) -> Self {
        Self(
            self.0
                .iter()
                .map(|(style, text)| match style {
                    Style::Selected => (Style::Selected, text.clone()),
                    _ => (Style::Dim, text.clone()),
                })
                .collect(),
        )
    }

    /// Its text, without styles.
    pub fn text(&self) -> String {
        self.0.iter().map(|(_, text)| text.as_str()).collect()
    }

    /// Whether any of it is selected.
    pub fn has_selection(&self) -> bool {
        self.0.iter().any(|(style, _)| *style == Style::Selected)
    }

    /// Its first `columns` characters, styles kept.
    pub fn cut(&self, columns: usize) -> Self {
        let mut left = columns;
        let mut runs = Vec::new();
        for (style, text) in &self.0 {
            if left == 0 {
                break;
            }
            let text: String = text.chars().take(left).collect();
            left -= text.chars().count();
            runs.push((*style, text));
        }
        Self(runs)
    }

    /// Whether it's lit whole.
    pub fn is_lit(&self) -> bool {
        !self.0.is_empty() && self.0.iter().all(|(style, _)| *style == Style::Selected)
    }

    /// Its escapes and text, cut to `columns` characters, or padded to
    /// them in its last run's style, so a lit line is lit across the
    /// window and nothing from the last frame shows through.
    fn render(&self, columns: usize) -> String {
        let mut out = String::new();
        let mut left = columns;
        let mut last = Style::Plain;
        for (style, text) in &self.0 {
            if left == 0 {
                break;
            }
            // Control characters would move the cursor.
            let text: String = text
                .chars()
                .filter(|c| !c.is_control())
                .take(left)
                .collect();
            left -= text.chars().count();
            out.push_str(style.escape());
            out.push_str(&text);
            last = *style;
        }
        out.push_str(last.escape());
        out.push_str(&" ".repeat(left));
        out.push_str(Style::Plain.escape());
        out
    }
}

/// The escapes that draw `lines` over a whole window `columns` wide, from
/// its top left; below the last line is cleared.
pub fn frame(lines: &[Line], columns: usize) -> String {
    let mut frame = String::from("\x1b[H");
    for (n, line) in lines.iter().enumerate() {
        if n > 0 {
            // Raw mode doesn't turn \n into \r\n.
            frame.push_str("\r\n");
        }
        frame.push_str(&line.render(columns));
    }
    frame.push_str("\x1b[J");
    frame
}

/// The escapes that ask a terminal its size: the cursor sent as far as it
/// goes, and its position reported, which comes back as a key,
/// `Key::Size`. A serial line can't say its size otherwise.
pub const ASK_SIZE: &[u8] = b"\x1b7\x1b[999;999H\x1b[6n\x1b8";

/// A key pressed, or the terminal's answer about its size. What a key does
/// is the program's to say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// A printable character, such as `j` or `G`.
    Char(char),
    /// A letter with Ctrl held, such as `Ctrl('d')`.
    Ctrl(char),
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    Enter,
    Escape,
    Backspace,
    Delete,
    Tab,
    /// A function key, F1 as 1.
    Function(u8),
    /// The terminal's size, rows then columns, as it answered `ASK_SIZE`.
    Size(u16, u16),
}

/// The keys in what one read gave. A terminal sends a key that isn't a
/// character as an escape sequence, which arrives in one read.
pub fn keys(bytes: &[u8]) -> Vec<Key> {
    let text = String::from_utf8_lossy(bytes);
    let mut chars = text.chars().peekable();
    let mut keys = Vec::new();
    while let Some(c) = chars.next() {
        let key = match c {
            '\r' | '\n' => Some(Key::Enter),
            '\t' => Some(Key::Tab),
            '\x7f' | '\x08' => Some(Key::Backspace),
            // ESC [ or ESC O and the rest of a sequence; ESC alone is the
            // Escape key.
            '\x1b' => match chars.peek() {
                Some('O') => {
                    chars.next();
                    match chars.next() {
                        Some('A') => Some(Key::Up),
                        Some('B') => Some(Key::Down),
                        Some('C') => Some(Key::Right),
                        Some('D') => Some(Key::Left),
                        Some('H') => Some(Key::Home),
                        Some('F') => Some(Key::End),
                        Some('P') => Some(Key::Function(1)),
                        Some('Q') => Some(Key::Function(2)),
                        Some('R') => Some(Key::Function(3)),
                        Some('S') => Some(Key::Function(4)),
                        _ => None,
                    }
                }
                Some('[') => {
                    chars.next();
                    // Parameters, then the final character.
                    let mut parameters = String::new();
                    let last = loop {
                        match chars.next() {
                            Some(c @ '\x40'..='\x7e') => break Some(c),
                            Some(c) => parameters.push(c),
                            None => break None,
                        }
                    };
                    sequence(last, &parameters)
                }
                None | Some(_) => Some(Key::Escape),
            },
            // Ctrl with a letter sends 1 to 26.
            '\x01'..='\x1a' => Some(Key::Ctrl((b'a' + c as u8 - 1) as char)),
            c if !c.is_control() => Some(Key::Char(c)),
            _ => None,
        };
        keys.extend(key);
    }
    keys
}

/// The key a `ESC [` sequence ending in `last` with `parameters` is.
fn sequence(last: Option<char>, parameters: &str) -> Option<Key> {
    Some(match (last?, parameters) {
        ('A', _) => Key::Up,
        ('B', _) => Key::Down,
        ('C', _) => Key::Right,
        ('D', _) => Key::Left,
        ('H', _) | ('~', "1" | "7") => Key::Home,
        ('F', _) | ('~', "4" | "8") => Key::End,
        ('~', "3") => Key::Delete,
        ('~', "5") => Key::PageUp,
        ('~', "6") => Key::PageDown,
        ('~', "11") => Key::Function(1),
        ('~', "12") => Key::Function(2),
        ('~', "13") => Key::Function(3),
        ('~', "14") => Key::Function(4),
        ('~', "15") => Key::Function(5),
        ('R', position) => {
            let mut numbers = position.split(';').filter_map(|n| n.parse().ok());
            Key::Size(numbers.next()?, numbers.next()?)
        }
        _ => return None,
    })
}

/// A line of text being typed, with a cursor: ← and → move it, Home and
/// End (or Ctrl-A and Ctrl-E) go to the ends, Backspace and Delete take
/// out the character before or under it, Ctrl-W the word before it, and
/// Ctrl-U and Ctrl-K everything before or after it. What every console
/// prompt types into: a search, a question for an agent, a path.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Input {
    text: Vec<char>,
    /// Where the cursor is, in characters from the start.
    at: usize,
}

impl Input {
    /// Holding `text`, the cursor at its end.
    pub fn new(text: &str) -> Self {
        let text: Vec<char> = text.chars().collect();
        Self {
            at: text.len(),
            text,
        }
    }

    pub fn text(&self) -> String {
        self.text.iter().collect()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Where the cursor is, in characters from the start.
    pub fn cursor(&self) -> usize {
        self.at
    }

    /// Takes in a key that edits; says whether it did. Enter, Esc and the
    /// rest are the caller's.
    pub fn press(&mut self, key: Key) -> bool {
        match key {
            Key::Char(c) => {
                self.text.insert(self.at, c);
                self.at += 1;
            }
            Key::Left => self.at = self.at.saturating_sub(1),
            Key::Right => self.at = (self.at + 1).min(self.text.len()),
            Key::Home | Key::Ctrl('a') => self.at = 0,
            Key::End | Key::Ctrl('e') => self.at = self.text.len(),
            Key::Backspace if self.at > 0 => {
                self.at -= 1;
                self.text.remove(self.at);
            }
            Key::Delete if self.at < self.text.len() => {
                self.text.remove(self.at);
            }
            Key::Ctrl('w') => {
                // The word before the cursor, and the spaces or slashes
                // after it.
                let mut start = self.at;
                while start > 0 && matches!(self.text[start - 1], ' ' | '/') {
                    start -= 1;
                }
                while start > 0 && !matches!(self.text[start - 1], ' ' | '/') {
                    start -= 1;
                }
                self.text.drain(start..self.at);
                self.at = start;
            }
            Key::Ctrl('u') => {
                self.text.drain(..self.at);
                self.at = 0;
            }
            Key::Ctrl('k') => self.text.truncate(self.at),
            Key::Backspace | Key::Delete => {}
            _ => return false,
        }
        true
    }

    /// Its text with the cursor marked by `▏`, for a line of plain text.
    pub fn marked(&self) -> String {
        let before: String = self.text[..self.at].iter().collect();
        let after: String = self.text[self.at..].iter().collect();
        format!("{before}▏{after}")
    }

    /// As shown, after `prompt`: the cursor a lit cell, the character
    /// under it or a space at the end.
    pub fn line(&self, prompt: &str) -> Line {
        let before: String = self.text[..self.at].iter().collect();
        let under = self.text.get(self.at).map_or(' ', |c| *c);
        let after: String = self
            .text
            .get(self.at + 1..)
            .unwrap_or_default()
            .iter()
            .collect();
        let mut line = Line::new(format!("{prompt}{before}"));
        line.push(Style::Selected, &under.to_string());
        line.push(Style::Plain, &after);
        line
    }
}

/// Cuts `text` to `width` characters, ending in … when cut, or pads it with
/// spaces to `width`.
pub fn fit(text: &str, width: usize) -> String {
    let count = text.chars().count();
    if count > width {
        let mut cut: String = text.chars().take(width.saturating_sub(1)).collect();
        if width > 0 {
            cut.push('…');
        }
        cut
    } else {
        format!("{text}{}", " ".repeat(width - count))
    }
}

/// `left` and `right` on one line `columns` wide, with `right` at its end.
pub fn spread(left: &str, right: &str, columns: usize) -> String {
    let gap = columns.saturating_sub(left.chars().count() + right.chars().count());
    format!("{left}{}{right}", " ".repeat(gap.max(1)))
}

/// `text` as a terminal may be handed it: every control character but a
/// line break and a tab left out, as a line on screen leaves them all out,
/// since the rest move the cursor, clear the screen or set its title. For
/// text the node keeps that someone else wrote, such as a model's answer:
/// the record keeps it as written, and only what's shown is cleaned.
pub fn printable(text: &str) -> String {
    text.chars()
        .filter(|&c| !c.is_control() || c == '\n' || c == '\t')
        .collect()
}

/// [`printable`] for text that comes in pieces of bytes, such as a model's
/// tokens: a character split across pieces is held until it's whole, and
/// bytes that are no character are shown as U+FFFD.
#[derive(Default)]
pub struct Printable {
    held: Vec<u8>,
}

impl Printable {
    /// What of `bytes`, after what was held, may be shown now.
    pub fn pass(&mut self, bytes: &[u8]) -> Vec<u8> {
        self.held.extend_from_slice(bytes);
        let mut rest = self.held.as_slice();
        let mut shown = String::new();
        while !rest.is_empty() {
            match std::str::from_utf8(rest) {
                Ok(text) => {
                    shown.push_str(&printable(text));
                    rest = &[];
                }
                Err(error) => {
                    let (valid, tail) = rest.split_at(error.valid_up_to());
                    shown.push_str(&printable(
                        std::str::from_utf8(valid).expect("valid prefix"),
                    ));
                    rest = tail;
                    let Some(length) = error.error_len() else {
                        break;
                    };
                    shown.push('\u{fffd}');
                    rest = &tail[length..];
                }
            }
        }
        self.held.drain(..self.held.len() - rest.len());
        shown.into_bytes()
    }

    /// A final incomplete character is invalid once the stream ends.
    pub fn finish(self) -> &'static [u8] {
        if self.held.is_empty() {
            b""
        } else {
            "\u{fffd}".as_bytes()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What a terminal is handed holds no control character but a line
    /// break and a tab: no escape (ESC, or C1's CSI), carriage return,
    /// backspace or bell; the rest is unchanged.
    #[test]
    fn printable_text_holds_no_control_but_lines_and_tabs() {
        assert_eq!(
            printable("fine\u{1b}[2J\u{1b}[H\rall well\u{8}\u{7}\u{9b}31m\n\tnext ünïcode"),
            "fine[2J[Hall well31m\n\tnext ünïcode"
        );
        let mut stream = Printable::default();
        // ü split across two pieces, then C1's CSI (C2 9B) split too.
        let mut shown = stream.pass(b"a\xc3");
        shown.extend(stream.pass(b"\xbc\x1b[2J\xc2"));
        shown.extend(stream.pass(b"\x9b1m\r\n\xffz"));
        assert_eq!(String::from_utf8(shown).unwrap(), "aü[2J1m\n\u{fffd}z");
    }

    #[test]
    fn incomplete_characters_wait_until_the_stream_ends() {
        let mut stream = Printable::default();
        assert_eq!(stream.pass(b"\xff\xff\xe2\x82"), "��".as_bytes());
        assert_eq!(stream.finish(), "�".as_bytes());
        assert!(Printable::default().finish().is_empty());
    }

    #[test]
    fn keys_reads_characters_arrows_and_ctrl() {
        assert_eq!(
            keys(b"jG/"),
            [Key::Char('j'), Key::Char('G'), Key::Char('/')]
        );
        assert_eq!(keys(b"\x1b[A\x1b[B"), [Key::Up, Key::Down]);
        assert_eq!(keys(b"\x1bOC\x1b[D"), [Key::Right, Key::Left]);
        assert_eq!(
            keys(b"\x03\x04\x15"),
            [Key::Ctrl('c'), Key::Ctrl('d'), Key::Ctrl('u')]
        );
        assert_eq!(
            keys(b"\r\x7f\x1b\t"),
            [Key::Enter, Key::Backspace, Key::Escape, Key::Tab]
        );
        assert_eq!(keys("é".as_bytes()), [Key::Char('é')]);
    }

    #[test]
    fn keys_reads_paging_function_keys_and_the_size() {
        assert_eq!(
            keys(b"\x1b[5~\x1b[6~\x1b[H\x1b[F\x1b[4~"),
            [Key::PageUp, Key::PageDown, Key::Home, Key::End, Key::End]
        );
        assert_eq!(
            keys(b"\x1bOP\x1b[12~\x1bOR"),
            [Key::Function(1), Key::Function(2), Key::Function(3)]
        );
        assert_eq!(keys(b"\x1b[24;80R"), [Key::Size(24, 80)]);
        // A sequence it doesn't know is no key.
        assert_eq!(keys(b"\x1b[99~j"), [Key::Char('j')]);
    }

    #[test]
    fn a_line_is_cut_or_padded_in_its_last_style() {
        let mut line = Line::of(Style::Dim, "12.5 ");
        line.push(Style::Bad, "failed");
        assert_eq!(line.text(), "12.5 failed");
        assert_eq!(
            line.render(13),
            "\x1b[0;2m12.5 \x1b[0;31mfailed\x1b[0;31m  \x1b[0m"
        );
        assert_eq!(Line::new("hello").render(3), "\x1b[0mhel\x1b[0m\x1b[0m");
        assert!(Line::lit("row").is_lit() && !line.is_lit());
    }

    #[test]
    fn input_edits_where_its_cursor_is() {
        let mut input = Input::new("/a/captures/node.capture");
        for _ in 0..8 {
            input.press(Key::Left);
        }
        input.press(Key::Ctrl('w'));
        assert_eq!(input.text(), "/a/captures/.capture");
        for c in "eth0".chars() {
            input.press(Key::Char(c));
        }
        assert_eq!(input.text(), "/a/captures/eth0.capture");
        input.press(Key::Home);
        input.press(Key::Delete);
        input.press(Key::Ctrl('e'));
        input.press(Key::Backspace);
        assert_eq!(input.text(), "a/captures/eth0.captur");
        assert_eq!(input.line("> ").text(), "> a/captures/eth0.captur ");
        input.press(Key::Ctrl('u'));
        assert!(input.is_empty());
        assert!(!input.press(Key::Enter));
        assert_eq!(keys(b"\x1b[3~\x1b[1~"), [Key::Delete, Key::Home]);
    }

    #[test]
    fn fit_cuts_and_pads() {
        assert_eq!(fit("hello", 8), "hello   ");
        assert_eq!(fit("hello", 5), "hello");
        assert_eq!(fit("hello", 4), "hel…");
        assert_eq!(fit("▸ a", 4), "▸ a ");
        assert_eq!(fit("hello", 0), "");
    }

    #[test]
    fn spread_puts_right_at_the_end() {
        assert_eq!(spread("a", "b", 5), "a   b");
        assert_eq!(spread("abc", "de", 3), "abc de");
    }
}
