// SPDX-License-Identifier: MPL-2.0

//! Forward links and backlinks, as a reader works them out from what it has
//! read: each record's links are its marked fields' addresses
//! (`store::links`, from its type's published schema), and a backlink is
//! the same link read the other way, from a reverse index over the records
//! read. Nothing on the node writes a backlink. One reader, for the CLI and
//! any client that links this library, such as the app's backend.

use std::collections::{BTreeMap, BTreeSet};

use config::yaml;
use store::Key;
use store::links::Address;

/// What links where, among the records read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Links {
    forward: BTreeMap<Key, Vec<(String, Address)>>,
    /// Each target, as the address of a record (no field), a type's every
    /// record or a condition, and what links to it: the record and field.
    back: BTreeMap<String, BTreeSet<(Key, String)>>,
}

impl Links {
    /// The links among `records`, each record's key and spec, read with its
    /// type's published schema as `schema` gives it (`<type>.schema/default`).
    pub fn read<'a>(
        records: impl IntoIterator<Item = (&'a Key, &'a [u8])>,
        schema: &dyn Fn(&str, &str) -> Option<String>,
    ) -> Self {
        let mut shapes = Shapes::default();
        let mut links = Links::default();
        for (key, spec) in records {
            links.put(key, spec, shapes.of(key, schema));
        }
        links
    }

    /// Takes in the record at `key`, read with `shape`, in place of what
    /// it linked to before.
    fn put(&mut self, key: &Key, spec: &[u8], shape: &yaml::Value) {
        self.remove(key);
        let read = store::Read::of(spec);
        let found = store::links::links(shape, &read.values);
        for (field, address) in &found {
            self.back
                .entry(target(address))
                .or_default()
                .insert((key.clone(), field.clone()));
        }
        if !found.is_empty() {
            self.forward.insert(key.clone(), found);
        }
    }

    /// Takes out what the record at `key` linked to.
    fn remove(&mut self, key: &Key) {
        for (field, address) in self.forward.remove(key).unwrap_or_default() {
            let target = target(&address);
            if let Some(from) = self.back.get_mut(&target) {
                from.remove(&(key.clone(), field));
                if from.is_empty() {
                    self.back.remove(&target);
                }
            }
        }
    }

    /// What the record at `key` links to: each field and address.
    pub fn forward(&self, key: &Key) -> &[(String, Address)] {
        self.forward.get(key).map_or(&[], Vec::as_slice)
    }

    /// What links to the record at `key`, among those read: each record and
    /// field, those naming the record or a field of it, and those naming
    /// every record of its type.
    pub fn back(&self, key: &Key) -> Vec<(Key, String)> {
        let every = format!("{}/{}/*", key.namespace, key.r#type);
        [key.to_string(), every]
            .iter()
            .filter_map(|target| self.back.get(target))
            .flatten()
            .cloned()
            .collect()
    }

    /// What links to the condition `<namespace>/<name>`.
    pub fn back_to_condition(&self, namespace: &str, name: &str) -> Vec<(Key, String)> {
        self.back
            .get(&format!("{namespace}/{name}"))
            .into_iter()
            .flatten()
            .cloned()
            .collect()
    }
}

/// Each type's shape, as its published schema gives it, once per type.
#[derive(Default)]
struct Shapes(BTreeMap<(String, String), yaml::Value>);

