// SPDX-License-Identifier: MPL-2.0

//! The store's gate for rule 1: a type is claimed only with a schema that
//! describes it and every field it holds, and a record names only fields
//! its type's schema describes. Checked here, at the store, for every
//! writer, so a part written anywhere is held to it, not only the parts
//! whose build checks their `Described`.
//!
//! A type described with no fields holds text that isn't fields, such as
//! the history's trees and blobs, and its records aren't checked. A record's
//! fields end at its first `=== ` line: what follows are sections, such as
//! an apply's documents. `source`, every record's cause, is every type's.

use protocol::foundation::{Comparison, standard};
use std::collections::BTreeSet;

/// Where a word may stand in a schema document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// The top of a type's schema (state, secret, intent, or series).
    Top,
    /// The top of a namespace's schema (`class: namespace`).
    Namespace,
    /// An item of a type's top-level `fields` list alone (read only at depth 1).
    TopField,
    /// An item of `fields` at any depth (top-level, inside a map, or inside `items`).
    Field,
    /// A shape inside a list's `items`, at any depth (`items` under `items` too).
    Item,
    /// An item of a namespace's `conditions` list.
    Condition,
}

impl Place {
    /// How this place names itself in a refusal.
    const fn label(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Namespace => "a namespace",
            Self::TopField => "a top-level field",
            Self::Field => "a field",
            Self::Item => "items",
            Self::Condition => "a condition",
        }
    }
}

/// Who writes a word into a schema.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Writer {
    /// Written by a part in the schema text it hands the store.
    Part,
    /// Written by the store itself from the call made, never by a part.
    Store,
}

/// What values a schema word accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Values {
    /// Non-empty text.
    Text,
    /// One of a closed set of literal texts.
    OneOf(&'static [&'static str]),
    /// A whole number (`i64`).
    Integer,
    /// A non-negative whole number of seconds (`u64`).
    Seconds,
    /// A non-empty list of text scalars.
    Texts,
    /// A list of field maps (`fields`).
    Fields,
    /// A list of condition maps (`conditions`).
    Conditions,
    /// A shape map (`items`).
    Shape,
    /// The name of another top-level field of the same schema (`progress`).
    FieldRef,
    /// `record`, `document`, `condition`, or a type's name (`link`).
    Link,
    /// `yes`, or `stand-in <kind>` (`shareable`).
    Shareable,
}

/// What class of type schema the gate is checking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A state type (or its generated series schema).
    State,
    /// A secret type.
    Secret,
    /// An intent with a lifetime.
    Ask,
    /// A config kind (an intent with no lifetime).
    Config,
}

/// One word a schema may hold: its name, where it may stand, who writes
/// it, what values it takes, and what it means. Built `const`: a row
/// without a name, a place, or a description fails the build (rule 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Word {
    pub name: &'static str,
    pub places: &'static [Place],
    pub writer: Writer,
    pub values: Values,
    pub description: &'static str,
    /// Whether it says only how a client shows a record. What the record
    /// means and how the node treats it never depend on such a word.
    pub display: bool,
}

impl Word {
    pub const fn new(
        name: &'static str,
        places: &'static [Place],
        writer: Writer,
        values: Values,
        description: &'static str,
    ) -> Self {
        if is_blank(name) || places.is_empty() || is_blank(description) {
            panic!("each schema word names itself, where it stands, and what it means");
        }
        Self {
            name,
            places,
            writer,
            values,
            description,
            display: false,
        }
    }

    /// The same word, saying only how a client shows a record.
    const fn display(self) -> Self {
        Self {
            display: true,
            ..self
        }
    }
}

/// Whether `text` is empty or ASCII whitespace only, in a `const`.
const fn is_blank(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        if !bytes[at].is_ascii_whitespace() {
            return false;
        }
        at += 1;
    }
    true
}

