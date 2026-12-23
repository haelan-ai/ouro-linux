// SPDX-License-Identifier: MPL-2.0

//! Browsing the store: its records as tables to move through, one level
//! at a time, from a watch of the whole store. The top lists the
//! namespaces, a namespace its kinds, a kind its records, desired beside
//! observed, and one record shows in full. The arrows move, Enter opens
//! and Esc goes back.
//!
//! It only reads and draws, so the node's own console and cli's share
//! it: each brings its own terminal, puts its own line on top and its own
//! keys at the foot, and cli adds what changes the node.

pub mod class;
pub mod console;
pub mod focus;
pub mod mark;
pub mod marked;
pub mod node;
pub mod systems;

pub use console::{Console, Tab};

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    time::{Duration, Instant},
};

use config::yaml::Value;
use screen::{Key as Press, Line, fit, spread};
use store::{Collection, Condition, Event, Key, Phase, Record};
use wizard::kind;

use crate::class::Class;

/// How long a row stays lit after it changes.
pub const LIT: Duration = Duration::from_secs(1);

/// Where an observed record comes from.
#[derive(Debug, PartialEq, Eq)]
pub enum Origin {
    /// The desired record whose config controls it, and the observed
    /// records on the way, the start first.
    Config(Key, Vec<Key>),
    /// The kernel, which nobody configures, and the records on the way.
    Kernel(Vec<Key>),
    /// No source is recorded, or the chain breaks.
    Unknown,
}

/// A store key written as it displays, `<namespace>/<type>/<id>`, as the
/// one address reader reads it (`store::links::key`). The ID may hold `/`;
/// the namespace and type never do.
pub fn parse_key(text: &str) -> Option<Key> {
    store::links::key(text)
}

/// Where the console is in the store, from the top down.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Level {
    /// Every namespace.
    Store,
    /// The kinds in one namespace.
    Namespace(String),
    /// The records of an exact facet, or all the visible facets of a
    /// versioned subject such as `network.Link.v1`.
    Type(Collection),
    /// One record of a type, desired and observed, in full.
    Record(Collection, String),
}

impl Level {
    /// The level above, if any.
    pub fn up(&self) -> Option<Self> {
        match self {
            Self::Store => None,
            Self::Namespace(_) => Some(Self::Store),
            Self::Type(records) => Some(Self::Namespace(records.namespace.clone())),
            Self::Record(records, _) => Some(Self::Type(records.clone())),
        }
    }

    /// The level below, through the entry named `name`, if any.
    pub fn down(&self, name: &str) -> Option<Self> {
        match self {
            Self::Store => Some(Self::Namespace(name.to_owned())),
            Self::Namespace(namespace) => Some(Self::Type(Collection::new(namespace, name))),
            Self::Type(records) => Some(Self::Record(records.clone(), name.to_owned())),
            Self::Record(..) => None,
        }
    }

