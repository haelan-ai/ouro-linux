// SPDX-License-Identifier: MPL-2.0

//! A read-only split of one mixed output. The input is a trusted, ordered
//! account for one writer connection, starting empty. This checks its
//! consistency. A watch or a saved value alone cannot attest to the cause.
//! No view key is registered, written, or used for admission.

pub mod checkpoint;

use crate::{Collection, Event, Key, Record, Store, Writer, names, request::Binding};
use std::collections::BTreeMap;

/// Positions count events in the original sequence, including removals.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cause {
    Admission,
    Observation,
    Answer(usize),
}

/// The connection responsible for the pair, including when the store
/// retires its records. Older captures may lack evidence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub writer: Writer,
    pub event: Event,
    pub cause: Option<Cause>,
    /// Original change object, when the record has one. Never rewritten.
    pub history: Option<protocol::history::Hash>,
}

/// A second address for the very same evidence. Retain the original
/// for access checks, history hashes, and links embedded in signed bytes.
#[derive(Debug)]
pub struct Row<'a> {
    pub address: Key,
    pub original: &'a Entry,
    pub admission: Option<usize>,
}

pub struct Plan {
    before: Binding,
    after: Binding,
    writer: Writer,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    Unbound,
    Destination,
    Evidence(usize),
    Conflict(usize),
    Incomplete,
}