/// The closed, described vocabulary of every word a schema may hold.
/// Nothing outside this table is admitted at the gate.
pub const WORDS: &[Word] = &[
    // Store-written top-level words (and a namespace's conditions).
    Word::new(
        "class",
        &[Place::Top, Place::Namespace],
        Writer::Store,
        Values::OneOf(&["state", "secret", "intent", "namespace"]),
        "a schema's class: state observed on the node, a secret fetched once, an intent applied through config, or a namespace's own schema",
    ),
    Word::new(
        "lifetime",
        &[Place::Top],
        Writer::Store,
        Values::Seconds,
        "how many seconds the store keeps an intent with a lifetime and its answer before expiring both",
    ),
    Word::new(
        "mark",
        &[Place::Top],
        Writer::Store,
        Values::OneOf(&["no"]),
        "mark: no leaves a state type out of known-good marks because it changes continuously or repeats history",
    ),
    Word::new(
        "persist",
        &[Place::Top],
        Writer::Store,
        Values::OneOf(&["yes"]),
        "persist: yes keeps a state type's records in history across reboots and past their writer",
    ),
    Word::new(
        "holding",
        &[Place::Top],
        Writer::Store,
        Values::OneOf(&["yes"]),
        "holding: yes says each record names a file by SHA-256 served on its namespace's holder socket",
    ),
    Word::new(
        "conditions",
        &[Place::Namespace],
        Writer::Store,
        Values::Conditions,
        "the conditions declared in this namespace, including the store's own described and satisfied",
    ),
    // Part-written top-level words (and shared structural words).
    Word::new(
        "description",
        &[Place::Top, Place::Namespace, Place::Field, Place::Condition],
        Writer::Part,
        Values::Text,
        "what the type, namespace, field, or condition is, in a line",
    ),
    Word::new(
        "type",
        &[Place::Top],
        Writer::Part,
        Values::OneOf(&["map"]),
        "a type's record spec is a mapping of named fields",
    ),
    Word::new(
        "type",
        &[Place::Field, Place::Item],
        Writer::Part,
        Values::OneOf(&["text", "bool", "integer", "list", "map"]),
        "the kind of value a field or list item holds",
    ),
    Word::new(
        "fields",
        &[Place::Top, Place::Field, Place::Item],
        Writer::Part,
        Values::Fields,
        "the named fields of a type, a map field, or a list of maps",
    ),
    Word::new(
        "line",
        &[Place::Top],
        Writer::Part,
        Values::Text,
        "the label on the console's Node tab under which each record of this type appears on a line",
    )
    .display(),
    Word::new(
        "tab",
        &[Place::Top],
        Writer::Part,
        Values::Text,
        "the name of the console tab on which this type's records appear as rows of a table",
    )
    .display(),
    Word::new(
        "label",
        &[Place::Top, Place::TopField],
        Writer::Part,
        Values::Text,
        "the words a client shows for one of this type's records or for this field, in place of its name; on a yes-or-no field, what a yes says",
    )
    .display(),
    Word::new(
        "permanent",
        &[Place::Top],
        Writer::Part,
        Values::OneOf(&["yes"]),
        "permanent: yes on a config kind forbids changing or deleting its documents once applied",
    ),
    Word::new(
        "library",
        &[Place::Top],
        Writer::Part,
        Values::OneOf(&["yes"]),
        "this collection publishes immutable, versioned definitions for other schemas",
    ),
    Word::new(
        "reference",
        &[Place::Top],
        Writer::Part,
        Values::OneOf(&["no"]),
        "reference: no excludes this record from observations that feed expressions, waits and node selectors",
    ),
    Word::new(
        "prerequisite",
        &[Place::Top],
        Writer::Store,
        Values::OneOf(&["yes"]),
        "the signed declaration gives this collection a role in deciding whether installation may proceed",
    ),
    Word::new(
        "observed-by",
        &[Place::Top],
        Writer::Part,
        Values::Text,
        "the exact state type reporting on this configuration, with one or more independent observation IDs",
    ),
    Word::new(
        "result",
        &[Place::Top],
        Writer::Part,
        Values::Text,
        "the versioned type carrying progress and the result under the request ID, written by the same writer",
    ),
    Word::new(
        "chat",
        &[Place::Top],
        Writer::Part,
        Values::OneOf(&["yes"]),
        "chat: yes on an intent with a lifetime says a person can talk through it: it carries text and conversation, and its answer carries reply",
    ),
    Word::new(
        "history",
        &[Place::Top],
        Writer::Part,
        Values::OneOf(&["entry", "proposal"]),
        "keep an individual change for this persisted record, with proposal also allowing signed changes to cite it",
    ),
    Word::new(
        "predecessors",
        &[Place::Top],
        Writer::Part,
        Values::Text,
        "space-separated SHA-256 digests of earlier persisted declarations this writer can read without converting their records",
    ),
    Word::new(
        "retention",
        &[Place::Top],
        Writer::Part,
        Values::OneOf(&["0", "1", "2", "3"]),
        "priority when the persisted snapshot fills, from 0 discarded first to 3 kept longest by default",
    ),
    Word::new(
        "discard-first",
        &[Place::TopField],
        Writer::Part,
        Values::Text,
        "discard records with this field value first among records at the same retention priority",
    ),
    // Field, item, and condition words.
    Word::new(
        "name",
        &[Place::Field, Place::Condition],
        Writer::Part,
        Values::Text,
        "the field's or condition's name",
    ),
    Word::new(
        "required",
        &[Place::Field],
        Writer::Part,
        Values::OneOf(&["true", "false"]),
        "whether a field must be set in a record or config document",
    ),
    Word::new(
        "sensitive",
        &[Place::Field, Place::Item],
        Writer::Part,
        Values::OneOf(&["true"]),
        "sensitive: true masks the field's value on every read except its owner's explicit sensitive read",
    ),
    Word::new(
        "format",
        &[Place::Field, Place::Item],
        Writer::Part,
        Values::Text,
        "a named text format check, such as ipv4, hostname, or domain",
    ),
    Word::new(
        "min",
        &[Place::Field, Place::Item],
        Writer::Part,
        Values::Integer,
        "the lowest whole number allowed for an integer field or item",
    ),
    Word::new(
        "max",
        &[Place::Field, Place::Item],
        Writer::Part,
        Values::Integer,
        "the highest whole number allowed for an integer field or item",
    ),
    Word::new(
        "choices",
        &[Place::Field, Place::Item],
        Writer::Part,
        Values::Texts,
        "the closed list of text values allowed for a text field or item",
    ),
    Word::new(
        "items",
        &[Place::Field, Place::Item],
        Writer::Part,
        Values::Shape,
        "the shape of each item in a list field or nested list",
    ),
    Word::new(
        "value",
        &[Place::TopField],
        Writer::Part,
        Values::OneOf(&[standard::FACT.key.name, standard::READING.key.name]),
        "whether the field describes an attribute or a measured quantity",
    ),
    Word::new(
        "meaning",
        &[Place::TopField],
        Writer::Part,
        Values::Text,
        "the versioned definition that refines this field's fact or measurement",
    ),
    Word::new(
        "compare",
        &[Place::TopField],
        Writer::Part,
        Values::OneOf(&[standard::CHANGE.key.name, standard::SAMPLE.key.name]),
        "change counts a difference in history and baseline comparisons, sample accompanies the next change",
    ),
    Word::new(
        "rate-of",
        &[Place::TopField],
        Writer::Part,
        Values::Text,
        "the counter on this observation whose change per second this field measures",
    ),
    Word::new(
        "unit-definition",
        &[Place::TopField],
        Writer::Part,
        Values::Text,
        "the versioned definition of the unit for this measurement",
    ),
    Word::new(
        "unit",
        &[Place::Field],
        Writer::Part,
        Values::Text,
        "the unit of a numeric field's values, such as bytes, s, or unix-seconds",
    ),
    Word::new(
        crate::links::MARK,
        &[Place::Field],
        Writer::Part,
        Values::Link,
        "marks a scalar or list of scalars as holding record, document, condition or typed record addresses",
    ),
    Word::new(
        crate::links::RELATION,
        &[Place::Field],
        Writer::Part,
        Values::OneOf(&["member", "cause", "change"]),
        "what a link means to its publisher, independently of any permissions",
    ),
    Word::new(
        crate::links::GRANTS,
        &[Place::Field],
        Writer::Part,
        Values::OneOf(&["x"]),
        "grants: x on a config kind's field names intents a delegate acting for the document may run",
    ),
    Word::new(
        "shown",
        &[Place::TopField],
        Writer::Part,
        Values::OneOf(&["yes"]),
        "shown: yes displays this top-level field on the console's line or table",
    )
    .display(),
    Word::new(
        crate::telemetry::CONFIRMS,
        &[Place::TopField],
        Writer::Part,
        Values::Text,
        "the exact value that confirms a condition citing this field on a completed observation of the source revision",
    ),
    Word::new(
        "good",
        &[Place::TopField],
        Writer::Part,
        Values::Text,
        "comma-separated values (or *) the console marks good on this top-level field",
    )
    .display(),
    Word::new(
        "bad",
        &[Place::TopField],
        Writer::Part,
        Values::Text,
        "comma-separated values (or *) the console marks bad on this top-level field",
    )
    .display(),
    Word::new(
        "progress",
        &[Place::TopField],
        Writer::Part,
        Values::FieldRef,
        "names another top-level field of the same schema this field counts up toward",
    )
    .display(),
    Word::new(
        "shareable",
        &[Place::TopField],
        Writer::Part,
        Values::Shareable,
        "whether an anonymized export may carry this field: yes as-is, or stand-in <kind> replaced",
    ),
];

