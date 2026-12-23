// SPDX-License-Identifier: MPL-2.0

//! YAML, the block form people write config files in: nested mappings and
//! lists, plain and quoted strings, `|` and `>` multi-line strings,
//! comments, and several documents separated by `---`.
//!
//! Anchors, aliases, tags and the `{ }` and `[ ]` flow forms are refused
//! with a clear error. Every scalar is kept as text; a schema decides
//! whether it is a number, a boolean or an address.
//! An empty mapping field is unset even if quoted. An empty string
//! inside a list occupies a position and stays in the list.

pub mod shape;

/// A YAML value.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Value {
    Scalar(String),
    /// Keys in the order written.
    Map(Vec<(String, Value)>),
    List(Vec<Value>),
}

impl Value {
    /// The value at `key`, if this is a mapping that has it.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Map(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Scalar(text) => Some(text),
            _ => None,
        }
    }
}

/// `value` as block YAML, which [`parse`] reads back the same.
pub fn render(value: &Value) -> String {
    let mut out = String::new();
    write_block(&mut out, value, 0);
    out
}

fn write_block(out: &mut String, value: &Value, indent: usize) {
    let pad = " ".repeat(indent);
    match value {
        Value::Scalar(text) => {
            out.push_str(&pad);
            out.push_str(&quote(text));
            out.push('\n');
        }
        Value::Map(entries) => {
            for (key, value) in entries {
                out.push_str(&pad);
                out.push_str(&quote(key));
                out.push(':');
                match value {
                    // Empty is unset: a bare key, as a list with no items is.
                    Value::Scalar(text) if text.is_empty() => out.push('\n'),
                    Value::Scalar(text) => {
                        out.push(' ');
                        out.push_str(&scalar(text, indent));
                        out.push('\n');
                    }
                    nested => {
                        out.push('\n');
                        write_block(out, nested, indent + 2);
                    }
                }
            }
        }
        Value::List(items) => {
            for item in items {
                out.push_str(&pad);
                out.push('-');
                match item {
                    Value::Scalar(text) => {
                        out.push(' ');
                        out.push_str(&scalar(text, indent));
                        out.push('\n');
                    }
                    Value::Map(_) => {
                        // The mapping's first line goes after the dash.
                        let mut inner = String::new();
                        write_block(&mut inner, item, indent + 2);
                        out.push(' ');
                        out.push_str(inner.trim_start_matches(' '));
                    }
                    Value::List(_) => {
                        out.push('\n');
                        write_block(out, item, indent + 2);
                    }
                }
            }
        }
    }
}

/// `text` as a value after `key:` or `- ` at `indent`: a literal block,
/// `|`, when it holds a line break and the block reads back as exactly
/// `text`, else one line, quoted where plain text would read differently.
fn scalar(text: &str, indent: usize) -> String {
    match block(text) {
        Some(block) => {
            let pad = " ".repeat(indent);
            // The block's lines are written for a parent at column 0.
            let mut lines = block.split('\n');
            let mut out = lines.next().unwrap_or_default().to_owned();
            for line in lines {
                out.push('\n');
                if !line.is_empty() {
                    out.push_str(&pad);
                }
                out.push_str(line);
            }
            out
        }
        None => quote(text),
    }
}

/// `text` as a literal block for a parent at column 0, its header and
/// each line two columns in, without the last line's break; `None` when
/// it has no line break, or when the block wouldn't read back as `text`
/// byte for byte (a carriage return, a last line of only spaces, a control
/// character), which a quoted line holds instead.
fn block(text: &str) -> Option<String> {
    if !text.contains('\n')
        || text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
    {
        return None;
    }
    // How its last line breaks are kept: none (`-`), one, or all (`+`).
    let breaks = text.len() - text.trim_end_matches('\n').len();
    let chomp = match breaks {
        0 => "-",
        1 => "",
        _ => "+",
    };
    let mut lines: Vec<&str> = text.split('\n').collect();
    if breaks > 0 {
        lines.pop();
    }
    // Where its first line with text starts with a space, the block says
    // how far in it is, since that line can't show it.
    let indicator = match lines.iter().find(|line| !line.is_empty()) {
        Some(line) if line.starts_with(' ') => "2",
        _ => "",
    };
    let mut out = format!("|{indicator}{chomp}");
    for line in lines {
        out.push('\n');
        if !line.is_empty() {
            out.push_str("  ");
            out.push_str(line);
        }
    }
    let read = parse(&format!("k: {out}\n")).ok()?;
    let same = matches!(
        read.as_slice(),
        [(_, Value::Map(entries))]
            if matches!(entries.as_slice(), [(_, Value::Scalar(back))] if back == text)
    );
    same.then_some(out)
}

