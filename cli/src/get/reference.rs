// SPDX-License-Identifier: MPL-2.0

//! The reference is a projection of the schemas the caller received.
//! A link can name a second type only when its own schema is also visible.

use super::{Address, Class, Record, in_scope, mode, schema_type, wrap, yours};
use config::yaml::Value;
use std::collections::BTreeMap;
use store::names;

type Catalog<'a> = BTreeMap<&'a str, (&'a Record, Value)>;

fn text<'a>(shape: &'a Value, key: &str) -> Option<&'a str> {
    shape.get(key)?.as_str()
}

/// Only the renderer chooses line breaks, indentation and text direction.
/// Keep the original bytes in the record.
fn clean(value: &str) -> String {
    let mut line = platform::screen::printable(value);
    line.retain(|c| !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'));
    line
}

fn plain(value: &str) -> String {
    clean(value)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Apply the same audience to text and YAML, including addresses embedded
/// in field help or nested inside lists. Never fetch a hidden dependency.
fn disclosed(value: &str, visible: &Catalog<'_>) -> bool {
    value
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '.')
        .all(|word| {
            let ty = names::described(word.trim_matches('.'));
            names::versioned(ty).is_none() || visible.contains_key(ty)
        })
}

fn help(out: &mut String, shape: &Value, indent: &str, visible: &Catalog<'_>) {
    if let Some(description) = text(shape, "description") {
        let description = plain(description);
        if !disclosed(&description, visible) {
            return;
        }
        for line in wrap(&description, 80 - indent.len()) {
            out.push_str(indent);
            out.push_str(&line);
            out.push('\n');
        }
    }
}

/// A map in a list has one schema for all its items. Use [] in its
/// children's paths so the manual doesn't have to invent a sample ID.
fn fields_in_map(out: &mut String, shape: &Value, parent: &str, visible: &Catalog<'_>) {
    let Some(Value::List(fields)) = shape.get("fields") else {
        return;
    };
    for field in fields {
        let Some(name) = text(field, "name") else {
            continue;
        };
        let mut path = format!("{parent}{}", plain(name));
        let mut item = field;
        while text(item, "type") == Some("list") {
            let Some(child) = item.get("items") else {
                break;
            };
            item = child;
            path.push_str("[]");
        }
        let mut notes = vec![plain(text(item, "type").unwrap_or("—"))];
        if let Some(format) = text(item, "format") {
            notes.push(plain(format));
        }
        if let (Some(min), Some(max)) = (text(item, "min"), text(item, "max")) {
            notes.push(format!("{} to {}", plain(min), plain(max)));
        }
        if let Some(Value::List(options)) = item.get("choices") {
            notes.push(
                options
                    .iter()
                    .filter_map(Value::as_str)
                    .map(plain)
                    .collect::<Vec<_>>()
                    .join(" | "),
            );
        }
        match text(field, "required") {
            Some("true") => notes.push("required".into()),
            Some("false") => notes.push("optional".into()),
            _ => {}
        }
        if text(item, "sensitive") == Some("true") {
            notes.push("sensitive".into());
        }
        if let Some(nature @ ("fact" | "measurement")) = text(field, "value") {
            notes.push(nature.into());
        }
        if let Some(unit) = text(field, "unit") {
            notes.push(plain(unit));
        }
        if let Some(source) = text(field, "rate-of") {
            notes.push(format!("rate of {}", plain(source)));
        }
        if let Some(meaning) = text(field, "meaning")
            && disclosed(meaning, visible)
        {
            notes.push(plain(meaning));
        }
        if let Some(policy) = store::described::comparison(field) {
            notes.push(format!("compare as {}", policy.definition().key.name));
        }
        out.push_str(&format!("    {path}  {}\n", notes.join(", ")));
        help(out, field, "      ", visible);
        fields_in_map(out, item, &format!("{path}."), visible);
    }
}

fn catalog(schemas: &[Record]) -> Catalog<'_> {
    schemas
        .iter()
        .filter_map(|r| {
            let ty = schema_type(r)?;
            let shape = store::Read::declaration(&r.spec)?;
            Some((ty, (r, shape)))
        })
        .collect()
}

fn project(value: &Value, visible: &Catalog<'_>) -> Option<Value> {
    match value {
        Value::Scalar(s) => {
            let clean = clean(s);
            disclosed(&clean, visible).then_some(Value::Scalar(clean))
        }
        Value::List(items) => Some(Value::List(
            items.iter().filter_map(|v| project(v, visible)).collect(),
        )),
        Value::Map(pairs) => Some(Value::Map(
            pairs
                .iter()
                .filter_map(|(k, v)| {
                    disclosed(k, visible).then_some(())?;
                    Some((k.clone(), project(v, visible)?))
                })
                .collect(),
        )),
    }
}

/// A document per concrete type, kept separate from an apply document.
/// No record payloads or login credentials take part in this projection.
pub(super) fn schema(
    schemas: &[Record],
    address: Option<&Address>,
    _held: Option<&[String]>,
) -> Result<String, String> {
    let visible = catalog(schemas);
    let mut documents = Vec::new();
    for (&ty, (_, shape)) in &visible {
        if in_scope(address, ty)
            && let Some(schema) = project(shape, &visible)
        {
            documents.push(config::yaml::render(&Value::Map(vec![
                ("type".to_owned(), Value::Scalar(ty.to_owned())),
                ("schema".to_owned(), schema),
            ])));
        }
    }
    if documents.is_empty() {
        return Err("no visible types match".into());
    }
    Ok(documents.join("---\n"))
}

pub(super) fn manual(
    schemas: &[Record],
    address: Option<&Address>,
    held: Option<&[String]>,
) -> Result<String, String> {
    let visible = catalog(schemas);
    let mut out = String::new();
    for (&ty, (record, shape)) in &visible {
        if !in_scope(address, ty) {
            continue;
        }
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(ty);
        out.push('\n');
        help(&mut out, shape, "  ", &visible);
        let class = Class::of(Some(&record.spec));
        out.push_str(&format!(
            "  Class  {}    Mode  {}    You  {}\n",
            plain(&class.to_string()),
            mode(&class),
            yours(held, ty, &class)
        ));
        let collection = store::Collection::new(record.key.namespace(), ty);
        if let Some(binding) = store::request::Binding::read(&collection, &record.spec)
            && visible.contains_key(binding.result.r#type.as_str())
        {
            out.push_str(&format!("  Result  {}\n", binding.result.r#type));
        }
        if let Some(target) = store::observation::target(ty, shape)
            && visible.contains_key(target)
        {
            out.push_str(&format!("  Observed by  {target}\n"));
        }
        if let Some(Value::List(items)) = shape.get("fields")
            && !items.is_empty()
        {
            out.push_str("  Fields\n");
            fields_in_map(&mut out, shape, "", &visible);
        }
    }
    if out.is_empty() {
        return Err("no visible types match".into());
    }
    Ok(out)
}