/// Whether `a` and `b` are identical strings, in a `const`.
const fn same_str(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut at = 0;
    while at < a.len() {
        if a[at] != b[at] {
            return false;
        }
        at += 1;
    }
    true
}

/// Whether two places are the same, in a `const`.
const fn same_place(a: Place, b: Place) -> bool {
    matches!(
        (a, b),
        (Place::Top, Place::Top)
            | (Place::Namespace, Place::Namespace)
            | (Place::TopField, Place::TopField)
            | (Place::Field, Place::Field)
            | (Place::Item, Place::Item)
            | (Place::Condition, Place::Condition)
    )
}

// No `(word, place)` pair appears twice in `WORDS`.
const _: () = {
    let mut i = 0;
    while i < WORDS.len() {
        let mut j = i + 1;
        while j < WORDS.len() {
            if same_str(WORDS[i].name, WORDS[j].name) {
                let mut pi = 0;
                while pi < WORDS[i].places.len() {
                    let mut pj = 0;
                    while pj < WORDS[j].places.len() {
                        if same_place(WORDS[i].places[pi], WORDS[j].places[pj]) {
                            panic!("each schema word appears once per place");
                        }
                        pj += 1;
                    }
                    pi += 1;
                }
            }
            j += 1;
        }
        i += 1;
    }
};

/// Whether a word whose allowed places are `allowed` may stand at `place`:
/// a top-level field accepts both `TopField` and `Field` words.
fn fits_place(allowed: &[Place], place: Place) -> bool {
    allowed
        .iter()
        .any(|&p| p == place || (place == Place::TopField && p == Place::Field))
}

/// The row in [`WORDS`] for `key` at `place`, if any.
pub fn word_at(key: &str, place: Place) -> Option<&'static Word> {
    WORDS
        .iter()
        .find(|word| word.name == key && fits_place(word.places, place))
}

/// The fields `schema` describes, the part-authored text handed to the
/// store (without store-written words such as `class` or `persist`), if it
/// describes the type and every field and uses only words and values
/// [`WORDS`] allows at each place; else what is wrong.
pub fn fields(schema: &str) -> Result<BTreeSet<String>, String> {
    walk(schema, false, None)
}

/// As [`fields`], for a part-authored schema of a known [`Kind`]: refuses
/// words restricted to another class (such as `permanent` or `grants` on a
/// state, secret, or lifetime intent).
pub fn check(schema: &str, kind: Kind) -> Result<BTreeSet<String>, String> {
    walk(schema, false, Some(kind))
}

