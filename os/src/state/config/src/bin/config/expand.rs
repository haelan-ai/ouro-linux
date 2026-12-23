// SPDX-License-Identifier: MPL-2.0

//! Expanding: keeps every config document that holds expressions
//! expanded, in its owner's namespace, as `<namespace>.Expanded.v1/<document
//! id>`, such as `network.Expanded.v1/network.Hostname.v1.configuration`, so
//! values that read observed state follow it. Owners act on the expanded
//! form, and read nothing of another namespace's to get it; the document of
//! record keeps its expressions, each of which its applier was let read
//! when it was applied. See `config::expression`.
//!
//! When an expression stops expanding, because what it reads is gone or
//! has no such field, the last expanded form stays in use, and the
//! `config` namespace's condition `expanded` turns false, naming the
//! document and why. It is true while every document expands.
//!
//! It watches the whole store, since a document can read any namespace's
//! observed state, and keeps a copy of it to expand from.

use std::{
    collections::BTreeMap,
    error::Error,
    sync::{Arc, Mutex, MutexGuard},
    thread,
    time::Duration,
};

use config::{Document, NAMESPACE, expanded_type, expression};
use controller::{Controller, Trigger};
use store::{Collection, Event, Key, Record, SOCKET, client::Client};

/// Every record in the store, by namespace, type and ID, with its spec.
type Mirror = Arc<Mutex<BTreeMap<(String, String, String), Vec<u8>>>>;

#[derive(Default)]
pub struct Expand {
    mirror: Mirror,
    /// The namespaces it has claimed expanded documents in.
    claimed: std::collections::BTreeSet<String>,
}

impl Controller for Expand {
    fn name(&self) -> &str {
        "config"
    }

    /// None the runtime watches: expressions can read any namespace, so
    /// the plugin watches the whole store itself.
    fn inputs(&self) -> Vec<Collection> {
        Vec::new()
    }

    /// Its namespace alone, to set conditions there.
    fn claims(&self) -> Vec<Collection> {
        vec![Collection::in_namespace(NAMESPACE)]
    }

    /// Keeps the copy of the store, and runs again on each change.
    fn start(&mut self, trigger: Trigger) {
        let mirror = Arc::clone(&self.mirror);
        thread::spawn(move || {
            loop {
                if let Err(err) = follow(&mirror, &trigger) {
                    println!("config: watching the store failed: {err}; watching again");
                }
                thread::sleep(Duration::from_secs(1));
            }
        });
    }

