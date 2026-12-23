// SPDX-License-Identifier: MPL-2.0

//! The node's history, as a client reads it: what changed, and the way
//! back. One reader for the CLI and any client that links this library,
//! such as the app; the commands that print it are the CLI's (`diff.rs`).
//!
//! The history publishes each change as `history.Change.v1.state/<number>`
//! (`hash=`, `tree=`, `time=`, `requester=`, and `added=`, `removed=` or
//! `changed=` a document), the config after it as `history.Tree.v1.state/<hash>`
//! (`<address>=<blob>` lines), and each document's spec as
//! `history.Blob.v1.state/<hash>`. A known-good mark is a change by `history`
//! whose `observed=` blob holds the node's state then, `--- <type>[/<id>]`
//! before each record's lines.
//!
//! With no change named, a difference is what changed since the newest
//! mark: the config, between the mark's tree and the newest change's, and
//! the node's state, between the mark's and now. With one, that change
//! against the one before it; with two, the config between them.

use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use store::{Collection, Key, Record, client::Client};

use crate::endpoint::Endpoint;

mod review;
#[cfg(test)]
use review::revert;
pub use review::{APPLIED, ApprovedRevert, Revert, Reverting, already, prepare_revert, refused};
pub(crate) use review::{Restoration, prepare_read};

pub const HISTORY: &str = "history";
pub const CHANGE: &str = "history.Change.v1.state";
pub const TREE: &str = "history.Tree.v1.state";
pub const BLOB: &str = "history.Blob.v1.state";
/// What says the history is back after a boot.
pub const ANCHOR: &str = "history.Anchor.v1.state";

/// How long a node has to answer at all.
const REACH: Duration = Duration::from_secs(10);
/// How long the history's read may take: every change, then each config used.
const READ: Duration = Duration::from_secs(60);

/// One change, as the history publishes it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Change {
    pub number: u64,
    /// Its hash, which names it for good: a number is reused when a node
    /// is installed again.
    pub hash: String,
    /// The preceding change on this branch, when there is one.
    pub parent: Option<String>,
    /// Outside the history the node could confirm after recovery.
    pub set_aside: bool,
    pub tree: String,
    pub time: u64,
    pub requester: String,
    pub intent: Option<String>,
    pub observed: Option<String>,
    /// The documents it added, removed or changed, by address.
    pub touched: Vec<String>,
    /// The same, each with what happened to it: `added`, `removed` or
    /// `changed`.
    pub what: Vec<(String, String)>,
}

impl Change {
    pub fn parse(number: u64, spec: &str) -> Self {
        let mut change = Self {
            number,
            ..Self::default()
        };
        for (key, value) in store::Read::of(spec.as_bytes()).fields() {
            let value = value.as_str();
            match key.as_str() {
                "hash" => change.hash = value.to_owned(),
                "parent" => change.parent = Some(value.to_owned()),
                "set-aside" => change.set_aside = value == "yes",
                "tree" => change.tree = value.to_owned(),
                "time" => change.time = value.parse().unwrap_or_default(),
                "requester" => change.requester = value.to_owned(),
                "intent" => change.intent = Some(value.to_owned()),
                "observed" => change.observed = Some(value.to_owned()),
                "added" | "removed" | "changed" => {
                    change.touched.push(value.to_owned());
                    change.what.push((key.to_owned(), value.to_owned()));
                }
                _ => {}
            }
        }
        change
    }

    /// Whether it marks the node good.
    pub fn marks(&self) -> bool {
        !self.set_aside
            && self.requester == HISTORY
            && self.observed.as_deref().is_some_and(|s| !s.is_empty())
    }
}

/// The node's history and state, as far as a client read them.
pub struct History {
    pub changes: BTreeMap<u64, Change>,
    trees: BTreeMap<String, String>,
    blobs: BTreeMap<String, String>,
    /// Everything else: the node's state now.
    state: Vec<Record>,
    /// Which changes' config was read, and whether what the newest mark
    /// observed was: none for a read of everything. Using any other is the
    /// reader's fault, never something missing on the node.
    asked: Option<(BTreeSet<u64>, bool)>,
}

impl History {
    pub fn of(records: Vec<Record>) -> Self {
        let mut history = Self {
            changes: BTreeMap::new(),
            trees: BTreeMap::new(),
            blobs: BTreeMap::new(),
            state: Vec::new(),
            asked: None,
        };
        for record in records {
            let key = &record.key;
            let spec = String::from_utf8_lossy(&record.spec).into_owned();
            match (key.namespace(), key.r#type.as_str()) {
                (HISTORY, CHANGE) => {
                    if let Ok(number) = key.id.parse() {
                        history.changes.insert(number, Change::parse(number, &spec));
                    }
                }
                (HISTORY, TREE) => {
                    history.trees.insert(key.id.clone(), spec);
                }
                (HISTORY, BLOB) => {
                    history.blobs.insert(key.id.clone(), spec);
                }
                // Every other record: a mark keeps each of a type whose
                // class is state, `.state` or not (an owner's published
                // rules, `<namespace>.Rule.v1`), and only the types a mark
                // kept are compared.
                _ => history.state.push(record),
            }
        }
        history
    }

    /// The config after change `number`: each document's spec, by address.
    fn config(&self, number: u64) -> BTreeMap<String, String> {
        let Some(tree) = self
            .changes
            .get(&number)
            .and_then(|change| self.trees.get(&change.tree))
        else {
            return BTreeMap::new();
        };
        // A tree is text, as its hash is of it: a line `<address>=<blob>`
        // each document.
        tree.lines()
            .filter_map(|line| line.split_once('='))
            .map(|(address, blob)| {
                let spec = self.blobs.get(blob).cloned().unwrap_or_default();
                (address.to_owned(), spec)
            })
            .collect()
    }