/// Checks a store-published schema (state, secret, intent, series, or
/// namespace): requires a valid `class`, allows store-written words valid
/// for that class, and checks every word, place, value, and `progress`
/// reference in one walk.
pub fn published(schema: &str) -> Result<BTreeSet<String>, String> {
    walk(schema, true, None)
}

/// The one walker for part-authored and store-published schemas alike.
fn walk(schema: &str, allow_store: bool, kind: Option<Kind>) -> Result<BTreeSet<String>, String> {
    let documents = yaml::parse(schema).map_err(|why| {
        // A broken document cannot be walked. Keep the link diagnostic
        // for authors who supplied a mark, without using text to decide
        // which marks count in a document that does parse.
        if schema.lines().any(|line| {
            line.trim_start()
                .strip_prefix(crate::links::MARK)
                .is_some_and(|rest| rest.starts_with(':'))
        }) {
            "the schema doesn't read as YAML, so its link marks can't be checked".to_owned()
        } else {
            format!("it isn't YAML: {why}")
        }
    })?;
    let value = match documents.as_slice() {
        [] => return Err("the type has no description".to_owned()),
        [(_, value)] => value,
        _ => return Err("it holds more than one document".to_owned()),
    };
    let yaml::Value::Map(entries) = value else {
        return Err("it isn't a map of its keys".to_owned());
    };
    let (top_place, top_at, kind) = if allow_store {
        match value.get("class") {
            Some(class_val) => match class_val.as_str() {
                Some("namespace") => (Place::Namespace, "namespace", None),
                Some("state") => (Place::Top, "top", Some(Kind::State)),
                Some("secret") => (Place::Top, "top", Some(Kind::Secret)),
                Some("intent") => {
                    let intent_kind = if value.get("lifetime").is_some() {
                        Kind::Ask
                    } else {
                        Kind::Config
                    };
                    (Place::Top, "top", Some(intent_kind))
                }
                Some(other) => {
                    return Err(format!(
                        "top: class: {other} isn't one of state, secret, intent, namespace"
                    ));
                }
                None => {
                    return Err(
                        "top: class isn't one of state, secret, intent, namespace".to_owned()
                    );
                }
            },
            None => {
                return Err(
                    "top: a published schema has a class: state, secret, intent, namespace"
                        .to_owned(),
                );
            }
        }
    } else {
        (Place::Top, "top", kind)
    };
    if !said(value) {
        return Err(if top_place == Place::Namespace {
            "the namespace has no description".to_owned()
        } else {
            "the type has no description".to_owned()
        });
    }
    let mut names = BTreeSet::new();
    let mut progress: Vec<(String, String)> = Vec::new();
    for (key, val) in entries {
        check_word(key, val, top_place, top_at, allow_store, kind, None)?;
        match (top_place, key.as_str()) {
            (Place::Top, "fields") => {
                listed(
                    val,
                    "",
                    Some(&mut names),
                    Some(&mut progress),
                    allow_store,
                    kind,
                )?;
            }
            (Place::Namespace, "conditions") => {
                listed_conditions(val, &mut names, allow_store, kind)?;
            }
            _ => {}
        }
    }
    if kind == Some(Kind::Ask) && value.get("chat").is_some() {
        for needed in ["text", "conversation"] {
            if !names.contains(needed) {
                return Err(format!(
                    "top: chat needs a {needed} field: what a person says, and the conversation it's in"
                ));
            }
        }
    }
    for (field, target) in progress {
        if target == field {
            return Err(format!(
                "{field}: progress: {target} names itself, not another field"
            ));
        }
        if !names.contains(&target) {
            return Err(format!(
                "{field}: progress: {target} names no field of this schema"
            ));
        }
    }
    Ok(names)
}

/// Whether `map` says what it is: a `description` that isn't empty.
fn said(map: &yaml::Value) -> bool {
    map.get("description")
        .and_then(yaml::Value::as_str)
        .is_some_and(|text| !text.trim().is_empty())
}

/// The relationship stays inside one record. A public rate over a hidden
/// counter would reveal the very changes its author marked sensitive.
fn check_rate(
    field: &yaml::Value,
    source: &yaml::Value,
    fields: &[yaml::Value],
) -> Result<(), &'static str> {
    let mut matches = fields.iter().filter(|f| f.get("name") == Some(source));
    let original = matches.next().ok_or("needs a counter on the same record")?;
    if matches.next().is_some()
        || [field, original].iter().any(|f| {
            f.get("type").and_then(yaml::Value::as_str) != Some("integer")
                || f.get("value").and_then(yaml::Value::as_str) != Some("measurement")
        })
        || original.get("unit-definition").is_none()
        || original.get("rate-of").is_some()
        || field.get("unit-definition").is_some()
        || !protocol::foundation::counter::permits_rate(
            sensitive_tree(original),
            sensitive_tree(field),
        )
    {
        return Err("needs an unambiguous counter with compatible visibility");
    }
    let unit = original
        .get("unit")
        .and_then(yaml::Value::as_str)
        .ok_or("needs a counter unit")?;
    if field.get("unit").and_then(yaml::Value::as_str)
        != Some(protocol::foundation::counter::rate_unit(unit).as_str())
    {
        return Err("needs its counter's unit per second");
    }
    Ok(())
}

/// A unit and a refinement use the same canonical definition address.
fn definition(reference: &yaml::Value) -> Option<(&str, &str, u32)> {
    protocol::foundation::address(reference.as_str()?)
}

