// SPDX-License-Identifier: MPL-2.0

//! Bounded JSON, adapted from Ouro Linux's host client for local stdio.

use std::fmt::{self, Write as _};

/// A JSON value. Numbers keep their text.
#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Number(String),
    Text(String),
    List(Vec<Json>),
    /// Keys in the order written.
    Object(Vec<(String, Json)>),
}

impl Json {
    /// The value at `key`, in an object.
    pub fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Self::Object(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }

    /// The items of a list, or none.
    pub fn items(&self) -> &[Json] {
        match self {
            Self::List(items) => items,
            _ => &[],
        }
    }
}

/// Written compactly, as JSON.
impl fmt::Display for Json {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Null => f.write_str("null"),
            Self::Bool(value) => write!(f, "{value}"),
            Self::Number(text) => f.write_str(text),
            Self::Text(text) => f.write_str(&quote(text)),
            Self::List(items) => {
                f.write_char('[')?;
                for (n, item) in items.iter().enumerate() {
                    if n > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{item}")?;
                }
                f.write_char(']')
            }
            Self::Object(entries) => {
                f.write_char('{')?;
                for (n, (key, value)) in entries.iter().enumerate() {
                    if n > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{}: {value}", quote(key))?;
                }
                f.write_char('}')
            }
        }
    }
}

/// `text` as a JSON string, quotes and all.
pub fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Reads `text`, one JSON value with nothing after it but whitespace.
pub fn parse(text: &str) -> Result<Json, String> {
    let mut reader = Reader {
        chars: text.chars().collect(),
        at: 0,
    };
    let value = reader.value(0)?;
    reader.space();
    if reader.at != reader.chars.len() {
        return Err(format!("text after the JSON value, at {}", reader.at));
    }
    Ok(value)
}

/// How deep values may nest, so a hostile answer can't exhaust the stack.
const DEPTH: usize = 64;

struct Reader {
    chars: Vec<char>,
    at: usize,
}

impl Reader {
    fn space(&mut self) {
        while matches!(self.chars.get(self.at), Some(' ' | '\n' | '\r' | '\t')) {
            self.at += 1;
        }
    }

    fn next(&mut self) -> Option<char> {
        let c = self.chars.get(self.at).copied();
        self.at += 1;
        c
    }

    fn expect(&mut self, c: char) -> Result<(), String> {
        self.space();
        match self.next() {
            Some(got) if got == c => Ok(()),
            got => Err(format!("expected {c:?} at {}, got {got:?}", self.at - 1)),
        }
    }

    fn word(&mut self, word: &str, value: Json) -> Result<Json, String> {
        for c in word.chars() {
            if self.next() != Some(c) {
                return Err(format!("expected {word} at {}", self.at - 1));
            }
        }
        Ok(value)
    }

