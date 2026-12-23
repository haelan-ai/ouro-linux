// SPDX-License-Identifier: MPL-2.0

//! A checkpoint for a declared pair across writer connections. The pin is
//! supplied independently of the bytes being opened. This offline rehearsal
//! assumes a quiescent store and a complete trusted history. It never writes
//! the boot selection, the history or a live request.
use super::{Entry, Plan, last_release};
use crate::{Collection, Event, Key, Phase, Record, Store};
use protocol::history::{Hash, History, Object};
use std::collections::BTreeMap;

#[derive(Debug, PartialEq, Eq)]
pub enum Refusal {
    Contract,
    Untrusted,
    Incomplete,
    Occupied,
    Cause,
}

/// An answer names an immutable admission change. A watch position or
/// connection number has meaning only inside a single run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    Observation,
    Answer(Hash),
}

pub enum Display {
    Mixed,
    Observation,
    Result,
}

pub struct View<'a> {
    pub display: Display,
    pub address: Key,
    pub original: &'a Record,
    pub origin: Origin,
}

type Rows = BTreeMap<Key, (Record, Origin)>;

/// Evidence about rows that survived the last boot. No caller grant,
/// writer connection or monotonic deadline can be restored from it.
#[derive(Debug)]
pub struct Recovered {
    head: Hash,
    pair: super::Binding,
    display: super::Binding,
    writer: crate::Writer,
    rows: Rows,
    // Revisions are local to this run. A freshly restored table starts
    // its own sequence, then remembers removals as they happen.
    retired: BTreeMap<Key, u64>,
}

impl Recovered {
    #[cfg(test)]
    pub(super) fn origin(&self, key: &Key) -> Option<Origin> {
        self.rows.get(key).map(|(_, why)| *why)
    }

    /// The calling rehearsal supplies the current reader's grants. Check
    /// the source before producing either layout, including the cause.
    pub fn read(&self, key: &Key, grants: &[String], separate: bool) -> Option<View<'_>> {
        if !pki::may(grants, 'r', &self.pair.result.r#type, pki::Class::State) {
            return None;
        }
        let (row, why) = self.rows.get(key)?;
        let (display, address) = match (separate, why) {
            (false, _) => (Display::Mixed, key.clone()),
            (true, Origin::Observation) => (Display::Observation, key.clone()),
            (true, Origin::Answer(_)) => (Display::Result, self.display.key(&key.id)),
        };
        Some(View {
            display,
            address,
            original: row,
            origin: *why,
        })
    }

    /// Only changes to surviving rows. A later creation, even at the
    /// same key, needs fresh evidence from the current writer's trace.
    pub fn follow(&mut self, event: &Event) -> Result<(), Refusal> {
        let (new, deleted) = match event {
            Event::Updated(r) => (r, false),
            Event::Deleted(r) => (r, true),
            _ => return Err(Refusal::Cause),
        };
        let (old, _) = self.rows.get_mut(&new.key).ok_or(Refusal::Cause)?;
        if deleted && (old == new || last_release(old, new)) {
            self.rows.remove(&new.key);
            self.retired.insert(new.key.clone(), new.version);
        } else if !deleted && old.version.checked_add(1) == Some(new.version) {
            *old = new.clone();
        } else {
            return Err(Refusal::Cause);
        }
        Ok(())
    }
}

/// Encoded separately from the unchanged history objects. Pin this tree
/// together with the history it names. A hash read from the same untrusted
/// package would provide no freshness.
#[derive(Debug)]
pub struct Checkpoint {
    pub bytes: Vec<u8>,
    pub pin: Hash,
}

fn blob(bytes: &[u8]) -> Result<Hash, Refusal> {
    let text = std::str::from_utf8(bytes).map_err(|_| Refusal::Incomplete)?;
    Ok(Object::Blob(text.to_owned()).hash())
}