/// Holds every item of `list`, a `fields` value, to a name, a description,
/// and only words [`WORDS`] allows at this depth, recursing into nested
/// `fields` and `items` (and `items` under `items`) in one walk.
fn listed(
    list: &yaml::Value,
    path: &str,
    mut top: Option<&mut BTreeSet<String>>,
    mut progress: Option<&mut Vec<(String, String)>>,
    allow_store: bool,
    kind: Option<Kind>,
) -> Result<(), String> {
    let yaml::Value::List(items) = list else {
        return Err(format!("{path}fields isn't a list of fields"));
    };
    let place = if path.is_empty() {
        Place::TopField
    } else {
        Place::Field
    };
    for item in items {
        let name = item
            .get("name")
            .and_then(yaml::Value::as_str)
            .filter(|name| !name.trim().is_empty())
            .ok_or_else(|| format!("a field under {path}fields has no name"))?;
        if !said(item) {
            return Err(format!("{path}{name} has no description"));
        }
        let at = format!("{path}{name}");
        let yaml::Value::Map(entries) = item else {
            return Err(format!("{at} isn't a map of its keys"));
        };
        if let Some(source) = item.get("rate-of") {
            check_rate(item, source, items).map_err(|reason| format!("{at} {reason}"))?;
        }
        // A unit's display text cannot stand in for its identity. Check
        // the declared reference without requiring access to the writer.
        let field = |key: &str| item.get(key).and_then(yaml::Value::as_str);
        if item.get(crate::telemetry::CONFIRMS).is_some() {
            use crate::telemetry::{OBSERVATION, REVISION};
            if matches!(name, OBSERVATION | REVISION)
                || !matches!(field("type"), Some("text" | "bool" | "integer"))
                || field("value") != Some("fact")
                || field("sensitive") == Some("true")
                || comparison(item) != Some(Comparison::Change)
            {
                return Err(format!(
                    "{at}: confirms needs a public scalar fact compared for change"
                ));
            }
            for identity in [OBSERVATION, REVISION] {
                if !items.iter().any(|f| {
                    let text = |k| f.get(k).and_then(yaml::Value::as_str);
                    text("name") == Some(identity)
                        && text("type") == Some("text")
                        && text("value") == Some("fact")
                        && text("sensitive") != Some("true")
                        && comparison(f) == Some(Comparison::Sample)
                }) {
                    return Err(format!(
                        "{at}: confirms needs a {identity} field declared as a text fact compared as a sample"
                    ));
                }
            }
        }
        if item.get("compare").is_some() && comparison(item).is_none() {
            return Err(format!(
                "{at} needs a valid comparison and a fact or measurement"
            ));
        }
        if let Some(reference) = item.get("meaning") {
            if definition(reference).is_none() {
                return Err(format!("{at} needs a versioned definition for its meaning"));
            }
            if comparison(item).is_none() {
                return Err(format!("{at} needs a fact or measurement for its meaning"));
            }
            // Only the store knows the release's complete vocabulary and
            // this writer's view. Admission resolves every namespace there.
        }
        if let Some(reference) = item.get("unit-definition") {
            let valid = definition(reference).is_some_and(|(_, name, _)| {
                field("value") == Some(standard::READING.key.name) && field("unit") == Some(name)
            });
            if !valid {
                return Err(format!(
                    "{at} needs the exact definition of its measurement unit"
                ));
            }
        }
        if let Some(top) = top.as_deref_mut()
            && !top.insert(name.to_owned())
        {
            return Err(format!("{at} is declared more than once"));
        }
        let below = format!("{at}.");
        for (key, val) in entries {
            check_word(key, val, place, &at, allow_store, kind, Some(item))?;
            match key.as_str() {
                "progress" => {
                    if let (Some(progress), Some(target)) = (progress.as_deref_mut(), val.as_str())
                    {
                        progress.push((at.clone(), target.to_owned()));
                    }
                }
                "fields" => {
                    listed(val, &below, None, None, allow_store, kind)?;
                }
                "items" => {
                    item_shape(val, &below, &format!("{below}items"), allow_store, kind)?;
                }
                _ => {}
            }
        }
    }
    Ok(())
}

/// Checks a shape map under `items:` (at any depth, including `items` under
/// `items`), recursing into its `fields` or nested `items` in the same walk.
fn item_shape(
    value: &yaml::Value,
    path: &str,
    at: &str,
    allow_store: bool,
    kind: Option<Kind>,
) -> Result<(), String> {
    let yaml::Value::Map(entries) = value else {
        return Err(format!("{at} isn't a shape map"));
    };
    for (key, val) in entries {
        check_word(key, val, Place::Item, at, allow_store, kind, None)?;
        match key.as_str() {
            "fields" => {
                listed(val, path, None, None, allow_store, kind)?;
            }
            "items" => {
                item_shape(val, path, &format!("{at}.items"), allow_store, kind)?;
            }
            _ => {}
        }
    }
    Ok(())
}

