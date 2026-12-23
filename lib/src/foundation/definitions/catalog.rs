// SPDX-License-Identifier: MPL-2.0

//! Validate a proposed vocabulary in order. Every reference points to
//! an earlier entry, so walking a chain must eventually reach a root.
use super::{Category, Definition, Key};
use crate::foundation::standard;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Default, Debug, Eq, PartialEq)]
pub(crate) struct Catalog(BTreeMap<Key, Definition>);

impl Catalog {
    pub(crate) fn get(&self, key: &Key) -> Option<&Definition> {
        self.0.get(key)
    }

    fn parent(&self, key: &Key) -> Option<&Key> {
        let uses = &self.get(key)?.uses;
        if uses.len() == 1 { uses.first() } else { None }
    }

    // A nature explains what sort of value a field contains. A more specific
    // nature such as an identifier refines a fact. Follow its prerequisites to
    // find the root that determines which field shapes make sense.
    pub(crate) fn nature(&self, key: &Key) -> Option<Key> {
        let mut entry = self.get(key)?;
        while entry.category == Category::Nature {
            match self.parent(&entry.key) {
                Some(parent) => entry = self.get(parent)?,
                None => return Some(entry.key.clone()),
            }
        }
        None
    }

    // Adapt the admitted, owned keys to the shared counter vocabulary.
    // Reject multiple parents even when one of them looks familiar.
    pub(crate) fn counts_events(&self, unit: &Key) -> bool {
        use crate::foundation::counter::{Meaning, is_count};
        is_count(unit, &standard::count(), &standard::measurement(), |key| {
            let term = self.get(key)?;
            match term.category {
                Category::Unit => Some(Meaning::Unit(self.parent(key)?)),
                Category::Quantity => Some(Meaning::Quantity(&term.description, self.parent(key)?)),
                Category::Nature if term.uses.is_empty() => {
                    Some(Meaning::Nature(&term.description))
                }
                _ => None,
            }
        })
    }

    pub(crate) fn quantity(&self, unit: &Key) -> Option<&Key> {
        if self.get(unit)?.category != Category::Unit {
            return None;
        }
        self.parent(unit)
    }

    /// A reader needs every step of an explanation. A missing term and
    /// a hidden prerequisite both make the whole explanation unavailable.
    pub(crate) fn accessible(
        &self,
        start: &Key,
        can_read: impl Fn(&Key) -> bool,
        can_link: impl Fn(&Key, &Key) -> bool,
    ) -> bool {
        // A caller must be able to read the whole explanation. Mark shared
        // ancestors as we go. Each edge is checked even if we reached its
        // destination by another path.
        let mut pending = vec![start];
        let mut seen = BTreeSet::new();
        while let Some(key) = pending.pop() {
            if !seen.insert(key) {
                continue;
            }
            if !can_read(key) {
                return false;
            }
            let Some(item) = self.get(key) else {
                return false;
            };
            for parent in &item.uses {
                if !can_link(key, parent) {
                    return false;
                }
                pending.push(parent);
            }
        }
        true
    }

    pub(crate) fn insert(&mut self, item: &Definition) -> bool {
        // First reject a malformed name, an empty explanation, a replacement or a
        // reference into the future. This is what makes walking prerequisites
        // finite without setting a depth limit.
        if !item.key.valid()
            || !description(&item.description)
            || self.0.contains_key(&item.key)
            || item.uses.iter().any(|parent| !self.0.contains_key(parent))
        {
            return false;
        }
        // A unit needs one quantity. A quantity needs one measurement or a
        // refinement of one. Views and questions can combine several ideas, so
        // their references need no single parent.
        let parent = item.uses.first().filter(|_| item.uses.len() == 1);
        let role = parent.and_then(|k| self.get(k)).map(|d| &d.category);
        let valid = match &item.category {
            Category::Nature
                if item.key == standard::fact()
                    || item.key == standard::measurement()
                    || super::super::Form::from_root(&item.key).is_some() =>
            {
                item.uses.is_empty()
            }
            Category::Nature => role == Some(&Category::Nature),
            Category::Comparison(_) => role == Some(&Category::Nature),
            Category::Quantity => {
                parent.and_then(|key| self.nature(key)) == Some(standard::measurement())
            }
            Category::Unit => role == Some(&Category::Quantity),
            Category::Rule(enforcement) => description(enforcement),
            // A contribution can introduce a new facet. Reusing a standard facet
            // name must preserve the minimum behavior readers already know.
            Category::Facet(behavior) => {
                standard::behavior(&item.key.name).is_none_or(|b| b == *behavior)
            }
            Category::Question | Category::View => true,
        };
        if valid {
            self.0.insert(item.key.clone(), item.clone());
        }
        valid
    }
}

pub(crate) fn description(text: &str) -> bool {
    !text.trim().is_empty() && !text.chars().any(char::is_control)
}
