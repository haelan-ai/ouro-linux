// SPDX-License-Identifier: MPL-2.0

//! Expressions: config values that read the node's observed state.
//!
//! A value can hold `${<type>[/<id>]#<field>}`, written the way the store
//! writes everything else: the full type, which must be observed state
//! according to its published schema, `/` and the ID, then `#` and the field. It stands for that
//! field's value:
//!
//! ```yaml
//! spec:
//!   hostname: node-${storage.Disk.v1.state/vda#serial}
//! ```
//!
//! That's all the language has: references, and the text around them. No
//! loops, no conditions, nothing that writes. `$${` is a literal `${`. An
//! ID can hold `/` and `.`, but never `#` or `}`, so a reference reads
//! unambiguously. `spec.name` can't hold one: it is the document's ID.
//!
//! The document of record keeps its expressions; expanding it gives the
//! document plugins see. Values stay live: the `expand` controller expands
//! documents again whenever what they read changes, into
//! `<namespace>.Expanded.v1/<document id>`.

use crate::{Document, schema::Check, yaml::Value};

/// One reference, such as `storage.Disk.v1.state/vda#serial`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    /// The type: `storage.Disk.v1.state`.
    pub r#type: String,
    pub id: String,
    pub field: String,
}

impl Reference {
    fn key(&self) -> store::Key {
        store::Key::of(&self.r#type, &self.id)
    }

    /// The namespace: the complete prefix before the kind.
    pub fn namespace(&self) -> &str {
        store::names::namespace(&self.r#type)
    }
}

/// A field of an observed record, `<type>[/<id>]#<field>`, such as
/// `storage.Disk.v1.state/vda#size`: written plainly, never as an
/// expression, for a program that reads it itself from what the node
/// holds. A schema names it as the format `record-field`.
pub const RECORD: Check = Check {
    format: "record-field",
    check: |text| record_with(text, store::links::is_type).map(drop),
    prefix: |text| !text.contains('$'),
};

/// Parse a wait using the caller's catalog of observable types.
pub fn record_with(text: &str, observed: impl Fn(&str) -> bool) -> Result<Reference, String> {
    let r = parse_wait(text)?;
    if !store::links::is_type(&r.r#type) || !observed(&r.r#type) {
        return Err(format!("{} isn't an available observation", r.r#type));
    }
    Ok(r)
}

fn parse_wait(text: &str) -> Result<Reference, String> {
    if text.contains('$') {
        return Err(format!(
            "{text} is an expression: a wait names its record's field plainly, `<type>[/<id>]#<field>`"
        ));
    }
    let Some(store::links::Address::Record {
        key,
        field: Some(field),
    }) = store::links::reference(text)
    else {
        return Err(format!(
            "{text} is not a record's field, `<type>[/<id>]#<field>`"
        ));
    };
    Ok(Reference {
        r#type: key.r#type.clone(),
        id: key.id,
        field,
    })
}

/// The same refusal covers a missing type and a type the caller cannot see.
pub fn readable(store: &store::Store, ty: &str, grants: Option<&[String]>) -> bool {
    store::links::is_type(ty)
        && store.observes(&store::Collection::of(ty))
        && grants.is_none_or(|g| pki::may(g, 'r', ty, pki::Class::State))
}

/// Whether `value` holds an expression anywhere.
pub fn has_expressions(value: &Value) -> bool {
    match value {
        Value::Scalar(text) => {
            !pieces(text).is_ok_and(|parts| parts.iter().all(|p| matches!(p, Piece::Text(_))))
        }
        Value::Map(entries) => entries.iter().any(|(_, v)| has_expressions(v)),
        Value::List(items) => items.iter().any(has_expressions),
    }
}

/// Every reference `document` makes, or what's wrong with one.
pub fn document_references(document: &Document) -> Result<Vec<Reference>, String> {
    let mut found = Vec::new();
    walk(&document.spec, "spec", &mut |text, path| {
        if path == "spec.name" && text.contains("${") {
            return Err("spec.name: the name can't hold an expression".to_owned());
        }
        found.extend(parsed(text).map_err(|why| format!("{path}: {why}"))?);
        Ok(text.to_owned())
    })?;
    Ok(found)
}

/// Check every input before asking for a single value. The live catalog
/// and the value lookup must describe the same snapshot.
pub fn expand_with(
    document: &Document,
    observed: impl Fn(&str) -> bool,
    lookup: &mut impl FnMut(&Reference) -> Option<Option<String>>,
) -> Result<Document, String> {
    for reference in document_references(document)? {
        if !observed(&reference.r#type) {
            return Err(format!(
                "{} is unavailable, only observed state can be read",
                reference.r#type
            ));
        }
    }
    let spec = walk(&document.spec, "spec", &mut |text, path| {
        substitute(text, lookup).map_err(|why| format!("{path}: {why}"))
    })?;
    Ok(Document {
        spec,
        ..document.clone()
    })
}

/// The value of `field` in a record's spec, its YAML.
pub fn field(spec: &[u8], field: &str) -> Option<String> {
    store::Read::of(spec).get(field).map(str::to_owned)
}

/// Copies `value`, passing every scalar, with its path, through `edit`.
fn walk(
    value: &Value,
    path: &str,
    edit: &mut impl FnMut(&str, &str) -> Result<String, String>,
) -> Result<Value, String> {
    Ok(match value {
        Value::Scalar(text) => Value::Scalar(edit(text, path)?),
        Value::Map(entries) => Value::Map(
            entries
                .iter()
                .map(|(key, v)| Ok((key.clone(), walk(v, &format!("{path}.{key}"), edit)?)))
                .collect::<Result<_, String>>()?,
        ),
        Value::List(items) => Value::List(
            items
                .iter()
                .enumerate()
                .map(|(at, v)| walk(v, &format!("{path}[{at}]"), edit))
                .collect::<Result<_, String>>()?,
        ),
    })
}

/// A part of a value: literal text, or a reference.
enum Piece {
    Text(String),
    Reference(Reference),
}

fn pieces(text: &str) -> Result<Vec<Piece>, String> {
    let mut pieces = Vec::new();
    let mut literal = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('$') {
        literal.push_str(&rest[..at]);
        rest = &rest[at..];
        if let Some(after) = rest.strip_prefix("$${") {
            literal.push_str("${");
            rest = after;
        } else if let Some(after) = rest.strip_prefix("${") {
            let end = after.find('}').ok_or("`${` is never closed with `}`")?;
            if !literal.is_empty() {
                pieces.push(Piece::Text(std::mem::take(&mut literal)));
            }
            pieces.push(Piece::Reference(reference(&after[..end])?));
            rest = &after[end + 1..];
        } else {
            literal.push('$');
            rest = &rest[1..];
        }
    }
    literal.push_str(rest);
    if !literal.is_empty() {
        pieces.push(Piece::Text(literal));
    }
    Ok(pieces)
}

/// The references `text` holds, `${<type>[/<id>]#<field>}` each.
pub fn references(text: &str, observed: impl Fn(&str) -> bool) -> Result<Vec<Reference>, String> {
    let found = parsed(text)?;
    for reference in &found {
        if !observed(&reference.r#type) {
            return Err(format!(
                "`${{{}}}` reads {}, but only observed state can be read",
                reference.key().field(&reference.field),
                reference.r#type
            ));
        }
    }
    Ok(found)
}

fn parsed(text: &str) -> Result<Vec<Reference>, String> {
    Ok(pieces(text)?
        .into_iter()
        .filter_map(|piece| match piece {
            Piece::Reference(reference) => Some(reference),
            Piece::Text(_) => None,
        })
        .collect())
}

/// Reads `<type>[/<id>]#<field>`.
fn reference(text: &str) -> Result<Reference, String> {
    let Some(store::links::Address::Record {
        key,
        field: Some(field),
    }) = store::links::reference(text)
    else {
        return Err(format!("`${{{text}}}` is not `${{<type>[/<id>]#<field>}}`"));
    };
    let (r#type, id) = (key.r#type.clone(), key.id);
    Ok(Reference { r#type, id, field })
}

fn substitute(
    text: &str,
    lookup: &mut impl FnMut(&Reference) -> Option<Option<String>>,
) -> Result<String, String> {
    let mut out = String::new();
    for piece in pieces(text)? {
        match piece {
            Piece::Text(text) => out.push_str(&text),
            Piece::Reference(reference) => match lookup(&reference) {
                // Every read masks a sensitive value, and one is never
                // carried into another field, where it would be shown.
                Some(Some(value)) if value == crate::schema::MASK => {
                    return Err(format!(
                        "{} is sensitive: a sensitive value can't be read into another",
                        reference.key().field(&reference.field)
                    ));
                }
                Some(Some(value)) => out.push_str(&value),
                Some(None) => {
                    return Err(format!("{} has no {}", reference.key(), reference.field));
                }
                None => {
                    return Err(format!("{} is not there", reference.key()));
                }
            },
        }
    }
    Ok(out)
}

#[cfg(test)]
mod addresses {
    /// What an expression's reference reads as, pinned: each text and the
    /// type, ID and field it gives, or the refusal.
    #[test]
    fn a_reference_reads_as_it_did() {
        let read = |text: &str| {
            let catalog = [
                "storage.Disk.v1.state",
                "network.Address.v1.state",
                "n.T.v1.state",
            ];
            super::references(text, |ty| catalog.contains(&ty)).map(|found| {
                found
                    .into_iter()
                    .map(|r| format!("{} {} {}", r.r#type, r.id, r.field))
                    .collect::<Vec<_>>()
            })
        };
        let took = |text: &str, read_as: &str| {
            assert_eq!(read(text), Ok(vec![read_as.to_owned()]), "{text}");
        };
        took(
            "${storage.Disk.v1.state/vda#size}",
            "storage.Disk.v1.state vda size",
        );
        took(
            "${network.Address.v1.state/eth0:10.0.2.15/24#address}",
            "network.Address.v1.state eth0:10.0.2.15/24 address",
        );
        took("${n.T.v1.state#x}", "n.T.v1.state default x");
        assert_eq!(read("$${n.T.v1.state/x#y}"), Ok(Vec::new()));
        assert_eq!(
            super::substitute("${n.T.v1.state#x}", &mut |_| None).unwrap_err(),
            "n.T.v1.state is not there"
        );
        let shape = |text: &str| format!("`${{{text}}}` is not `${{<type>[/<id>]#<field>}}`");
        for (text, inner) in [
            ("${n.T.v1.state/x}", "n.T.v1.state/x"),
            ("${a.state/x#y}", "a.state/x#y"),
            ("${n.T.v1.state/x#a/b}", "n.T.v1.state/x#a/b"),
            ("${n.T.v1.state/x#y#z}", "n.T.v1.state/x#y#z"),
            ("${/x#y}", "/x#y"),
            ("${n.T.v1.state/#y}", "n.T.v1.state/#y"),
            ("${n.T.v1.state/x#}", "n.T.v1.state/x#"),
        ] {
            assert_eq!(read(text), Err(shape(inner)), "{text}");
        }
        assert_eq!(
            read("${n.T.v1/x#y}"),
            Err("`${n.T.v1/x#y}` reads n.T.v1, but only observed state can be read".to_owned())
        );
    }
}