/// Holds every item of a namespace's `conditions` list to `name`,
/// `description`, and no other keys.
fn listed_conditions(
    list: &yaml::Value,
    names: &mut BTreeSet<String>,
    allow_store: bool,
    kind: Option<Kind>,
) -> Result<(), String> {
    let yaml::Value::List(items) = list else {
        return Err("conditions isn't a list of conditions".to_owned());
    };
    for item in items {
        let name = item
            .get("name")
            .and_then(yaml::Value::as_str)
            .filter(|name| !name.trim().is_empty())
            .ok_or_else(|| "a condition under conditions has no name".to_owned())?;
        if !said(item) {
            return Err(format!("conditions.{name} has no description"));
        }
        let at = format!("conditions.{name}");
        let yaml::Value::Map(entries) = item else {
            return Err(format!("{at} isn't a map of its keys"));
        };
        names.insert(name.to_owned());
        for (key, val) in entries {
            check_word(key, val, Place::Condition, &at, allow_store, kind, None)?;
        }
    }
    Ok(())
}

/// Checks one `(key, val)` pair at `place` (described as `at`) against
/// [`WORDS`]: existence, writer, class restriction, placement, and value.
fn check_word(
    key: &str,
    val: &yaml::Value,
    place: Place,
    at: &str,
    allow_store: bool,
    kind: Option<Kind>,
    field: Option<&yaml::Value>,
) -> Result<(), String> {
    let Some(row) = word_at(key, place) else {
        // Keep the exact mark placement refusal for `link` and `grants` under `items:`.
        if place == Place::Item && key == crate::links::MARK {
            if let Some(mark) = val.as_str()
                && crate::links::Mark::parse(mark).is_none()
            {
                return Err(format!(
                    "link: {mark} must be record, document, condition or a type's name"
                ));
            }
            return Err(
                "a link mark sits where no field can hold an address: on a map, on a list of maps or of lists, or under items: alone"
                    .to_owned(),
            );
        }
        if place == Place::Item && key == crate::links::GRANTS {
            return Err(
                "a grants mark sits where no field can name an intent: on a map, on a list of maps or of lists, or under items: alone"
                    .to_owned(),
            );
        }
        let mut known = WORDS.iter().filter(|word| word.name == key).peekable();
        if known.peek().is_none() {
            return Err(format!("{at}: {key} isn't a schema word"));
        }
        if !allow_store && known.clone().any(|word| word.writer == Writer::Store) {
            return Err(format!("{at}: {key} is the store's word, not a part's"));
        }
        if place == Place::Field && known.any(|word| word.places.contains(&Place::TopField)) {
            return Err(format!("{at}: {key} is only allowed on a top-level field"));
        }
        return Err(format!("{at}: {key} isn't allowed at {}", place.label()));
    };

    if row.writer == Writer::Store && !allow_store {
        return Err(format!("{at}: {key} is the store's word, not a part's"));
    }

    // Class-specific restrictions.
    match (key, kind) {
        ("permanent", Some(Kind::Config)) => {
            if let Some(value) = val.as_str().filter(|value| *value != "yes") {
                return Err(format!(
                    "permanent: {value} says nothing: a permanent kind says yes"
                ));
            }
        }
        ("permanent", Some(k)) if k != Kind::Config => {
            return Err(format!("{at}: permanent is only allowed on a config kind"));
        }
        (k, Some(kind)) if k == crate::links::GRANTS && kind != Kind::Config => {
            return Err(format!("{at}: grants is only allowed on a config kind"));
        }
        ("reference" | "prerequisite" | "library", Some(k)) if k != Kind::State => {
            return Err(format!("{at}: {key} is only allowed on observed state"));
        }
        ("observed-by", Some(k)) if k != Kind::Config => {
            return Err(format!("{at}: observed-by belongs on configuration"));
        }
        ("result", Some(k)) if k != Kind::Ask => {
            return Err(format!(
                "{at}: result is only allowed on an intent with a lifetime"
            ));
        }
        ("chat", Some(k)) if k != Kind::Ask => {
            return Err(format!(
                "{at}: chat is only allowed on an intent with a lifetime"
            ));
        }
        ("lifetime", Some(k)) if k != Kind::Ask => {
            return Err(format!("{at}: lifetime is only allowed on an intent"));
        }
        (
            "mark"
            | "persist"
            | "holding"
            | "history"
            | "retention"
            | "discard-first"
            | "meaning"
            | "compare"
            | "predecessors"
            | crate::telemetry::CONFIRMS,
            Some(k),
        ) if k != Kind::State => {
            return Err(format!("{at}: {key} is only allowed on a state type"));
        }
        _ => {}
    }

    if key == "predecessors"
        && !val.as_str().is_some_and(|text| {
            let mut seen = BTreeSet::new();
            text.split(' ').all(|item| {
                protocol::history::Hash::parse(item)
                    .is_some_and(|digest| digest.to_string() == item && seen.insert(digest))
            })
        })
    {
        return Err(format!(
            "{at}: predecessors needs distinct lowercase SHA-256 digests"
        ));
    }
    if key == "discard-first"
        && field.is_none_or(|f| {
            !matches!(
                f.get("type").and_then(yaml::Value::as_str),
                Some("text" | "bool" | "integer")
            )
        })
    {
        return Err(format!("{at}: discard-first needs a scalar field"));
    }
    if key == crate::links::RELATION {
        let mark = field
            .and_then(|f| f.get(crate::links::MARK))
            .and_then(yaml::Value::as_str);
        if mark.is_none() || (mark == Some("condition") && val.as_str() != Some("cause")) {
            return Err(format!(
                "{at}: a relation needs a link to a record, or a cause can link to a condition"
            ));
        }
    }
    if key == crate::links::GRANTS {
        if field.is_none_or(|f| !crate::links::holds_address(f)) {
            return Err(
                "a grants mark sits where no field can name an intent: on a map, on a list of maps or of lists, or under items: alone"
                    .to_owned(),
            );
        }
        return match val.as_str() {
            Some("x") => Ok(()),
            Some(letter) => Err(format!(
                "grants: {letter} grants nothing: a grants mark says x"
            )),
            None => Err("grants: a grants mark says x".to_owned()),
        };
    }

    check_value(row.name, row.values, val, at, field)
}

