// SPDX-License-Identifier: MPL-2.0

//! Just enough JSON to read a LUKS2 header back: objects, arrays, strings
//! without escapes beyond `\"` and `\\`, and whole numbers.

use std::collections::BTreeMap;

pub enum Value {
    Object(BTreeMap<String, Value>),
    /// An array: its items aren't needed.
    Array,
    String(String),
    Number(u64),
    Other,
}

impl Value {
    /// The value at `path`, by object keys.
    pub fn get(&self, path: &[&str]) -> Option<&Value> {
        path.iter().try_fold(self, |value, key| match value {
            Value::Object(map) => map.get(*key),
            _ => None,
        })
    }
}

pub fn parse(text: &str) -> Option<Value> {
    let mut input = text.as_bytes();
    let value = value(&mut input)?;
    Some(value)
}

fn skip(input: &mut &[u8]) {
    while let [b' ' | b'\n' | b'\r' | b'\t', rest @ ..] = input {
        *input = rest;
    }
}

fn value(input: &mut &[u8]) -> Option<Value> {
    skip(input);
    match input.first()? {
        b'{' => {
            *input = &input[1..];
            let mut map = BTreeMap::new();
            loop {
                skip(input);
                if input.first()? == &b'}' {
                    *input = &input[1..];
                    return Some(Value::Object(map));
                }
                let Value::String(key) = value(input)? else {
                    return None;
                };
                skip(input);
                if input.first()? != &b':' {
                    return None;
                }
                *input = &input[1..];
                map.insert(key, value(input)?);
                skip(input);
                if input.first()? == &b',' {
                    *input = &input[1..];
                }
            }
        }
        b'[' => {
            *input = &input[1..];
            loop {
                skip(input);
                if input.first()? == &b']' {
                    *input = &input[1..];
                    return Some(Value::Array);
                }
                value(input)?;
                skip(input);
                if input.first()? == &b',' {
                    *input = &input[1..];
                }
            }
        }
        b'"' => {
            *input = &input[1..];
            let mut text = String::new();
            loop {
                match input.first()? {
                    b'"' => {
                        *input = &input[1..];
                        return Some(Value::String(text));
                    }
                    b'\\' => {
                        text.push(*input.get(1)? as char);
                        *input = &input[2..];
                    }
                    &c => {
                        text.push(c as char);
                        *input = &input[1..];
                    }
                }
            }
        }
        b'0'..=b'9' => {
            let end = input
                .iter()
                .position(|c| !c.is_ascii_digit())
                .unwrap_or(input.len());
            let n = std::str::from_utf8(&input[..end]).ok()?.parse().ok()?;
            *input = &input[end..];
            Some(Value::Number(n))
        }
        _ => {
            // true, false, null: skipped to the next delimiter.
            let end = input
                .iter()
                .position(|c| matches!(c, b',' | b'}' | b']'))
                .unwrap_or(input.len());
            *input = &input[end..];
            Some(Value::Other)
        }
    }
}