fn schema(c: &Collection) -> Key {
    Key::new(&c.namespace, &format!("{}.schema", c.r#type), "default")
}

struct Snapshot {
    head: Hash,
    tree: BTreeMap<String, Hash>,
    rows: BTreeMap<Key, Vec<u8>>,
    admissions: BTreeMap<String, Hash>,
}

impl Plan {
    /// Reconcile against the final persisted listing, after the applies
    /// that give replies their causes. Never substitute an older head.
    fn snapshot(&self, store: &Store, history: &History) -> Result<Snapshot, Refusal> {
        use Refusal::*;
        let mut parent = None;
        let mut admissions = BTreeMap::new();
        for (i, (hash, change)) in history.changes().enumerate() {
            if change.parent != parent || change.number != i as u64 + 1 {
                return Err(Incomplete);
            }
            // Check older persisted trees too. An intact head alone
            // cannot show what a deleted row used to contain.
            if let Some(expected) = change.records {
                let hashes = history
                    .records_at(&hash)
                    .into_iter()
                    .map(|(k, v)| (k, Object::Blob(v).hash()))
                    .collect();
                if Object::Tree(hashes).hash() != expected
                    || !history
                        .snapshot(&hash)
                        .iter()
                        .any(|b| Hash::of(b) == expected)
                {
                    return Err(Incomplete);
                }
            }
            parent = Some(hash);
            if let Some(key) = &change.intent {
                admissions.insert(key.clone(), hash);
            }
        }
        let head = parent.ok_or(Incomplete)?;
        let saved = history.records_at(&head);
        history
            .change(&head)
            .and_then(|c| c.records)
            .ok_or(Incomplete)?;
        let request = &self.before.request;
        let output = &self.before.result;
        let state = store.state();
        if state.results.get(request) != Some(output) || !state.persisted.contains(output) {
            return Err(Contract);
        }
        let mut tree = BTreeMap::from([("head".to_owned(), head)]);
        for c in [request, output] {
            if state.claims.get(c) != Some(&self.writer) {
                return Err(Contract);
            }
            let key = schema(c);
            let bytes = &state.records.get(&key).ok_or(Contract)?.spec;
            tree.insert(key.to_string(), blob(bytes)?);
        }
        let mut rows = BTreeMap::new();
        for (address, text) in &saved {
            let key = crate::links::key(address).ok_or(Incomplete)?;
            if key.is_in(output) {
                if key.id.is_empty()
                    || key.to_string() != *address
                    || state.check_described(&key, text.as_bytes()).is_err()
                {
                    return Err(Contract);
                }
                rows.insert(key, text.as_bytes().to_vec());
            }
        }
        let description = schema(output);
        if !rows.is_empty() || saved.contains_key(&description.to_string()) {
            let stored = saved.get(&description.to_string()).ok_or(Incomplete)?;
            if stored.as_bytes() != state.records[&description].spec {
                return Err(Contract);
            }
        }
        Ok(Snapshot {
            head,
            tree,
            rows,
            admissions,
        })
    }

    fn mark(&self, image: &mut Snapshot, key: &Key, why: Origin) -> Result<(), Refusal> {
        let (label, hash) = match why {
            Origin::Observation => ("observation", blob(&image.rows[key])?),
            Origin::Answer(hash) => {
                let request = format!("{}/{}", self.before.request.r#type, key.id);
                if image.admissions.get(&request) != Some(&hash) {
                    return Err(Refusal::Cause);
                }
                ("answer", hash)
            }
        };
        image.tree.insert(format!("{label} {key}"), hash);
        Ok(())
    }

    /// For a new boot supply its recovered survivors plus the ordered
    /// events for newly admitted or independently created records.
    pub fn checkpoint(
        &self,
        store: &mut Store,
        history: &History,
        prior: Option<&Recovered>,
        entries: &[Entry],
    ) -> Result<Checkpoint, Refusal> {
        use Refusal::*;
        let mut image = self.snapshot(store, history)?;
        let mut rows = match prior {
            Some(prev)
                if history.change(&prev.head).is_some()
                    && prev.pair == self.before
                    && prev.writer == self.writer =>
            {
                prev.rows.clone()
            }
            Some(_) => return Err(Untrusted),
            None => Rows::new(),
        };
        let retired = prior.map(|p| p.retired.clone()).unwrap_or_default();
        let new = self.project_since(entries, retired).map_err(|_| Cause)?;
        let mut last = prior
            .and_then(|p| history.change(&p.head))
            .map_or(0, |c| c.number);
        for row in new {
            if let Event::Created(r) = &row.original.event
                && r.key.is_in(&self.before.request)
            {
                let hash = row.original.history.ok_or(Cause)?;
                let change = history.change(&hash).ok_or(Cause)?;
                let (who, _) = crate::server::vouched(&r.spec).ok_or(Cause)?;
                if who.is_empty()
                    || who != change.requester
                    || change.number <= last
                    || change.intent.as_deref() != Some(&format!("{}/{}", r.key.r#type, r.key.id))
                {
                    return Err(Cause);
                }
                last = change.number;
            }
            let r = match &row.original.event {
                Event::Created(r) | Event::Updated(r) => r,
                Event::Deleted(r) => {
                    if r.key.is_in(&self.before.result) {
                        rows.remove(&r.key);
                    }
                    continue;
                }
                _ => return Err(Cause),
            };
            if !r.key.is_in(&self.before.result) {
                continue;
            }
            if prior.is_some_and(|p| p.rows.contains_key(&r.key)) {
                return Err(Cause);
            }
            let origin = match row.admission {
                None => Origin::Observation,
                Some(pos) => Origin::Answer(entries[pos].history.ok_or(Cause)?),
            };
            rows.insert(r.key.clone(), (r.clone(), origin));
        }
        // No row is inferred from absence in a possibly lagging watch.
        let state = store.state();
        let output = &self.before.result;
        if rows.len() != image.rows.len()
            || rows.len() != state.records.keys().filter(|k| k.is_in(output)).count()
        {
            return Err(Incomplete);
        }
        for (key, (r, why)) in &rows {
            if image.rows.get(key) != Some(&r.spec)
                || state.records.get(key) != Some(r)
                || r.phase != Phase::Active
                || !r.finalizers.is_empty()
            {
                return Err(Incomplete);
            }
            let reserved = state.answers.get(key).and_then(|req| state.asked.get(req));
            if prior.is_some_and(|p| p.rows.contains_key(key)) {
                if reserved.is_some() {
                    return Err(Cause);
                }
            } else {
                match (why, reserved) {
                    (Origin::Observation, None) => (),
                    (Origin::Answer(_), Some(p)) if p.owns_result() && p.writer == self.writer => {}
                    _ => return Err(Cause),
                }
            }
            self.mark(&mut image, key, *why)?;
        }
        let object = Object::Tree(image.tree);
        let bytes = object.encode();
        if Object::decode(&bytes).as_ref() != Some(&object) {
            return Err(Incomplete);
        }
        Ok(Checkpoint {
            pin: object.hash(),
            bytes,
        })
    }

    /// Rehearse on a fresh store after the destination has made its own
    /// claims. Validate the complete image before using ordinary restore.
    /// A refused checkpoint leaves the destination's existing rows alone.
    pub fn recover(
        &self,
        store: &mut Store,
        history: &History,
        pin: Hash,
        bytes: &[u8],
    ) -> Result<Recovered, Refusal> {
        use Refusal::*;
        if Hash::of(bytes) != pin {
            return Err(Untrusted);
        }
        let Some(Object::Tree(witness)) = Object::decode(bytes) else {
            return Err(Incomplete);
        };
        let mut image = self.snapshot(store, history)?;
        if witness.get("head") != Some(&image.head) {
            return Err(Untrusted);
        }
        let output = &self.before.result;
        {
            let state = store.state();
            if state
                .records
                .keys()
                .any(|k| k.is_in(output) || k.is_in(&self.before.request))
                || state.answers.keys().any(|k| k.is_in(output))
                || state.pending_restore.contains_key(output)
            {
                return Err(Occupied);
            }
        }
        let mut origins = BTreeMap::new();
        for key in image.rows.keys().cloned().collect::<Vec<_>>() {
            let why = match (
                witness.get(&format!("answer {key}")),
                witness.get(&format!("observation {key}")),
            ) {
                (Some(hash), None) => Origin::Answer(*hash),
                (None, Some(_)) => Origin::Observation,
                _ => return Err(Cause),
            };
            self.mark(&mut image, &key, why)?;
            origins.insert(key, why);
        }
        if image.tree != witness {
            return Err(Contract);
        }
        let mut rows = Rows::new();
        if !image.rows.is_empty() {
            let mut batch: Vec<_> = image.rows.into_iter().collect();
            let description = schema(output);
            batch.push((
                description.clone(),
                store.get(&description).ok_or(Contract)?.spec,
            ));
            store.restore(batch);
            for (key, why) in origins {
                let record = store.get(&key).ok_or(Incomplete)?;
                rows.insert(key, (record, why));
            }
        }
        Ok(Recovered {
            head: image.head,
            pair: self.before.clone(),
            display: self.after.clone(),
            writer: self.writer,
            rows,
            retired: BTreeMap::new(),
        })
    }
}
