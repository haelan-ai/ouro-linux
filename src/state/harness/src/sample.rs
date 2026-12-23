// SPDX-License-Identifier: MPL-2.0

//! Values drawn from a schema, and sets of documents for an owner.
//!
//! Most values fit their schema, so documents get past the schema to the
//! rules and the model; with `wrong`, some don't, at every place a schema
//! can be broken: a missing required field, an unknown one, a value out of
//! range or in the wrong format. Some values are expressions.

use config::{
    Document, ONLY,
    schema::Shape,
    yaml::{self, Value},
};

use crate::{property::Case, rng::Rng};

/// What values are drawn from.
#[derive(Clone)]
pub struct Pool {
    /// Text a value may be. Those a format accepts are its valid values.
    pub scalars: Vec<String>,
    /// What a document may be named.
    pub names: Vec<String>,
    /// Expressions a value may hold, such as
    /// `${storage.Disk.v1.state/vda#serial}`.
    pub references: Vec<String>,
}

/// Text that comes up in config, and its edges, for any namespace.
const SCALARS: &[&str] = &[
    "",
    "true",
    "false",
    "yes",
    "0",
    "1",
    "-1",
    "68",
    "1500",
    "65535",
    "65536",
    "9223372036854775808",
    "eth0",
    "eth1",
    "lo",
    "default",
    "node1",
    "node-1",
    "-node",
    "10.0.2.15",
    "10.0.2.2",
    "10.0.2.3",
    "10.0.2.99/24",
    "10.0.2.0/24",
    "0.0.0.0/0",
    "192.168.1.5/24",
    "192.168.1.1",
    "10.0.2.15/33",
    "256.1.1.1",
    "time.cloudflare.com",
    "lan.test",
    "a..b",
    "é",
    " leading",
    "a: b",
    "x #y",
    "${",
    "$${literal}",
];

const NAMES: &[&str] = &["eth0", "eth1", "lo", "a", "b"];

impl Default for Pool {
    fn default() -> Self {
        let own = |list: &[&str]| list.iter().map(|s| (*s).to_owned()).collect();
        let mut scalars: Vec<String> = own(SCALARS);
        scalars.push("x".repeat(64));
        Self {
            scalars,
            names: own(NAMES),
            references: Vec::new(),
        }
    }
}

impl Pool {
    /// The pool with `scalars` added.
    pub fn with(mut self, scalars: &[&str]) -> Self {
        self.scalars.extend(scalars.iter().map(|s| (*s).to_owned()));
        self
    }

    /// The pool with these names, in place of its own.
    pub fn names(mut self, names: &[&str]) -> Self {
        self.names = names.iter().map(|s| (*s).to_owned()).collect();
        self
    }

    /// The pool with `references` added.
    pub fn references(mut self, references: impl IntoIterator<Item = String>) -> Self {
        self.references.extend(references);
        self
    }

    /// Any scalar, valid for its place or not.
    fn any(&self, rng: &mut Rng) -> String {
        rng.pick(&self.scalars).clone()
    }

    /// An expression, alone or inside text, if there are any.
    fn expression(&self, rng: &mut Rng) -> Option<String> {
        if self.references.is_empty() {
            return None;
        }
        let reference = rng.pick(&self.references).clone();
        Some(if rng.one_in(3) {
            format!("node-{reference}")
        } else {
            reference
        })
    }
}

/// A value of `shape`; with `wrong`, sometimes one that breaks it.
pub fn value(rng: &mut Rng, shape: &Shape, pool: &Pool, wrong: bool) -> Value {
    let scalar = |text: String| Value::Scalar(text);
    if let Shape::Text | Shape::Bool | Shape::Integer { .. } | Shape::Check(_) = shape {
        if wrong && rng.one_in(8) {
            return scalar(pool.any(rng));
        }
        if rng.one_in(6)
            && let Some(expression) = pool.expression(rng)
        {
            return scalar(expression);
        }
    }
    match shape {
        // Text often names another document, as an address names its link.
        Shape::Text if rng.one_in(2) => scalar(rng.pick(&pool.names).clone()),
        Shape::Text => scalar(pool.any(rng)),
        Shape::Sensitive => scalar(format!("{:x}", rng.number())),
        Shape::Bool => scalar(rng.pick(&["true", "false"]).to_string()),
        Shape::Integer { min, max } => {
            let edges = [*min, *max, min.saturating_add(1), max.saturating_sub(1)];
            let n = if rng.one_in(2) {
                *rng.pick(&edges)
            } else {
                let span = max.saturating_sub(*min).max(1) as u64;
                min.saturating_add((rng.number() % span) as i64)
            };
            if wrong && rng.one_in(6) {
                let outside = [min.saturating_sub(1), max.saturating_add(1)];
                return scalar(rng.pick(&outside).to_string());
            }
            scalar(n.to_string())
        }
        // Sometimes, when wrong is wanted, something not among them.
        Shape::Choice(_) if wrong && rng.one_in(6) => scalar(pool.any(rng)),
        Shape::Choice(choices) => scalar((*rng.pick(choices)).to_owned()),
        Shape::Check(check) => {
            let valid: Vec<&String> = pool
                .scalars
                .iter()
                .filter(|s| (check.check)(s).is_ok())
                .collect();
            if valid.is_empty() {
                scalar(pool.any(rng))
            } else {
                scalar((*rng.pick(&valid)).clone())
            }
        }
        Shape::List(item) => {
            // At least one: YAML block style has no way to write an empty
            // list, and `key:` with nothing is an unset field.
            // Nor an item with nothing set: a list item is a value.
            let items = (0..=rng.below(3))
                .map(|_| value(rng, item, pool, wrong))
                .filter(|item| *item != Value::Map(Vec::new()))
                .collect();
            Value::List(items)
        }
        Shape::Map(fields) => {
            let mut entries = Vec::new();
            for field in *fields {
                let skip = if field.required {
                    wrong && rng.one_in(12)
                } else {
                    rng.one_in(2)
                };
                if skip {
                    continue;
                }
                let value = if field.name == "name" {
                    scalar(rng.pick(&pool.names).clone())
                } else {
                    value(rng, &field.shape, pool, wrong)
                };
                // An optional field whose value, written down, would read
                // as unset (an empty map or list is `key:` with nothing
                // after it) is drawn unset: its text can't say otherwise.
                if !field.required && reads_as_unset(&value) {
                    continue;
                }
                entries.push((field.name.to_owned(), value));
            }
            if wrong && rng.one_in(20) {
                entries.push(("color".to_owned(), scalar("red".to_owned())));
            }
            Value::Map(entries)
        }
    }
}

