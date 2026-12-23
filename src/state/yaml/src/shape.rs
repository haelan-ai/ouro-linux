// SPDX-License-Identifier: MPL-2.0

//! Shapes: what a YAML value may hold, and the one check of a value
//! against one. A config kind's spec and a record's fields are both held
//! to their shapes here: each field named, required where it says, its
//! type, range, choices and format. Errors give the field's path, such as
//! `spec.routes[1].via`, and a field the shape doesn't name is refused, so
//! a typo never silently does nothing. A shape is also published, as YAML
//! from [`render`], so a reader checks against the writer's own.

use crate::Value;

/// What a value must look like.
pub enum Shape {
    /// Any text.
    Text,
    /// Text on one line that's written and never shown, such as a Wi-Fi
    /// key or a token: every read the store serves gives `store::MASK` in
    /// its place, and only its owner reads it, to apply it. Published as
    /// text with `sensitive: true`.
    Sensitive,
    /// `true` or `false`.
    Bool,
    /// A whole number in `min..=max`.
    Integer { min: i64, max: i64 },
    /// Text in a named format, such as an IPv4 address.
    Check(&'static Check),
    /// One of these texts, a closed set, published as text with its
    /// `choices:`, so a schema read from the node holds a field to them.
    Choice(&'static [&'static str]),
    /// A list, each item of the shape given.
    List(&'static Shape),
    /// A mapping with these fields and no others.
    Map(&'static [Field]),
}

/// One field of a mapping.
pub struct Field {
    pub name: &'static str,
    pub shape: Shape,
    pub required: bool,
    /// What the field is for, in a line.
    pub description: &'static str,
}

/// A text format: its name, such as `ipv4`, and what accepts it, or says
/// why not.
pub struct Check {
    pub format: &'static str,
    pub check: fn(&str) -> Result<(), String>,
    /// Whether text could still become a value: the start of one, or a
    /// whole one. A model writing a value under a grammar is held to it, so
    /// it can't wander into text its check will refuse (`begins` has the
    /// common ones).
    pub prefix: fn(&str) -> bool,
}

/// An IPv4 address, such as `10.0.2.2`.
pub const IPV4: Check = Check {
    format: "ipv4",
    check: ipv4,
    prefix: begins::ipv4,
};

/// A host name, one DNS label, such as `node1`.
pub const HOSTNAME: Check = Check {
    format: "hostname",
    check: label,
    prefix: begins::label,
};

/// A DNS domain, such as `lan.test`.
pub const DOMAIN: Check = Check {
    format: "domain",
    check: domain,
    prefix: begins::domain,
};

pub fn ipv4(text: &str) -> Result<(), String> {
    text.parse::<std::net::Ipv4Addr>()
        .map(drop)
        .map_err(|_| format!("{text} is not an IPv4 address"))
}

/// A DNS label, as RFC 1123 has it for host names: 1 to 63 letters,
/// digits and hyphens, not starting or ending with a hyphen.
pub fn label(text: &str) -> Result<(), String> {
    let fits = (1..=63).contains(&text.len())
        && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !text.starts_with('-')
        && !text.ends_with('-');
    if fits {
        Ok(())
    } else {
        Err(format!(
            "{text} is not a host name: 1 to 63 letters, digits and hyphens, with no hyphen at either end"
        ))
    }
}

/// A DNS domain: labels joined by dots, at most 253 bytes.
pub fn domain(text: &str) -> Result<(), String> {
    let fits = text.len() <= 253 && text.split('.').all(|part| label(part).is_ok());
    if fits {
        Ok(())
    } else {
        Err(format!("{text} is not a domain: labels joined by dots"))
    }
}

/// Checks `value` against `shape`; errors start with `path`.
pub fn check(value: &Value, shape: &Shape, path: &str) -> Result<(), String> {
    match (shape, value) {
        (Shape::Text, Value::Scalar(_)) => Ok(()),
        (Shape::Sensitive, Value::Scalar(text)) if text.contains('\n') => {
            Err(format!("{path}: a sensitive value is one line"))
        }
        (Shape::Sensitive, Value::Scalar(_)) => Ok(()),
        (Shape::Bool, Value::Scalar(text)) => match text.as_str() {
            "true" | "false" => Ok(()),
            _ => Err(format!("{path}: `{text}` is not true or false")),
        },
        (Shape::Integer { min, max }, Value::Scalar(text)) => match text.parse::<i64>() {
            Ok(n) if (*min..=*max).contains(&n) => Ok(()),
            Ok(n) => Err(format!("{path}: {n} is not between {min} and {max}")),
            Err(_) => Err(format!("{path}: `{text}` is not a whole number")),
        },
        (Shape::Choice(choices), Value::Scalar(text)) => {
            if choices.contains(&text.as_str()) {
                Ok(())
            } else {
                Err(format!(
                    "{path}: `{text}` is not one of {}",
                    choices.join(", ")
                ))
            }
        }
        (Shape::Check(format), Value::Scalar(text)) => {
            (format.check)(text).map_err(|why| format!("{path}: {why}"))
        }
        (Shape::List(item), Value::List(items)) => items
            .iter()
            .enumerate()
            .try_for_each(|(at, value)| check(value, item, &format!("{path}[{at}]"))),
        (Shape::Map(fields), Value::Map(entries)) => {
            if let Some((unknown, _)) = entries
                .iter()
                .find(|(key, _)| !fields.iter().any(|field| field.name == key))
            {
                let known: Vec<&str> = fields.iter().map(|field| field.name).collect();
                return Err(format!(
                    "{path}: unknown field `{unknown}`; the fields are {}",
                    known.join(", ")
                ));
            }
            for field in *fields {
                let at = format!("{path}.{}", field.name);
                // Empty is unset: an empty text or list is no value.
                match entries
                    .iter()
                    .find(|(key, value)| key == field.name && !unset(value))
                {
                    Some((_, value)) => check(value, &field.shape, &at)?,
                    None if field.required => return Err(format!("{at} is required")),
                    None => {}
                }
            }
            Ok(())
        }
        (shape, _) => Err(format!("{path}: expected {}", describe(shape))),
    }
}

/// Checks `value` against a schema as its owner published it
/// (`<type>.schema/default`, from [`render`]), for a document read
/// somewhere its owner didn't judge it: fields named and required, types, ranges, and the formats this library
/// knows, and those `formats` add; a format it doesn't know is its owner's
/// to check, and passes.
pub fn check_published(
    value: &Value,
    schema: &Value,
    path: &str,
    formats: &[&Check],
) -> Result<(), String> {
    let text = |key: &str| schema.get(key).and_then(Value::as_str);
    // A value with a unit is a number of it: whole, or with a fraction.
    if let (Some(unit), Value::Scalar(value)) = (text("unit"), value)
        && !number(value)
    {
        return Err(format!("{path}: `{value}` is not a number of {unit}"));
    }
    match (text("type"), value) {
        (Some("map"), Value::Map(entries)) => {
            let Some(Value::List(fields)) = schema.get("fields") else {
                return Ok(());
            };
            let name = |field: &Value| field.get("name").and_then(Value::as_str).map(str::to_owned);
            if let Some((unknown, _)) = entries
                .iter()
                .find(|(key, _)| !fields.iter().any(|f| name(f).as_deref() == Some(key)))
            {
                return Err(format!("{path}: unknown field `{unknown}`"));
            }
            for field in fields {
                let Some(field_name) = name(field) else {
                    continue;
                };
                let at = format!("{path}.{field_name}");
                match entries
                    .iter()
                    .find(|(key, value)| *key == field_name && !unset(value))
                {
                    Some((_, value)) => check_published(value, field, &at, formats)?,
                    None if field.get("required").and_then(Value::as_str) == Some("true") => {
                        return Err(format!("{at} is required"));
                    }
                    None => {}
                }
            }
            Ok(())
        }
        (Some("list"), Value::List(items)) => match schema.get("items") {
            Some(item) => items.iter().enumerate().try_for_each(|(n, value)| {
                check_published(value, item, &format!("{path}[{n}]"), formats)
            }),
            None => Ok(()),
        },
        (Some("text"), Value::Scalar(value)) if schema.get("choices").is_some() => {
            let choices: Vec<&str> = match schema.get("choices") {
                Some(Value::List(items)) => items.iter().filter_map(Value::as_str).collect(),
                _ => Vec::new(),
            };
            if choices.contains(&value.as_str()) {
                Ok(())
            } else {
                Err(format!(
                    "{path}: `{value}` is not one of {}",
                    choices.join(", ")
                ))
            }
        }
        (Some("text"), Value::Scalar(value)) => {
            let mut known = vec![&IPV4, &HOSTNAME, &DOMAIN];
            known.extend(formats);
            match text("format").and_then(|f| known.iter().find(|c| c.format == f)) {
                Some(check) => (check.check)(value).map_err(|why| format!("{path}: {why}")),
                None => Ok(()),
            }
        }
        (Some("bool"), Value::Scalar(value)) if value == "true" || value == "false" => Ok(()),
        (Some("integer"), Value::Scalar(value)) => {
            let number: i64 = value
                .parse()
                .map_err(|_| format!("{path}: `{value}` is not a whole number"))?;
            let bound = |key: &str| text(key).and_then(|n| n.parse::<i64>().ok());
            if bound("min").is_some_and(|min| number < min)
                || bound("max").is_some_and(|max| number > max)
            {
                return Err(format!("{path}: {number} is out of range"));
            }
            Ok(())
        }
        (None, _) => Ok(()),
        (Some(kind), _) => Err(format!("{path}: expected {kind}")),
    }
}

/// Whether `value` is unset: an empty text or an empty list, which a
/// person writes as a bare key and YAML reads back as no value.
pub fn unset(value: &Value) -> bool {
    match value {
        Value::Scalar(text) => text.is_empty(),
        Value::List(items) => items.is_empty(),
        Value::Map(_) => false,
    }
}

/// Whether `text` is a number: digits, a `-` first if it's below zero, and
/// a fraction after one `.` if any.
fn number(text: &str) -> bool {
    let digits = text.strip_prefix('-').unwrap_or(text);
    let (whole, fraction) = digits.split_once('.').unwrap_or((digits, "0"));
    !whole.is_empty()
        && !fraction.is_empty()
        && whole.bytes().all(|b| b.is_ascii_digit())
        && fraction.bytes().all(|b| b.is_ascii_digit())
}

fn describe(shape: &Shape) -> &'static str {
    match shape {
        Shape::Text | Shape::Sensitive | Shape::Check(_) => "a value",
        Shape::Choice(_) => "one of its choices",
        Shape::Bool => "true or false",
        Shape::Integer { .. } => "a whole number",
        Shape::List(_) => "a list, one `- item` per line",
        Shape::Map(_) => "fields, one `key: value` per line",
    }
}

/// `shape` as YAML, for publishing: its `type` (text, bool, integer, list
/// or map), with a text's `format`, an integer's `min` and `max`, a list's
/// `items`, and a map's `fields`, each with its `name`, `required` and
/// `description`.
/// What an intent with a lifetime publishes after its class: a line
/// `description:`, what it does, then `shape`'s fields as [`render`] gives
/// them, as YAML.
pub fn published(shape: &Shape, description: &str) -> String {
    format!(
        "description: {description}\n{}",
        crate::render(&render(shape))
    )
}

pub fn render(shape: &Shape) -> Value {
    let text = |text: &str| Value::Scalar(text.to_owned());
    let mut out = Vec::new();
    let mut put = |key: &str, value: Value| out.push((key.to_owned(), value));
    match shape {
        Shape::Text => put("type", text("text")),
        Shape::Sensitive => {
            put("type", text("text"));
            put("sensitive", text("true"));
        }
        Shape::Bool => put("type", text("bool")),
        Shape::Integer { min, max } => {
            put("type", text("integer"));
            put("min", text(&min.to_string()));
            put("max", text(&max.to_string()));
        }
        Shape::Choice(choices) => {
            put("type", text("text"));
            put(
                "choices",
                Value::List(choices.iter().map(|choice| text(choice)).collect()),
            );
        }
        Shape::Check(format) => {
            put("type", text("text"));
            put("format", text(format.format));
        }
        Shape::List(item) => {
            put("type", text("list"));
            put("items", render(item));
        }
        Shape::Map(fields) => {
            put("type", text("map"));
            let fields = fields
                .iter()
                .map(|field| {
                    let mut entries = vec![("name".to_owned(), text(field.name))];
                    let Value::Map(shape) = render(&field.shape) else {
                        unreachable!("render gives a map")
                    };
                    entries.extend(shape);
                    entries.push(("required".to_owned(), text(&field.required.to_string())));
                    entries.push(("description".to_owned(), text(field.description)));
                    Value::Map(entries)
                })
                .collect();
            put("fields", Value::List(fields));
        }
    }
    Value::Map(out)
}

/// Whether text could begin a value of a common format, for a
/// [`Check`]'s `prefix`.
pub mod begins {
    /// Any text.
    pub fn any(_: &str) -> bool {
        true
    }

