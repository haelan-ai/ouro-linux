// SPDX-License-Identifier: MPL-2.0

//! An application can change several owners' settings. They judge in
//! parallel, so the answers must still describe the same proposed change
//! when they are brought together. No store lock is held while they work.

use super::{
    Collection, Error, Key, Phase, Read, Result, State, Store, Writer, Written, configuration::Role,
};
mod candidate;

use candidate::Candidate;
use protocol::review::Review;
use std::collections::{BTreeMap, BTreeSet};

/// A proposal and the first verdict observed for that exact proposal.
/// Replacing either after publication invalidates the decision.
struct Published {
    revision: u64,
    verdict: Option<u64>,
}

#[derive(PartialEq, Eq)]
struct Scope {
    judges: BTreeMap<Collection, (Writer, u64)>,
    settings: BTreeMap<Collection, (Writer, u64)>,
    versions: BTreeMap<Key, u64>,
}

impl Scope {
    fn capture(store: &Store, state: &State, namespaces: &BTreeSet<String>) -> Result<Self> {
        let mut judges = BTreeMap::new();
        let mut settings = BTreeMap::new();
        let claim = |c: &Collection| {
            state
                .claims
                .get(c)
                .copied()
                .zip(state.claims.generation(c))
                .ok_or_else(|| Error::Denied(format!("{c} is no longer claimed")))
        };
        for ns in namespaces {
            let judge = Collection::new(ns, &store.configuration().address(ns, Role::Verdict));
            let owner = claim(&judge)?;
            judges.insert(judge, owner);
            for (kind, lifetime) in &state.intents {
                if lifetime.is_none()
                    && kind.namespace() == ns
                    && state.claims.get(kind) == Some(&owner.0)
                {
                    settings.insert(kind.clone(), claim(kind)?);
                }
            }
        }
        let versions = state
            .records
            .keys()
            .filter(|k| settings.contains_key(&k.collection()))
            .map(|k| (k.clone(), state.records[k].version))
            .collect();
        Ok(Self {
            judges,
            settings,
            versions,
        })
    }
}

/// Only the store that opened the review can publish its proposals or
/// install its settings. Dropping an unfinished review installs nothing.
pub struct ConfigurationReview<'a> {
    store: &'a Store,
    namespaces: BTreeSet<String>,
    replacing: BTreeSet<Collection>,
    decisions: Review<Key, Scope, Candidate>,
    published: BTreeMap<Key, Published>,
}

fn distinct(documents: &[(Key, Vec<u8>)]) -> Result<()> {
    if documents
        .iter()
        .map(|(k, _)| k)
        .collect::<BTreeSet<_>>()
        .len()
        != documents.len()
    {
        return Err(Error::Denied("a configuration record appears twice".into()));
    }

    Ok(())
}

fn changed() -> Error {
    Error::Denied("the proposal, its owners, or their verdicts changed during review".into())
}

/// A record can hold lists or several documents. An approval must be one
/// unambiguous statement. Never select the first or last of several votes.
fn accepts(spec: &[u8]) -> bool {
    Read::declaration(spec).is_some_and(|message| {
        message.get("verdict").and_then(yaml::Value::as_str) == Some("accept")
    })
}

