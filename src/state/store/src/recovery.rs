// SPDX-License-Identifier: MPL-2.0

//! History supplies evidence. The owner of the current declaration must
//! independently opt in. The Engine checks a complete collection before
//! the store publishes any of its rows. A claim can arrive on either
//! side of the snapshot, so both paths meet in State::resume.
use super::{Collection, Error, Key, State, Store, admission, bounded, names};
use protocol::recovery::{Batch, Destination, Rejected};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod tests;

pub(super) type Saved = Batch<Key, Vec<u8>, Vec<u8>>;

impl Store {
    /// Supply a trusted local snapshot. For earlier, untyped snapshots the
    /// in-process host may also request retention for an already claimed
    /// collection. The socket restorer never has that authority.
    pub fn restore(&self, records: Vec<(Key, Vec<u8>)>) {
        self.stage_history(records, true);
    }

    pub(super) fn restore_history(&self, records: Vec<(Key, Vec<u8>)>) {
        self.stage_history(records, false);
    }

    fn stage_history(&self, records: Vec<(Key, Vec<u8>)>, local: bool) {
        let mut batches = BTreeMap::<Collection, Saved>::new();
        let mut malformed = BTreeSet::new();
        for (key, spec) in records {
            let ty = names::described(&key.r#type);
            let c = Collection::new(&key.namespace, ty);
            let batch = batches.entry(c.clone()).or_default();
            if !names::is_type(ty)
                || names::namespace(ty) != key.namespace
                || key.id.is_empty()
                || (key.r#type != ty && key.id != "default")
            {
                malformed.insert(c);
            } else if key.r#type == ty {
                batch.insert(key, spec);
            } else {
                batch.describe(spec);
            }
        }
        let mut state = self.state();
        for (c, batch) in batches {
            if malformed.contains(&c) || batch.ambiguous() {
                state.refuse_history(&c, "ambiguous history snapshot");
                continue;
            }
            if admission::definition_collection(&c) {
                state.refuse_history(&c, "a saved row cannot admit a definition");
                continue;
            }
            if !local && batch.declaration().is_none() {
                state.refuse_history(&c, "the saved declaration is missing");
                continue;
            }
            if !batch.needed(&state.records) {
                continue;
            }
            if let Some(held) = state.pending_restore.get(&c) {
                if held != &batch {
                    state.refuse_history(&c, "a different snapshot is already waiting");
                }
                continue;
            }
            let legacy = local && batch.declaration().is_none() && state.claims.contains_key(&c);
            state.pending_restore.insert(c.clone(), batch);
            state.recover(&c, legacy);
        }
    }
}

impl State {
    pub(super) fn keep_collection(&mut self, collection: &Collection) {
        self.recovering.insert(collection.clone());
        self.persisted.insert(collection.clone());
        if let Some(event) = self
            .published
            .add(&mut self.records, collection, "persist: yes")
        {
            self.notify(event);
        }
    }

    fn refuse_history(&mut self, c: &Collection, why: &str) {
        let error = Error::Denied(format!("{c}: {why}"));
        let _ = self.gated::<()>(&c.namespace, &[format!("{c}/*")], Err(error));
    }

    pub(super) fn resume(&mut self, c: &Collection) {
        self.recover(c, false);
    }

    fn recover(&mut self, c: &Collection, local_retention: bool) {
        let Some(batch) = self.pending_restore.get(c) else {
            return;
        };
        let declaration = self.published.schema(c);
        let destination = if self.intents.contains_key(c)
            || self.secrets.contains(c)
            || admission::definition_collection(c)
        {
            Destination::Forbidden
        } else if self.claims.contains_key(c)
            && declaration.is_some()
            && (local_retention || self.recovering.contains(c))
        {
            Destination::Ready
        } else {
            Destination::Waiting
        };
        let checked = batch.prepare(
            &self.records,
            destination,
            |saved| {
                saved.is_none_or(|old| {
                    declaration.is_some_and(|schema| {
                        Store::preserves_declaration(old, schema.persisted_text().as_bytes())
                    })
                })
            },
            |key, spec| {
                // A historical reply cannot answer a live request.
                if self.answers.contains_key(key) {
                    return None;
                }
                bounded(key, spec).ok()?;
                self.check_described(key, spec).ok()?;
                Some((key.clone(), spec.clone()))
            },
        );
        if matches!(checked, Err(Rejected::Waiting)) {
            return;
        }
        self.pending_restore.remove(c);
        let plan = match checked {
            Ok(plan) => plan,
            Err(reason) => {
                let why = match reason {
                    Rejected::Incompatible => "the saved and current declarations differ",
                    Rejected::Invalid => "the current type is not recoverable state",
                    Rejected::Refused => "a saved value does not satisfy its declaration",
                    Rejected::Waiting => unreachable!(),
                };
                self.refuse_history(c, why);
                return;
            }
        };
        let changes = plan.into_changes();
        if !self
            .records
            .fits(changes.len().saturating_add(usize::from(local_retention)))
        {
            self.refuse_history(c, "the decision sequence cannot fit this collection");
            return;
        }
        // Restore all rows or none. Publish retention only after the
        // Engine has accepted the batch, then disclose through the same
        // filter as a live record. Recovery never emits a fresh sample.
        let Ok(notices) = self.records.restore(changes) else {
            self.refuse_history(c, "a saved value cannot be installed");
            return;
        };
        if local_retention {
            self.keep_collection(c);
        }
        for event in notices {
            let key = match &event {
                super::Event::Created(row) => row.key.clone(),
                _ => unreachable!("a recovery requires an unused address"),
            };
            self.broadcast(event, Some(&key));
        }
    }
}
