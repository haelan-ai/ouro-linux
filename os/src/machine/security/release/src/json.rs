// SPDX-License-Identifier: MPL-2.0

//! Just enough JSON for an OCI image layout: objects, with their keys in
//! the order written, arrays, strings with every escape, and whole
//! numbers. Written compactly, so the same value gives the same bytes.

/// A JSON value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    /// An object's members, in order.
    Object(Vec<(String, Value)>),
    Array(Vec<Value>),
    String(String),
    Number(u64),
}

impl Value {
    /// An object of `members`.
    pub fn object<const N: usize>(members: [(&str, Value); N]) -> Self {
        Value::Object(
            members
                .into_iter()
                .map(|(key, value)| (key.to_owned(), value))
                .collect(),
        )
    }

    pub fn string(text: &str) -> Self {
        Value::String(text.to_owned())
    }

    /// The member `key` of an object.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Object(members) => members
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(text) => Some(text),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Number(number) => Some(*number),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Value::Array(items) => Some(items),
            _ => None,
        }
    }

    pub fn encode(&self) -> String {
        let mut out = String::new();
        self.write(&mut out);
        out
    }

    fn write(&self, out: &mut String) {
        match self {
            Value::Object(members) => {
                out.push('{');
                for (n, (key, value)) in members.iter().enumerate() {
                    if n > 0 {
                        out.push(',');
                    }
                    quote(key, out);
                    out.push(':');
                    value.write(out);
                }
                out.push('}');
            }
            Value::Array(items) => {
                out.push('[');
                for (n, item) in items.iter().enumerate() {
                    if n > 0 {
                        out.push(',');
                    }
                    item.write(out);
                }
                out.push(']');
            }
            Value::String(text) => quote(text, out),
            Value::Number(number) => out.push_str(&number.to_string()),
        }
    }
}

fn quote(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// `text` as one JSON value, with nothing but whitespace after it.
pub fn parse(text: &str) -> Option<Value> {
    let mut input = text.as_bytes();
    let value = value(&mut input, 0)?;
    skip(&mut input);
    input.is_empty().then_some(value)
}

/// How deep values may nest: more than a layout needs, and few enough
/// that hostile input can't exhaust the stack.
const DEPTH: usize = 16;

fn skip(input: &mut &[u8]) {
    while let [b' ' | b'\n' | b'\r' | b'\t', rest @ ..] = input {
        *input = rest;
    }
}

/// Takes `byte` from the front of `input`, after any whitespace.
fn take(input: &mut &[u8], byte: u8) -> bool {
    skip(input);
    match input.split_first() {
        Some((&first, rest)) if first == byte => {
            *input = rest;
            true
        }
        _ => false,
    }
}

fn value(input: &mut &[u8], depth: usize) -> Option<Value> {
    if depth > DEPTH {
        return None;
    }
    skip(input);
    match *input.first()? {
        b'{' => {
            *input = &input[1..];
            let mut members = Vec::new();
            if take(input, b'}') {
                return Some(Value::Object(members));
            }
            loop {
                skip(input);
                let key = string(input)?;
                if !take(input, b':') {
                    return None;
                }
                members.push((key, value(input, depth + 1)?));
                if take(input, b'}') {
                    return Some(Value::Object(members));
                }
                if !take(input, b',') {
                    return None;
                }
            }
        }
        b'[' => {
            *input = &input[1..];
            let mut items = Vec::new();
            if take(input, b']') {
                return Some(Value::Array(items));
            }
            loop {
                items.push(value(input, depth + 1)?);
                if take(input, b']') {
                    return Some(Value::Array(items));
                }
                if !take(input, b',') {
                    return None;
                }
            }
        }
        b'"' => string(input).map(Value::String),
        b'0'..=b'9' => {
            let digits = input.iter().take_while(|c| c.is_ascii_digit()).count();
            let text = std::str::from_utf8(&input[..digits]).ok()?;
            // JSON allows no leading zeros.
            if digits > 1 && text.starts_with('0') {
                return None;
            }
            *input = &input[digits..];
            text.parse().ok().map(Value::Number)
        }
        _ => None,
    }
}

fn string(input: &mut &[u8]) -> Option<String> {
    *input = input.strip_prefix(b"\"")?;
    let mut out = Vec::new();
    loop {
        let (&c, rest) = input.split_first()?;
        *input = rest;
        match c {
            b'"' => return String::from_utf8(out).ok(),
            b'\\' => {
                let (&escape, rest) = input.split_first()?;
                *input = rest;
                let c = match escape {
                    b'"' => '"',
                    b'\\' => '\\',
                    b'/' => '/',
                    b'b' => '\u{8}',
                    b'f' => '\u{c}',
                    b'n' => '\n',
                    b'r' => '\r',
                    b't' => '\t',
                    b'u' => {
                        let high = unit(input)?;
                        if (0xd800..0xdc00).contains(&high) {
                            *input = input.strip_prefix(b"\\u")?;
                            let low = unit(input)?;
                            if !(0xdc00..0xe000).contains(&low) {
                                return None;
                            }
                            char::from_u32(0x10000 + ((high - 0xd800) << 10) + (low - 0xdc00))?
                        } else {
                            char::from_u32(high)?
                        }
                    }
                    _ => return None,
                };
                out.extend(c.encode_utf8(&mut [0; 4]).as_bytes());
            }
            0..0x20 => return None,
            c => out.push(c),
        }
    }
}

/// The four hex digits of a `\u` escape.
fn unit(input: &mut &[u8]) -> Option<u32> {
    let digits = std::str::from_utf8(input.get(..4)?).ok()?;
    let unit = u32::from_str_radix(digits, 16).ok()?;
    *input = &input[4..];
    Some(unit)
}