    /// Whether the config after change `number` is on the node in full: the
    /// change, its tree, and every document the tree names. Only then does a
    /// namespace missing from it mean it had none.
    fn whole(&self, number: u64) -> bool {
        let Some(tree) = self
            .changes
            .get(&number)
            .and_then(|change| self.trees.get(&change.tree))
        else {
            return false;
        };
        let mut addresses = BTreeSet::new();
        tree.lines().all(|line| {
            line.split_once('=').is_some_and(|(address, blob)| {
                !address.is_empty()
                    && !blob.is_empty()
                    && addresses.insert(address)
                    && self.blobs.contains_key(blob)
            })
        })
    }

    /// The config after change `number` as documents to apply, a text a
    /// namespace: each document's `api` from its address, and its spec.
    fn documents(&self, number: u64) -> Result<BTreeMap<String, String>, String> {
        let mut namespaces: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for (address, spec) in self.config(number) {
            // As config writes a record's document, a facet's included
            // (`network.Link.v1.reflex`: `version: v1`, `facet: reflex`).
            let r#type = address.split_once('/').map_or(address.as_str(), |(t, _)| t);
            let namespace = store::names::namespace(r#type);
            // A missing or mislabeled document would become an unintended
            // deletion. Refuse the entire edit if we cannot account for it.
            let document = config::Document::from_record(namespace, r#type, spec.as_bytes())
                .filter(|document| document.id() == address)
                .ok_or_else(|| format!("change #{number} has an invalid document at {address}"))?;
            namespaces
                .entry(namespace.to_owned())
                .or_default()
                .push(document.to_string());
        }
        Ok(namespaces
            .into_iter()
            .map(|(namespace, documents)| (namespace, documents.join("---\n")))
            .collect())
    }

    /// The change before `number` that the history still keeps.
    fn before(&self, number: u64) -> Option<u64> {
        self.changes.range(..number).next_back().map(|(n, _)| *n)
    }

    /// The newest known-good mark.
    pub fn mark(&self) -> Option<&Change> {
        self.changes.values().rev().find(|change| change.marks())
    }

    /// The latest observation still covers this configuration only if
    /// every link since it retained the tree. A return to the same bytes
    /// after an intervening edit needs a new observation.
    pub(crate) fn current_mark(&self) -> Option<&Change> {
        let mark = self.mark()?;
        if mark.hash.is_empty() || mark.tree.is_empty() {
            return None;
        }
        let mut previous = mark;
        for (_, change) in self.changes.range(mark.number..).skip(1) {
            if change.set_aside
                || change.hash.is_empty()
                || change.tree != mark.tree
                || change.parent.as_ref() != Some(&previous.hash)
            {
                return None;
            }
            previous = change;
        }
        Some(mark)
    }

    /// The config's differences from change `from` to change `to`, a line
    /// a document: its kind and name, what changed, and the newest change
    /// in between that touched it, with who asked.
    fn config_lines(&self, from: u64, to: u64) -> Vec<[String; 3]> {
        let (before, after) = (self.config(from), self.config(to));
        let addresses: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
        addresses
            .into_iter()
            .filter_map(|address| {
                let what = match (before.get(address), after.get(address)) {
                    (None, Some(_)) => "added".to_owned(),
                    (Some(_), None) => "removed".to_owned(),
                    (Some(old), Some(new)) if old != new => fields(&yaml(old), &yaml(new)),
                    _ => return None,
                };
                // Going back, as a revert does, nothing in between did it.
                let by = (from < to)
                    .then(|| {
                        self.changes
                            .range(from + 1..=to)
                            .rev()
                            .find(|(_, change)| change.touched.contains(address))
                            .map(|(n, change)| format!("#{n} {}", change.requester))
                    })
                    .flatten()
                    .unwrap_or_default();
                Some([name(address), what, by])
            })
            .collect()
    }

    /// A declaration with no sample-only fields is different from a
    /// missing declaration. Numeric identifiers may participate in drift.
    fn samples(&self, ty: &str) -> Option<BTreeSet<String>> {
        let schema = format!("{ty}.schema");
        self.state.iter().find_map(|r| {
            let k = &r.key;
            if k.r#type != schema {
                return None;
            }
            Some(store::telemetry::discover(k.namespace(), &k.r#type, &k.id, &r.spec)?.samples)
        })
    }

    /// The node's state's differences since `mark`, a line a record the
    /// mark kept: what is gone, what is new of the types it kept, and what
    /// changed.
    fn state_lines(&self, mark: &Change) -> (Vec<[String; 2]>, Vec<String>) {
        let Some(observed) = mark.observed.as_ref().and_then(|blob| self.blobs.get(blob)) else {
            return (Vec::new(), Vec::new());
        };
        let then = observed_state(observed);
        let types: BTreeSet<&str> = then.keys().map(|(r#type, _)| r#type.as_str()).collect();
        let now: BTreeMap<(String, String), Vec<(String, String)>> = self
            .state
            .iter()
            .filter(|record| types.contains(record.key.r#type.as_str()))
            .map(|record| {
                (
                    (record.key.r#type.clone(), record.key.id.clone()),
                    pairs(&String::from_utf8_lossy(&record.spec)),
                )
            })
            .collect();
        let keys: BTreeSet<&(String, String)> = then.keys().chain(now.keys()).collect();
        let (mut lines, mut readings) = (Vec::new(), Vec::new());
        for key in keys {
            let samples = self.samples(&key.0);
            let name = format!("{} {}", kind(&key.0), key.1);
            let what = match (then.get(key), now.get(key)) {
                (Some(_), None) => "gone".to_owned(),
                (None, Some(_)) => "new".to_owned(),
                (Some(old), Some(new)) if old != new => {
                    // Only captures without a schema need the old display heuristic.
                    let moved = |key: &str| {
                        if samples.as_ref().is_some_and(|fields| fields.contains(key)) {
                            return false;
                        }
                        let get = |fields: &[(String, String)]| {
                            fields
                                .iter()
                                .find(|(k, _)| k == key)
                                .map(|(_, v)| v.clone())
                        };
                        match (get(old), get(new)) {
                            (Some(was), Some(is)) => {
                                was != is
                                    && (samples.is_some()
                                        || !(number(&was) && number(&is)
                                            || time(&was) && time(&is)))
                            }
                            (was, is) => was != is,
                        }
                    };
                    let keep = |fields: &[(String, String)]| -> Vec<(String, String)> {
                        fields.iter().filter(|(k, _)| moved(k)).cloned().collect()
                    };
                    let (old, new) = (keep(old), keep(new));
                    if old.is_empty() && new.is_empty() {
                        readings.push(name);
                        continue;
                    }
                    fields(&old, &new)
                }
                _ => continue,
            };
            lines.push([name, what]);
        }
        (lines, readings)
    }
}

/// Whether `value` is a time as the node writes them,
/// `2026-12-18T00:45:57Z`.
fn time(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() >= 20
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes[10] == b'T'
        && bytes[..4].iter().all(u8::is_ascii_digit)
}

/// Whether `value` is a number.
fn number(value: &str) -> bool {
    value.parse::<f64>().is_ok()
}

/// A document's address as a person reads it: `Link eth0`, or `Hostname`
/// for one with no name.
pub fn name(address: &str) -> String {
    match address.split_once('/') {
        Some((r#type, id)) => format!("{} {id}", kind(r#type)),
        None => kind(address).to_owned(),
    }
}

/// A type's kind: `network.Link.v1.state` is `Link`.
fn kind(r#type: &str) -> &str {
    wizard::kind(r#type).0
}

/// A spec's fields, each as it reads on one line, from its YAML.
fn yaml(spec: &str) -> Vec<(String, String)> {
    match config::yaml::parse(spec) {
        Ok(documents) => match documents.into_iter().next() {
            Some((_, config::yaml::Value::Map(fields))) => fields
                .into_iter()
                .map(|(key, value)| (key, flat(&value)))
                .collect(),
            _ => Vec::new(),
        },
        Err(_) => Vec::new(),
    }
}

fn flat(value: &config::yaml::Value) -> String {
    match value {
        config::yaml::Value::Scalar(text) => text.clone(),
        config::yaml::Value::List(items) => items.iter().map(flat).collect::<Vec<_>>().join(", "),
        config::yaml::Value::Map(fields) => fields
            .iter()
            .map(|(key, value)| format!("{key}: {}", flat(value)))
            .collect::<Vec<_>>()
            .join(", "),
    }
}

/// An observed spec's fields, as the store reads them, without its cause,
/// a list's lines joined.
fn pairs(spec: &str) -> Vec<(String, String)> {
    let mut fields: Vec<(String, String)> = Vec::new();
    for (key, value) in store::Read::of(spec.as_bytes()).fields() {
        match fields.iter_mut().find(|(k, _)| *k == key) {
            Some((_, values)) => {
                values.push_str(", ");
                values.push_str(&value);
            }
            None => fields.push((key, value)),
        }
    }
    fields
}

/// A mark's observed state, by type and ID.
fn observed_state(text: &str) -> BTreeMap<(String, String), Vec<(String, String)>> {
    let mut state = BTreeMap::new();
    let mut current: Option<((String, String), String)> = None;
    for line in text.lines() {
        if let Some(address) = line.strip_prefix("--- ") {
            if let Some((key, spec)) = current.take() {
                state.insert(key, pairs(&spec));
            }
            if let Some(key) = store::links::key(address) {
                current = Some(((key.r#type.clone(), key.id), String::new()));
            }
        } else if let Some((_, spec)) = &mut current {
            spec.push_str(line);
            spec.push('\n');
        }
    }
    if let Some((key, spec)) = current {
        state.insert(key, pairs(&spec));
    }
    state
}

/// What changed between two specs' fields: `key: old → new`, `—` for one
/// not there.
fn fields(old: &[(String, String)], new: &[(String, String)]) -> String {
    let mut keys: Vec<&String> = old.iter().map(|(k, _)| k).collect();
    for (key, _) in new {
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    let get = |fields: &[(String, String)], key: &str| {
        fields
            .iter()
            .find(|(k, _)| k == key)
            .map_or("—".to_owned(), |(_, v)| v.clone())
    };
    keys.into_iter()
        .filter_map(|key| {
            let (was, is) = (get(old, key), get(new, key));
            (was != is).then(|| format!("{key}: {was} → {is}"))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// How long ago `time`, seconds since 1970, was.
pub fn ago(time: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or(Duration::ZERO)
        .as_secs();
    match now.saturating_sub(time) {
        s if s < 60 => format!("{s} s ago"),
        s if s < 3_600 => format!("{} min ago", s / 60),
        s if s < 86_400 => format!("{} h ago", s / 3_600),
        s => format!("{} d ago", s / 86_400),
    }
}

/// Rows under no heading, each column as wide as its widest cell, indented.
pub fn table<const N: usize>(rows: &[[String; N]]) -> String {
    let mut widths = [0; N];
    for row in rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    rows.iter()
        .map(|row| {
            let mut line = String::from(" ");
            for (at, cell) in row.iter().enumerate() {
                line.push_str("  ");
                if at + 1 == N {
                    line.push_str(cell);
                } else {
                    line.push_str(&format!("{cell:width$}", width = widths[at]));
                }
            }
            line.trim_end().to_owned() + "\n"
        })
        .collect()
}

/// What `config diff` prints for `from` and `to`.
pub fn render(history: &History, from: Option<u64>, to: Option<u64>) -> Result<String, String> {
    let one = from.is_some() && to.is_none();
    let (from, to, marked) = history.ends(from, to)?;
    history.read_for(&[from, to], marked)?;
    let mark = marked.then(|| &history.changes[&from]);
    let mut text = String::new();
    let config = history.config_lines(from, to);
    let since = match (mark, history.changes.get(&to)) {
        (Some(mark), _) => format!(", since #{} (known good, {})", mark.number, ago(mark.time)),
        (None, Some(change)) if one => {
            let by = match &change.intent {
                Some(intent) => format!("{}, {intent}", change.requester),
                None => change.requester.clone(),
            };
            format!(", #{to} by {by}, {}", ago(change.time))
        }
        _ => format!(", #{from} → #{to}"),
    };
    text.push_str(&format!("config{since}:\n"));
    if config.is_empty() {
        text.push_str("   no change\n");
    } else {
        text.push_str(&table(&config));
    }
    if let Some(mark) = mark {
        let (state, readings) = history.state_lines(mark);
        text.push_str(&format!("\nnode{since}:\n"));
        if state.is_empty() {
            text.push_str("   no change\n");
        } else {
            text.push_str(&table(&state));
        }
        if !readings.is_empty() {
            text.push_str(&format!("   readings moved: {}\n", readings.join(", ")));
        }
    }
    Ok(text)
}

/// Why change `n` isn't there: older than the history the node shows (it
/// shows only its newest changes), or not made yet.
pub fn missing(history: &History, n: u64) -> String {
    let (Some(oldest), Some(newest)) = (
        history.changes.keys().next().copied(),
        history.changes.keys().next_back().copied(),
    ) else {
        return "the node has no history yet".to_owned();
    };
    match n < oldest {
        true => format!(
            "change #{n} is older than the history the node shows: it shows #{oldest} to #{newest}"
        ),
        false => format!("the node has no change #{n} yet: its newest is #{newest}"),
    }
}

/// Reads the node's history: its changes alone, with no change's config.
pub fn read_changes(endpoint: &Endpoint) -> Result<History, String> {
    read_with(endpoint, &|_| Vec::new(), false)
}

/// Reads the node's history: its changes, then the config after each
/// change `used` names from them, and with `marked`, the state the newest
/// mark observed and the records of each type it observed, with their
/// schemas: what `config diff` compares with the mark.
pub fn read_with(
    endpoint: &Endpoint,
    used: &dyn Fn(&History) -> Vec<u64>,
    marked: bool,
) -> Result<History, String> {
    let mut node = endpoint
        .connect(Some(REACH))
        .map_err(|err| err.to_string())?;
    read_connected(&mut node, used, marked)
}

/// Keep the same authenticated connection when a history read leads to
/// an edit. Switching nodes between those two steps would change its meaning.
pub(crate) fn read_connected(
    node: &mut Client,
    used: &dyn Fn(&History) -> Vec<u64>,
    marked: bool,
) -> Result<History, String> {
    node.set_timeout(Some(READ));
    let result = History::read_using(node, used, marked).map_err(|err| match err {
        store::client::Error::Io(err) if err.kind() == std::io::ErrorKind::TimedOut => {
            format!("the node's history: no answer in {} s", READ.as_secs())
        }
        err => err.to_string(),
    });
    node.set_timeout(None);
    result
}

impl History {
    /// As [`read_with`] reads it, from `node`.
    pub fn read_using(
        node: &mut Client,
        used: &dyn Fn(&History) -> Vec<u64>,
        marked: bool,
    ) -> store::client::Result<Self> {
        let mut history = Self::of(node.list(&Collection::of(CHANGE))?);
        let mut numbers = used(&history);
        if marked {
            numbers.extend(history.mark().map(|mark| mark.number));
        }
        history.objects(node, &numbers, marked)?;
        history.asked = Some((numbers.into_iter().collect(), marked));
        if marked {
            history.read_marked(node)?;
        }
        Ok(history)
    }

    /// Gets the tree of each change in `numbers` and every blob it names,
    /// and with `observed`, the blob each observed, by hash. The node
    /// writes them before the change that names them, so each is there
    /// unless it was removed since: then [`History::whole`] says so. Only a
    /// type the node counts records of for this reader is asked for by
    /// name.
    fn objects(
        &mut self,
        node: &mut Client,
        numbers: &[u64],
        observed: bool,
    ) -> store::client::Result<()> {
        let held: BTreeSet<String> = node
            .types(Some(HISTORY))?
            .into_iter()
            .filter(|(_, records, _)| *records > 0)
            .map(|(collection, ..)| collection.r#type)
            .collect();
        let mut blobs = BTreeSet::new();
        for number in numbers {
            let Some(change) = self.changes.get(number) else {
                continue;
            };
            if observed {
                blobs.extend(change.observed.clone());
            }
            let tree = change.tree.clone();
            if !tree.is_empty()
                && !self.trees.contains_key(&tree)
                && held.contains(TREE)
                && let Some(record) = node.get(&Key::of(TREE, &tree))?
            {
                self.trees.insert(
                    tree.clone(),
                    String::from_utf8_lossy(&record.spec).into_owned(),
                );
            }
            if let Some(text) = self.trees.get(&tree) {
                blobs.extend(
                    text.lines()
                        .filter_map(|line| line.split_once('='))
                        .map(|(_, blob)| blob.to_owned()),
                );
            }
        }
        if !held.contains(BLOB) {
            return Ok(());
        }
        for blob in blobs {
            if blob.is_empty() || self.blobs.contains_key(&blob) {
                continue;
            }
            if let Some(record) = node.get(&Key::of(BLOB, &blob))? {
                self.blobs
                    .insert(blob, String::from_utf8_lossy(&record.spec).into_owned());
            }
        }
        Ok(())
    }

    /// The change a revert to `number` goes back to: that change, or with
    /// none named, the newest known-good mark.
    fn target(&self, number: Option<u64>) -> Result<u64, String> {
        match number {
            Some(number) if self.changes.contains_key(&number) => Ok(number),
            Some(number) => Err(missing(self, number)),
            None => Ok(self
                .mark()
                .ok_or(concat!(
                    "the node hasn't been marked good yet: name a change, such as ",
                    env!("CLI"),
                    " config revert 3"
                ))?
                .number),
        }
    }

    /// The two changes [`render`] compares for `from` and `to`, and
    /// whether the first is the newest mark, whose observed state is
    /// compared too.
    fn ends(&self, from: Option<u64>, to: Option<u64>) -> Result<(u64, u64, bool), String> {
        let newest = *self
            .changes
            .keys()
            .next_back()
            .ok_or("the node has no history yet")?;
        let known = |n: u64| {
            self.changes
                .contains_key(&n)
                .then_some(n)
                .ok_or_else(|| missing(self, n))
        };
        Ok(match (from, to) {
            (None, _) => {
                let mark = self.mark().ok_or(concat!(
                    "the node hasn't been marked good yet: name a change, such as ",
                    env!("CLI"),
                    " config diff 3"
                ))?;
                (mark.number, newest, true)
            }
            (Some(one), None) => {
                let one = known(one)?;
                // The node's first change is against no config at all.
                (self.before(one).unwrap_or(0), one, false)
            }
            (Some(from), Some(to)) => (known(from)?, known(to)?, false),
        })
    }

    /// Whether the config of each change in `numbers` was read, and with
    /// `observed`, what the newest mark observed: if not, the reader asked
    /// for too little, which is no fault of the node's.
    fn read_for(&self, numbers: &[u64], observed: bool) -> Result<(), String> {
        let Some((read, marked)) = &self.asked else {
            return Ok(());
        };
        // Before the first change there was no config to read.
        if let Some(n) = numbers.iter().find(|n| **n != 0 && !read.contains(n)) {
            return Err(format!(
                "a fault in {}: change #{n}'s config wasn't read, so nothing can be said of it",
                env!("CLI")
            ));
        }
        if observed && !marked {
            return Err(format!(
                "a fault in {}: what the mark observed wasn't read, so nothing can be said of it",
                env!("CLI")
            ));
        }
        Ok(())
    }

    /// The changes whose config a revert to `number` reads: the newest and
    /// the target, as [`prepare_revert`] picks it.
    pub fn reverting(&self, number: Option<u64>) -> Vec<u64> {
        let newest = self.changes.keys().next_back().copied();
        newest.into_iter().chain(self.target(number).ok()).collect()
    }

    /// The changes whose config [`render`] compares for `from` and `to`.
    pub fn compared(&self, from: Option<u64>, to: Option<u64>) -> Vec<u64> {
        self.ends(from, to)
            .map(|(from, to, _)| vec![from, to])
            .unwrap_or_default()
    }

    /// Adds the node's state as [`History::state_lines`] compares it with
    /// the newest mark: each type that mark observed, and its schema. Only
    /// a type the node counts records of for this reader is read, so no
    /// type is asked for by name that the reader may not read.
    pub fn read_marked(&mut self, node: &mut Client) -> store::client::Result<()> {
        let Some(observed) = self
            .mark()
            .and_then(|mark| mark.observed.as_ref())
            .and_then(|blob| self.blobs.get(blob))
        else {
            return Ok(());
        };
        let wanted: BTreeSet<(String, String)> = observed
            .lines()
            .filter_map(|line| line.strip_prefix("--- "))
            .filter_map(|address| match store::links::record(address) {
                Some(store::links::Address::Record { key, field: None }) => {
                    Some((key.namespace().to_owned(), key.r#type.clone()))
                }
                _ => None,
            })
            .flat_map(|(namespace, r#type)| {
                let schema = format!("{type}.schema");
                [(namespace.clone(), r#type), (namespace, schema)]
            })
            .collect();
        let held: BTreeSet<(String, String)> = node
            .types(None)?
            .into_iter()
            .filter(|(_, records, _)| *records > 0)
            .map(|(collection, ..)| (collection.namespace().to_owned(), collection.r#type))
            .collect();
        for (namespace, r#type) in wanted.intersection(&held) {
            self.state
                .extend(node.list(&Collection::new(namespace, r#type))?);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use store::{Key, Phase};

    /// The history read by what each use needs (its changes, then by hash
    /// the trees and blobs of the changes it uses) gives what one read of
    /// the whole store gave: the same changes, revert, difference and,
    /// against the newest mark, the same state, on a node holding several namespaces,
    /// a sensitive field and more than one page of one type. (A reader
    /// held to less isn't made here: on a node's own socket in a test, the
    /// store checks no reader.)
    #[test]
    fn the_history_read_by_hash_is_what_the_whole_store_gave() {
        use std::os::unix::net::UnixListener;

        let path = std::env::temp_dir().join(format!("cli-{}-by-type.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let store = std::sync::Arc::new(store::Store::new());
        let served = std::sync::Arc::clone(&store);
        std::thread::spawn(move || store::server::serve(served, listener));
        let mut plugin = Client::connect(&path).unwrap();
        let claim = |plugin: &mut Client, namespace: &str, r#type: &str, schema: &str| {
            plugin
                .claim_described(&[Collection::new(namespace, r#type)], schema)
                .unwrap();
        };
        for r#type in [CHANGE, TREE, BLOB] {
            claim(
                &mut plugin,
                HISTORY,
                r#type,
                "description: a test's history record
",
            );
        }
        claim(
            &mut plugin,
            "example",
            "example.Seen.v1.state",
            "description: a seen thing\nfields:\n  - name: x\n    type: text\n    description: x\n",
        );
        claim(
            &mut plugin,
            "other",
            "other.Key.v1.state",
            "description: a key\nfields:\n  - name: key\n    type: text\n    sensitive: true\n    description: the key\n",
        );
        claim(
            &mut plugin,
            "unmarked",
            "unmarked.Noise.v1.state",
            "description: what no mark observed\n",
        );
        let put = |plugin: &mut Client, namespace: &str, r#type: &str, id: &str, spec: &str| {
            plugin
                .create(
                    Key::new(namespace, r#type, id),
                    match namespace {
                        HISTORY => store::door::text(spec.to_owned()),
                        _ => store::door::read(store::Read::of(spec.as_bytes())),
                    },
                )
                .unwrap();
        };
        put(
            &mut plugin,
            "example",
            "example.Seen.v1.state",
            "a",
            "x: 2\n",
        );
        put(
            &mut plugin,
            "example",
            "example.Seen.v1.state",
            "b",
            "x: 3\n",
        );
        put(
            &mut plugin,
            "other",
            "other.Key.v1.state",
            "k",
            "key: hunter3\n",
        );
        put(
            &mut plugin,
            "unmarked",
            "unmarked.Noise.v1.state",
            "n",
            "x: 1\n",
        );
        // More than one page of blobs: a page is about `store::PAGE` bytes.
        let big = "y".repeat(store::PAGE / 2);
        for n in 0..5 {
            put(&mut plugin, HISTORY, BLOB, &format!("big{n}"), &big);
        }
        put(&mut plugin, HISTORY, BLOB, "b1", "servers:\n- 10.0.2.3\n");
        put(&mut plugin, HISTORY, BLOB, "b2", "servers:\n- 10.0.2.9\n");
        put(
            &mut plugin,
            HISTORY,
            BLOB,
            "o1",
            "--- example.Seen.v1.state/a\nx: 1\n--- other.Key.v1.state/k\nkey: hunter2\n",
        );
        put(&mut plugin, HISTORY, TREE, "t1", "example.Thing.v1=b1\n");
        put(&mut plugin, HISTORY, TREE, "t2", "example.Thing.v1=b2\n");
        put(
            &mut plugin,
            HISTORY,
            CHANGE,
            "1",
            "tree: t1\ntime: 0\nrequester: admin\nadded: example.Thing.v1\n",
        );
        put(
            &mut plugin,
            HISTORY,
            CHANGE,
            "2",
            "tree: t1\ntime: 1\nrequester: history\nobserved: o1\n",
        );
        put(
            &mut plugin,
            HISTORY,
            CHANGE,
            "3",
            "tree: t2\ntime: 2\nrequester: admin\nchanged: example.Thing.v1\n",
        );

        let whole = {
            let mut watch = Client::connect(&path).unwrap().watch_all().unwrap();
            match watch.next_event().unwrap() {
                store::Event::Snapshot(records) => History::of(records),
                other => panic!("{other:?}"),
            }
        };
        let narrow = |used: &dyn Fn(&History) -> Vec<u64>, marked: bool| {
            let mut reader = Client::connect(&path).unwrap();
            History::read_using(&mut reader, used, marked).unwrap()
        };
        let changes = narrow(&|_| Vec::new(), false);
        assert_eq!(changes.changes, whole.changes);
        assert!(changes.trees.is_empty() && changes.blobs.is_empty());
        // What revert uses: the newest change's config and the target's.
        let reverting = narrow(&|history| history.reverting(Some(1)), false);
        assert_eq!(reverting.changes, whole.changes);
        assert!(revert(&reverting, Some(1)).is_ok());
        assert_eq!(
            format!("{:?}", revert(&reverting, Some(1))),
            format!("{:?}", revert(&whole, Some(1)))
        );
        let read: Vec<&String> = reverting.blobs.keys().collect();
        assert_eq!(read, ["b1", "b2"]);
        assert_eq!(reverting.trees.len(), 2);
        for (from, to) in [(Some(1), Some(3)), (Some(3), None)] {
            let compared = narrow(&|history| history.compared(from, to), false);
            assert_eq!(render(&compared, from, to), render(&whole, from, to));
            assert!(compared.blobs.keys().all(|blob| !blob.starts_with("big")));
        }
        // Against the mark: its observed state, its types and their
        // schemas, nothing else.
        let marked = narrow(&|history| history.compared(None, None), true);
        let mut read: Vec<String> = marked.state.iter().map(|r| r.key.to_string()).collect();
        read.sort();
        assert_eq!(
            read,
            [
                "example.Seen.v1.state.schema",
                "example.Seen.v1.state/a",
                "example.Seen.v1.state/b",
                "other.Key.v1.state.schema",
                "other.Key.v1.state/k",
            ]
        );
        let read: Vec<&String> = marked.blobs.keys().collect();
        assert_eq!(read, ["b1", "b2", "o1"]);
        assert_eq!(
            marked.state_lines(marked.mark().unwrap()),
            whole.state_lines(whole.mark().unwrap())
        );
        // Something to compare: b is new since the mark.
        let (lines, _) = marked.state_lines(marked.mark().unwrap());
        assert!(!lines.is_empty());
        assert_eq!(render(&marked, None, None), render(&whole, None, None));
        // A change whose config isn't all there any more: both refuse it.
        put(&mut plugin, HISTORY, TREE, "t3", "example.Thing.v1=gone\n");
        put(
            &mut plugin,
            HISTORY,
            CHANGE,
            "4",
            "tree: t3\ntime: 3\nrequester: admin\nchanged: example.Thing.v1\n",
        );
        let whole = {
            let mut watch = Client::connect(&path).unwrap().watch_all().unwrap();
            match watch.next_event().unwrap() {
                store::Event::Snapshot(records) => History::of(records),
                other => panic!("{other:?}"),
            }
        };
        for target in [Some(4), Some(1), None] {
            let reverting = narrow(&|history| history.reverting(target), false);
            assert_eq!(
                format!("{:?}", revert(&reverting, target)),
                format!("{:?}", revert(&whole, target))
            );
        }
        assert!(revert(&whole, Some(4)).is_err());
        // Asking for too little is the reader's fault, said as such, never
        // a config missing on the node.
        let reverting = narrow(&|history| history.reverting(Some(1)), false);
        let fault = format!("a fault in {}: change #2's config wasn't read", env!("CLI"));
        assert!(matches!(revert(&reverting, Some(2)), Err(why) if why.starts_with(&fault)));
        assert!(
            matches!(render(&reverting, Some(1), Some(2)), Err(why) if why.starts_with(&fault))
        );
        let compared = narrow(&|history| history.compared(None, None), false);
        assert!(matches!(
            render(&compared, None, None),
            Err(why) if why.contains("what the mark observed wasn't read")
        ));
        let changes = narrow(&|_| Vec::new(), false);
        assert!(
            revert(&changes, Some(1))
                .unwrap_err()
                .starts_with("a fault in ")
        );
        let _ = std::fs::remove_file(path);
    }

    fn at(namespace: &str, r#type: &str, id: &str, spec: &str) -> Record {
        Record {
            key: Key::new(namespace, r#type, id),
            version: 1,
            spec: spec.as_bytes().to_vec(),
            phase: Phase::Active,
            finalizers: Vec::new(),
        }
    }

    fn history() -> History {
        History::of(vec![
            at(HISTORY, BLOB, "b1", "name: eth0\nup: true\ndhcp: true\n"),
            at(HISTORY, BLOB, "b2", "name: eth0\nup: true\ndhcp: false\n"),
            at(HISTORY, BLOB, "b3", "name: eth0:10.0.2.15-24\nlink: eth0\n"),
            at(
                HISTORY,
                BLOB,
                "seen",
                "--- network.Lease.v1.state/eth0\naddress: 10.0.2.15/24\nsource: network/x\n\
                 --- network.Route.v1.state/default:10.0.2.2\nto: default\nvia: 10.0.2.2\n\
                 --- network.Rule.v1.definition/reachable\ndescription: a link\n",
            ),
            at(
                HISTORY,
                TREE,
                "t1",
                "network.Link.v1.configuration/eth0=b1\n",
            ),
            at(
                HISTORY,
                TREE,
                "t2",
                "network.Link.v1.configuration/eth0=b2\nnetwork.Address.v1.configuration/eth0:10.0.2.15-24=b3\n",
            ),
            at(
                HISTORY,
                CHANGE,
                "1",
                "tree: t1\ntime: 0\nrequester: admin\nadded: network.Link.v1.configuration/eth0\n",
            ),
            at(
                HISTORY,
                CHANGE,
                "2",
                "tree: t1\ntime: 0\nrequester: history\nobserved: seen\n",
            ),
            at(
                HISTORY,
                CHANGE,
                "3",
                "tree: t2\ntime: 0\nrequester: admin\nchanged: network.Link.v1.configuration/eth0\n\
                 added: network.Address.v1.configuration/eth0:10.0.2.15-24\n",
            ),
            at(
                "network",
                "network.Route.v1.state",
                "default:10.0.2.2",
                "to: default\nvia: 10.0.2.1\n",
            ),
            // A rule its owner still publishes: no change.
            at(
                "network",
                "network.Rule.v1.definition",
                "reachable",
                "description: a link\n",
            ),
        ])
    }

    #[test]
    fn the_config_since_the_mark_by_document() {
        let history = history();
        assert_eq!(history.mark().map(|mark| mark.number), Some(2));
        assert_eq!(
            history.config_lines(2, 3),
            [
                [
                    "Address eth0:10.0.2.15-24".to_owned(),
                    "added".to_owned(),
                    "#3 admin".to_owned()
                ],
                [
                    "Link eth0".to_owned(),
                    "dhcp: true → false".to_owned(),
                    "#3 admin".to_owned()
                ],
            ]
        );
    }

    #[test]
    fn the_nodes_state_since_the_mark() {
        let history = history();
        let mark = history.mark().unwrap().clone();
        let (lines, readings) = history.state_lines(&mark);
        assert!(readings.is_empty());
        assert_eq!(
            lines,
            [
                ["Lease eth0".to_owned(), "gone".to_owned()],
                [
                    "Route default:10.0.2.2".to_owned(),
                    "via: 10.0.2.2 → 10.0.2.1".to_owned()
                ],
            ]
        );
    }

    #[test]
    fn comparison_follows_the_schema_even_for_two_numbers() {
        let history = History::of(vec![
            at(
                HISTORY,
                BLOB,
                "seen",
                "--- garden.Vase.v1.state/blue\nlabel: 40\nrefills: 1\n",
            ),
            at(HISTORY, TREE, "t1", ""),
            at(
                HISTORY,
                CHANGE,
                "1",
                "tree: t1\ntime: 0\nrequester: history\nobserved: seen\n",
            ),
            at(
                "garden",
                "garden.Vase.v1.state.schema",
                "default",
                "class: state\nfields:\n  - name: label\n    value: fact\n    compare: sample\n  - name: refills\n    value: measurement\n    compare: change\n",
            ),
            at(
                "garden",
                "garden.Vase.v1.state",
                "blue",
                "label: 41\nrefills: 2\n",
            ),
        ]);
        let (changes, samples) = history.state_lines(history.mark().unwrap());
        assert_eq!(changes, [["Vase blue", "refills: 1 → 2"]]);
        assert!(samples.is_empty());
    }

    #[test]
    fn a_measurement_or_a_time_that_moved_is_a_reading() {
        let history = History::of(vec![
            at(
                HISTORY,
                BLOB,
                "seen",
                "--- network.Service.v1.state/rosey\nheard: 2026-12-18T00:45:59Z\nport: 50000\n\
                 --- time.Sync.v1.state\nserver: a\nstratum: 3\n",
            ),
            at(HISTORY, TREE, "t1", ""),
            at(
                HISTORY,
                CHANGE,
                "1",
                "tree: t1\ntime: 0\nrequester: history\nobserved: seen\n",
            ),
            at(
                "network",
                "network.Service.v1.state",
                "rosey",
                "heard: 2026-12-18T00:53:03Z\nport: 50000\n",
            ),
            // Its schema calls the server a measurement: moving it is a
            // reading too.
            at(
                "time",
                "time.Sync.v1.state.schema",
                "default",
                "class: state\ntype: map\nfields:\n  - name: server\n    type: text\n    value: measurement\n    description: the server\n",
            ),
            at(
                "time",
                "time.Sync.v1.state",
                "default",
                "server: b\nstratum: 3\n",
            ),
        ]);
        let mark = history.mark().unwrap().clone();
        let (lines, readings) = history.state_lines(&mark);
        assert!(lines.is_empty(), "{lines:?}");
        assert_eq!(readings, ["Service rosey", "Sync default"]);
    }

    #[test]
    fn damaged_history_cannot_authorize_removal_by_omission() {
        for text in [
            "a malformed line\n",
            "network.Link.v1.configuration/eth0=b1\nnetwork.Link.v1.configuration/eth0=b2\n",
            "network.Link.v1.configuration/eth1=b1\n",
        ] {
            let mut h = history();
            h.trees.insert("t1".to_owned(), text.to_owned());
            assert!(revert(&h, Some(1)).is_err(), "{text}");
        }
    }

    #[test]
    fn a_change_becomes_documents_again() {
        let documents = history().documents(3).unwrap();
        assert_eq!(
            documents["network"],
            "api:\n  namespace: network\n  kind: Address\n  version: v1\n  facet: configuration\nspec:\n  name: eth0:10.0.2.15-24\n  link: eth0\n\
             ---\n\
             api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\nspec:\n  name: eth0\n  up: true\n  dhcp: false\n"
        );
        assert!(config::parse(&documents["network"]).is_ok());
        // A facet's document, such as a reflex, as config writes one.
        let mut reflexive = history();
        reflexive.blobs.insert(
            "b4".to_owned(),
            "name: rx-stall\nrefractory: 10m\n".to_owned(),
        );
        reflexive.trees.insert(
            "t2".to_owned(),
            "network.Link.v1.configuration/eth0=b2\nnetwork.Link.v1.reflex/rx-stall=b4\n"
                .to_owned(),
        );
        let documents = reflexive.documents(3).unwrap();
        assert!(
            documents["network"].contains("  version: v1\n  facet: reflex\n"),
            "{}",
            documents["network"]
        );
        let parsed = config::parse(&documents["network"]).unwrap();
        assert!(
            parsed
                .iter()
                .any(|document| document.id() == "network.Link.v1.reflex/rx-stall")
        );
        // Back from #3 to #1: the Link turns DHCP on again, the Address goes.
        let back = history().config_lines(3, 1);
        assert_eq!(back[0][1], "removed");
        assert_eq!(back[1][1], "dhcp: false → true");
    }

    #[test]
    fn one_change_is_against_the_one_before() {
        let text = render(&history(), Some(3), None).unwrap();
        assert!(text.starts_with("config, #3 by admin, "));
        assert!(text.contains("Link eth0"));
        assert!(!text.contains("node"));
        assert!(render(&history(), Some(9), None).is_err());
        let first = render(&history(), Some(1), None).unwrap();
        assert!(first.contains("Link eth0") && first.contains("added"));
    }

    #[test]
    fn a_change_past_what_the_node_shows_says_which_way() {
        let history = History {
            changes: (70..=133).map(|n| (n, Change::parse(n, ""))).collect(),
            trees: BTreeMap::new(),
            blobs: BTreeMap::new(),
            state: Vec::new(),
            asked: None,
        };
        assert_eq!(
            missing(&history, 3),
            "change #3 is older than the history the node shows: it shows #70 to #133"
        );
        assert_eq!(
            missing(&history, 140),
            "the node has no change #140 yet: its newest is #133"
        );
    }
}

/// A history change read as it was, pinned before the readers went
/// through the store's reading.
#[cfg(test)]
mod read_pins {
    /// A difference compares a record's fields, a memory's `acquired`
    /// among them, but never its cause, nor a kept text by its lines.
    #[test]
    fn a_difference_compares_fields_not_the_cause() {
        assert_eq!(
            super::pairs("kind: semantic\nacquired: taught\nthen: x\n"),
            [("kind", "semantic"), ("acquired", "taught"), ("then", "x")]
                .map(|(n, v)| (n.to_owned(), v.to_owned()))
        );
        assert_eq!(
            super::pairs("time: 1\nbefore: |\n  rx_packets=1\nsource: kernel\n"),
            [("time", "1"), ("before", "rx_packets=1\n")]
                .map(|(n, v)| (n.to_owned(), v.to_owned()))
        );
    }

    #[test]
    fn a_change_reads_as_it_did() {
        let spec = "hash: aa\nparent: bb\ntree: cc\ntime: 1797000000\nrequester: admin\nadded: network.Link.v1.configuration/eth0\nchanged: time.Sync.v1.configuration\nremoved: network.Route.v1.configuration/x\nverdict: accepted\n";
        let change = super::Change::parse(7, spec);
        assert_eq!(
            (change.tree.as_str(), change.time, change.requester.as_str()),
            ("cc", 1797000000, "admin")
        );
        assert_eq!(change.intent, None);
        assert_eq!(
            change.what,
            [
                ("added", "network.Link.v1.configuration/eth0"),
                ("changed", "time.Sync.v1.configuration"),
                ("removed", "network.Route.v1.configuration/x"),
            ]
            .map(|(what, address)| (what.to_owned(), address.to_owned()))
        );
        assert_eq!(
            super::pairs("up: true\nnameservers:\n  - a\n  - b\nsource: kernel\n"),
            [
                ("up".to_owned(), "true".to_owned()),
                ("nameservers".to_owned(), "a, b".to_owned()),
            ]
        );
    }
}

#[cfg(test)]
mod addresses {
    #[test]
    fn marks_require_canonical_record_names() {
        let read = |address: &str| {
            super::observed_state(&format!("--- {address}\nup: yes\n"))
                .into_keys()
                .map(|(r#type, id)| format!("{type} {id}"))
                .collect::<Vec<_>>()
        };
        for (address, read_as) in [
            ("time.Sync.v1.state", "time.Sync.v1.state default"),
            ("network.Link.v1.state/eth0", "network.Link.v1.state eth0"),
            (
                "network.Address.v1.state/eth0:10.0.2.15/24",
                "network.Address.v1.state eth0:10.0.2.15/24",
            ),
            (
                "kernel.Card.v1.state/0008:01:00.0",
                "kernel.Card.v1.state 0008:01:00.0",
            ),
        ] {
            assert_eq!(read(address), [read_as], "{address}");
        }
        for address in [
            "kernel",
            "network/eth0",
            "network/network.Link.v1.state/eth0",
            "time.Sync.v1.state/default",
        ] {
            assert!(read(address).is_empty(), "{address}");
        }
        // Lines no mark writes, which can't be addressed.
        for address in ["a/b.C.v1/c#d", "a/b.C.v1/*", "a/b-c/d"] {
            assert!(read(address).is_empty(), "{address}");
        }
    }
}
