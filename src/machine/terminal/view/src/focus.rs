// SPDX-License-Identifier: MPL-2.0

//! Focus: one record in all its facets and everything connected to it,
//! from what the store holds, live as it changes. Nothing names a kind:
//!
//! - its facets are the records of its type with each facet after the
//!   version (`.state`, `.schema`), and any whose ID is its
//!   document's ID (an owner's accepted form, config's expanded one);
//! - what it points to is every record whose address a field of one of
//!   them holds; what points at it, every record with a field holding the
//!   address of one of them (`source=`, a memory's `changed=`);
//! - its conditions are its namespace's;
//! - its history is each change that added, changed or took out its
//!   document, with what that did to its fields.
//!
//! An address is `<namespace>/<type>/<id>`, or `<type>/<id>`, or a
//! document's ID (`network.Link.v1.configuration/eth0`, `network.Resolver.v1.configuration`); a field
//! holds one when its value is one, or starts with one before `:` or a
//! space (`lost=network/network.Resolver.v1.state/default: nameservers`).

use std::{
    collections::{BTreeMap, BTreeSet},
    time::{Instant, SystemTime, UNIX_EPOCH},
};

use config::yaml::Value;
use screen::{Line, Style};
use store::{Condition, Key};

use crate::Row;

/// The history's namespace, and its changes' type.
const HISTORY: &str = "history";
const CHANGE: &str = "history.Change.v1.state";
const TREE: &str = "history.Tree.v1.state";
const BLOB: &str = "history.Blob.v1.state";
/// How many fields a connected record shows beside its address.
const FIELDS: usize = 3;
/// How many changes the history shows, newest first.
const CHANGES: usize = 8;

/// Where focus is, and where it has been: a trail to walk back and
/// forward, the link picked, and the places marked.
#[derive(Debug, Default)]
pub struct Focus {
    trail: Vec<Key>,
    at: usize,
    /// The connected record picked, by its place in the view's links.
    pub pick: usize,
    /// Places marked, to come back to.
    pub places: Vec<Key>,
    /// Whether the places are listed, to pick one.
    pub listing: bool,
}

impl Focus {
    /// The record in focus.
    pub fn key(&self) -> Option<&Key> {
        self.trail.get(self.at)
    }

    /// Focuses `key`, after the one in focus, dropping the trail ahead.
    pub fn go(&mut self, key: Key) {
        if self.key() == Some(&key) {
            return;
        }
        if !self.trail.is_empty() {
            self.trail.truncate(self.at + 1);
        }
        self.trail.push(key);
        self.at = self.trail.len() - 1;
        self.pick = 0;
        self.listing = false;
    }

    /// Back along the trail; whether there was a step back.
    pub fn back(&mut self) -> bool {
        if self.at == 0 {
            return false;
        }
        self.at -= 1;
        self.pick = 0;
        true
    }

    /// Forward along the trail; whether there was a step forward.
    pub fn forward(&mut self) -> bool {
        if self.at + 1 >= self.trail.len() {
            return false;
        }
        self.at += 1;
        self.pick = 0;
        true
    }

    /// Marks the record in focus as a place, or unmarks it.
    pub fn mark(&mut self) {
        let Some(key) = self.key().cloned() else {
            return;
        };
        match self.places.iter().position(|place| *place == key) {
            Some(at) => {
                self.places.remove(at);
            }
            None => self.places.push(key),
        }
    }

    /// The trail as it reads atop the view, the newest last: each step's
    /// type's kind and ID.
    fn path(&self) -> String {
        self.trail[..=self.at.min(self.trail.len().saturating_sub(1))]
            .iter()
            .rev()
            .skip(1)
            .take(3)
            .map(short)
            .collect::<Vec<_>>()
            .join(" ← ")
    }
}