/// `text` as a scalar, quoted when plain text would read differently.
fn quote(text: &str) -> String {
    let plain = !text.is_empty()
        && !text.starts_with(|c: char| "-?:,[]{}#&*!|>'\"%@` ".contains(c))
        && !text.ends_with([' ', ':'])
        && !text.contains(": ")
        && !text.contains(" #")
        && !text.contains(char::is_control);
    if plain {
        return text.to_owned();
    }
    let mut out = String::from('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => {
                use std::fmt::Write;
                write!(out, "\\u{:04x}", c as u32).expect("writing to a String");
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Every document in `text`, each with the line its first content is on.
pub fn parse(text: &str) -> Result<Vec<(usize, Value)>, String> {
    documents(text, EmptyFields::Unset)
}

/// Validate user input before applying the convention for stored values.
/// A validator may need to explain that a field was supplied but empty.
/// Bare keys are still unset. Use [parse] for values that will be saved.
pub fn parse_for_validation(text: &str) -> Result<Vec<(usize, Value)>, String> {
    documents(text, EmptyFields::Preserve)
}

#[derive(Clone, Copy)]
enum EmptyFields {
    Unset,
    Preserve,
}

fn documents(text: &str, empty: EmptyFields) -> Result<Vec<(usize, Value)>, String> {
    let mut documents = Vec::new();
    let mut lines: Vec<Line> = Vec::new();
    for (number, raw) in text.lines().enumerate().map(|(i, l)| (i + 1, l)) {
        if raw.trim_end() == "---" {
            if lines.iter().any(|line| !line.blank()) {
                documents.push(document(&lines, empty)?);
            }
            lines.clear();
            continue;
        }
        if raw.trim_end() == "..." {
            continue;
        }
        lines.push(Line::new(number, raw)?);
    }
    if lines.iter().any(|line| !line.blank()) {
        documents.push(document(&lines, empty)?);
    }
    Ok(documents)
}

/// One source line: its number, its indentation, and its text with any
/// comment removed. Blank and comment-only lines are kept, since a
/// multi-line string may contain them.
#[derive(Clone, Debug)]
struct Line<'a> {
    number: usize,
    indent: usize,
    text: &'a str,
    raw: &'a str,
}

impl<'a> Line<'a> {
    fn new(number: usize, raw: &'a str) -> Result<Self, String> {
        let indent = raw.len() - raw.trim_start_matches(' ').len();
        Ok(Self {
            number,
            indent,
            text: strip_comment(raw[indent..].trim_end()),
            raw,
        })
    }

    /// Whether it's indented with a tab: refused as structure, kept in a
    /// block's text.
    fn tabbed(&self) -> bool {
        self.raw.trim_start_matches(' ').starts_with('\t') && !self.raw.trim().is_empty()
    }

    fn blank(&self) -> bool {
        self.text.is_empty()
    }
}

/// `text` without a trailing `# comment`. A `#` starts a comment at the
/// start of the text or after a space, and not inside quotes.
fn strip_comment(text: &str) -> &str {
    let mut quote = None;
    let mut previous = ' ';
    let mut escaped = false;
    for (at, c) in text.char_indices() {
        if escaped {
            escaped = false;
            previous = c;
            continue;
        }
        match (quote, c) {
            (Some('"'), '\\') => escaped = true,
            (None, '"' | '\'') if previous == ' ' || previous == ':' || at == 0 => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '#') if previous == ' ' || at == 0 => return text[..at].trim_end(),
            _ => {}
        }
        previous = c;
    }
    text
}