/// Checks `val` against `expected`, naming the place, word, and allowed set
/// on refusal.
fn check_value(
    word: &str,
    expected: Values,
    val: &yaml::Value,
    at: &str,
    field: Option<&yaml::Value>,
) -> Result<(), String> {
    match expected {
        Values::Text => match val.as_str() {
            Some(text) if !text.trim().is_empty() => Ok(()),
            _ => Err(format!("{at}: {word} isn't non-empty text")),
        },
        Values::OneOf(allowed) => match val.as_str() {
            Some(text) if allowed.contains(&text) => Ok(()),
            Some(text) => Err(format!("{at}: {word}: {text} isn't {}", one_of(allowed))),
            None => Err(format!("{at}: {word} isn't {}", one_of(allowed))),
        },
        Values::Integer => match val.as_str() {
            Some(text) if text.parse::<i64>().is_ok() => Ok(()),
            Some(text) => Err(format!("{at}: {word}: {text} isn't a whole number")),
            None => Err(format!("{at}: {word} isn't a whole number")),
        },
        Values::Seconds => match val.as_str() {
            Some(text) if text.parse::<u64>().is_ok() => Ok(()),
            Some(text) => Err(format!("{at}: {word}: {text} isn't a number of seconds")),
            None => Err(format!("{at}: {word} isn't a number of seconds")),
        },
        Values::Texts => match val {
            yaml::Value::List(items)
                if !items.is_empty() && items.iter().all(|item| item.as_str().is_some()) =>
            {
                Ok(())
            }
            _ => Err(format!("{at}: {word} isn't a list of texts")),
        },
        Values::Fields | Values::Conditions | Values::Shape => Ok(()),
        Values::FieldRef => match val.as_str() {
            Some(text) if !text.trim().is_empty() => Ok(()),
            _ => Err(format!("{at}: {word} isn't a field's name")),
        },
        Values::Link => {
            let mark = val.as_str().unwrap_or_default();
            if crate::links::Mark::parse(mark).is_none() {
                return Err(format!(
                    "link: {mark} must be record, document, condition or a type's name"
                ));
            }
            if field.is_none_or(|f| !crate::links::holds_address(f)) {
                return Err(
                    "a link mark sits where no field can hold an address: on a map, on a list of maps or of lists, or under items: alone"
                        .to_owned(),
                );
            }
            Ok(())
        }
        Values::Shareable => match val.as_str() {
            Some(text) if valid_shareable(text) => Ok(()),
            Some(text) => Err(format!("{at}: {word}: {text} isn't yes or stand-in <kind>")),
            None => Err(format!("{at}: {word} isn't yes or stand-in <kind>")),
        },
    }
}

/// Formats a closed set of allowed values for a refusal.
fn one_of(allowed: &[&str]) -> String {
    match allowed {
        [only] => (*only).to_owned(),
        many => format!("one of {}", many.join(", ")),
    }
}

/// Whether `text` is a valid `shareable` value: `yes`, or `stand-in <kind>`
/// where `<kind>` is a single lowercase word of letters, digits, and `-`.
fn valid_shareable(text: &str) -> bool {
    text == "yes"
        || text.strip_prefix("stand-in ").is_some_and(|kind| {
            !kind.is_empty()
                && kind
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                && !kind.starts_with('-')
                && !kind.ends_with('-')
        })
}

/// What a record of a type whose `schema` is the published text must hold,
/// as a shape to check it against: its fields, and `source`, every type's;
/// none for a type described with no fields, whose text isn't checked.
pub fn shape(schema: &str) -> Option<yaml::Value> {
    let (_, schema) = yaml::parse(schema).ok()?.pop()?;
    let yaml::Value::Map(mut entries) = schema else {
        return None;
    };
    let Some((_, yaml::Value::List(fields))) = entries.iter_mut().find(|(key, _)| key == "fields")
    else {
        return None;
    };
    // `source`, every type's, is a link to its cause.
    let source = fields
        .iter_mut()
        .find(|field| field.get("name").and_then(yaml::Value::as_str) == Some(SOURCE_NAME));
    match source {
        Some(yaml::Value::Map(field)) => {
            if !field.iter().any(|(key, _)| key == crate::links::MARK) {
                field.push((
                    crate::links::MARK.to_owned(),
                    yaml::Value::Scalar("record".to_owned()),
                ));
            }
        }
        _ => fields.push(source_field()),
    }
    Some(yaml::Value::Map(entries))
}

/// Why `spec` doesn't hold to `shape`, its type's, if it doesn't: a field
/// the type doesn't describe, one it requires left unset, or a value its
/// field's type, range, choices, format or unit refuses.
pub fn refused(spec: &[u8], shape: &yaml::Value) -> Option<String> {
    let text = std::str::from_utf8(spec).ok()?;
    let value = match yaml::parse(text) {
        Ok(mut documents) => match documents.pop() {
            Some((_, value)) => value,
            None => yaml::Value::Map(Vec::new()),
        },
        Err(why) => return Some(format!("its fields aren't YAML: {why}")),
    };
    yaml::shape::check_published(&value, shape, "spec", &[]).err()
}

