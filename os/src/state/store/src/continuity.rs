// SPDX-License-Identifier: MPL-2.0

//! A saved declaration describes the past. Only a fresh claim can
//! describe live records. Both have to agree before a value crosses over.
use super::{Collection, Error, Result, State, Store, described, published};
use std::collections::BTreeSet;
use yaml::Value;

/// What is compared of one canonical declaration: all of it but the words
/// that say only how a client shows a record. What a row means never
/// depends on those, so a writer may change them while its rows stay. Any
/// other text stays opaque: none.
fn compared(text: &str) -> Option<Value> {
    fn keep(value: &mut Value, place: described::Place) {
        if let Value::Map(entries) = value {
            entries.retain(|(key, _)| !described::word_at(key, place).is_some_and(|w| w.display));
        }
    }
    let mut docs = yaml::parse(text).ok()?;
    let (_, mut value) = docs.pop()?;
    if !docs.is_empty() || yaml::render(&value) != text {
        return None;
    }
    keep(&mut value, described::Place::Top);
    if let Value::Map(entries) = &mut value
        && let Some((_, Value::List(fields))) = entries.iter_mut().find(|(key, _)| key == "fields")
    {
        for field in fields {
            keep(field, described::Place::TopField);
        }
    }
    Some(value)
}

/// Remove only new protections from named fields for comparison. Treat
/// literal text, units, and all other attributes as opaque.
fn without_new_masks(value: &mut Value, extra: &BTreeSet<String>) {
    let named = value
        .get("name")
        .and_then(Value::as_str)
        .is_some_and(|name| extra.contains(name));
    let Value::Map(entries) = value else { return };
    if named {
        entries.retain(|(key, value)| key != "sensitive" || value.as_str() != Some("true"));
    }
    for (key, child) in entries {
        match (key.as_str(), child) {
            ("fields", Value::List(fields)) => {
                for field in fields {
                    without_new_masks(field, extra);
                }
            }
            ("items", item) => without_new_masks(item, extra),
            _ => {}
        }
    }
}

/// A writer can promise to read one exact earlier publication. The promise
/// cannot authorize a conversion. Project away only new optional scalar
/// facts and explanatory text on existing plain facts. Every other key,
/// including nested shapes, sources, units, links, masks and retention,
/// must still compare equal, in order.
fn extension(previous: &str, current: &str) -> Option<bool> {
    fn publication(text: &str) -> Option<Value> {
        let value = compared(text)?;
        (value.get("class")?.as_str()? == "state"
            && value.get("persist")?.as_str()? == "yes"
            && value.get("type")?.as_str()? == "map")
            .then_some(value)
    }
    fn plain(field: &Value) -> bool {
        let Value::Map(entries) = field else {
            return false;
        };
        field.get("value").and_then(Value::as_str) == Some("fact")
            && field.get("type").and_then(Value::as_str) == Some("text")
            && entries.iter().all(|(key, _)| {
                matches!(
                    key.as_str(),
                    "name" | "type" | "choices" | "description" | "value"
                )
            })
    }
    fn contract(value: &mut Value) -> Option<&mut Vec<Value>> {
        let Value::Map(entries) = value else {
            return None;
        };
        entries.retain(|(key, _)| key != "predecessors");
        let (_, Value::List(fields)) = entries.iter_mut().find(|(key, _)| key == "fields")? else {
            return None;
        };
        Some(fields)
    }
    let mut after = publication(current)?;
    let digest = Store::declaration_digest(previous.as_bytes());
    if !after
        .get("predecessors")?
        .as_str()?
        .split(' ')
        .any(|id| id == digest)
    {
        return None;
    }
    let mut before = publication(previous)?;
    let old = contract(&mut before)?;
    let new = contract(&mut after)?;
    let mut names = BTreeSet::new();
    for field in old.iter() {
        if !names.insert(field.get("name")?.as_str()?) {
            return None;
        }
    }
    let mut seen = BTreeSet::new();
    for field in new.iter() {
        let name = field.get("name")?.as_str()?;
        if !seen.insert(name) || (!names.contains(name) && !plain(field)) {
            return None;
        }
    }
    new.retain(|field| {
        field
            .get("name")
            .and_then(Value::as_str)
            .is_some_and(|name| names.contains(name))
    });
    for field in old.iter_mut().chain(new) {
        if plain(field)
            && let Value::Map(entries) = field
        {
            entries.retain(|(key, _)| key != "description");
        }
    }
    Some(before == after)
}

impl Store {
    /// Identify the exact published bytes a writer has tested. This
    /// identifies a contract, without granting permission to write it.
    pub fn declaration_digest(publication: &[u8]) -> String {
        protocol::history::Hash::of(publication).to_string()
    }

    /// A reader's upgrade instructions belong to this live claim. The
    /// next boot needs only the declaration that describes the bytes.
    /// Leave all other publications, including literal blocks, untouched.
    pub fn retained_declaration(text: &str) -> std::borrow::Cow<'_, str> {
        if text.contains("\npredecessors:")
            && let Ok(mut docs) = yaml::parse(text)
            && let [(_, value)] = docs.as_mut_slice()
            && yaml::render(value) == text
            && let Value::Map(entries) = value
        {
            entries.retain(|(key, _)| key != "predecessors");
            return yaml::render(value).into();
        }
        text.into()
    }

    /// Recovery, a later writer claim, and the history writer all use
    /// this decision. Exact replay needs no declaration of predecessors.
    /// Additional masking, and any change to how a client shows a record,
    /// remain safe without a writer promise.
    pub fn preserves_declaration(previous: &[u8], current: &[u8]) -> bool {
        if previous == current {
            return true;
        }
        let (Ok(previous), Ok(current)) =
            (std::str::from_utf8(previous), std::str::from_utf8(current))
        else {
            return false;
        };
        let durable = Self::retained_declaration(current);
        if previous == durable {
            return true;
        }
        let (Some(saved), Some(mut live)) = (compared(previous), compared(&durable)) else {
            return false;
        };
        let before = super::sensitive::names(previous);
        let after = super::sensitive::names(current);
        if before == after {
            return saved == live || extension(previous, current) == Some(true);
        }
        if !before.is_subset(&after) {
            return false;
        }
        without_new_masks(&mut live, &(&after - &before));
        live == saved
    }
}

impl State {
    pub(super) fn check_continuity(
        &mut self,
        c: &Collection,
        proposed: Option<&published::Schema>,
    ) -> Result<()> {
        let waiting = self.pending_restore.get(c);
        let held = self.persisted.contains(c) && self.records.keys().any(|key| key.is_in(c));
        if waiting.is_none() && !held {
            return Ok(());
        }
        let same = proposed.is_some_and(|schema| {
            let candidate = schema.persisted_text();
            (!held
                || self.published.schema(c).is_some_and(|old| {
                    Store::preserves_declaration(
                        Store::retained_declaration(&old.persisted_text()).as_bytes(),
                        candidate.as_bytes(),
                    )
                }))
                && waiting
                    .and_then(|b| b.declaration())
                    .is_none_or(|saved| Store::preserves_declaration(saved, candidate.as_bytes()))
        });
        if same {
            return Ok(());
        }
        let why = Error::Denied(format!(
            "{c} still has records under a different declaration. Publish a new version or convert the saved records explicitly."
        ));
        self.gated(c.namespace(), &[format!("{c}/*")], Err(why))
    }
}