fn document(lines: &[Line], empty: EmptyFields) -> Result<(usize, Value), String> {
    let mut parser = Parser {
        lines,
        at: 0,
        empty,
    };
    parser.skip_blank();
    let first = parser.peek().ok_or("an empty document")?;
    let (number, indent) = (first.number, first.indent);
    let value = parser.block(indent)?;
    parser.skip_blank();
    if let Some(line) = parser.peek() {
        return Err(format!(
            "line {}: this line is indented less than the document",
            line.number
        ));
    }
    Ok((number, value))
}

struct Parser<'a> {
    empty: EmptyFields,
    lines: &'a [Line<'a>],
    at: usize,
}

impl<'a> Parser<'a> {
    fn peek(&self) -> Option<&'a Line<'a>> {
        self.lines.get(self.at)
    }

    /// The current line as structure, a key or an item: one indented with
    /// a tab is refused.
    fn structure(&self) -> Result<Option<&'a Line<'a>>, String> {
        match self.peek() {
            Some(line) if line.tabbed() => Err(format!(
                "line {}: indent with spaces, not tabs",
                line.number
            )),
            line => Ok(line),
        }
    }

    fn skip_blank(&mut self) {
        while self.peek().is_some_and(Line::blank) {
            self.at += 1;
        }
    }

    /// The block value starting at the current line, all of whose lines are
    /// at `indent`: a list if it starts with `- `, otherwise a mapping.
    fn block(&mut self, indent: usize) -> Result<Value, String> {
        self.skip_blank();
        let line = self.structure()?.ok_or("a value is missing")?;
        if line.text == "-" || line.text.starts_with("- ") {
            self.list(indent)
        } else {
            self.map(indent)
        }
    }

    fn list(&mut self, indent: usize) -> Result<Value, String> {
        let mut items = Vec::new();
        let number = self.peek().map_or(0, |line| line.number);
        loop {
            self.skip_blank();
            let Some(line) = self.structure()? else { break };
            if line.indent < indent {
                break;
            }
            if line.indent > indent {
                return Err(format!("line {}: unexpected indentation", line.number));
            }
            if !(line.text == "-" || line.text.starts_with("- ")) {
                break;
            }

            let rest = line.text[1..].trim_start();
            if rest.is_empty() {
                // `-` alone: the item is the block below it.
                self.at += 1;
                let next = self.next_indent(indent)?;
                items.push(self.block(next)?);
            } else if key_value(rest).is_some() {
                // `- key: value`: a mapping whose keys line up after the
                // dash.
                let inner = indent + (line.text.len() - rest.len());
                items.push(self.map_from(inner, rest, line)?);
            } else {
                self.at += 1;
                items.push(self.scalar(rest, line, indent)?);
            }
        }
        // An item is a value: one with nothing set is a mistake, not an
        // unset field.
        if items.contains(&Value::Map(Vec::new())) {
            return Err(format!("line {number}: a list item has nothing set"));
        }
        Ok(Value::List(items))
    }

    fn map(&mut self, indent: usize) -> Result<Value, String> {
        let line = self.peek().ok_or("a value is missing")?;
        self.map_from(indent, line.text, line)
    }

