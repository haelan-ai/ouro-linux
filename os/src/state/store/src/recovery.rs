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

/// A missing snapshot and an authenticated empty snapshot are different
/// states. A refusal survives retries and later successful collections.
#[derive(Default)]
pub(super) enum Restoration {
    #[default]
    Unreported,
    Submitted,
    Refused(BTreeSet<Collection>),
}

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
            let c = Collection::new(key.namespace(), ty);
            let batch = batches.entry(c.clone()).or_default();
            if !names::is_type(ty)
                || names::namespace(ty) != key.namespace()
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
        if !local && matches!(state.restoration, Restoration::Unreported) {
            state.restoration = Restoration::Submitted;
        }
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
                // Newer observations win at each address. They cannot
                // make an incompatible declaration safe for history.
                if let Some(saved) = batch.declaration()
                    && let Some(live) = state.published.schema(&c)
                    && !Store::preserves_declaration(saved, live.persisted_text().as_bytes())
                {
                    state.refuse_history(&c, "the saved and current declarations differ");
                }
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
        // No intermediate prefix of the snapshot can authorize a boot.
        state.report_restoration();
    }
}

impl State {
    fn keep_collection(&mut self, collection: &Collection) {
        self.recovering.insert(collection.clone());
        self.persisted.insert(collection.clone());
        if matches!(&self.restoration, Restoration::Refused(blocked) if blocked.contains(collection))
        {
            return;
        }
        if let Some(event) = self
            .published
            .add(&mut self.records, collection, "persist: yes")
        {
            self.notify(event);
        }
    }

    fn refuse_history(&mut self, c: &Collection, why: &str) {
        if !matches!(self.restoration, Restoration::Unreported) {
            if let Restoration::Refused(blocked) = &mut self.restoration {
                blocked.insert(c.clone());
            } else {
                self.restoration = Restoration::Refused(BTreeSet::from([c.clone()]));
            }
            // Keep live rows in memory, but never let the history writer
            // mistake a refused batch for an authoritative empty list.
            // The lock covers the refusal and the change of declaration.
            if let Some(event) = self.published.suspend_checkpoint(&mut self.records, c) {
                self.notify(event);
            }
        }
        let error = Error::Denied(format!("{c}: {why}"));
        let _ = self.gated::<()>(c.namespace(), &[format!("{c}/*")], Err(error));
    }

    pub(super) fn resume(&mut self, c: &Collection) {
        // Grant recovery permission before checking a waiting batch.
        // Publish the persistence mark only once that check has finished.
        // A watch can see intermediate events even under the store lock.
        self.recovering.insert(c.clone());
        if self.pending_restore.contains_key(c) {
            self.recover(c, false);
        } else {
            self.keep_collection(c);
        }
        self.report_restoration();
    }

    fn report_restoration(&mut self) {
        let (status, reason, source) = match &self.restoration {
            Restoration::Unreported => return,
            Restoration::Refused(blocked) => {
                (false, "a saved collection was refused", blocked.first())
            }
            Restoration::Submitted => match self.pending_restore.keys().next() {
                Some(c) => (
                    false,
                    "waiting for a compatible writer of saved records",
                    Some(c),
                ),
                None => (
                    true,
                    "all collections in the submitted snapshot passed recovery",
                    None,
                ),
            },
        };
        // Condition sources are filtered for each reader. The public
        // reason never embeds a private collection name or record value.
        let links = source
            .filter(|c| names::is_type(&c.r#type) && names::namespace(&c.r#type) == c.namespace())
            .map(|c| format!("{c}/*"))
            .into_iter()
            .collect::<Vec<_>>();
        self.report_condition(
            super::Writer::STORE,
            "node",
            super::RESTORED,
            status,
            reason,
            &links,
        )
        .expect("the store exclusively publishes the recovery judgment");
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
        let publish = local_retention || !self.persisted.contains(c);
        if !self
            .records
            .fits(changes.len().saturating_add(usize::from(publish)))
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
        if publish {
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