impl ConfigurationReview<'_> {
    /// Settings that survive an approval, including those whose owner
    /// might reconnect while the review waits. For sizing history only.
    pub fn retained_settings(&self) -> Vec<crate::Record> {
        self.store.state().retained_settings(&self.replacing)
    }

    /// Proposal addresses follow the input order. The caller can route
    /// them to their owners but cannot supply their contents separately.
    pub fn proposals(&self) -> &[Key] {
        self.decisions.keys()
    }

    /// Save the revision issued at creation. A later edit at this address
    /// cannot stand in for the proposal that was sent to the owner.
    pub fn propose(&mut self, writer: Writer, key: &Key) -> Result<()> {
        let candidate = self.decisions.candidate(key).ok_or_else(changed)?;
        if self.published.contains_key(key) {
            return Err(changed());
        }
        let spec = candidate.question();
        // Revisions are local to a key. Require a vacant answer in the
        // same critical section as proposal creation to establish order.
        let mut state = self.store.state();
        if state.records.contains_key(&self.store.answer_to(key)) {
            return Err(changed());
        }
        let record = Store::create_locked(&mut state, writer.into(), key.clone(), spec)?;
        self.published.insert(
            key.clone(),
            Published {
                revision: record.version,
                verdict: None,
            },
        );
        Ok(())
    }

    /// Poll the exact owner answers in proposal order. A missing answer
    /// remains pending. Once an owner has answered, remember that revision
    /// even if another owner takes longer to decide.
    pub fn verdicts(&mut self) -> Vec<Option<String>> {
        self.decisions
            .keys()
            .iter()
            .map(|key| {
                let published = self.published.get_mut(key)?;
                let answer = self.store.get(&self.store.answer_to(key))?;
                Read::of(&answer.spec).get("verdict")?;
                published.verdict.get_or_insert(answer.version);
                Some(String::from_utf8_lossy(&answer.spec).into_owned())
            })
            .collect()
    }

    /// Close a review that stopped before the final vote check. The host
    /// keeps the explanation. The Engine links the refused proposal addresses
    /// before the intake withdraws them. No setting can change on this path.
    pub fn refuse(self) {
        self.store
            .state()
            .records
            .refuse_review(self.decisions.keys().to_vec());
    }

    /// Only this final check authorizes publication, while the store
    /// excludes other writes. No replacement body enters through this call.
    pub fn commit(self) -> Result<()> {
        let mut state = self.store.state();
        let keys = self.decisions.keys().to_vec();
        let approval = (|| {
            let current = Scope::capture(self.store, &state, &self.namespaces)?;
            let approved = self
                .decisions
                .finish(&current, |key, _| {
                    let proposed = state.records.get(key).ok_or(())?;
                    let published = self.published.get(key).ok_or(())?;
                    let answer = state.records.get(&self.store.answer_to(key)).ok_or(())?;
                    (proposed.phase == Phase::Active
                        && proposed.version == published.revision
                        && answer.phase == Phase::Active
                        && Some(answer.version) == published.verdict
                        && accepts(&answer.spec))
                    .then_some(())
                    .ok_or(())
                })
                .map_err(|_| changed())?;

            // Only candidates returned by the Engine can reach the store.
            // Keep proposal order for the audit trail and reader notices.
            let mut basis = Vec::new();
            let mut documents = Vec::new();
            for (key, candidate) in approved.into_changes() {
                let published = &self.published[&key];
                basis.push((key.clone(), published.revision));
                basis.push((
                    self.store.answer_to(&key),
                    published.verdict.ok_or_else(changed)?,
                ));
                if let Some(document) = candidate.document() {
                    documents.push(document);
                }
            }
            distinct(&documents)?;
            Ok((current, documents, basis))
        })();
        // A missing answer or a changed scope is a decision too. Keep
        // the addresses in the journal without notifying setting readers.
        let (current, documents, basis) =
            approval.inspect_err(|_| state.records.refuse_review(keys))?;
        let types: Vec<_> = current.settings.into_keys().collect();
        state.replace_configuration(&types, &documents, basis)
    }
}

impl Store {
    fn answer_to(&self, proposal: &Key) -> Key {
        let ns = proposal.namespace();
        Key::new(
            ns,
            &self.configuration().address(ns, Role::Verdict),
            &proposal.id,
        )
    }

