// SPDX-License-Identifier: MPL-2.0

//! A saved declaration describes the past. Only a fresh claim can
//! describe live records. Both have to agree before a value crosses over.
use super::{Collection, Error, Result, State, Store, published};
use std::collections::BTreeSet;
use yaml::Value;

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

impl Store {
    /// A retained declaration must match byte for byte. A new writer may
    /// additionally mask existing fields. Verify the masks the store will
    /// really apply, then compare the rest of the publication exactly.
    /// History uses this same check when updating a retained declaration.
    pub fn preserves_declaration(previous: &[u8], current: &[u8]) -> bool {
        if previous == current {
            return true;
        }
        let (Ok(previous), Ok(current)) =
            (std::str::from_utf8(previous), std::str::from_utf8(current))
        else {
            return false;
        };
        let before = super::sensitive::names(previous);
        let after = super::sensitive::names(current);
        if before == after || !before.is_subset(&after) {
            return false;
        }
        let Ok(mut documents) = yaml::parse(current) else {
            return false;
        };
        let [(_, declaration)] = documents.as_mut_slice() else {
            return false;
        };
        if yaml::render(declaration) != current {
            return false;
        }
        without_new_masks(declaration, &(&after - &before));
        yaml::render(declaration) == previous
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
                        old.persisted_text().as_bytes(),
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
        self.gated(&c.namespace, &[format!("{c}/*")], Err(why))
    }
}