    /// Whether `key` is under this level.
    pub fn holds(&self, key: &Key) -> bool {
        match self {
            Self::Store => true,
            Self::Namespace(namespace) => key.namespace == *namespace,
            Self::Type(records) => key.namespace == records.namespace && belongs(records, key),
            // A record's kind's schema describes it too.
            Self::Record(records, id) => {
                key.namespace == records.namespace
                    && belongs(records, key)
                    && (key.id == *id || is_schema(&key.r#type))
            }
        }
    }

    /// The name `key` has as an entry at this level.
    pub fn entry<'a>(&self, key: &'a Key) -> &'a str {
        match self {
            Self::Store => &key.namespace,
            Self::Namespace(_) => desired(&key.r#type),
            Self::Type(_) | Self::Record(..) => &key.id,
        }
    }
}

/// The store as the watch last gave it, and where in it the person is.
pub struct Browser {
    /// Every record, in key order: namespace, then type, then ID.
    pub rows: BTreeMap<Key, Row>,
    pub level: Level,
    /// The entry last selected at each level, so going back finds it.
    pub selected: HashMap<Level, String>,
    /// Whether a snapshot has arrived yet.
    pub synced: bool,
    /// Each namespace's conditions, by namespace and name, with when each
    /// last changed status while the console was watching.
    pub conditions: BTreeMap<(String, String), (Condition, Option<Instant>)>,
    /// What is typed after `/`, while a search is being typed.
    pub searching: Option<screen::Input>,
    /// The last search, for `n` and `N`.
    pub search: Option<String>,
    /// What the last key or action came to, shown beside the keys.
    pub status: Option<String>,
}

#[cfg(test)]
#[test]
fn the_browser_preserves_distinct_facets_even_when_the_ids_match() {
    let ns = "lab.remote";
    let id = "west:10.0.0.1/24";
    let config = "lab.remote.Gauge.v2.configuration";
    let reading = "lab.remote.Gauge.v2.telemetry";
    let result = "lab.remote.Gauge.v2.result";
    let row = |ty: &str, id: &str, body: &str| Record {
        key: Key::new(ns, ty, id),
        spec: body.as_bytes().to_vec(),
        version: 1,
        phase: Phase::Active,
        finalizers: vec![],
    };
    let mut browser = Browser::new(Level::Namespace(ns.into()));
    let mut records = Vec::new();
    for (ty, class, value) in [
        (config, "intent", "wanted"),
        (reading, "state", "measured"),
        (result, "state", "answered"),
    ] {
        records.push(row(
            &format!("{ty}.schema"),
            config::ONLY,
            &format!("class: {class}\n"),
        ));
        records.push(row(ty, id, value));
    }
    browser.apply(Event::Snapshot(records), Instant::now());
    assert_eq!(browser.names(), [config, result, reading]);
    assert_eq!(browser.classes(ns), (1, 2));
    let source = Collection::new(ns, config);
    assert_eq!(
        browser.configuration_for(&Key::new(ns, reading, id)),
        Some(source.clone())
    );
    assert!(browser.pair(&source, id).1.is_none());
    browser.level = Level::Record(Collection::new(ns, "lab.remote.Gauge.v2"), id.into());
    let detail: Vec<_> = browser.detail(100).iter().map(Line::text).collect();
    for ty in [config, result, reading] {
        assert!(detail.iter().any(|line| line.contains(ty)), "{detail:?}");
    }
    browser.level = Level::Type(Collection::new(ns, result));
    assert_eq!(browser.schemas().count(), 0);
    assert_eq!(browser.names(), [id]);
    browser.level = Level::Type(source.clone());
    assert_eq!(browser.schemas().count(), 1);
    browser.rows.remove(&Key::new(ns, result, id));
    assert_eq!(
        browser.pair(&source, id).1.unwrap().record.key.r#type,
        reading
    );
}

#[test]
fn a_new_watch_replaces_conditions_and_still_highlights_changed_records() {
    let mut browser = Browser::new(Level::Store);
    let now = Instant::now();
    let later = now + LIT;
    let key = Key::new("garden", "garden.Light.v1.state", "bed");
    let snapshot = |version| {
        Event::Snapshot(vec![Record {
            key: key.clone(),
            version,
            spec: Vec::new(),
            phase: Phase::Active,
            finalizers: Vec::new(),
        }])
    };
    let ready = |status| {
        Event::Condition(Condition {
            namespace: "node".into(),
            name: "ready".into(),
            status,
            reason: String::new(),
            since: String::new(),
            source: Vec::new(),
        })
    };
    browser.apply(snapshot(1), now);
    browser.apply(ready(false), now);
    browser.apply(ready(true), now);
    assert_eq!(browser.readiness(), "ready");
    assert_eq!(browser.condition_line("node", false).1, Some(now));
    assert_eq!(browser.rows[&key].changed, None);

    // A writer can disappear during the gap. The new watch will never
    // send a clearance for a condition it did not see.
    browser.apply(snapshot(2), later);
    assert!(browser.readiness().is_empty());
    assert_eq!(browser.names(), ["garden"]);
    assert_eq!(browser.rows[&key].changed, Some(later));

    // A first report establishes a baseline. Only the next transition
    // deserves a highlight.
    browser.apply(ready(false), later);
    assert_eq!(browser.readiness(), "not ready");
    assert_eq!(browser.condition_line("node", false).1, None);
    browser.apply(ready(true), later);
    assert_eq!(browser.condition_line("node", false).1, Some(later));
}

#[test]
fn a_whole_subject_pairs_unique_rows_without_becoming_an_edit_target() {
    let ns = "farm.east";
    let subject = Collection::new(ns, "farm.east.Level.v2");
    let setting = Collection::new(ns, "farm.east.Level.v2.configuration");
    let reading = Collection::new(ns, "farm.east.Level.v2.telemetry");
    let row = |ty: &str, id: &str, body: &str| Record {
        key: Key::new(ns, ty, id),
        spec: body.as_bytes().to_vec(),
        version: 1,
        phase: Phase::Active,
        finalizers: vec![],
    };
    let mut browser = Browser::new(Level::Type(subject.clone()));
    browser.apply(
        Event::Snapshot(vec![
            row(
                "farm.east.Level.v2.configuration.schema",
                config::ONLY,
                "class: intent\n",
            ),
            row(
                "farm.east.Level.v2.telemetry.schema",
                config::ONLY,
                "class: state\n",
            ),
            row(&setting.r#type, "a", "level: 50\n"),
            row(&reading.r#type, "a", "level: 38\n"),
            row(&reading.r#type, "b", "level: 41\n"),
        ]),
        Instant::now(),
    );
    assert_eq!(browser.names(), ["a", "b"]);
    assert_eq!(browser.schemas().count(), 0);
    let (left, right) = browser.pair(&subject, "a");
    assert_eq!(left.unwrap().record.key.r#type, setting.r#type);
    assert_eq!(right.unwrap().record.key.r#type, reading.r#type);
    browser.level = Level::Type(setting.clone());
    assert_eq!(browser.names(), ["a"]);
    assert_eq!(browser.schemas().count(), 1);
    browser.level = Level::Type(reading.clone());
    assert_eq!(browser.schemas().count(), 0);
    assert!(browser.pair(&reading, "a").0.is_none());
    browser.apply(
        Event::Created(row(
            "farm.east.Level.v2.fallback.schema",
            config::ONLY,
            "class: intent\n",
        )),
        Instant::now(),
    );
    assert!(browser.pair(&subject, "a").0.is_none());
    assert!(browser.pair(&setting, "a").0.is_some());
}

/// A request's published relationship takes precedence over ordinary
/// configuration and observation pairing.
fn observed_key(rows: &BTreeMap<Key, Row>, key: &Key) -> Option<Key> {
    let schema = Key::new(
        &key.namespace,
        &format!("{}.schema", key.r#type),
        config::ONLY,
    );
    if let Some(row) = rows.get(&schema)
        && let Some(binding) = store::request::Binding::read(&key.collection(), &row.record.spec)
    {
        return Some(binding.key(&key.id));
    }
    // A request can name a result from a different family. Only ordinary
    // observations use the same subject and ID, and only if unambiguous.
    match presentation(rows, key) {
        Class::State => return rows.contains_key(key).then(|| key.clone()),
        Class::Secret => return None,
        Class::Intent(_) => {}
    }
    if store::names::facet(&key.r#type).is_some() && !rows.contains_key(&schema) {
        return None;
    }
    let subject = desired(&key.r#type);
    let mut candidates = rows
        .range(Key::new(&key.namespace, subject, "")..)
        .take_while(|(k, _)| k.namespace == key.namespace && k.r#type.starts_with(subject))
        .map(|(k, _)| k)
        .filter(|other| {
            other.id == key.id
                && store::names::is_type(&other.r#type)
                && desired(&other.r#type) == subject
                && presentation(rows, other) == Class::State
        });
    let first = candidates.next()?;
    candidates.next().is_none().then(|| first.clone())
}

fn declared(rows: &BTreeMap<Key, Row>, key: &Key) -> Class {
    let schema = Key::new(
        &key.namespace,
        &format!("{}.schema", key.r#type),
        config::ONLY,
    );
    Class::of(rows.get(&schema).map(|row| row.record.spec.as_slice()))
}

/// Old snapshots can lack schemas. Their bare row was the desired
/// side and the facet row the observed side. This fallback only drives
/// display and provenance. Any actual edit still needs its exact schema.
fn presentation(rows: &BTreeMap<Key, Row>, key: &Key) -> Class {
    let schema = Key::new(
        &key.namespace,
        &format!("{}.schema", key.r#type),
        config::ONLY,
    );
    if store::names::facet(&key.r#type).is_none() && !rows.contains_key(&schema) {
        return Class::Intent(None);
    }
    declared(rows, key)
}

fn belongs(collection: &Collection, key: &Key) -> bool {
    let ty = &collection.r#type;
    store::names::described(&key.r#type) == ty || desired(&key.r#type) == ty
}

fn label(ty: &str) -> String {
    let base = kind(ty).0;
    store::names::facet(ty).map_or_else(|| base.to_owned(), |facet| format!("{base}.{facet}"))
}

pub struct Row {
    pub record: Record,
    /// When it last changed while the console was watching.
    pub changed: Option<Instant>,
}

/// One entry in the table at a level above the records: a namespace, or
/// a type.
#[derive(Default)]
pub struct Entry {
    /// The types under it, desired and observed counted as one.
    pub types: BTreeSet<String>,
    pub desired: usize,
    pub observed: usize,
    /// When anything under it last changed.
    pub changed: Option<Instant>,
}

impl Browser {
    pub fn new(level: Level) -> Self {
        Self {
            rows: BTreeMap::new(),
            level,
            selected: HashMap::new(),
            synced: false,
            conditions: BTreeMap::new(),
            searching: None,
            search: None,
            status: None,
        }
    }

    /// Takes in one event from the watch.
    pub fn apply(&mut self, event: Event, now: Instant) {
        match event {
            Event::Snapshot(records) => {
                // The new watch sends its current conditions separately
                // after the records. Until each arrives its status is unknown.
                self.conditions.clear();
                // A snapshot after a reconnect lights whatever changed
                // while the watch was down. The first lights nothing.
                let old = std::mem::take(&mut self.rows);
                for record in records {
                    let changed = old
                        .get(&record.key)
                        .is_none_or(|row| row.record.version != record.version);
                    let changed = (self.synced && changed).then_some(now);
                    self.rows
                        .insert(record.key.clone(), Row { record, changed });
                }
                self.synced = true;
            }
            Event::Created(record) | Event::Updated(record) => {
                let changed = Some(now);
                self.rows
                    .insert(record.key.clone(), Row { record, changed });
            }
            Event::Deleted(record) => {
                self.rows.remove(&record.key);
            }
            // A condition lights when its status changes. One first seen,
            // after a snapshot, lights nothing.
            Event::Condition(condition) => {
                let key = (condition.namespace.clone(), condition.name.clone());
                let changed = match self.conditions.get(&key) {
                    Some((old, changed)) if old.status == condition.status => *changed,
                    Some(_) => Some(now),
                    None => None,
                };
                self.conditions.insert(key, (condition, changed));
            }
            Event::Cleared(condition) => {
                self.conditions
                    .remove(&(condition.namespace, condition.name));
            }
        }
    }

    /// A namespace's conditions, in name order.
    pub fn conditions(
        &self,
        namespace: &str,
    ) -> impl Iterator<Item = &(Condition, Option<Instant>)> {
        self.conditions
            .range((namespace.to_owned(), String::new())..)
            .take_while(move |((other, _), _)| other == namespace)
            .map(|(_, condition)| condition)
    }

    /// A namespace's conditions on one line, `online ✓  resolvable ✗`, with
    /// the reason after each that is false when `reasons` is set, and when
    /// any last changed.
    pub fn condition_line(&self, namespace: &str, reasons: bool) -> (String, Option<Instant>) {
        let mut changed = None;
        let line = self
            .conditions(namespace)
            .map(|(condition, at)| {
                changed = changed.max(*at);
                match (condition.status, reasons && !condition.reason.is_empty()) {
                    (true, _) => format!("{} ✓", condition.name),
                    (false, true) => format!("{} ✗ {}", condition.name, condition.reason),
                    (false, false) => format!("{} ✗", condition.name),
                }
            })
            .chain(self.broken(namespace).into_iter().map(|(rule, why)| {
                match (reasons, why.is_empty()) {
                    (true, false) => format!("{rule} ✗ {why}"),
                    _ => format!("{rule} ✗"),
                }
            }))
            .collect::<Vec<_>>()
            .join("  ");
        (line, changed)
    }

    /// The rules `namespace`'s applied config breaks, as its owner judges
    /// them: each one's name, and why it doesn't hold, or what it requires.
    pub fn broken(&self, namespace: &str) -> Vec<(String, String)> {
        self.rows
            .iter()
            .filter(|(key, _)| {
                key.namespace == namespace && key.r#type == config::rule_state_type(namespace)
            })
            .filter(|(_, row)| field_of(&row.record.spec, "holds").as_deref() == Some("false"))
            .map(|(key, row)| {
                let why = field_of(&row.record.spec, "why").unwrap_or_default();
                (key.id.clone(), why)
            })
            .collect()
    }

    /// The namespace in view, below the top.
    pub fn namespace(&self) -> Option<&str> {
        match &self.level {
            Level::Store => None,
            Level::Namespace(namespace) => Some(namespace),
            Level::Type(records) | Level::Record(records, _) => Some(&records.namespace),
        }
    }

    /// The records under the current level, desired and observed. A
    /// kind's published schema describes the kind, so it is not one of
    /// them.
    pub fn under(&self) -> impl Iterator<Item = &Row> + Clone {
        self.rows.values().filter(|row| {
            let key = &row.record.key;
            self.level.holds(key) && !is_metadata(key)
        })
    }

    /// The schemas of config under the current level: of intents kept
    /// until replaced, which are what `e` edits. Every type has a schema,
    /// and its first line says its class.
    pub fn schemas(&self) -> impl Iterator<Item = &Row> {
        self.rows.values().filter(|row| {
            let key = &row.record.key;
            self.level.holds(key)
                && match &self.level {
                    Level::Type(c) | Level::Record(c, _) => {
                        store::names::described(&key.r#type) == c.r#type
                    }
                    _ => true,
                }
                && is_schema(&key.r#type)
                && Class::of(Some(&row.record.spec)) == Class::Intent(None)
        })
    }

    /// The names of the entries at the current level, in order.
    pub fn names(&self) -> Vec<&str> {
        match self.level {
            Level::Type(_) => {
                let mut ids: Vec<&str> =
                    self.under().map(|row| row.record.key.id.as_str()).collect();
                ids.sort_unstable_by(|a, b| order(a, b));
                ids.dedup();
                // The node's programs go by layer, then by system.
                if let Some(places) = self.places() {
                    ids.sort_by_key(|id| systems::order(&places, id));
                }
                ids
            }
            // One record has no list.
            Level::Record(..) => Vec::new(),
            Level::Namespace(_) => self.kinds().into_iter().map(|(name, _, _)| name).collect(),
            Level::Store => self.entries().into_keys().collect(),
        }
    }

    /// The record in view: the selected one in a type's list, or the
    /// one open.
    pub fn focus(&self) -> Option<(&Collection, &str)> {
        match &self.level {
            Level::Type(records) => Some((records, self.current()?)),
            Level::Record(records, id) => Some((records, id)),
            _ => None,
        }
    }

    /// The selected entry: the one last selected here if it is still
    /// there, else the one after where it was, else the last. With none
    /// selected here yet, the first.
    pub fn current(&self) -> Option<&str> {
        let names = self.names();
        match self.selected.get(&self.level) {
            None => names.first().copied(),
            // The one selected, if it is still there. A list grouped by
            // class or layer isn't in name order, so only when it is gone
            // does the next by name stand in for it.
            Some(selected) => names
                .iter()
                .find(|name| **name == selected.as_str())
                .or_else(|| names.iter().find(|name| order(name, selected).is_ge()))
                .or(names.last())
                .copied(),
        }
    }

    /// The selected entry's place in the table.
    pub fn position(&self) -> Option<usize> {
        let current = self.current()?;
        self.names().iter().position(|name| *name == current)
    }

    /// Moves the selection `by` rows, staying within the table.
    pub fn select(&mut self, by: isize) {
        let Some(at) = self.position() else {
            return;
        };
        let names = self.names();
        let to = names[at.saturating_add_signed(by).min(names.len() - 1)].to_owned();
        self.selected.insert(self.level.clone(), to);
    }

    /// Goes into the selected entry.
    pub fn open(&mut self) {
        let Some(name) = self.current() else {
            return;
        };
        if let Some(down) = self.level.down(name) {
            let name = name.to_owned();
            self.selected.insert(self.level.clone(), name);
            self.level = down;
        }
    }

    /// Goes back up a level.
    pub fn back(&mut self) {
        if let Some(up) = self.level.up() {
            self.level = up;
        }
    }

    /// Where each of the node's programs sits, by layer and system, when
    /// the level in view is its programs and the node publishes its
    /// systems.
    pub fn places(&self) -> Option<BTreeMap<String, systems::Place>> {
        let Level::Type(records) = &self.level else {
            return None;
        };
        if desired(systems::PROGRAMS) != desired(&records.r#type) {
            return None;
        }
        let places = systems::places(self.rows.values().map(|row| {
            let key = &row.record.key;
            (
                key.r#type.as_str(),
                key.id.as_str(),
                row.record.spec.as_slice(),
            )
        }));
        (!places.is_empty()).then_some(places)
    }

    /// A namespace's kinds with their classes, a group a class, intents
    /// first, each in order of kind.
    pub fn kinds(&self) -> Vec<(&str, Entry, Class)> {
        let namespace = self.namespace().unwrap_or_default();
        let mut kinds: Vec<(&str, Entry, Class)> = self
            .entries()
            .into_iter()
            .map(|(name, entry)| {
                let schema = Key::new(namespace, &format!("{name}.schema"), config::ONLY);
                let class = Class::of(self.rows.get(&schema).map(|row| row.record.spec.as_slice()));
                (name, entry, class)
            })
            .collect();
        kinds.sort_by(|a, b| (a.2.rank(), a.0).cmp(&(b.2.rank(), b.0)));
        kinds
    }

    /// Class used to trace a visible row back to its source.
    pub fn config_type(&self, key: &Key) -> bool {
        !is_metadata(key) && presentation(&self.rows, key) == Class::Intent(None)
    }

    pub fn observed_type(&self, key: &Key) -> bool {
        !is_metadata(key) && presentation(&self.rows, key) == Class::State
    }

    /// A suggested edit must have one unambiguous configuration target.
    pub fn configuration_for(&self, key: &Key) -> Option<Collection> {
        let subject = desired(&key.r#type);
        let mut candidates = self
            .rows
            .range(Key::new(&key.namespace, subject, "")..)
            .take_while(|(k, _)| k.namespace == key.namespace && k.r#type.starts_with(subject))
            .filter_map(|(k, row)| {
                let ty = k.r#type.strip_suffix(".schema")?;
                (k.id == config::ONLY
                    && desired(ty) == subject
                    && Class::of(Some(&row.record.spec)) == Class::Intent(None))
                .then(|| Collection::new(&k.namespace, ty))
            });
        let first = candidates.next()?;
        candidates.next().is_none().then_some(first)
    }

    /// How many of `namespace`'s records are intents you applied, and how
    /// many are state the node writes.
    pub fn classes(&self, namespace: &str) -> (usize, usize) {
        let mut counts = (0, 0);
        for key in self.rows.keys().filter(|key| key.namespace == namespace) {
            if key.r#type.ends_with(".schema") {
                continue;
            }
            if declared(&self.rows, key).is_intent() {
                counts.0 += 1;
            } else {
                counts.1 += 1;
            }
        }
        counts
    }

    /// The entries at a level above the records, by name.
    pub fn entries(&self) -> BTreeMap<&str, Entry> {
        let mut entries: BTreeMap<&str, Entry> = BTreeMap::new();
        // Give every explicitly described facet its own navigable row.
        // Snapshots that predate facet schemas retain their paired rows.
        let entry_name = |key: &'_ Key| {
            let ty = store::names::described(&key.r#type);
            matches!(self.level, Level::Namespace(_))
                && store::names::facet(ty).is_some()
                && self.rows.contains_key(&Key::new(
                    &key.namespace,
                    &format!("{ty}.schema"),
                    config::ONLY,
                ))
        };
        for row in self.under() {
            let key = &row.record.key;
            let name = if entry_name(key) {
                store::names::described(&key.r#type)
            } else {
                self.level.entry(key)
            };
            let entry = entries.entry(name).or_default();
            entry.types.insert(desired(&key.r#type).to_owned());
            if presentation(&self.rows, key).is_intent() {
                entry.desired += 1;
            } else {
                entry.observed += 1;
            }
            entry.changed = entry.changed.max(row.changed);
        }
        // A namespace with conditions is listed, even with no records.
        if let Level::Store = self.level {
            for (namespace, _) in self.conditions.keys() {
                entries.entry(namespace.as_str()).or_default();
            }
        }
        // A kind with a schema is listed, so it can be edited, even with
        // nothing desired or observed yet.
        for row in self.schemas() {
            let key = &row.record.key;
            let name = if entry_name(key) {
                store::names::described(&key.r#type)
            } else {
                self.level.entry(key)
            };
            let entry = entries.entry(name).or_default();
            entry.types.insert(desired(&key.r#type).to_owned());
        }
        entries
    }

    /// When browsing a whole subject, one unambiguous configuration
    /// supplies the desired column. Keep exact addresses and the set of
    /// editable schemas unchanged.
    fn displayed_configuration(&self, collection: &Collection) -> Option<Collection> {
        let ty = &collection.r#type;
        if store::names::facet(ty).is_some()
            || self.rows.contains_key(&Key::new(
                &collection.namespace,
                &format!("{ty}.schema"),
                config::ONLY,
            ))
        {
            return None;
        }
        self.configuration_for(&Key::new(&collection.namespace, ty, config::ONLY))
    }

    /// Whether a type is ever desired: it has a schema, so it is config,
    /// or some record of it is desired. Otherwise it is only observed.
    pub fn desires(&self, collection: &Collection) -> bool {
        let key = Key::new(&collection.namespace, &collection.r#type, config::ONLY);
        self.displayed_configuration(collection).is_some()
            || declared(&self.rows, &key).is_intent()
            || self.under().any(|row| {
                row.record.key.r#type == collection.r#type
                    && presentation(&self.rows, &row.record.key).is_intent()
            })
    }

    /// The desired and observed rows of record `id` at a type's level.
    pub fn pair(&self, collection: &Collection, id: &str) -> (Option<&Row>, Option<&Row>) {
        let displayed = self.displayed_configuration(collection);
        let collection = displayed.as_ref().unwrap_or(collection);
        let key = Key::new(&collection.namespace, &collection.r#type, id);
        (
            self.rows
                .get(&key)
                .filter(|_| presentation(&self.rows, &key).is_intent()),
            observed_key(&self.rows, &key).and_then(|k| self.rows.get(&k)),
        )
    }

    /// Where the observed record at `start` comes from, following each
    /// record's `source=` line: to the desired record, and so the config,
    /// that controls it, or to the kernel.
    pub fn origin(&self, start: &Key) -> Origin {
        let mut path = Vec::new();
        let mut at = start.clone();
        // A chain is short; a longer one is a loop.
        for _ in 0..8 {
            let Some(row) = self.rows.get(&at) else {
                return Origin::Unknown;
            };
            if self.config_type(&at) && at != *start {
                return Origin::Config(at, path);
            }
            // Its cause: its last field, `source`.
            let source = store::Read::of(&row.record.spec)
                .source()
                .map(str::to_owned);
            path.push(at.clone());
            at = match source.as_deref() {
                None => return Origin::Unknown,
                Some("kernel") => return Origin::Kernel(path),
                Some(source) => match parse_key(source) {
                    Some(key) => key,
                    None => return Origin::Unknown,
                },
            };
        }
        Origin::Unknown
    }

    /// Where an observed record comes from, in words, such as
    /// `Lease eth0 ← Link eth0 (config)` or `the kernel`, if it says.
    pub fn provenance(&self, key: &Key) -> Option<String> {
        let name = |key: &Key| format!("{} {}", kind(&key.r#type).0, key.id);
        let (path, end) = match self.origin(key) {
            Origin::Unknown => return None,
            Origin::Kernel(path) => (path, "the kernel".to_owned()),
            Origin::Config(controller, path) => (path, format!("{} (config)", name(&controller))),
        };
        let steps: Vec<String> = path.iter().skip(1).map(name).chain([end]).collect();
        Some(steps.join(" ← "))
    }

    /// Takes in a key that moves: ↑ and ↓ move, → or Enter opens, ← or Esc
    /// goes back, Home and End go to the top and the bottom, PgUp and PgDn
    /// move `half` a window, `/` searches and `n` and `N` find the next and
    /// the last match. While a search is typed, every key is its. Says
    /// whether it took the key.
    pub fn navigate(&mut self, key: Press, half: usize) -> bool {
        let half = isize::try_from(half).unwrap_or(isize::MAX);
        if let Some(query) = &mut self.searching {
            match key {
                Press::Enter => {
                    let query = self.searching.take().unwrap_or_default().text();
                    self.find(&query, 0);
                    self.search = Some(query);
                    return true;
                }
                // Esc, or Backspace with nothing left, leaves the search.
                Press::Backspace if query.is_empty() => {
                    self.searching = None;
                    self.status = None;
                    return true;
                }
                Press::Escape => {
                    self.searching = None;
                    self.status = None;
                    return true;
                }
                key => {
                    query.press(key);
                }
            }
            self.status = Some(format!("/{}", query.marked()));
            return true;
        }
        match key {
            Press::Down => self.select(1),
            Press::Up => self.select(-1),
            Press::Right | Press::Enter => self.open(),
            Press::Left | Press::Escape | Press::Backspace => self.back(),
            Press::Home => self.select(isize::MIN),
            Press::End => self.select(isize::MAX),
            Press::PageDown => self.select(half),
            Press::PageUp => self.select(-half),
            Press::Char('/') => {
                self.searching = Some(screen::Input::default());
                self.status = Some("/▏".to_owned());
            }
            Press::Char('n') => self.again(1),
            Press::Char('N') => self.again(-1),
            _ => return false,
        }
        true
    }

    /// The keys that move from here, for the foot of the screen.
    pub fn moves(&self) -> Vec<&'static str> {
        let one = matches!(self.level, Level::Record(..));
        let mut keys = Vec::new();
        if !one {
            keys.extend(["↑↓ move", "Enter open"]);
        }
        if !matches!(self.level, Level::Store) {
            keys.push("Esc back");
        }
        if !one {
            keys.push("/ search");
        }
        keys
    }

    /// Finds the last search again, `by` 1 for the next match and -1 for the
    /// one before.
    pub fn again(&mut self, by: isize) {
        match self.search.clone() {
            Some(query) => self.find(&query, by),
            None => self.status = Some("no search yet: / to search".to_owned()),
        }
    }

    /// Selects the entry that holds `query`, ignoring case, starting at the
    /// selected one for `by` 0, else the next one that way, round the end.
    pub fn find(&mut self, query: &str, by: isize) {
        let names = self.names();
        let at = self.position().unwrap_or(0);
        let count = names.len();
        let query = query.to_lowercase();
        let step = if by < 0 { count - 1 } else { 1 };
        let first = if by == 0 { 0 } else { step };
        let found = (0..count)
            .map(|n| (at + first + n * step) % count.max(1))
            .find(|&n| names[n].to_lowercase().contains(&query))
            .map(|n| names[n].to_owned());
        match found {
            Some(name) => {
                self.selected.insert(self.level.clone(), name);
                self.status = None;
            }
            None => self.status = Some(format!("not found: {query}")),
        }
    }

    /// The fields of a config type's published schema, in order.
    pub fn fields(&self, namespace: &str, r#type: &str) -> Vec<Value> {
        let schema = Key::new(namespace, &format!("{type}.schema"), config::ONLY);
        let schema = self
            .rows
            .get(&schema)
            .and_then(|row| config::yaml::parse(&String::from_utf8_lossy(&row.record.spec)).ok())
            .and_then(|mut values| (!values.is_empty()).then(|| values.remove(0).1));
        match schema.and_then(|schema| schema.get("fields").cloned()) {
            Some(Value::List(fields)) => fields,
            _ => Vec::new(),
        }
    }

    /// The frame for a window `columns` wide and `rows` high, at `now`,
    /// with `top` above, saying whose store it is, and `keys` at the foot.
    pub fn frame(
        &self,
        columns: usize,
        rows: usize,
        now: Instant,
        top: Line,
        keys: Line,
    ) -> Vec<Line> {
        // Two header lines, three rules, the column heads and the keys.
        const FIXED: usize = 7;
        if rows < FIXED + 2 {
            return vec![Line::new("window too small")];
        }

        let (place, count) = match &self.level {
            Level::Store => ("store".to_owned(), count(self.names().len(), "namespace")),
            Level::Namespace(namespace) => {
                let (conditions, _) = self.condition_line(namespace, true);
                let place = match conditions.as_str() {
                    "" => namespace.clone(),
                    conditions => format!("{namespace}   {conditions}"),
                };
                (place, count(self.names().len(), "kind"))
            }
            Level::Type(records) => {
                let (kind, version) = kind(&records.r#type);
                (
                    format!("{} / {kind} {version}", records.namespace),
                    count(self.names().len(), "record"),
                )
            }
            Level::Record(records, id) => {
                let (kind, version) = kind(&records.r#type);
                (
                    format!("{} / {kind} {version} / {id}", records.namespace),
                    String::new(),
                )
            }
        };
        let rule = "─".repeat(columns);
        let mut frame = vec![
            top,
            Line::new(spread(&place, &count, columns)),
            Line::new(rule.clone()),
        ];

        let lit = |changed: Option<Instant>| changed.is_some_and(|changed| now - changed < LIT);
        let line = |text: String, changed| {
            if lit(changed) {
                Line::lit(text)
            } else {
                Line::new(text)
            }
        };
        let at = self.position().unwrap_or(0);

        let space = rows - FIXED;

        // One record fills the window; a list fills it otherwise.
        if let Level::Record(..) = self.level {
            let mut detail = self.detail(columns);
            detail.remove(0); // the header already names it
            frame.extend(detail.into_iter().take(space + 1));
            frame.resize(rows - 2, Line::new(""));
            frame.push(Line::new(rule));
            frame.push(keys);
            return frame;
        }
        let table_rows = space + 1;
        let top = (at + 1).saturating_sub(table_rows);

        let names = self.names();
        let marker = |n: usize| if n == at { "▸ " } else { "  " };
        match &self.level {
            Level::Type(records) => {
                let pairs: Vec<(&str, Option<&Row>, Option<&Row>)> = names
                    .iter()
                    .map(|id| {
                        let (desired, observed) = self.pair(records, id);
                        (*id, desired, observed)
                    })
                    .collect();
                // The node's programs show their layer, on the first of
                // each, and their system where its name differs.
                let places = self.places();
                let shown: Vec<(String, String)> = names
                    .iter()
                    .scan(None::<String>, |last, id| {
                        let Some(places) = &places else {
                            return Some((String::new(), (*id).to_owned()));
                        };
                        let layer = places
                            .get(*id)
                            .map_or_else(String::new, |place| place.layer.clone());
                        let first = last.as_ref() != Some(&layer);
                        *last = Some(layer.clone());
                        Some((
                            if first { layer } else { String::new() },
                            systems::label(places, id),
                        ))
                    })
                    .collect();
                let layer_width = match places {
                    None => 0,
                    Some(_) => shown
                        .iter()
                        .map(|(layer, _)| layer.chars().count())
                        .max()
                        .unwrap_or(0)
                        .max("LAYER".len()),
                };
                let id_width = shown
                    .iter()
                    .map(|(_, id)| id.chars().count())
                    .max()
                    .unwrap_or(0)
                    .clamp(2, 24);
                // A kind that is only observed has no desired column.
                let desires = self.desires(records);
                let layered = layer_width + if layer_width > 0 { GAP.len() } else { 0 };
                let rest = columns.saturating_sub(2 + layered + id_width + 2 * GAP.len());
                let desired_width = match desires {
                    false => 0,
                    true => pairs
                        .iter()
                        .map(|(_, desired, _)| side(*desired, "—").chars().count())
                        .max()
                        .unwrap_or(0)
                        .clamp("DESIRED".len(), rest / 2),
                };
                let observed_width = rest.saturating_sub(desired_width);
                let text = |marker: &str, layer: &str, id: &str, desired: &str, observed: &str| {
                    let mut columns = Vec::new();
                    if layer_width > 0 {
                        columns.push(fit(layer, layer_width));
                    }
                    columns.push(fit(id, id_width));
                    if desires {
                        columns.push(fit(desired, desired_width));
                    }
                    columns.push(fit(observed, observed_width));
                    format!("{marker}{}", columns.join(GAP).trim_end())
                };
                frame.push(Line::new(text("  ", "LAYER", "ID", "DESIRED", "OBSERVED")));
                for (n, ((_, desired, observed), (layer, id))) in pairs
                    .iter()
                    .zip(&shown)
                    .enumerate()
                    .skip(top)
                    .take(table_rows)
                {
                    let text = text(
                        marker(n),
                        layer,
                        id,
                        &side(*desired, "—"),
                        &match observed.and_then(|row| self.progress(row)) {
                            Some(progress) => format!("{progress}  {}", side(*observed, "—")),
                            None => side(*observed, "—"),
                        },
                    );
                    let changed = desired
                        .and_then(|row| row.changed)
                        .max(observed.and_then(|row| row.changed));
                    frame.push(line(text, changed));
                }
            }
            Level::Store => {
                let entries = self.entries();
                let width = names
                    .iter()
                    .map(|name| name.chars().count())
                    .max()
                    .unwrap_or(0)
                    .max("NAMESPACE".len());
                // The conditions column shows only when there are any.
                let heads = format!(
                    "  {}{GAP}INTENTS{GAP}STATE{GAP}{}",
                    fit("NAMESPACE", width),
                    if self.conditions.is_empty() {
                        ""
                    } else {
                        "CONDITIONS"
                    }
                );
                let heads = heads.trim_end().to_owned();
                frame.push(Line::new(heads));
                let count = |n: usize| match n {
                    0 => "—".to_owned(),
                    n => n.to_string(),
                };
                for (n, (name, entry)) in entries.iter().enumerate().skip(top).take(table_rows) {
                    let (conditions, changed) = self.condition_line(name, false);
                    let (intents, state) = self.classes(name);
                    let text = format!(
                        "{}{}{GAP}{:>7}{GAP}{:>5}{GAP}{conditions}",
                        marker(n),
                        fit(name, width),
                        count(intents),
                        count(state)
                    );
                    frame.push(line(text.trim_end().to_owned(), entry.changed.max(changed)));
                }
            }
            // Drawn on its own screen above.
            Level::Record(..) => {}
            Level::Namespace(_) => {
                let kinds = self.kinds();
                let width = names
                    .iter()
                    .map(|name| label(name).chars().count())
                    .max()
                    .unwrap_or(0)
                    .max("KIND".len());
                let count = |n: usize| match n {
                    0 => "—".to_owned(),
                    n => n.to_string(),
                };
                let class_width = kinds
                    .iter()
                    .map(|(_, _, class)| class.to_string().chars().count())
                    .max()
                    .unwrap_or(0)
                    .max("CLASS".len());
                let heads = format!(
                    "  {}{GAP}VERSION{GAP}{}{GAP}DESIRED{GAP}OBSERVED",
                    fit("KIND", width),
                    fit("CLASS", class_width)
                );
                frame.push(Line::new(heads));
                for (n, (name, entry, class)) in kinds.iter().enumerate().skip(top).take(table_rows)
                {
                    let (_, version) = kind(name);
                    let kind = label(name);
                    // A state kind's own records are the node's too.
                    let (desired, observed) = if class.is_intent() {
                        (entry.desired, entry.observed)
                    } else {
                        (0, entry.desired + entry.observed)
                    };
                    let text = format!(
                        "{}{}{GAP}{}{GAP}{}{GAP}{:>7}{GAP}{:>8}",
                        marker(n),
                        fit(&kind, width),
                        fit(version, "VERSION".len()),
                        fit(&class.to_string(), class_width),
                        count(desired),
                        count(observed)
                    );
                    frame.push(line(text, entry.changed));
                }
            }
        }
        frame.resize(3 + 1 + table_rows, Line::new(""));
        frame.resize(rows - 2, Line::new(""));
        frame.push(Line::new(rule));
        frame.push(keys);
        frame
    }

    /// Whether the node is ready, from the `node` namespace's `ready`
    /// condition, with what it is waiting for when it isn't. Nothing when
    /// the node publishes no such condition.
    pub fn readiness(&self) -> String {
        let ready = self
            .conditions
            .get(&("node".to_owned(), "ready".to_owned()));
        match ready.map(|(condition, _)| condition) {
            Some(condition) if condition.status => "ready".to_owned(),
            Some(condition) if condition.reason.is_empty() => "not ready".to_owned(),
            Some(condition) => format!("not ready: {}", condition.reason),
            None => String::new(),
        }
    }

    /// The selected record in full: what is desired of it, and what the
    /// node observes.
    pub fn detail(&self, columns: usize) -> Vec<Line> {
        let Some((records, id)) = self.focus() else {
            return vec![Line::new("no records")];
        };
        let (desired, observed) = self.pair(records, id);
        let mut lines = vec![Line::new(format!("{} {id}", label(&records.r#type)))];
        let width = columns.saturating_sub(LABEL).max(1);
        let desires = self.desires(records);
        let displayed = self.displayed_configuration(records);
        let source = displayed.as_ref().unwrap_or(records);
        let fields = self.fields(&source.namespace, &source.r#type);
        let multiple = displayed.is_some()
            && self
                .under()
                .filter(|row| row.record.key.id == id)
                .nth(2)
                .is_some();
        for (label, row, none) in [
            ("desired", desired, "none"),
            ("observed", observed, "none yet"),
        ] {
            if label == "desired" && !desires {
                continue;
            }
            let Some(row) = row else {
                lines.push(Line::new(format!("{label:LABEL$}{none}")));
                continue;
            };
            let record = &row.record;
            if multiple {
                lines.push(Line::new(record.key.r#type.clone()));
            }
            let held = match record.finalizers.as_slice() {
                [] => String::new(),
                names => format!("     held by {}", names.join(", ")),
            };
            lines.push(Line::new(format!(
                "{label:LABEL$}version {}     {}{held}",
                record.version,
                phase(record.phase)
            )));
            if label == "observed" {
                let from = self.provenance(&record.key);
                if let Some(from) = from {
                    lines.push(Line::new(format!("{:LABEL$}from {from}", "")));
                }
                if let Some(progress) = self.progress(row) {
                    lines.push(Line::new(format!("{:LABEL$}{progress}", "")));
                }
            }
            let expanded = (label == "desired")
                .then(|| self.expanded(source, id))
                .flatten();
            for text in shown(&record.spec) {
                // A field written as an expression also shows what it
                // expands to.
                let value = match &expanded {
                    Some(expanded) if text.contains("${") => Some(format!(
                        "  → {}",
                        value_of(expanded, &text).unwrap_or("not expanded yet")
                    )),
                    None if text.contains("${") => Some("  → not expanded yet".to_owned()),
                    _ => None,
                };
                for text in std::iter::once(text).chain(value) {
                    let text: Vec<char> = text.chars().collect();
                    // An empty line still takes a row, so the spec's shape
                    // shows.
                    for chunk in text.chunks(width).chain(text.is_empty().then_some(&[][..])) {
                        let chunk: String = chunk.iter().collect();
                        lines.push(Line::new(format!("{:LABEL$}{chunk}", "")));
                    }
                }
            }
        }
        // What the kind's config takes, from its schema.
        let width = fields
            .iter()
            .filter_map(|field| field.get("name").and_then(Value::as_str))
            .map(|key| key.chars().count())
            .max()
            .unwrap_or(0);
        // A subject can carry more than two facets for the same ID.
        // Keep the address on every additional row so none can overwrite
        // another and none becomes a proposed edit.
        for row in self.under().filter(|row| {
            let key = &row.record.key;
            key.id == id
                && desired.is_none_or(|r| r.record.key != *key)
                && observed.is_none_or(|r| r.record.key != *key)
        }) {
            lines.push(Line::new(row.record.key.r#type.clone()));
            for line in shown(&row.record.spec) {
                lines.push(Line::new(format!("  {line}")));
            }
        }
        let mut label = "fields";
        for field in &fields {
            let Some(key) = field.get("name").and_then(Value::as_str) else {
                continue;
            };
            let about = note(field);
            lines.push(Line::new(format!("{label:LABEL$}{key:width$}   {about}")));
            label = "";
        }
        lines
    }

    /// How far along `row` is, if its type's published schema says how to
    /// tell (`progressed`).
    pub fn progress(&self, row: &Row) -> Option<String> {
        let key = &row.record.key;
        let schema = Key::new(
            &key.namespace,
            &format!("{}.schema", key.r#type),
            config::ONLY,
        );
        let schema = self.rows.get(&schema)?;
        progressed(
            &String::from_utf8_lossy(&schema.record.spec),
            &row.record.spec,
        )
    }

    /// The expanded form of the config document a desired record comes
    /// from, as YAML, if config has expanded it, in its owner's namespace. A document's ID is its
    /// type, then its name where the kind has one.
    pub fn expanded(&self, collection: &Collection, id: &str) -> Option<String> {
        let at = |document: &str| {
            self.rows.get(&Key::new(
                &collection.namespace,
                &config::expanded_type(&collection.namespace),
                document,
            ))
        };
        at(&format!("{}/{id}", collection.r#type))
            .or_else(|| at(&collection.r#type))
            .map(|row| String::from_utf8_lossy(&row.record.spec).into_owned())
    }
}

/// The width of the labels in the detail pane.
pub const LABEL: usize = 13;

/// The gap between columns.
pub const GAP: &str = "   ";

/// One side of a record in the table: its spec on one line, `deleting`
/// first while it is being deleted, or `none` when there is no such side.
pub fn side(row: Option<&Row>, none: &str) -> String {
    match row {
        None => none.to_owned(),
        Some(row) => {
            let spec = shown(&row.record.spec).join("  ");
            match row.record.phase {
                Phase::Deleting => format!("deleting  {spec}"),
                Phase::Active => spec,
            }
        }
    }
}

/// How far along an observed record is, drawn, if its type's published
/// schema marks a progress pair: a field with `progress: <total>` (and
/// `unit: bytes` to count in MiB), such as a model's `bytes` of its `size`.
/// Nothing once the count reaches the total, or either is gone.
pub fn progressed(schema: &str, spec: &[u8]) -> Option<String> {
    let schema = config::yaml::parse(schema).ok()?.into_iter().next()?.1;
    let Some(Value::List(fields)) = schema.get("fields") else {
        return None;
    };
    let (count, total, unit) = fields.iter().find_map(|field| {
        let name = field.get("name")?.as_str()?;
        let total = field.get("progress")?.as_str()?;
        let unit = field
            .get("unit")
            .and_then(Value::as_str)
            .unwrap_or_default();
        Some((name, total, unit))
    })?;
    let read = |key: &str| field_of(spec, key)?.parse::<u64>().ok();
    let (done, of) = (read(count)?, read(total)?);
    if of == 0 || done >= of {
        return None;
    }
    let share = done as f64 / of as f64;
    const WIDTH: usize = 20;
    let filled = ((share * WIDTH as f64) as usize).min(WIDTH);
    let bar = format!("{}{}", "█".repeat(filled), "░".repeat(WIDTH - filled));
    let amounts = match unit {
        "bytes" => {
            let mib = |n: u64| grouped(n >> 20);
            format!("{} of {} MiB", mib(done), mib(of))
        }
        _ => format!("{} of {}", grouped(done), grouped(of)),
    };
    Some(format!("{bar} {:.0}%  {amounts}", share * 100.0))
}

/// `n` with its thousands grouped by commas.
pub fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// The versioned subject used for browsing. This is never a write target.
pub fn desired(r#type: &str) -> &str {
    store::names::family(store::names::described(r#type))
}

/// Whether a type is a kind's published schema.
pub fn is_schema(r#type: &str) -> bool {
    r#type.ends_with(".schema")
}

/// Whether a record describes a namespace's config rather than being one
/// of its records: a kind's schema, or what the config library keeps in
/// an owner's namespace, such as its rules.
pub fn is_metadata(key: &Key) -> bool {
    let namespace = key.namespace.as_str();
    is_schema(&key.r#type)
        || [
            config::rule_type(namespace),
            config::rule_state_type(namespace),
            config::verdict_type(namespace),
            config::accepted_type(namespace),
        ]
        .contains(&key.r#type)
}

/// What a field is, from its schema, in a line: whether it is required,
/// what it takes, and what it is for, as in
/// `optional · 68 to 65535 · the largest packet, in bytes`.
pub fn note(field: &Value) -> String {
    let get = |key: &str| field.get(key).and_then(Value::as_str);
    let required = get("required") == Some("true");
    let mut about = vec![if required { "required" } else { "optional" }.to_owned()];
    // Any text is what a field takes unless it says otherwise.
    about.extend(Some(takes(field)).filter(|takes| takes != "text"));
    about.extend(get("description").map(|text| text.trim_end_matches('.').to_owned()));
    about.join(" · ")
}

/// What a shape takes, in words: `true or false`, `68 to 65535`, a text's
/// format, `a list of ipv4`, or a map's fields.
pub fn takes(shape: &Value) -> String {
    let get = |key: &str| shape.get(key).and_then(Value::as_str);
    match get("type").unwrap_or("text") {
        "bool" => "true or false".to_owned(),
        "integer" => format!(
            "{} to {}",
            get("min").unwrap_or("?"),
            get("max").unwrap_or("?")
        ),
        "list" => match shape.get("items") {
            Some(items) => format!("a list of {}", takes(items)),
            None => "a list".to_owned(),
        },
        "map" => match shape.get("fields") {
            Some(Value::List(fields)) => {
                let names: Vec<&str> = fields
                    .iter()
                    .filter_map(|field| field.get("name").and_then(Value::as_str))
                    .collect();
                format!("{{{}}}", names.join(", "))
            }
            _ => "a map".to_owned(),
        },
        _ => get("format").unwrap_or("text").to_owned(),
    }
}

/// The order entries are listed in: by number where both are numbers,
/// such as process IDs, so 2 comes before 10, and otherwise as text.
pub fn order(a: &str, b: &str) -> std::cmp::Ordering {
    match (a.parse::<u64>(), b.parse::<u64>()) {
        (Ok(a), Ok(b)) => a.cmp(&b),
        _ => a.cmp(b),
    }
}

/// The value in `expanded`, a whole expanded document, of the field a spec
/// line sets, such as `node-ABC` for `hostname: node-${...}`: the first
/// line under its `spec:` with the same key.
pub fn value_of<'a>(expanded: &'a str, line: &str) -> Option<&'a str> {
    let (key, _) = line.split_once(':')?;
    let key = key.trim().trim_start_matches("- ");
    expanded
        .lines()
        .skip_while(|other| other.trim_end() != "spec:")
        .find_map(|other| {
            let other = other.trim_start().trim_start_matches("- ");
            other.strip_prefix(key)?.strip_prefix(':')
        })
        .map(str::trim)
}

/// A phase in the store's own words.
pub fn phase(phase: Phase) -> &'static str {
    match phase {
        Phase::Active => "active",
        Phase::Deleting => "deleting",
    }
}

/// A spec's lines: its text when it is printable, else its bytes in hex
/// on one line. A record's spec is its YAML, as the store keeps it.
pub fn spec(bytes: &[u8]) -> Vec<String> {
    match std::str::from_utf8(bytes) {
        Ok(text) if !text.chars().any(|c| c.is_control() && c != '\n') => {
            // A final newline ends the last line; it doesn't start another.
            let text = text.strip_suffix('\n').unwrap_or(text);
            text.split('\n').map(str::to_owned).collect()
        }
        _ => vec![
            bytes
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<Vec<_>>()
                .join(" "),
        ],
    }
}

/// The first value of `key` in a spec, as the store reads its fields: its
/// text, or a list's first item.
pub fn field_of(spec_bytes: &[u8], key: &str) -> Option<String> {
    store::Read::of(spec_bytes).get(key).map(str::to_owned)
}

/// `n` of `thing`, as in "1 type" or "4 types".
pub fn count(n: usize, thing: &str) -> String {
    match n {
        1 => format!("1 {thing}"),
        n => format!("{n} {thing}s"),
    }
}

/// Every value of `name` in a record's spec, as the store reads its
/// fields: its text, or each item of its list; its cause is `source`.
pub(crate) fn values(spec: &[u8], name: &str) -> Vec<String> {
    store::Read::of(spec).all(name).map(str::to_owned).collect()
}

/// A spec's lines as the tables and the detail show them: its YAML without
/// the `source` field, which the detail shows as where the record comes
/// from.
pub fn shown(bytes: &[u8]) -> Vec<String> {
    spec(bytes)
        .into_iter()
        .filter(|line| !line.starts_with("source:"))
        .collect()
}

#[cfg(test)]
mod progress {
    use super::*;

    const SCHEMA: &str = "class: state\ntype: map\nfields:\n  - name: bytes\n    type: integer\n    value: measurement\n    progress: size\n    unit: bytes\n    description: fetched so far\n  - name: size\n    type: integer\n    value: fact\n    unit: bytes\n    description: the whole file\n";

    #[test]
    fn the_browser_pairs_by_declaration_even_with_a_decoy() {
        let store = store::Store::new();
        let writer = store.writer();
        let input = Key::new("lab", "lab.Ask.v1.check", "abc");
        let answer = Key::new("lab", "lab.Receipt.v3.result", &input.id);
        let decoy = Key::new("lab", "lab.Ask.v1.check.state", &input.id);
        store
            .claim_intent(
                writer,
                &[input.collection()],
                Some(Duration::from_secs(60)),
                "description: a request\nresult: lab.Receipt.v3.result\n",
            )
            .unwrap();
        store
            .claim_described(
                writer,
                &[answer.collection(), decoy.collection()],
                "description: a reply\n",
            )
            .unwrap();
        let schema = store
            .get(&Key::new("lab", "lab.Ask.v1.check.schema", "default"))
            .unwrap();
        let mut browser = Browser::new(Level::Store);
        let request = store.ask(input.clone(), vec![]).unwrap();
        browser.apply(
            Event::Snapshot(vec![
                schema,
                store::Record {
                    key: answer.clone(),
                    ..request.clone()
                },
                store::Record {
                    key: decoy,
                    ..request.clone()
                },
                request,
            ]),
            Instant::now(),
        );
        let (asked, replied) = browser.pair(&input.collection(), &input.id);
        assert_eq!(asked.unwrap().record.key, input);
        assert_eq!(replied.unwrap().record.key, answer);
    }

    #[test]
    fn a_marked_pair_draws_how_far_along_it_is() {
        let spec = format!(
            "phase: fetching\nbytes: \"{}\"\nsize: \"{}\"\n",
            2654u64 << 20,
            17697u64 << 20
        );
        assert_eq!(
            progressed(SCHEMA, spec.as_bytes()).unwrap(),
            "██░░░░░░░░░░░░░░░░░░ 15%  2,654 of 17,697 MiB"
        );
        // Done, or no total: nothing.
        assert!(progressed(SCHEMA, b"phase: loaded\nbytes: 5\n").is_none());
        assert!(progressed(SCHEMA, b"bytes: 5\nsize: 5\n").is_none());
        // A schema that marks nothing draws nothing.
        assert!(progressed("type: map\nfields:\n  - name: bytes\n", spec.as_bytes()).is_none());
    }
}

#[cfg(test)]
mod addresses {
    use super::*;

    /// What a key written as it displays reads as, pinned.
    #[test]
    fn a_key_reads_as_it_did() {
        let read = |text: &str| parse_key(text).map(|key| key.to_string());
        for text in [
            "network/network.Link.v1.state/eth0",
            "network/network.Address.v1.state/eth0:10.0.2.0/24",
            "kernel/kernel.Card.v1.state/0008:01:00.0",
            "config/config.Expanded.v1/network.Link.v1.configuration/eth0",
            "network/network.Link.v1.reflex.schema/default",
            "network/network.schema/default",
        ] {
            assert_eq!(read(text).as_deref(), Some(text));
        }
        for text in [
            "network/network.Link.v1.configuration",
            "network.Link.v1.configuration/eth0",
            "//x",
            "/a/b",
            "a//b",
            "kernel",
        ] {
            assert_eq!(read(text), None, "{text}");
        }
        // Inputs no writer makes, which can't be addressed: an ID holding
        // `#` or being `*`, a namespace holding `.`, a type that isn't
        // dotted words.
        for text in ["a/b.C.v1/c#d", "a/b.C.v1/*", "a.x/b.C.v1/c", "a/b-c/d"] {
            assert_eq!(read(text), None, "{text}");
        }
    }
}