/// A record's address, `<namespace>/<type>/<id>`.
pub fn address(key: &Key) -> String {
    format!("{}/{}/{}", key.namespace, key.r#type, key.id)
}

/// A key from an address as a person writes it: `<namespace>/<type>/<id>`,
/// `<type>/<id>`, or a type alone (its record `default`), the namespace
/// the type's first part.
pub fn key(address: &str) -> Option<Key> {
    if !address.contains('/') && address.contains('.') {
        return Some(Key::new(
            store::names::namespace(address),
            address,
            config::ONLY,
        ));
    }
    match store::links::record(address)? {
        store::links::Address::Record { key, field: None } => Some(key),
        _ => None,
    }
}

/// A type's kind, without its facet: `network.Resolver.v1.configuration` of
/// `network.Resolver.v1.state`.
fn kind(r#type: &str) -> String {
    store::names::family(r#type).to_owned()
}

/// A record's document ID, as config writes it: the kind, then the ID
/// unless the kind has only one.
fn document(key: &Key) -> String {
    let kind = kind(&key.r#type);
    if key.id == config::ONLY {
        kind
    } else {
        format!("{kind}/{}", key.id)
    }
}

/// A key as the trail shows it: the kind's name and the ID.
fn short(key: &Key) -> String {
    let name = crate::label(&key.r#type);
    format!("{name} {}", key.id)
}

/// A field note follows a colon and a space. A colon within an ID
/// belongs to the address.
fn holds(value: &str, address: &str) -> bool {
    value == address
        || value
            .strip_prefix(address)
            .is_some_and(|rest| rest.starts_with(": ") || rest.starts_with(' '))
}

/// A spec's fields, in order, as the store reads them, its cause last as
/// `source`.
fn fields(spec: &[u8]) -> Vec<(String, String)> {
    let read = store::Read::of(spec);
    let mut fields = read.fields();
    fields.extend(
        read.source()
            .map(|source| ("source".to_owned(), source.to_owned())),
    );
    fields
}

/// A record's first fields, `name value`, as a connected one shows them,
/// read from its YAML.
fn summary(row: &Row) -> String {
    let spec = String::from_utf8_lossy(&row.record.spec);
    yaml_fields(&spec)
        .into_iter()
        .filter(|(name, _)| name != "name" && name != "source")
        .take(FIELDS)
        .map(|(name, value)| format!("{name} {}", cut(&value)))
        .collect::<Vec<_>>()
        .join("  ")
}

/// A YAML spec's top fields, each on one line.
fn yaml_fields(spec: &str) -> Vec<(String, String)> {
    match config::yaml::parse(spec)
        .ok()
        .and_then(|documents| documents.into_iter().next())
    {
        Some((_, Value::Map(entries))) => entries
            .iter()
            .map(|(name, value)| (name.clone(), flat(value)))
            .collect(),
        _ => Vec::new(),
    }
}

/// A value on one line: a list's items with commas between.
fn flat(value: &Value) -> String {
    match value {
        Value::Scalar(text) => text.clone(),
        Value::List(items) => items.iter().map(flat).collect::<Vec<_>>().join(", "),
        Value::Map(entries) => entries
            .iter()
            .map(|(name, value)| format!("{name} {}", flat(value)))
            .collect::<Vec<_>>()
            .join(", "),
    }
}

/// `text`, cut to 32 characters with `…`.
fn cut(text: &str) -> String {
    if text.chars().count() <= 32 {
        return text.to_owned();
    }
    format!("{}…", text.chars().take(31).collect::<String>())
}

/// How long ago `seconds` since the epoch was.
fn ago(seconds: u64) -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_secs());
    let gone = now.saturating_sub(seconds);
    match gone {
        0..60 => "just now".to_owned(),
        60..3600 => format!("{} min ago", gone / 60),
        3600..86_400 => format!("{} h ago", gone / 3600),
        _ => format!("{} days ago", gone / 86_400),
    }
}

/// The view of the record in `focus`, and the records it links to, in the
/// order the view lists them, for a pick to focus. `columns` wide.
pub fn view(
    focus: &Focus,
    rows: &BTreeMap<Key, Row>,
    conditions: &BTreeMap<(String, String), (Condition, Option<Instant>)>,
    columns: usize,
) -> (Vec<Line>, Vec<Key>) {
    let mut lines = Vec::new();
    let mut links: Vec<Key> = Vec::new();
    if focus.listing {
        lines.push(Line::of(Style::Bold, " places"));
        if focus.places.is_empty() {
            lines.push(Line::of(
                Style::Dim,
                "   none marked: m marks the record in focus",
            ));
        }
        for place in &focus.places {
            links.push(place.clone());
            lines.push(Line::of(Style::Plain, &format!("   {}", address(place))));
        }
        return picked(lines, links, focus.pick);
    }
    let Some(key) = focus.key() else {
        lines.push(Line::of(
            Style::Dim,
            " nothing in focus: f on a record focuses it",
        ));
        return (lines, links);
    };
    let mut head = Line::of(Style::Bold, &format!(" focus  {}/{}", key.r#type, key.id));
    let path = focus.path();
    if !path.is_empty() {
        head.push(Style::Dim, &format!("   ← {path}"));
    }
    if focus.places.contains(key) {
        head.push(Style::Accent, "   ★ marked");
    }
    lines.push(head);
    lines.push(Line::of(Style::Dim, &"─".repeat(columns)));
    // The record's facets: its kind's records with this ID, any facet,
    // and any record whose ID is its document's.
    let kind = kind(&key.r#type);
    let id = document(key);
    let facets: Vec<&Row> = rows
        .values()
        .filter(|row| {
            let other = &row.record.key;
            let same_kind = other.namespace == key.namespace
                && kind_of(&other.r#type) == kind
                && (other.id == key.id || other.r#type.ends_with(".schema"));
            same_kind || other.id == id
        })
        .collect();
    let family: BTreeSet<&Key> = facets.iter().map(|row| &row.record.key).collect();
    let mut addresses: Vec<String> = Vec::new();
    for row in &facets {
        let other = &row.record.key;
        addresses.push(address(other));
        addresses.push(format!("{}/{}", other.r#type, other.id));
    }
    addresses.push(id.clone());
    let mut section = |lines: &mut Vec<Line>, title: &str, rows: Vec<(String, &Row)>| {
        lines.push(Line::of(Style::Bold, &format!(" {title}")));
        if rows.is_empty() {
            lines.push(Line::of(Style::Dim, "   —"));
        }
        let width = rows
            .iter()
            .map(|(label, row)| label.chars().count() + address(&row.record.key).chars().count())
            .max()
            .unwrap_or(0);
        for (label, row) in rows {
            links.push(row.record.key.clone());
            let named = format!("{label}{}", address(&row.record.key));
            let mut line = Line::of(Style::Plain, &format!("   {named:<width$}  "));
            line.push(Style::Dim, &summary(row));
            lines.push(line);
        }
    };
    section(
        &mut lines,
        "facets",
        facets
            .iter()
            .map(|row| {
                let other = &row.record.key;
                let facet = if other.r#type == kind {
                    match crate::presentation(rows, other) {
                        crate::class::Class::Intent(None) => "config".to_owned(),
                        class => class.to_string(),
                    }
                } else if let Some(rest) = other
                    .r#type
                    .strip_prefix(&kind)
                    .and_then(|s| s.strip_prefix('.'))
                {
                    rest.to_owned()
                } else {
                    store::names::kind(&other.r#type).to_lowercase()
                };
                (format!("{facet:<9} "), *row)
            })
            .collect(),
    );
    // Its namespace's conditions.
    let mut held: Vec<(&String, &Condition)> = conditions
        .iter()
        .filter(|((namespace, _), _)| *namespace == key.namespace)
        .map(|((_, name), (condition, _))| (name, condition))
        .collect();
    held.sort_by_key(|(name, _)| *name);
    let mut line = Line::of(Style::Bold, " conditions");
    if held.is_empty() {
        line.push(Style::Dim, "  —");
    }
    for (name, condition) in &held {
        let (style, mark) = if condition.status {
            (Style::Good, "✓")
        } else {
            (Style::Bad, "✗")
        };
        line.push(style, &format!("  {mark} {}/{name}", key.namespace));
    }
    lines.push(line);
    // What each was judged from, as it says.
    for (name, condition) in &held {
        if !condition.source.is_empty() {
            lines.push(Line::of(
                Style::Dim,
                &format!(
                    "   {}/{name}, judged from {}",
                    key.namespace,
                    condition.source.join(", ")
                ),
            ));
        }
    }
    // What its facets' fields point to, and what points at them.
    let target = |value: &str| -> Option<&Row> {
        let address = value.split_once(": ").map_or(value, |(address, _)| address);
        let key = self::key(address)?;
        rows.get(&key)
            .or_else(|| crate::observed_key(rows, &key).and_then(|other| rows.get(&other)))
    };
    let mut to: Vec<(String, &Row)> = Vec::new();
    for row in &facets {
        for (name, value) in fields(&row.record.spec) {
            if let Some(other) = target(&value)
                && !family.contains(&other.record.key)
                && !to
                    .iter()
                    .any(|(_, seen)| seen.record.key == other.record.key)
            {
                to.push((format!("{name:<9} "), other));
            }
        }
    }
    section(&mut lines, "points to", to);
    let mut from: Vec<(String, &Row)> = Vec::new();
    for row in rows.values() {
        let other = &row.record.key;
        if family.contains(other) || other.namespace == HISTORY {
            continue;
        }
        if let Some((name, _)) = fields(&row.record.spec)
            .into_iter()
            .find(|(_, value)| addresses.iter().any(|address| holds(value, address)))
        {
            from.push((format!("{name:<9} "), row));
        }
    }
    section(&mut lines, "pointed at by", from);
    // The changes that touched its document, newest first.
    lines.push(Line::of(Style::Bold, " history"));
    let mut changes: Vec<(u64, &Row, String, String)> = rows
        .values()
        .filter(|row| row.record.key.namespace == HISTORY && row.record.key.r#type == CHANGE)
        .filter_map(|row| {
            let number = row.record.key.id.parse::<u64>().ok()?;
            let (what, named) = fields(&row.record.spec).into_iter().find(|(name, value)| {
                matches!(name.as_str(), "added" | "changed" | "removed")
                    && addresses.iter().any(|address| address == value)
            })?;
            Some((number, row, what, named))
        })
        .collect();
    changes.sort_by(|a, b| b.0.cmp(&a.0));
    if changes.is_empty() {
        lines.push(Line::of(Style::Dim, "   —"));
    }
    for (number, row, what, named) in changes.into_iter().take(CHANGES) {
        let spec = fields(&row.record.spec);
        let field = |name: &str| {
            spec.iter()
                .find(|(key, _)| key == name)
                .map(|(_, value)| value.clone())
        };
        let when = field("time")
            .and_then(|time| time.parse().ok())
            .map(ago)
            .unwrap_or_default();
        let by = match (field("requester"), field("intent")) {
            (Some(by), Some(intent)) => format!("{by}, {intent}"),
            (Some(by), None) => by,
            (None, _) => String::new(),
        };
        let mut line = Line::of(Style::Plain, &format!("   #{number:<5} {when:<11} {by}  "));
        line.push(
            Style::Dim,
            &format!("{what}  {}", changed(rows, number, &named)),
        );
        links.push(row.record.key.clone());
        lines.push(line);
    }
    picked(lines, links, focus.pick)
}

/// The kind of a type, facets and schemas aside.
fn kind_of(r#type: &str) -> String {
    kind(r#type.strip_suffix(".schema").unwrap_or(r#type))
}

/// What change `number` did to document `id`'s fields: each that
/// differs from the change before, `name before → after`.
fn changed(rows: &BTreeMap<Key, Row>, number: u64, id: &str) -> String {
    let spec_at = |number: u64| -> Option<Vec<(String, String)>> {
        let change = rows.get(&Key::new(HISTORY, CHANGE, &number.to_string()))?;
        let tree = fields(&change.record.spec)
            .into_iter()
            .find(|(name, _)| name == "tree")?
            .1;
        let tree = rows.get(&Key::new(HISTORY, TREE, &tree))?;
        // A tree is text, as its hash is of it: a line
        // `<address>=<blob>` each document.
        let blob = String::from_utf8_lossy(&tree.record.spec)
            .lines()
            .find_map(|line| {
                let (address, blob) = line.split_once('=')?;
                (address == id).then(|| blob.to_owned())
            })?;
        let blob = rows.get(&Key::new(HISTORY, BLOB, &blob))?;
        Some(yaml_fields(&String::from_utf8_lossy(&blob.record.spec)))
    };
    let before = (1..number)
        .rev()
        .find(|n| rows.contains_key(&Key::new(HISTORY, CHANGE, &n.to_string())))
        .and_then(spec_at)
        .unwrap_or_default();
    let after = spec_at(number).unwrap_or_default();
    let names: BTreeSet<&String> = before.iter().chain(&after).map(|(name, _)| name).collect();
    let value = |side: &[(String, String)], name: &str| {
        side.iter()
            .find(|(field, _)| field == name)
            .map_or("—".to_owned(), |(_, value)| value.clone())
    };
    names
        .into_iter()
        .filter(|name| name.as_str() != "name")
        .filter_map(|name| {
            let (was, is) = (value(&before, name), value(&after, name));
            (was != is).then(|| format!("{name} {was} → {is}"))
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// `lines` with the line of link `pick` marked `▸`.
fn picked(mut lines: Vec<Line>, links: Vec<Key>, pick: usize) -> (Vec<Line>, Vec<Key>) {
    if let Some(at) = links.get(pick) {
        let wanted = address(at);
        if let Some(line) = lines
            .iter_mut()
            .find(|line| line.text().contains(&wanted) && line.text().starts_with("   "))
        {
            let text = line.text();
            let mut marked = Line::of(Style::Accent, " ▸");
            marked.push(Style::Accent, &text[2.min(text.len())..]);
            *line = marked;
        }
    }
    (lines, links)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::node::tests::row;

    #[test]
    fn exact_facet_and_colons_survive_focus_and_reverse_links() {
        let ns = "lab.remote";
        let bare = "lab.remote.Flow.v2";
        let reading = "lab.remote.Flow.v2.telemetry";
        let rows: BTreeMap<Key, Row> = [
            row(ns, bare, "west", "rate: 4\n"),
            row(ns, "lab.remote.Flow.v2.schema", "default", "class: state\n"),
            row(ns, reading, "west", "rate: 3\n"),
            row(
                ns,
                "lab.remote.Note.v1",
                "different",
                "source: lab.remote.Flow.v2.telemetry/west:10.0.0.1/24\n",
            ),
            row(
                ns,
                "lab.remote.Note.v1",
                "same",
                "source: lab.remote.Flow.v2.telemetry/west\n",
            ),
        ]
        .into_iter()
        .collect();
        let mut focus = Focus::default();
        focus.go(Key::new(ns, reading, "west"));
        let (lines, links) = view(&focus, &rows, &BTreeMap::new(), 120);
        let text = lines.iter().map(Line::text).collect::<Vec<_>>().join("\n");
        assert!(links.iter().all(|key| key.id != "different"), "{text}");
        assert!(links.iter().any(|key| key.id == "same"), "{text}");
        assert!(
            text.starts_with(" focus  lab.remote.Flow.v2.telemetry/west"),
            "{text}"
        );
        assert!(
            text.contains("state     lab.remote/lab.remote.Flow.v2/west"),
            "{text}"
        );
    }

    /// A record's fields, in order, its cause last, pinned before the
    /// readers went through the store's reading.
    #[test]
    fn a_records_fields_list_as_they_did() {
        let pairs = |spec: &[u8]| -> Vec<(String, String)> { fields(spec) };
        let link: &[u8] = b"up: true\nmtu: 1500\nnameservers:\n  - 1.1.1.1\n  - 8.8.8.8\nsource: network/network.Link.v1.configuration/eth0\n";
        assert_eq!(
            pairs(link),
            [
                ("up", "true"),
                ("mtu", "1500"),
                ("nameservers", "1.1.1.1"),
                ("nameservers", "8.8.8.8"),
                ("source", "network/network.Link.v1.configuration/eth0"),
            ]
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
        );
        let memory: &[u8] =
            b"kind: semantic\nacquired: taught\nthen: Put it back.\nagent: helper\n";
        assert_eq!(
            pairs(memory)[1],
            ("acquired".to_owned(), "taught".to_owned())
        );
    }

    #[test]
    fn a_record_shows_its_facets_links_and_history() {
        let rows: BTreeMap<Key, Row> = [
            row(
                "network",
                "network.Resolver.v1.configuration",
                "default",
                "nameservers:\n  - 192.168.1.1\n",
            ),
            row(
                "network",
                "network.Resolver.v1.state",
                "default",
                "nameservers: 192.168.1.1\nsearch: localdomain\nsource: network/network.Resolver.v1.configuration/default\n",
            ),
            row(
                "network",
                "network.Lease.v1.state",
                "eth4",
                "nameserver: 192.168.1.1\nsource: network/network.Link.v1.configuration/eth4\n",
            ),
            row(
                "inference",
                "inference.Memory.v1.state",
                "04fe7855",
                "changed: network.Resolver.v1.configuration/default\nagent: helper\n",
            ),
            row(HISTORY, BLOB, "b1", "nameservers:\n  - 10.0.9.9\n"),
            row(HISTORY, BLOB, "b2", "nameservers:\n  - 192.168.1.1\n"),
            row(HISTORY, TREE, "t1", "network.Resolver.v1.configuration/default=b1\n"),
            row(HISTORY, TREE, "t2", "network.Resolver.v1.configuration/default=b2\n"),
            row(
                HISTORY,
                CHANGE,
                "347",
                "tree: t1\nrequester: admin\nadded: network.Resolver.v1.configuration/default\n",
            ),
            row(
                HISTORY,
                CHANGE,
                "349",
                "tree: t2\nrequester: admin\nchanged: network.Resolver.v1.configuration/default\n",
            ),
        ]
        .into_iter()
        .collect();
        let mut focus = Focus::default();
        focus.go(Key::new(
            "network",
            "network.Resolver.v1.configuration",
            "default",
        ));
        let (lines, links) = view(&focus, &rows, &BTreeMap::new(), 60);
        let said: Vec<String> = lines
            .iter()
            .map(|line| line.text().trim_end().to_owned())
            .collect();
        let text = said.join("\n");
        assert!(
            said[0].starts_with(" focus  network.Resolver.v1.configuration"),
            "{text}"
        );
        assert!(
            text.contains("configuration network/network.Resolver.v1.configuration/default"),
            "{text}"
        );
        assert!(
            text.contains("state     network/network.Resolver.v1.state/default"),
            "{text}"
        );
        // The lease names no address of it: not connected.
        assert!(!text.contains("Lease"), "{text}");
        assert!(
            text.contains("changed   inference/inference.Memory.v1.state/04fe7855"),
            "{text}"
        );
        assert!(text.contains("#349"), "{text}");
        assert!(
            text.contains("changed  nameservers 10.0.9.9 → 192.168.1.1"),
            "{text}"
        );
        assert!(text.contains("added  nameservers — → 10.0.9.9"), "{text}");
        // The first link is picked; Enter on it focuses it.
        assert!(said.iter().any(|line| line.starts_with(" ▸")), "{text}");
        assert_eq!(
            links[0],
            Key::new("network", "network.Resolver.v1.configuration", "default")
        );
        // The state points back at the document, a facet: not "points to".
        focus.go(Key::new("network", "network.Resolver.v1.state", "default"));
        let (lines, _) = view(&focus, &rows, &BTreeMap::new(), 60);
        let text: String = lines.iter().map(|line| line.text() + "\n").collect();
        assert!(text.contains("← Resolver.configuration default"), "{text}");
    }

    #[test]
    fn the_trail_goes_back_and_forward_and_places_are_kept() {
        let mut focus = Focus::default();
        let (a, b, c) = (
            key("a.A.v1/x").unwrap(),
            key("b.B.v1/y").unwrap(),
            key("c.C.v1").unwrap(),
        );
        assert_eq!(c, Key::new("c", "c.C.v1", config::ONLY));
        focus.go(a.clone());
        focus.go(b.clone());
        assert!(focus.back());
        assert_eq!(focus.key(), Some(&a));
        assert!(!focus.back());
        assert!(focus.forward());
        assert_eq!(focus.key(), Some(&b));
        // A new step from back along the trail drops what was ahead.
        focus.back();
        focus.go(c.clone());
        assert!(!focus.forward());
        focus.mark();
        assert_eq!(focus.places, std::slice::from_ref(&c));
        focus.mark();
        assert!(focus.places.is_empty());
        assert!(holds("network/x.X.v1.state/a: f", "network/x.X.v1.state/a"));
        assert!(!holds("network/x.X.v1.state/ab", "network/x.X.v1.state/a"));
    }
}