    fn value(&mut self, depth: usize) -> Result<Json, String> {
        if depth > DEPTH {
            return Err("JSON nested too deep".to_owned());
        }
        self.space();
        match self.chars.get(self.at) {
            Some('n') => self.word("null", Json::Null),
            Some('t') => self.word("true", Json::Bool(true)),
            Some('f') => self.word("false", Json::Bool(false)),
            Some('"') => self.string().map(Json::Text),
            Some('[') => {
                self.at += 1;
                let mut items = Vec::new();
                self.space();
                if self.chars.get(self.at) == Some(&']') {
                    self.at += 1;
                    return Ok(Json::List(items));
                }
                loop {
                    items.push(self.value(depth + 1)?);
                    self.space();
                    match self.next() {
                        Some(',') => {}
                        Some(']') => return Ok(Json::List(items)),
                        got => {
                            return Err(format!("expected , or ] at {}, got {got:?}", self.at - 1));
                        }
                    }
                }
            }
            Some('{') => {
                self.at += 1;
                let mut entries = Vec::new();
                let mut names = std::collections::BTreeSet::new();
                self.space();
                if self.chars.get(self.at) == Some(&'}') {
                    self.at += 1;
                    return Ok(Json::Object(entries));
                }
                loop {
                    self.space();
                    let key = self.string()?;
                    if !names.insert(key.clone()) {
                        return Err("duplicate field".into());
                    }
                    self.expect(':')?;
                    entries.push((key, self.value(depth + 1)?));
                    self.space();
                    match self.next() {
                        Some(',') => {}
                        Some('}') => return Ok(Json::Object(entries)),
                        got => {
                            return Err(format!(
                                "expected , or }} at {}, got {got:?}",
                                self.at - 1
                            ));
                        }
                    }
                }
            }
            Some(c) if *c == '-' || c.is_ascii_digit() => {
                let start = self.at;
                while self
                    .chars
                    .get(self.at)
                    .is_some_and(|c| c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E'))
                {
                    self.at += 1;
                }
                let token: String = self.chars[start..self.at].iter().collect();
                let digits = token.strip_prefix('-').unwrap_or(&token);
                if digits.is_empty()
                    || digits.starts_with('.')
                    || (digits.starts_with('0')
                        && digits.as_bytes().get(1).is_some_and(u8::is_ascii_digit))
                    || digits.ends_with('.')
                    || digits.contains(".e")
                    || digits.contains(".E")
                    || token.parse::<f64>().is_err()
                {
                    return Err("invalid number".into());
                }
                Ok(Json::Number(token))
            }
            got => Err(format!("expected a value at {}, got {got:?}", self.at)),
        }
    }

    fn string(&mut self) -> Result<String, String> {
        if self.next() != Some('"') {
            return Err(format!("expected a string at {}", self.at - 1));
        }
        let mut text = String::new();
        loop {
            match self.next().ok_or("a string that doesn't end")? {
                '"' => return Ok(text),
                '\\' => match self.next().ok_or("an escape that doesn't end")? {
                    'n' => text.push('\n'),
                    't' => text.push('\t'),
                    'r' => text.push('\r'),
                    'b' => text.push('\u{8}'),
                    'f' => text.push('\u{c}'),
                    'u' => {
                        let mut unit = self.hex()?;
                        // A pair of surrogates is one character.
                        if (0xd800..0xdc00).contains(&unit)
                            && self.chars.get(self.at) == Some(&'\\')
                            && self.chars.get(self.at + 1) == Some(&'u')
                        {
                            self.at += 2;
                            let low = self.hex()?;
                            if !(0xdc00..0xe000).contains(&low) {
                                return Err("invalid pair".into());
                            }
                            unit = 0x10000
                                + ((unit - 0xd800) << 10)
                                + (low.wrapping_sub(0xdc00) & 0x3ff);
                        }
                        text.push(char::from_u32(unit).ok_or("invalid scalar")?);
                    }
                    c @ ('\\' | '"' | '/') => text.push(c),
                    _ => return Err("invalid escape".into()),
                },
                '\0'..='\u{1f}' => return Err("unescaped control".into()),
                c => text.push(c),
            }
        }
    }

    fn hex(&mut self) -> Result<u32, String> {
        let digits: String = (0..4).filter_map(|_| self.next()).collect();
        if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err("invalid hex".into());
        }
        u32::from_str_radix(&digits, 16).map_err(|_| format!("a bad \\u escape: {digits}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_reads_back_as_it_was_written() {
        let text = r#"{"id": "msg_1", "stop_sequence": null, "content": [{"type": "text", "text": "a \"b\"\né 😀"}], "usage": {"input_tokens": 12}, "ok": true}"#;
        let value = parse(text).unwrap();
        assert_eq!(value.get("stop_sequence"), Some(&Json::Null));
        let content = &value.get("content").unwrap().items()[0];
        assert_eq!(content.get("text").unwrap().as_str(), Some("a \"b\"\né 😀"));
        assert_eq!(parse(&value.to_string()).unwrap(), value);
        assert!(parse("{\"a\": 1} x").is_err());
        assert!(parse(&"[".repeat(100)).is_err());
    }
}