/// `values`, a record's fields, in the order `shape` describes them, its
/// cause last, at any depth: a map's fields as its description orders
/// them, each item of a list of maps too. A name it doesn't describe goes
/// after those it does, as it came, for the gate to refuse.
pub fn order(values: &mut [(String, yaml::Value)], shape: &yaml::Value) {
    let Some(yaml::Value::List(fields)) = shape.get("fields") else {
        return;
    };
    let named = |name: &str| {
        fields
            .iter()
            .find(|field| field.get("name").and_then(yaml::Value::as_str) == Some(name))
    };
    let rank = |name: &str| match name {
        SOURCE_NAME => fields.len() + 1,
        _ => fields
            .iter()
            .position(|field| field.get("name").and_then(yaml::Value::as_str) == Some(name))
            .unwrap_or(fields.len()),
    };
    values.sort_by_key(|(name, _)| rank(name));
    for (name, value) in values.iter_mut() {
        let Some(field) = named(name) else { continue };
        match value {
            yaml::Value::Map(inner) => order(inner, field),
            yaml::Value::List(items) => {
                if let Some(item) = field.get("items") {
                    for each in items.iter_mut() {
                        if let yaml::Value::Map(inner) = each {
                            order(inner, item);
                        }
                    }
                }
            }
            yaml::Value::Scalar(_) => {}
        }
    }
}

/// Return a field's declared comparison, resolving short forms here only.
pub fn comparison(field: &yaml::Value) -> Option<Comparison> {
    let value = field.get("value")?.as_str()?;
    let policy = match field.get("compare") {
        Some(c) => Some(c.as_str()?),
        None => None,
    };
    Comparison::resolve(value, policy)
}

/// Samples travel with a snapshot, but don't independently trigger drift.
pub fn samples(shape: &yaml::Value) -> BTreeSet<String> {
    let Some(yaml::Value::List(fields)) = shape.get("fields") else {
        return BTreeSet::new();
    };
    fields
        .iter()
        .filter(|f| comparison(f) == Some(Comparison::Sample))
        .filter_map(|f| Some(f.get("name")?.as_str()?.to_owned()))
        .collect()
}

/// The fields `shape` marks `value: measurement`, each its field map as
/// described: the one reader of the mark, which config's
/// `schema::measurements` reads it through too.
pub fn measured(shape: &yaml::Value) -> Vec<&yaml::Value> {
    let Some(yaml::Value::List(fields)) = shape.get("fields") else {
        return Vec::new();
    };
    fields
        .iter()
        .filter(|field| field.get("value").and_then(yaml::Value::as_str) == Some("measurement"))
        .collect()
}

/// The measurement fields a series is kept of: each [`measured`] but a
/// sensitive one (`sensitive: true`), which is never shown.
pub fn series(shape: &yaml::Value) -> Vec<&yaml::Value> {
    measured(shape)
        .into_iter()
        .filter(|field| !sensitive_tree(field))
        .collect()
}

// Series serialize a whole field, including maps and list items. A
// private descendant makes the enclosing value unsuitable for a graph.
fn sensitive_tree(shape: &yaml::Value) -> bool {
    shape
        .get("sensitive")
        .is_some_and(|flag| flag.as_str() != Some("false"))
        || shape.get("items").is_some_and(sensitive_tree)
        || matches!(shape.get("fields"), Some(yaml::Value::List(fields)) if fields.iter().any(sensitive_tree))
}

/// The names of the measurement fields of the published schema `schema`,
/// as [`measured`] reads them.
pub fn measurements(schema: &str) -> BTreeSet<String> {
    let Some((_, shape)) = yaml::parse(schema).ok().and_then(|mut d| d.pop()) else {
        return BTreeSet::new();
    };
    measured(&shape)
        .into_iter()
        .filter_map(|field| {
            field
                .get("name")
                .and_then(yaml::Value::as_str)
                .map(str::to_owned)
        })
        .collect()
}

/// The store reserves this top-level field on observations. Its published
/// link already names the cause. Navigation can explain that link without
/// adding a word to the declaration kept with every saved observation.
pub(super) const SOURCE_NAME: &str = "source";

/// What `source` says, every type's field the store adds itself: as any
/// field, it describes itself (rule 1).
pub const SOURCE: &str = "what caused this record: the address of its nearest cause, or kernel when nothing configured it";
// A `source` without a description fails the build, as any field's does.
const _: () = assert!(!SOURCE.is_empty(), "source says what it is");

/// `source`, every type's field: its cause, a link to a record.
pub fn source_field() -> yaml::Value {
    yaml::Value::Map(vec![
        (
            "name".to_owned(),
            yaml::Value::Scalar(SOURCE_NAME.to_owned()),
        ),
        ("type".to_owned(), yaml::Value::Scalar("text".to_owned())),
        (
            "description".to_owned(),
            yaml::Value::Scalar(SOURCE.to_owned()),
        ),
        ("value".to_owned(), yaml::Value::Scalar("fact".to_owned())),
        (
            crate::links::MARK.to_owned(),
            yaml::Value::Scalar("record".to_owned()),
        ),
    ])
}
