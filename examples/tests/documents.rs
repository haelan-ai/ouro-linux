// SPDX-License-Identifier: MPL-2.0

//! Every config document in `examples/` is one its owner accepts, judged as
//! the owner judges an apply: its schema, its rules, and its expressions
//! read against a test node. A file's documents are judged together, per
//! namespace, as one apply of that file would send them.

use std::{fs, path::Path};

use config::Document;
use harness::{judge::Judge, world::World};

/// Intents with a lifetime that examples apply. Their owners publish their
/// schemas from the plugin's program, not its library, so here they are
/// checked as documents only.
const INTENTS: [&str; 5] = [
    "boot.Upgrade.v1.action",
    "network.Offer.v1.check",
    "node.Reboot.v1.action",
    "node.Shutdown.v1.action",
    // The lookup example's own: `cargo test -p lookup` holds its document
    // to the fields its plugin publishes.
    "lookup.Name.v1",
];

/// Files under `examples/` that aren't config: an extension's records.
const NOT_CONFIG: [&str; 4] = [
    "plugins/facts/facts/share/devices.yaml",
    // The plugins' declarations, which the extensions carry.
    "plugins/facts/facts/plugins/facts.yaml",
    "plugins/hello/hello/plugins/hello.yaml",
    "plugins/lookup/lookup/plugins/lookup.yaml",
];

/// What the test node has for rules and expressions to read: its links,
/// its disk, and a fact the facts plugin would publish.
fn world() -> World {
    let mut world = World::default();
    for link in ["lo", "eth0"] {
        world.set("network.Link.v1.state", link, "up", "true");
        world.set("network.Link.v1.state", link, "source", "kernel");
    }
    world.set("storage.Disk.v1.state", "vda", "serial", "test-disk");
    world.set("storage.Disk.v1.state", "vda", "source", "kernel");
    world.set("facts.Device.v1.state", "node-1", "rack", "r12");
    world
}

fn judge(namespace: &str) -> Option<Judge> {
    let owner = match namespace {
        "network" => network::owner(),
        "time" => time::owner(),
        "inference" => inference::owner(),
        "cluster" => cluster::owner(),
        "hello" => hello::owner(),
        "facts" => facts::owner(),
        _ => return None,
    };
    Some(Judge {
        owner,
        validate: |_| Ok(()),
    })
}

fn yaml_files(dir: &Path, found: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            yaml_files(&path, found);
        } else if path.extension().is_some_and(|e| e == "yaml") {
            found.push(path);
        }
    }
}

#[test]
fn every_document_is_accepted() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    yaml_files(root, &mut files);
    files.sort();
    let world = world();
    let mut judged = 0;
    for file in &files {
        let name = file
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .into_owned();
        if NOT_CONFIG.contains(&name.as_str()) {
            continue;
        }
        let documents = config::parse(&fs::read_to_string(file).unwrap())
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        let mut namespaces: Vec<&str> = documents.iter().map(|d| d.namespace.as_str()).collect();
        namespaces.dedup();
        for namespace in namespaces {
            let ours: Vec<Document> = documents
                .iter()
                // A deletion changes the applied config, which a file alone
                // doesn't hold: only what it sets is judged here.
                .filter(|d| {
                    d.namespace == namespace && !d.delete && !INTENTS.contains(&d.r#type().as_str())
                })
                .cloned()
                .collect();
            if ours.is_empty() {
                continue;
            }
            if namespace == "cluster" {
                // Its rule `signed` reads the node's trust anchors, which a
                // test has none of: judge each document by its schema here,
                // and the other rule directly.
                let owner = cluster::owner();
                for document in &ours {
                    let (_, shape) = owner
                        .kinds()
                        .into_iter()
                        .find(|(t, _)| *t == document.r#type())
                        .unwrap_or_else(|| panic!("{name}: cluster has no {}", document.r#type()));
                    config::schema::check(&document.spec, shape, "spec")
                        .unwrap_or_else(|why| panic!("{name}: {why}"));
                }
                assert!(cluster::distinct(&ours), "{name}: two members share a key");
            } else {
                let judge = judge(namespace).unwrap_or_else(|| {
                    panic!("{name}: no owner here for the namespace {namespace}")
                });
                judge
                    .judge(&ours, &world)
                    .unwrap_or_else(|why| panic!("{name}: {why}"));
            }
            judged += ours.len();
        }
    }
    assert!(judged > 20, "only {judged} documents were judged");
}

#[test]
fn the_first_boot_guide_uses_real_configuration_and_a_declared_wait() {
    let guide = include_str!("../../Start.md");
    let mut blocks = guide
        .split("\n```yaml\n")
        .skip(1)
        .map(|part| part.split_once("\n```").unwrap().0);
    let documents = config::parse(blocks.next().unwrap()).unwrap();
    assert_eq!(documents.len(), 2);
    let world = world();
    for (document, expected) in documents.iter().zip([
        "network.Link.v1.configuration",
        "time.Sync.v1.configuration",
    ]) {
        assert_eq!(document.r#type(), expected);
        judge(&document.namespace)
            .unwrap()
            .judge(std::slice::from_ref(document), &world)
            .unwrap();
    }
    let wait = blocks.next().unwrap();
    let actual = include_str!("../../src/systems/time/declaration.yaml");
    let without_comments = actual
        .lines()
        .filter(|s| !s.trim_start().starts_with('#'))
        .collect::<Vec<_>>()
        .join("\n");
    assert!(without_comments.contains(wait));
}