/// Whether `value`, written as a field's value, reads back as the field
/// unset: an empty map or list, which block YAML writes as `key:` alone.
fn reads_as_unset(value: &Value) -> bool {
    matches!(value, Value::Map(entries) if entries.is_empty())
        || matches!(value, Value::List(items) if items.is_empty())
}

/// A document of `type`, such as `network.Link.v1.configuration`, with `spec`.
pub fn document(r#type: &str, spec: Value) -> Document {
    let (namespace, tail) = store::names::split(r#type);
    let mut parts = tail.split('.');
    let (kind, version) = (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
    );
    let name = spec.get("name").and_then(Value::as_str).map(str::to_owned);
    Document {
        namespace: namespace.to_owned(),
        kind: kind.to_owned(),
        version: version.to_owned(),
        facet: parts.next().map(str::to_owned),
        name,
        spec,
        delete: false,
    }
}

/// A namespace's config: its documents, as one apply sends them.
#[derive(Clone, Debug, PartialEq)]
pub struct Documents(pub Vec<Document>);

/// Up to `most` documents of an owner's `kinds`, no two with one ID.
pub fn documents(
    rng: &mut Rng,
    kinds: &[(&str, &Shape)],
    pool: &Pool,
    most: usize,
    wrong: bool,
) -> Documents {
    let mut documents: Vec<Document> = Vec::new();
    for _ in 0..rng.below(most + 1) {
        let (r#type, shape) = rng.pick(kinds);
        let made = document(r#type, value(rng, shape, pool, wrong));
        if !documents.iter().any(|d| d.id() == made.id()) {
            documents.push(made);
        }
    }
    Documents(documents)
}

impl Documents {
    /// The documents as one text, as a client applies them.
    pub fn text(&self) -> String {
        self.0
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("---\n")
    }
}

impl Case for Documents {
    /// One document fewer, or one field fewer, or one list item fewer.
    fn shrink(&self) -> Vec<Self> {
        let mut smaller = Vec::new();
        for at in 0..self.0.len() {
            let mut fewer = self.0.clone();
            fewer.remove(at);
            smaller.push(Documents(fewer));
        }
        for (at, document) in self.0.iter().enumerate() {
            for spec in simpler(&document.spec) {
                let mut changed = self.0.clone();
                changed[at] = Document {
                    spec,
                    ..document.clone()
                };
                smaller.push(Documents(changed));
            }
        }
        smaller
    }

    fn show(&self) -> String {
        if self.0.is_empty() {
            return "(no documents)".to_owned();
        }
        self.text()
    }
}

/// `value` a step simpler: a field or list item fewer, at any depth. A
/// spec's `name` stays, since it is the document's ID.
fn simpler(value: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    match value {
        Value::Scalar(_) => {}
        Value::Map(entries) => {
            for (at, (key, inner)) in entries.iter().enumerate() {
                if key != "name" {
                    let mut fewer = entries.clone();
                    fewer.remove(at);
                    out.push(Value::Map(fewer));
                }
                for simpler in simpler(inner) {
                    let mut changed = entries.clone();
                    changed[at].1 = simpler;
                    out.push(Value::Map(changed));
                }
            }
        }
        Value::List(items) => {
            for (at, inner) in items.iter().enumerate() {
                // Never empty: an empty list can't be written.
                if items.len() > 1 {
                    let mut fewer = items.clone();
                    fewer.remove(at);
                    out.push(Value::List(fewer));
                }
                for simpler in simpler(inner) {
                    let mut changed = items.clone();
                    changed[at] = simpler;
                    out.push(Value::List(changed));
                }
            }
        }
    }
    out
}

/// The record ID a document is written as: its name, or [`ONLY`].
pub fn id(document: &Document) -> &str {
    document.name.as_deref().unwrap_or(ONLY)
}

/// `value` as YAML, for showing a spec.
pub fn show(value: &Value) -> String {
    yaml::render(value)
}
