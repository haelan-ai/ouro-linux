// SPDX-License-Identifier: MPL-2.0

//! Observed state for expressions to read: records, by type and
//! ID, with `key=value` specs as the plugins write them. A world changes
//! between applies, the way a node's does: a value moves, a record goes,
//! one comes.

use std::collections::BTreeMap;

use config::expression::{self, Reference};

use crate::rng::Rng;

/// Observed records: by type and ID, each spec's `key=value` lines.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct World {
    pub records: BTreeMap<(String, String), Vec<(String, String)>>,
}

impl World {
    /// Sets one field of a record, making the record if it isn't there.
    pub fn set(&mut self, r#type: &str, id: &str, field: &str, value: &str) {
        let fields = self
            .records
            .entry((r#type.to_owned(), id.to_owned()))
            .or_default();
        match fields.iter_mut().find(|(key, _)| key == field) {
            Some(entry) => entry.1 = value.to_owned(),
            None => fields.push((field.to_owned(), value.to_owned())),
        }
    }

    pub fn remove(&mut self, r#type: &str, id: &str) {
        self.records.remove(&(r#type.to_owned(), id.to_owned()));
    }

    /// A record's spec, as the store holds it: `key=value` lines.
    pub fn spec(&self, r#type: &str, id: &str) -> Option<Vec<u8>> {
        let fields = self.records.get(&(r#type.to_owned(), id.to_owned()))?;
        // As the store keeps a record: its fields as YAML.
        let spec = config::yaml::Value::Map(
            fields
                .iter()
                .map(|(k, v)| (k.clone(), config::yaml::Value::Scalar(v.clone())))
                .collect(),
        );
        Some(config::yaml::render(&spec).into_bytes())
    }

    /// What an expression reads, as `config::expression::expand_with` takes it.
    pub fn lookup(&self, reference: &Reference) -> Option<Option<String>> {
        let spec = self.spec(&reference.r#type, &reference.id)?;
        Some(expression::field(&spec, &reference.field))
    }

    /// The world as a node boots, before config: only what the kernel
    /// shows on its own, whose `source` is `kernel`. Leases and the rest
    /// that config causes aren't there yet.
    pub fn at_boot(&self) -> World {
        let mut boot = self.clone();
        boot.records
            .retain(|_, fields| fields.iter().any(|(k, v)| k == "source" && v == "kernel"));
        boot
    }

    /// Every field there is, as an expression.
    pub fn references(&self) -> Vec<String> {
        self.records
            .iter()
            .flat_map(|((r#type, id), fields)| {
                fields.iter().map(move |(field, _)| {
                    format!("${{{}}}", store::Key::of(r#type, id).field(field))
                })
            })
            .collect()
    }

    /// One change, as a node's state changes on its own: a field takes
    /// one of `values`, or a record goes.
    pub fn change(&self, rng: &mut Rng, values: &[String]) -> Option<Change> {
        let keys: Vec<&(String, String)> = self.records.keys().collect();
        if keys.is_empty() {
            return None;
        }
        let (r#type, id) = (*rng.pick(&keys)).clone();
        let fields = &self.records[&(r#type.clone(), id.clone())];
        if rng.one_in(6) || fields.is_empty() {
            return Some(Change::Remove(r#type, id));
        }
        let field = rng.pick(fields).0.clone();
        Some(Change::Set(r#type, id, field, rng.pick(values).clone()))
    }

    pub fn apply(&mut self, change: &Change) {
        match change {
            Change::Set(r#type, id, field, value) => self.set(r#type, id, field, value),
            Change::Remove(r#type, id) => self.remove(r#type, id),
        }
    }
}

/// A change to observed state.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    /// A field of a record takes a value: type, ID, field, value.
    Set(String, String, String, String),
    /// A record goes: type, ID.
    Remove(String, String),
}