impl Plan {
    /// Pin the existing reservation contract. The observation keeps its
    /// address. Include offline declarations in the supplied inventory.
    pub fn new(
        store: &Store,
        request: &Collection,
        action: &Collection,
        result: &Collection,
        inventory: &[Collection],
    ) -> Result<Self, Refusal> {
        let state = store.state();
        let mixed = state.results.get(request).ok_or(Refusal::Unbound)?;
        let writer = *state.claims.get(request).ok_or(Refusal::Unbound)?;
        if state.claims.get(mixed) != Some(&writer) {
            return Err(Refusal::Unbound);
        }
        for dest in [action, result] {
            if dest.namespace() != request.namespace()
                || !names::is_type(&dest.r#type)
                || names::namespace(&dest.r#type) != dest.namespace()
                || names::split(&dest.r#type).1 == names::CONDITIONS
                || store
                    .configuration()
                    .role(dest.namespace(), &dest.r#type)
                    .is_some()
                || (dest != request
                    && (inventory.contains(dest)
                        || state.claims.contains_key(dest)
                        || state.results.values().any(|c| c == dest)
                        || state.pending_restore.contains_key(dest)
                        || state.answers.keys().any(|k| k.is_in(dest))
                        || state.asked.keys().any(|k| k.is_in(dest))
                        || state.records.keys().any(|k| k.is_in(dest))))
            {
                return Err(Refusal::Destination);
            }
        }
        if result == request || !crate::request::valid_result(action, &result.r#type) {
            return Err(Refusal::Destination);
        }
        Ok(Self {
            before: Binding {
                request: request.clone(),
                result: mixed.clone(),
            },
            after: Binding {
                request: action.clone(),
                result: result.clone(),
            },
            writer,
        })
    }

    /// Evaluate permissions on these original collections. This mapping
    /// alone cannot select a record. The evidence must also select its role.
    pub fn original(&self, view: &Collection) -> Option<&Collection> {
        if view == &self.after.request {
            Some(&self.before.request)
        } else if view == &self.before.result || view == &self.after.result {
            Some(&self.before.result)
        } else {
            None
        }
    }

    /// Return the entire view or a refusal. A result never changes the
    /// source's ID, ordering, bytes, lifetime, or original caller.
    pub fn project<'a>(&self, entries: &'a [Entry]) -> Result<Vec<Row<'a>>, Refusal> {
        self.project_since(entries, BTreeMap::new())
    }

    // A checkpoint may have already observed a deletion during this
    // boot. Continue its exact revision sequence for reused addresses.
    fn project_since<'a>(
        &self,
        entries: &'a [Entry],
        mut retired: BTreeMap<Key, u64>,
    ) -> Result<Vec<Row<'a>>, Refusal> {
        let mut slots = BTreeMap::<&str, Slot>::new();
        let mut live = BTreeMap::<&Key, &Record>::new();
        let mut rows = Vec::with_capacity(entries.len());
        for (n, entry) in entries.iter().enumerate() {
            let cause = entry.cause.ok_or(Refusal::Evidence(n))?;
            let (op, record) = match &entry.event {
                Event::Created(r) => (Change::Create, r),
                Event::Updated(r) => (Change::Update, r),
                Event::Deleted(r) => (Change::Delete, r),
                _ => return Err(Refusal::Evidence(n)),
            };
            let (target, admission) = match cause {
                Cause::Admission => (&self.after.request, None),
                Cause::Observation => (&self.before.result, None),
                Cause::Answer(i) => (&self.after.result, Some(i)),
            };
            let key = &record.key;
            if entry.writer != self.writer
                || key.id.is_empty()
                || !self.original(target).is_some_and(|c| key.is_in(c))
            {
                return Err(Refusal::Evidence(n));
            }
            let slot = slots.entry(&key.id).or_default();
            *slot = slot.advance(n, op, cause).ok_or(Refusal::Conflict(n))?;
            let valid = match op {
                Change::Create => {
                    retired.get(key).copied().unwrap_or_default().checked_add(1)
                        == Some(record.version)
                        && live.insert(key, record).is_none()
                }
                Change::Update => live
                    .insert(key, record)
                    .is_some_and(|old| old.version.checked_add(1) == Some(record.version)),
                Change::Delete => live
                    .remove(key)
                    .is_some_and(|old| old == record || last_release(old, record)),
            };
            if !valid {
                return Err(Refusal::Conflict(n));
            }
            if matches!(op, Change::Delete) {
                retired.insert(key.clone(), record.version);
            }
            rows.push(Row {
                address: Key::new(target.namespace(), &target.r#type, &key.id),
                original: entry,
                admission,
            });
        }
        if slots.values().any(|s| matches!(s, Slot::Retiring(_))) {
            return Err(Refusal::Incomplete);
        }
        Ok(rows)
    }
}

// Removing the last finalizer increments the version on the delete itself.
fn last_release(old: &Record, gone: &Record) -> bool {
    old.phase == crate::Phase::Deleting
        && gone.phase == old.phase
        && old.finalizers.len() == 1
        && gone.finalizers.is_empty()
        && old.version.checked_add(1) == Some(gone.version)
        && old.spec == gone.spec
}

#[derive(Clone, Copy)]
enum Change {
    Create,
    Update,
    Delete,
}

#[derive(Clone, Copy, Default)]
enum Slot {
    #[default]
    Free,
    Observed,
    Reserved(usize, bool),
    Retiring(usize),
}

impl Slot {
    // The two displayed outputs still occupy one physical key. Expiry
    // removes the intent first and then its owned reply.
    fn advance(self, n: usize, op: Change, why: Cause) -> Option<Self> {
        use Cause::*;
        use Change::*;
        use Slot::*;
        match (why, op, self) {
            (Observation, Create, Free) | (Observation, Update, Observed) => Some(Observed),
            (Observation, Delete, Observed) => Some(Free),
            (Admission, Create, Free) => Some(Reserved(n, false)),
            (Admission, Update, Reserved(..)) => Some(self),
            (Admission, Delete, Reserved(i, true)) => Some(Retiring(i)),
            (Admission, Delete, Reserved(_, false)) => Some(Free),
            (Answer(k), Create, Reserved(i, false)) | (Answer(k), Update, Reserved(i, true))
                if k == i =>
            {
                Some(Reserved(i, true))
            }
            (Answer(k), Delete, Reserved(i, true)) if k == i => Some(Reserved(i, false)),
            (Answer(k), Delete, Retiring(i)) if k == i => Some(Free),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests;
