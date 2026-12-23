// SPDX-License-Identifier: MPL-2.0

use harness::{judge::Judge, world::World};

use crate::{Location, devices, location, owner, sources};

fn judge() -> Judge {
    Judge {
        owner: owner(),
        validate: |_| Ok(()),
    }
}

/// The example sources, as the README applies them, are accepted.
#[test]
fn sources_yaml_is_accepted() {
    let documents = config::parse(include_str!("../sources.yaml")).unwrap();
    let accepted = judge().judge(&documents, &World::default()).unwrap();
    assert_eq!(
        sources(&accepted),
        vec![
            (
                "inventory".to_owned(),
                Location::File("/extensions/facts/share/devices.yaml".to_owned())
            ),
            (
                "netbox".to_owned(),
                Location::Http {
                    host: "netbox-export.example.test".to_owned(),
                    port: 8080,
                    path: "/devices.yaml".to_owned(),
                }
            ),
        ]
    );
}

/// A source must say where it is, in a scheme the plugin can read.
#[test]
fn a_source_names_a_readable_place() {
    assert!(location("https://example.test/devices.yaml").is_err());
    assert!(location("file://relative/path").is_err());
    assert!(location("http://").is_err());
    assert_eq!(
        location("http://10.0.0.5/devices.yaml").unwrap(),
        Location::Http {
            host: "10.0.0.5".to_owned(),
            port: 80,
            path: "/devices.yaml".to_owned(),
        }
    );
}

/// The example records become one device each, every field a line, the
/// source as its cause.
#[test]
fn the_example_records_become_devices() {
    let found = devices(include_str!("../facts/share/devices.yaml"), "inventory").unwrap();
    assert_eq!(found.len(), 3);
    assert_eq!(found[0].0, "node-1");
    assert_eq!(
        found[0].1,
        "address: 10.0.0.11\nrack: r12\nrole: storage\nsite: lab\nsource: facts/facts.Source.v1/inventory\n"
    );
}

/// A record the plugin can't publish faithfully is refused whole, saying
/// why, rather than published in part.
#[test]
fn a_bad_record_is_refused() {
    assert!(devices("rack: r1\n", "inventory").is_err());
    assert!(devices("name: ../etc\n", "inventory").is_err());
    assert!(devices("name: node-1\nsource: forged\n", "inventory").is_err());
    assert!(devices("name: node-1\nports:\n  - 1\n", "inventory").is_err());
}

#[test]
fn facts_kind_claims_with_its_schema() {
    let store = store::Store::new();
    let w = store.writer();
    let intents = owner().intents();
    assert_eq!(intents.len(), 1);
    for (collection, schema) in intents {
        store
            .claim_intent(w, std::slice::from_ref(&collection), None, &schema)
            .unwrap();
        let key = store::Key::new(
            &collection.namespace,
            &format!("{}.schema", collection.r#type),
            config::ONLY,
        );
        let published = String::from_utf8(
            store
                .get(&key)
                .expect("schema present right after claim")
                .spec,
        )
        .unwrap();
        assert_eq!(published, format!("class: intent\n{schema}"));
        store::described::published(&published).unwrap();
    }
}