impl Shapes {
    /// The shape of `key`'s type: its schema's, or with none, only
    /// `source`, every type's.
    fn of(&mut self, key: &Key, schema: &dyn Fn(&str, &str) -> Option<String>) -> &yaml::Value {
        self.0
            .entry((key.namespace.clone(), key.r#type.clone()))
            .or_insert_with(|| {
                schema(&key.namespace, &key.r#type)
                    .and_then(|text| store::described::shape(&text))
                    .unwrap_or_else(|| {
                        yaml::Value::Map(vec![(
                            "fields".to_owned(),
                            yaml::Value::List(vec![store::described::source_field()]),
                        )])
                    })
            })
    }
}

/// The links among every record one watch shows, kept current by its
/// events: one read of the store, shared by every ask, for as long as the
/// watch lasts. It keeps each record's links alone, never its spec, and
/// each type's schema, to read the records that come.
#[derive(Default)]
pub struct Index {
    links: Links,
    schemas: BTreeMap<(String, String), String>,
    shapes: Shapes,
    /// How many records of each type it holds.
    held: BTreeMap<(String, String), usize>,
}

impl Index {
    /// The links among a watch's opening snapshot.
    pub fn of(records: &[store::Record]) -> Self {
        let mut index = Index::default();
        for record in records {
            if let Some(of) = record.key.r#type.strip_suffix(".schema") {
                index.schemas.insert(
                    (record.key.namespace.clone(), of.to_owned()),
                    String::from_utf8_lossy(&record.spec).into_owned(),
                );
            }
        }
        for record in records {
            index.put(record, true);
        }
        index
    }

    /// Takes in one event of the same watch: false when the index can't
    /// follow it and must be read again, as when a schema of a type it
    /// holds records of changed, since it keeps no specs to read them by.
    #[must_use]
    pub fn hear(&mut self, event: &store::Event) -> bool {
        match event {
            store::Event::Snapshot(records) => *self = Index::of(records),
            store::Event::Created(record) | store::Event::Updated(record) => {
                if !self.schema(record, false) {
                    return false;
                }
                self.put(record, matches!(event, store::Event::Created(_)));
            }
            store::Event::Deleted(record) => {
                if !self.schema(record, true) {
                    return false;
                }
                let r#type = (record.key.namespace.clone(), record.key.r#type.clone());
                if let Some(held) = self.held.get_mut(&r#type) {
                    *held -= 1;
                    if *held == 0 {
                        self.held.remove(&r#type);
                    }
                }
                self.links.remove(&record.key);
            }
            store::Event::Condition(_) | store::Event::Cleared(_) => {}
        }
        true
    }

    /// What links where, as of the last event heard.
    pub fn links(&self) -> &Links {
        &self.links
    }

    /// Takes in `record`, counted as one more of its type if `new`.
    fn put(&mut self, record: &store::Record, new: bool) {
        let key = &record.key;
        if new {
            *self
                .held
                .entry((key.namespace.clone(), key.r#type.clone()))
                .or_default() += 1;
        }
        let schemas = &self.schemas;
        let shape = self.shapes.of(key, &|namespace, r#type| {
            schemas
                .get(&(namespace.to_owned(), r#type.to_owned()))
                .cloned()
        });
        self.links.put(key, &record.spec, shape);
    }

    /// Takes in `record` if it is a type's schema: false if it changed
    /// what records the index holds were read by.
    fn schema(&mut self, record: &store::Record, deleted: bool) -> bool {
        let Some(of) = record.key.r#type.strip_suffix(".schema") else {
            return true;
        };
        let r#type = (record.key.namespace.clone(), of.to_owned());
        let text = (!deleted).then(|| String::from_utf8_lossy(&record.spec).into_owned());
        if self.schemas.get(&r#type) == text.as_ref() {
            return true;
        }
        if self.held.contains_key(&r#type) {
            return false;
        }
        self.shapes.0.remove(&r#type);
        match text {
            Some(text) => self.schemas.insert(r#type, text),
            None => self.schemas.remove(&r#type),
        };
        true
    }
}

/// The index key of a link's target: a record's address without its field.
fn target(address: &Address) -> String {
    match address {
        Address::Record { key, .. } => key.to_string(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backlinks_are_forward_links_read_the_other_way() {
        let schema = |_: &str, r#type: &str| {
            match r#type {
            "network.Address.v1.configuration" => Some(
                "class: intent\ndescription: an address\ntype: map\nfields:\n  - name: name\n    type: text\n    description: its name\n  - name: link\n    type: text\n    link: network.Link.v1.state\n    description: its link\n"
                    .to_owned(),
            ),
            "lab.Watch.v1.state" => Some(
                "class: state\ndescription: a watch\ntype: map\nfields:\n  - name: unmet\n    type: list\n    link: condition\n    description: what it waits on\n"
                    .to_owned(),
            ),
            _ => None,
        }
        };
        let configured = Key::new("network", "network.Address.v1.configuration", "lan");
        let watch = Key::new("lab", "lab.Watch.v1.state", "w");
        let lease = Key::new("network", "network.Lease.v1.state", "eth0");
        let address = Key::new("network", "network.Address.v1.state", "eth0:10.0.2.15/24");
        let configured_spec = b"name: lan\nlink: eth0\n";
        let watch_spec = b"unmet:\n  - network/online\nsource: kernel\n";
        let address_spec = b"source: network/network.Lease.v1.state/eth0\n";
        let records: Vec<(&Key, &[u8])> = vec![
            (&configured, configured_spec),
            (&watch, watch_spec),
            (&address, address_spec),
        ];
        let links = Links::read(records, &schema);
        assert_eq!(links.forward(&configured).len(), 1);
        assert_eq!(links.back(&lease), [(address.clone(), "source".to_owned())]);
        let link = Key::new("network", "network.Link.v1.state", "eth0");
        assert_eq!(links.back(&link), [(configured, "link".to_owned())]);
        assert_eq!(
            links.back_to_condition("network", "online"),
            [(watch, "unmet".to_owned())]
        );
        assert!(links.forward(&lease).is_empty());
    }

    #[test]
    fn links_below_a_field_and_a_config_kinds_are_walked_both_ways() {
        let schema = |_: &str, r#type: &str| {
            match r#type {
            "lab.Run.v1.state" => Some(
                "class: state\ndescription: a run\ntype: map\nfields:\n  - name: turns\n    type: list\n    items:\n      type: map\n      fields:\n        - name: record\n          type: text\n          link: record\n          description: what it read\n    description: each turn\n"
                    .to_owned(),
            ),
            "network.Address.v1.configuration" => Some(
                "class: intent\ndescription: an address\ntype: map\nfields:\n  - name: name\n    type: text\n    required: true\n    description: its name\n  - name: link\n    type: text\n    link: network.Link.v1.state\n    required: true\n    description: its link\n"
                    .to_owned(),
            ),
            _ => None,
        }
        };
        let run = Key::new("lab", "lab.Run.v1.state", "1");
        let document = Key::new("network", "network.Address.v1.configuration", "lan");
        let link = Key::new("network", "network.Link.v1.state", "eth0");
        let lease = Key::new("network", "network.Lease.v1.state", "eth0");
        let run_spec = b"turns:\n  - record: network/network.Lease.v1.state/eth0\n  - record: network/network.Link.v1.state/eth0\nsource: kernel\n";
        let document_spec = b"name: lan\nlink: eth0\n";
        let records: Vec<(&Key, &[u8])> = vec![(&run, run_spec), (&document, document_spec)];
        let links = Links::read(records, &schema);
        let forward: Vec<(String, String)> = links
            .forward(&run)
            .iter()
            .map(|(at, address)| (at.clone(), address.to_string()))
            .collect();
        assert_eq!(
            forward,
            [
                (
                    "turns[0].record".to_owned(),
                    "network/network.Lease.v1.state/eth0".to_owned()
                ),
                (
                    "turns[1].record".to_owned(),
                    "network/network.Link.v1.state/eth0".to_owned()
                ),
            ]
        );
        assert_eq!(
            links.back(&lease),
            [(run.clone(), "turns[0].record".to_owned())]
        );
        assert_eq!(
            links.back(&link),
            [
                (run, "turns[1].record".to_owned()),
                (document.clone(), "link".to_owned())
            ]
        );
        assert_eq!(links.forward(&document).len(), 1);
    }

    /// The index kept by a watch's events gives what a fresh read of the
    /// whole store gives, after records come, links change and records go.
    #[test]
    fn the_index_a_watch_keeps_is_what_a_fresh_read_gives() {
        use std::os::unix::net::UnixListener;

        use store::{Collection, client::Client};

        let path = std::env::temp_dir().join(format!("cli-{}-index.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let store = std::sync::Arc::new(store::Store::new());
        let served = std::sync::Arc::clone(&store);
        std::thread::spawn(move || store::server::serve(served, listener));
        let mut plugin = Client::connect(&path).unwrap();
        for (r#type, schema) in [
            (
                "lab.Run.v1.state",
                "description: a run\nfields:\n  - name: peer\n    type: text\n    link: record\n    description: its peer\n  - name: unmet\n    type: list\n    link: condition\n    items:\n      type: text\n    description: what it waits on\n",
            ),
            (
                "lab.Peer.v1.state",
                "description: a peer\nfields:\n  - name: name\n    type: text\n    description: its name\n",
            ),
        ] {
            plugin
                .claim_described(&[Collection::new("lab", r#type)], schema)
                .unwrap();
        }
        let put = |plugin: &mut Client, r#type: &str, id: &str, spec: &str| {
            let key = Key::new("lab", r#type, id);
            let written = store::door::read(store::Read::of(spec.as_bytes()));
            match plugin.get(&key).unwrap() {
                Some(record) => plugin.update(&key, record.version, written).map(|_| ()),
                None => plugin.create(key, written).map(|_| ()),
            }
            .unwrap();
        };
        put(&mut plugin, "lab.Peer.v1.state", "a", "name: a\n");
        put(
            &mut plugin,
            "lab.Run.v1.state",
            "1",
            "peer: lab/lab.Peer.v1.state/a\n",
        );

        let snapshot = |path: &std::path::Path| {
            let mut watch = Client::connect(path).unwrap().watch_all().unwrap();
            match watch.next_event().unwrap() {
                store::Event::Snapshot(records) => (watch, records),
                other => panic!("{other:?}"),
            }
        };
        // A fresh read, as the app read it before: every record, with the
        // schemas among them.
        let fresh = |path: &std::path::Path| {
            let (_, records) = snapshot(path);
            let schemas: BTreeMap<(String, String), String> = records
                .iter()
                .filter_map(|record| {
                    let of = record.key.r#type.strip_suffix(".schema")?;
                    Some((
                        (record.key.namespace.clone(), of.to_owned()),
                        String::from_utf8_lossy(&record.spec).into_owned(),
                    ))
                })
                .collect();
            let schema = |namespace: &str, r#type: &str| {
                schemas
                    .get(&(namespace.to_owned(), r#type.to_owned()))
                    .cloned()
            };
            Links::read(
                records
                    .iter()
                    .map(|record| (&record.key, record.spec.as_slice())),
                &schema,
            )
        };
        let (mut watch, records) = snapshot(&path);
        let mut index = Index::of(&records);
        assert_eq!(index.links(), &fresh(&path));

        put(&mut plugin, "lab.Peer.v1.state", "b", "name: b\n");
        put(
            &mut plugin,
            "lab.Run.v1.state",
            "2",
            "peer: lab/lab.Peer.v1.state/b\nunmet:\n- lab/ready\n",
        );
        put(
            &mut plugin,
            "lab.Run.v1.state",
            "3",
            "peer: lab/lab.Peer.v1.state/*\nsource: lab/lab.Peer.v1.state/a\n",
        );
        // A link field changed, and one record gone.
        put(
            &mut plugin,
            "lab.Run.v1.state",
            "1",
            "peer: lab/lab.Peer.v1.state/b\n",
        );
        let gone = plugin
            .get(&Key::new("lab", "lab.Run.v1.state", "2"))
            .unwrap()
            .unwrap();
        plugin.delete(&gone.key, gone.version).unwrap();
        watch.set_timeout(Some(std::time::Duration::from_millis(300)));
        let mut heard = 0;
        loop {
            match watch.next_event() {
                Ok(event) => {
                    assert!(index.hear(&event));
                    heard += 1;
                }
                Err(err) if err.kind() == std::io::ErrorKind::TimedOut => break,
                Err(err) => panic!("{err}"),
            }
        }
        assert!(heard >= 5);
        let now = fresh(&path);
        assert_eq!(index.links(), &now);
        let b = Key::new("lab", "lab.Peer.v1.state", "b");
        let run = |id: &str| Key::new("lab", "lab.Run.v1.state", id);
        assert_eq!(
            index.links().back(&b),
            [(run("1"), "peer".to_owned()), (run("3"), "peer".to_owned())]
        );
        assert!(index.links().back_to_condition("lab", "ready").is_empty());
        assert!(index.links().forward(&run("2")).is_empty());

        // A schema the index read records by, changed: it can't follow.
        let schema = |text: &str| store::Record {
            key: Key::new("lab", "lab.Run.v1.state.schema", "default"),
            version: 9,
            spec: text.as_bytes().to_vec(),
            phase: store::Phase::Active,
            finalizers: Vec::new(),
        };
        let same = records
            .iter()
            .find(|record| record.key.r#type == "lab.Run.v1.state.schema")
            .unwrap()
            .clone();
        assert!(index.hear(&store::Event::Updated(same)));
        assert!(!index.hear(&store::Event::Updated(schema("description: other\n"))));
        // One of a type it holds none of yet: taken in.
        let mut new = schema("description: new\n");
        new.key = Key::new("lab", "lab.New.v1.state.schema", "default");
        assert!(index.hear(&store::Event::Created(new)));
        let _ = std::fs::remove_file(path);
    }
}