    fn reconcile(&mut self, store: &mut Client) -> Result<(), Box<dyn Error>> {
        let mirror = lock(&self.mirror).clone();
        let mut expanded: BTreeMap<(String, String), String> = BTreeMap::new();
        let mut failed = Vec::new();
        for ((namespace, r#type, id), spec) in &mirror {
            // Config alone: the types whose published class is an intent
            // kept until replaced. The history's old documents aren't.
            let schema = (
                namespace.clone(),
                format!("{type}.schema"),
                "default".to_owned(),
            );
            let config = mirror.get(&schema).is_some_and(|schema| {
                let schema = String::from_utf8_lossy(schema);
                schema.starts_with("class: intent\n") && !schema.contains("\nlifetime:")
            });
            if !config {
                continue;
            }
            // The watch masks sensitive values: the document as it is, to
            // expand it for its owner.
            let real;
            let spec = if String::from_utf8_lossy(spec).contains(config::schema::MASK) {
                real = store
                    .get_sensitive(&Key::new(namespace, r#type, id))?
                    .map_or_else(|| spec.clone(), |record| record.spec);
                &real
            } else {
                spec
            };
            let Some(document) = document(namespace, r#type, spec) else {
                continue;
            };
            let mut lookup = |reference: &expression::Reference| {
                let key = (
                    reference.namespace().to_owned(),
                    reference.r#type.clone(),
                    reference.id.clone(),
                );
                let spec = mirror.get(&key)?;
                Some(expression::field(spec, &reference.field))
            };
            let observed = |ty: &str| {
                let schema = (
                    store::names::namespace(ty).to_owned(),
                    format!("{ty}.schema"),
                    "default".to_owned(),
                );
                store::links::is_type(ty)
                    && mirror
                        .get(&schema)
                        .is_some_and(|spec| store::observation::input(spec))
            };
            match expression::expand_with(&document, observed, &mut lookup) {
                Ok(done) => {
                    expanded.insert((namespace.clone(), document.id()), done.to_string());
                }
                Err(why) => failed.push((document.id(), why)),
            }
        }

        for ((namespace, id), text) in &expanded {
            if !self.claimed.contains(namespace) {
                store.claim_unmarked_described(
                    &[Collection::new(namespace, &expanded_type(namespace))],
                    &config::EXPANDED.published(&[], &[]),
                )?;
                self.claimed.insert(namespace.clone());
            }
            let key = Key::new(namespace, &expanded_type(namespace), id);
            match store.get_sensitive(&key)? {
                None => drop(store.create(key, store::door::text(text.clone()))?),
                Some(old) if old.spec != text.as_bytes() => {
                    drop(store.update(&key, old.version, store::door::text(text.clone()))?);
                }
                Some(_) => {}
            }
        }
        // A document gone, or without expressions now, has nothing to
        // expand. One that failed keeps its last expanded form.
        for namespace in &self.claimed {
            for old in store.list(&Collection::new(namespace, &expanded_type(namespace)))? {
                let kept = expanded.contains_key(&(namespace.clone(), old.key.id.clone()))
                    || failed.iter().any(|(id, _)| *id == old.key.id);
                if !kept {
                    store.delete(&old.key, old.version)?;
                }
            }
        }

        let reason = failed
            .iter()
            .map(|(id, why)| format!("{id}: {why}"))
            .collect::<Vec<_>>()
            .join("; ");
        config::NAMESPACE_DESCRIBED.describe(
            store,
            &[config::SAVED_CONDITION, config::EXPANDED_CONDITION],
        )?;
        // Judged from each document kept expanded.
        let expanded: Vec<String> = self
            .claimed
            .iter()
            .map(|namespace| Collection::of(&expanded_type(namespace)).every())
            .collect();
        store.set_condition_from(NAMESPACE, "expanded", failed.is_empty(), &reason, &expanded)?;
        Ok(())
    }
}

/// The caller already checked the published class and lifetime.
/// Keep any facet when recovering the document from its record.
fn document(namespace: &str, r#type: &str, spec: &[u8]) -> Option<Document> {
    if namespace == NAMESPACE || !String::from_utf8_lossy(spec).contains("${") {
        return None;
    }
    let document = Document::from_record(namespace, r#type, spec)?;
    expression::has_expressions(&document.spec).then_some(document)
}

/// Watches the whole store, keeping `mirror` a copy of it and pulling
/// `trigger` on each change, until the watch ends.
fn follow(mirror: &Mirror, trigger: &Trigger) -> Result<(), Box<dyn Error>> {
    let mut watch = Client::connect(SOCKET)?.watch_all()?;
    loop {
        match watch.next_event()? {
            Event::Snapshot(records) => {
                let mut all = lock(mirror);
                all.clear();
                for record in records {
                    all.insert(key(&record), record.spec);
                }
            }
            Event::Created(record) | Event::Updated(record) => {
                lock(mirror).insert(key(&record), record.spec);
            }
            Event::Deleted(record) => {
                lock(mirror).remove(&key(&record));
            }
            // Expressions read records, not conditions.
            Event::Condition(_) | Event::Cleared(_) => continue,
        }
        if !trigger.pull() {
            return Ok(());
        }
    }
}

fn key(record: &Record) -> (String, String, String) {
    let key = &record.key;
    (
        key.namespace().to_owned(),
        key.r#type.clone(),
        key.id.clone(),
    )
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