    /// A mapping at `indent` whose first entry is `first`, on `line`.
    fn map_from(
        &mut self,
        indent: usize,
        first: &'a str,
        line: &'a Line<'a>,
    ) -> Result<Value, String> {
        let mut entries: Vec<(String, Value)> = Vec::new();
        // Keep names until the mapping ends. Omitting an unset field
        // must never allow a second value for that name.
        let mut seen = std::collections::BTreeSet::new();
        let mut text = first;
        let mut current = line;
        loop {
            let (key, value) = key_value(text)
                .ok_or_else(|| format!("line {}: expected `key: value`", current.number))?;
            if !seen.insert(key.clone()) {
                return Err(format!("line {}: `{key}` appears twice", current.number));
            }
            self.at += 1;

            let value = if value.is_empty() {
                // `key:` alone: a nested block, more indented, or a list
                // at the same indentation.
                self.skip_blank();
                match self.peek() {
                    Some(next) if next.indent > indent => {
                        let at = next.indent;
                        Some(self.block(at)?)
                    }
                    Some(next)
                        if next.indent == indent
                            && (next.text == "-" || next.text.starts_with("- ")) =>
                    {
                        Some(self.list(indent)?)
                    }
                    // Neither: nothing. The field is unset, as if it weren't
                    // written, so an editor can show every field, with the
                    // unset ones empty.
                    _ => None,
                }
            } else {
                Some(self.scalar(value, current, indent)?)
            };
            // Use the same meaning of "unset" as the writer, including
            // when a quoted string or a literal block decodes to no text.
            if let Some(value) = value
                && (matches!(self.empty, EmptyFields::Preserve)
                    || !matches!(&value, Value::Scalar(text) if text.is_empty()))
                && value != Value::Map(Vec::new())
            {
                entries.push((key, value));
            }

            self.skip_blank();
            match self.structure()? {
                Some(next)
                    if next.indent == indent
                        && !next.text.starts_with("- ")
                        && next.text != "-" =>
                {
                    text = next.text;
                    current = next;
                }
                Some(next) if next.indent > indent => {
                    return Err(format!("line {}: unexpected indentation", next.number));
                }
                _ => break,
            }
        }
        Ok(Value::Map(entries))
    }

    /// The column the block after a `-` or `key:` line starts at.
    fn next_indent(&mut self, after: usize) -> Result<usize, String> {
        self.skip_blank();
        match self.peek() {
            Some(next) if next.indent > after => Ok(next.indent),
            Some(next) => Err(format!("line {}: a value is missing above", next.number)),
            None => Err("a value is missing at the end".to_owned()),
        }
    }

    /// A scalar written after `key:` or `- `: plain, quoted, or the start
    /// of a `|` or `>` block. `indent` is the parent's indentation.
    fn scalar(&mut self, text: &str, line: &Line, indent: usize) -> Result<Value, String> {
        let number = line.number;
        match text.chars().next() {
            Some('"') => double_quoted(text)
                .map(Value::Scalar)
                .ok_or_else(|| format!("line {number}: an unclosed or malformed \"string\"")),
            Some('\'') => single_quoted(text)
                .map(Value::Scalar)
                .ok_or_else(|| format!("line {number}: an unclosed or malformed 'string'")),
            Some('|' | '>') => {
                let (folded, header) = text.split_at(1);
                let header = Header::read(header)
                    .ok_or_else(|| format!("line {number}: a block's header is |, then an indentation from 1 to 9 and - or +, if any"))?;
                Ok(Value::Scalar(self.block_scalar(
                    folded == ">",
                    header,
                    indent,
                )))
            }
            Some('[' | '{') => Err(format!(
                "line {number}: the [ ] and {{ }} forms aren't supported; write one item per line"
            )),
            Some('&' | '*') => Err(format!(
                "line {number}: anchors and aliases aren't supported"
            )),
            Some('!') => Err(format!("line {number}: tags aren't supported")),
            _ => Ok(Value::Scalar(text.to_owned())),
        }
    }

    /// The lines of a `|` (kept as written) or `>` (folded into one line)
    /// string, all indented more than `indent`: at the column its header
    /// gives, or else its first line with text's. Its last line breaks go
    /// as its header says: all but one (`|`), all (`|-`) or none (`|+`).
    fn block_scalar(&mut self, folded: bool, header: Header, indent: usize) -> String {
        let column = match header.indentation {
            Some(by) => indent + by,
            None => self.lines[self.at..]
                .iter()
                .find(|line| !line.raw.trim().is_empty())
                .map_or(indent + 1, |line| line.indent),
        };
        let mut lines: Vec<&str> = Vec::new();
        while let Some(line) = self.peek() {
            let spaces = line.raw.len() - line.raw.trim_start_matches(' ').len();
            if !line.raw.trim().is_empty() && (spaces <= indent || spaces < column) {
                break;
            }
            lines.push(line.raw.get(column..).unwrap_or(""));
            self.at += 1;
        }
        // Its last line breaks: the empty lines after its text.
        let mut empty = 0;
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
            empty += 1;
        }
        if lines.is_empty() {
            // An empty block has no last text line to terminate. Only
            // explicit keep mode retains the blank lines that were present.
            return match header.chomp {
                Chomp::Keep => "\n".repeat(empty),
                Chomp::Strip | Chomp::Clip => String::new(),
            };
        }
        let mut joined = if folded {
            lines.join(" ")
        } else {
            lines.join("\n")
        };
        match header.chomp {
            Chomp::Strip => {}
            Chomp::Clip => joined.push('\n'),
            Chomp::Keep => joined.push_str(&"\n".repeat(empty + 1)),
        }
        joined
    }
}