    /// The start of a dotted quad: up to four numbers to 255, without
    /// leading zeros, which Rust's parser refuses.
    pub fn ipv4(text: &str) -> bool {
        let parts: Vec<&str> = text.split('.').collect();
        parts.len() <= 4
            && parts.iter().enumerate().all(|(i, part)| {
                let last = i == parts.len() - 1;
                (part.is_empty() && last && (i > 0 || text.is_empty()))
                    || (part.len() <= 3
                        && part.bytes().all(|b| b.is_ascii_digit())
                        && !(part.len() > 1 && part.starts_with('0'))
                        && part.parse::<u16>().is_ok_and(|n| n <= 255))
            })
    }

    /// An address, then `/` and a prefix length to 32.
    pub fn ipv4_prefix(text: &str) -> bool {
        match text.split_once('/') {
            None => ipv4(text),
            Some((address, length)) => {
                address.split('.').count() == 4
                    && ipv4(address)
                    && !address.ends_with('.')
                    && length.len() <= 2
                    && length.bytes().all(|b| b.is_ascii_digit())
                    && (length.is_empty() || length.parse::<u8>().is_ok_and(|n| n <= 32))
            }
        }
    }

    /// `default`, or an address and prefix length.
    pub fn default_or_ipv4_prefix(text: &str) -> bool {
        "default".starts_with(text) || ipv4_prefix(text)
    }

    /// An address, or a domain.
    pub fn ipv4_or_domain(text: &str) -> bool {
        ipv4(text) || domain(text)
    }

    /// The start of one DNS label: letters, digits and hyphens, not first
    /// a hyphen, at most 63.
    pub fn label(text: &str) -> bool {
        text.len() <= 63
            && !text.starts_with('-')
            && text.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    }

    /// The start of labels joined by dots, at most 253 bytes.
    pub fn domain(text: &str) -> bool {
        let parts: Vec<&str> = text.split('.').collect();
        text.len() <= 253
            && !text.starts_with('.')
            && parts
                .iter()
                .enumerate()
                .all(|(i, part)| label(part) && (!part.is_empty() || i == parts.len() - 1))
    }

    /// Lowercase hexadecimal, at most `n` digits: the start of a SHA-256
    /// with 64.
    pub fn hex(text: &str, n: usize) -> bool {
        text.len() <= n && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    }

    /// The start of one of `words`.
    pub fn one_of(text: &str, words: &[&str]) -> bool {
        words.iter().any(|word| word.starts_with(text))
    }
}