    /// Freeze the scope before publishing the first question. Review
    /// accepts complete settings or one explicit clear. The store derives
    /// every proposal address and verdict address from that single input.
    pub fn review_configuration(
        &self,
        number: u64,
        change: crate::configuration::Change,
    ) -> Result<ConfigurationReview<'_>> {
        let candidates = candidate::prepare(self, number, change)?;
        let namespaces = candidates
            .iter()
            .map(|(k, _)| k.namespace().to_owned())
            .collect();
        let state = self.state();
        let scope = Scope::capture(self, &state, &namespaces)?;
        for (proposal, candidate) in &candidates {
            if let Candidate::Setting { key, .. } = candidate
                && !scope.settings.contains_key(&key.collection())
            {
                return Err(Error::Denied(format!(
                    "{key} isn't among the types written"
                )));
            }
            if state.records.contains_key(proposal)
                || state.records.contains_key(&self.answer_to(proposal))
            {
                return Err(changed());
            }
        }
        // Only these exact collections are replaced by a successful
        // review. An unclaimed setting in the same namespace survives.
        let replacing = scope.settings.keys().cloned().collect();
        let decisions = Review::open(candidates, scope).map_err(|_| changed())?;
        Ok(ConfigurationReview {
            store: self,
            namespaces,
            replacing,
            decisions,
            published: BTreeMap::new(),
        })
    }

    /// The config types in the same namespace as `owner` that its writer
    /// holds. Read the claim and the lifetimes together, so a disconnect
    /// cannot make a partial list look complete.
    pub fn config_types(&self, owner: &Collection) -> Result<Vec<Collection>> {
        let state = self.state();
        let writer = state
            .claims
            .get(owner)
            .ok_or_else(|| Error::Denied(format!("{owner} is no longer claimed")))?;
        Ok(state
            .settings(owner.namespace(), *writer)
            .cloned()
            .collect())
    }

    /// The intake uses this snapshot for history and for comparing an
    /// edit with its parent. A remote reader also needs a scope check
    /// under this same lock, before any documents are selected.
    pub fn configuration_snapshot(
        &self,
        namespace: Option<&str>,
    ) -> (
        Vec<crate::Record>,
        std::sync::Arc<crate::sensitive::Sensitive>,
    ) {
        self.state()
            .configuration_snapshot(self.configuration(), namespace)
    }

    /// A request leaves every setting in place. Allow for the largest
    /// configuration its history could include if all writers reconnect.
    /// Only the live snapshot above is eligible for publication.
    pub fn retained_settings(&self) -> Vec<crate::Record> {
        self.state().retained_settings(&BTreeSet::new())
    }

    /// Seed a local test fixture without running the intake or owner.
    #[cfg(any(test, feature = "fixtures"))]
    pub fn write_intents(&self, types: &[Collection], documents: &[(Key, Vec<u8>)]) -> Result<()> {
        distinct(documents)?;
        self.state()
            .replace_configuration(types, documents, Vec::new())
    }
}

impl State {
    // A writer's departure clears its claim and lifetime. The schema
    // keeps the setting's class until the last record retires.
    fn retained_settings(&self, replacing: &BTreeSet<Collection>) -> Vec<crate::Record> {
        self.records
            .values()
            .filter(|record| {
                let kind = record.key.collection();
                !replacing.contains(&kind)
                    && self
                        .published
                        .schema(&kind)
                        .is_some_and(|schema| schema.kind() == crate::described::Kind::Config)
            })
            .cloned()
            .collect()
    }

    fn settings<'a>(
        &'a self,
        namespace: &'a str,
        writer: Writer,
    ) -> impl Iterator<Item = &'a Collection> {
        self.intents.iter().filter_map(move |(kind, lifetime)| {
            (lifetime.is_none()
                && kind.namespace() == namespace
                && self.claims.get(kind) == Some(&writer))
            .then_some(kind)
        })
    }

    // The verdict owner, its permanent settings, each value and the
    // masking rules must describe a single instant, even on disconnect.
    pub(crate) fn configuration_snapshot(
        &mut self,
        bindings: crate::configuration::Bindings,
        namespace: Option<&str>,
    ) -> (
        Vec<crate::Record>,
        std::sync::Arc<crate::sensitive::Sensitive>,
    ) {
        let mut records = Vec::new();
        for (owner, writer) in self.claims.iter() {
            if namespace.is_none_or(|ns| ns == owner.namespace())
                && bindings.role(owner.namespace(), &owner.r#type) == Some(Role::Verdict)
            {
                for kind in self.settings(owner.namespace(), *writer) {
                    records.extend(self.list(kind));
                }
            }
        }
        (records, self.masks(bindings))
    }

    fn replace_configuration(
        &mut self,
        types: &[Collection],
        documents: &[(Key, Vec<u8>)],
        basis: Vec<(Key, u64)>,
    ) -> Result<()> {
        for r#type in types {
            match self.intents.get(r#type) {
                Some(None) => {}
                _ => return Err(Error::Denied(format!("{type} isn't config"))),
            }
        }
        if let Some((key, _)) = documents
            .iter()
            .find(|(key, _)| !types.contains(&key.collection()))
        {
            return Err(Error::Denied(format!(
                "{key} isn't among the types written"
            )));
        }
        let stale: Vec<Key> = self
            .records
            .keys()
            .filter(|key| types.iter().any(|t| key.is_in(t)))
            .filter(|key| !documents.iter().any(|(kept, _)| kept == *key))
            .cloned()
            .collect();
        let events = self.records.configure(stale, basis, documents)?;
        for event in events {
            self.notify(event);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