/// What a block's header says after its `|` or `>`: how far in its lines
/// are from its parent's, if it says, and how its last line breaks go.
struct Header {
    indentation: Option<usize>,
    chomp: Chomp,
}

/// How a block's last line breaks are kept: one (clip, `|`), none (strip,
/// `|-`) or all (keep, `|+`).
enum Chomp {
    Clip,
    Strip,
    Keep,
}

impl Header {
    /// `text`, what follows the `|` or `>`: a digit from 1 to 9 and a `-`
    /// or `+`, each if given, in either order.
    fn read(text: &str) -> Option<Header> {
        let mut header = Header {
            indentation: None,
            chomp: Chomp::Clip,
        };
        let mut chomped = false;
        for c in text.chars() {
            match c {
                '1'..='9' if header.indentation.is_none() => {
                    header.indentation = c.to_digit(10).map(|d| d as usize);
                }
                '-' | '+' if !chomped => {
                    chomped = true;
                    header.chomp = if c == '-' { Chomp::Strip } else { Chomp::Keep };
                }
                _ => return None,
            }
        }
        Some(header)
    }
}

/// `key: value` or `key:`, split; `None` if `text` isn't a key.
fn key_value(text: &str) -> Option<(String, &str)> {
    let (key, value) = if let Some(rest) = text.strip_prefix('"') {
        // The closing quote is the first one no backslash escapes.
        let mut escaped = false;
        let end = rest.char_indices().find_map(|(at, c)| {
            let close = c == '"' && !escaped;
            escaped = c == '\\' && !escaped;
            close.then_some(at + 1)
        })?;
        let key = double_quoted(&text[..=end])?;
        (key, text[end + 1..].strip_prefix(':')?)
    } else {
        let at = text
            .find(": ")
            .or_else(|| text.strip_suffix(':').map(|t| t.len()))?;
        let key = text[..at].trim_end();
        if key.is_empty() || key.contains(['{', '[', '&', '*', '!']) {
            return None;
        }
        (key.to_owned(), &text[at + 1..])
    };
    if !value.is_empty() && !value.starts_with(' ') {
        return None;
    }
    Some((key, value.trim()))
}

/// The text of a `"..."` string, with `\"`, `\\`, `\n`, `\t` `\r` and `\uNNNN` escapes.
fn double_quoted(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = text[1..].chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return chars.as_str().trim().is_empty().then_some(out),
            '\\' => out.push(match chars.next()? {
                'n' => '\n',
                't' => '\t',
                'r' => '\r',
                'u' => {
                    let mut value = 0;
                    for _ in 0..4 {
                        value = 16 * value + chars.next()?.to_digit(16)?;
                    }
                    char::from_u32(value)?
                }
                c @ ('"' | '\\' | '/') => c,
                _ => return None,
            }),
            c => out.push(c),
        }
    }
    None
}

/// The text of a `'...'` string, where `''` is one quote.
fn single_quoted(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut chars = text[1..].chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\'' {
            if chars.peek() == Some(&'\'') {
                chars.next();
                out.push('\'');
            } else {
                return chars.collect::<String>().trim().is_empty().then_some(out);
            }
        } else {
            out.push(c);
        }
    }
    None
}

#[cfg(test)]
mod tests;
