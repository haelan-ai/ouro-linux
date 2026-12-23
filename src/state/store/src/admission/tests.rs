// SPDX-License-Identifier: MPL-2.0

use super::*;

const LIBRARY: &str = "description: a library
library: yes
fields:
  - name: category
    type: text
    description: its role
  - name: description
    type: text
    description: what it means
  - name: behavior
    type: text
    description: behavior
  - name: uses
    type: list
    items:
      type: text
    link: record
    description: earlier definitions
";
const SCHEMA: &str = "description: a plant
fields:
  - name: tag
    type: text
    value: fact
    meaning: garden.labels.Definition.v1.definition/tag.v1
    description: a label
";

fn library(ns: &str) -> Collection {
    Collection::new(ns, &format!("{ns}.Definition.v1.definition"))
}

fn owner(db: &Store, ns: &str) -> Writer {
    let writer = db.writer();
    db.claim_described(writer, &[library(ns)], LIBRARY).unwrap();
    writer
}

fn tag(ns: &str) -> Key {
    Key::new(ns, &library(ns).r#type, "tag.v1")
}

fn refinement(parent: &str) -> Vec<u8> {
    format!("category: nature\ndescription: a tag\nuses:\n  - {parent}\nsource: test\n")
        .into_bytes()
}

#[test]
fn a_writer_cannot_publish_under_an_undeclared_or_unrelated_library() {
    let db = Store::new();
    let w = db.writer();
    let shelf = library("garden.labels");
    for invalid in [
        LIBRARY.replace("library: yes\n", ""),
        LIBRARY.replace("link: record", "link: condition"),
        LIBRARY.replacen("type: text", "type: integer", 1),
        LIBRARY.replace("      type: text", "      type: integer"),
    ] {
        assert!(
            db.claim_described(w, std::slice::from_ref(&shelf), &invalid)
                .is_err()
        );
    }
    let other = Collection::new("garden", "garden.Bed.v1.definition");
    assert!(
        db.claim_described(w, std::slice::from_ref(&other), LIBRARY)
            .is_err()
    );
    assert!(
        db.claim_secret_described(w, std::slice::from_ref(&shelf), LIBRARY)
            .is_err()
    );
    assert!(
        db.claim_intent(w, std::slice::from_ref(&shelf), None, LIBRARY)
            .is_err()
    );
    assert_eq!(db.claimant(&other), None);
    assert_eq!(db.claimant(&shelf), None);
}

#[test]
fn a_batch_must_resolve_and_hold_every_collection_before_it_can_publish_any() {
    let db = Store::new();
    let w = db.writer();
    let first = Collection::new("garden", "garden.Plant.v1.state");
    let second = Collection::new("garden", "garden.Bed.v1.state");
    let publication = Key::new("garden", "garden.Plant.v1.state.schema", "default");
    assert!(
        db.claim_described(
            w,
            &[first.clone(), library("garden")],
            "description: plant\n"
        )
        .is_err()
    );
    assert!(db.get(&publication).is_none());
    assert_eq!(db.claimant(&first), None);
    db.claim_described(
        db.writer(),
        std::slice::from_ref(&second),
        "description: held\n",
    )
    .unwrap();
    assert!(matches!(
        db.claim_described(w, &[first.clone(), second], "description: mixed\n"),
        Err(Error::Claimed(_))
    ));
    assert_eq!(db.claimant(&first), None);
    assert!(db.get(&publication).is_none());
    db.claim_described(w, std::slice::from_ref(&first), "description: current\n")
        .unwrap();
    let before = db.get(&publication).unwrap();
    assert!(db.claim_described(w, &[first], SCHEMA).is_err());
    assert_eq!(db.get(&publication).unwrap().spec, before.spec);
    assert!(
        db.conditions(Some("garden"))
            .iter()
            .any(|c| c.name == crate::DESCRIBED && !c.status)
    );
}

#[test]
fn the_release_can_extend_its_own_vocabulary_before_any_writer_connects() {
    let ns = standard::FACT.key.namespace;
    let known = protocol::foundation::Definition {
        key: protocol::foundation::Key::new("foundation", "tag", 1),
        category: Category::Nature,
        description: "a tag",
        uses: &[standard::IDENTIFIER.key],
    };
    static RELEASE: std::sync::OnceLock<Catalog> = std::sync::OnceLock::new();
    let release = RELEASE.get_or_init(|| {
        standard::catalog()
            .extend(&[known], |k| k.namespace == ns)
            .unwrap()
    });
    let db = Store::with_bootstrap([], release);
    let plant = [Collection::new("garden", "garden.Plant.v1.state")];
    let schema = SCHEMA.replace("garden.labels.", "foundation.");
    assert!(!db.is_claimed(&library(ns)));
    assert!(db.get(&tag(ns)).is_none());
    let plain = Store::new();
    assert!(
        plain
            .claim_described(plain.writer(), &plant, &schema)
            .is_err()
    );
    assert!(
        db.claim_described(db.writer(), &plant, &schema.replace("tag.v1", "tag.v2"))
            .is_err()
    );
    assert!(
        db.claim_described(
            db.writer(),
            &plant,
            &schema.replace("value: fact", "value: measurement")
        )
        .is_err()
    );
    let writer = db.writer();
    db.claim_described(writer, &plant, &schema).unwrap();
    let publisher = owner(&db, ns);
    db.create(
        publisher,
        tag(ns),
        refinement(&standard::IDENTIFIER.key.address()),
    )
    .unwrap();
    db.release(publisher);
    db.claim_described(writer, &plant, &schema).unwrap();
}

#[test]
fn publication_cannot_replace_the_bootstrap_definition() {
    let db = Store::new();
    let id = standard::IDENTIFIER.key;
    let key = Key::new(id.namespace, &id.collection(), &id.id());
    let w = owner(&db, id.namespace);
    assert!(
        db.create(w, key.clone(), refinement(&standard::READING.key.address()))
            .is_err()
    );
    assert!(db.get(&key).is_none());
    let schema = SCHEMA.replace(
        "garden.labels.Definition.v1.definition/tag.v1",
        &id.address(),
    );
    db.claim_described(
        db.writer(),
        &[Collection::new("garden", "garden.Plant.v1.state")],
        &schema,
    )
    .unwrap();
}

#[test]
fn a_reference_is_neither_a_read_grant_nor_a_probe_for_hidden_ancestors() {
    let db = Store::new();
    let ns = "garden.labels";
    let publication = [Collection::new("garden", "garden.Plant.v1.state")];
    let viewer = db.writer();
    let limited = Applicant {
        writer: viewer,
        reads: &|_, ns, _| ns == "garden.labels",
    };
    let denied = || {
        db.claim_checked(limited, &publication, false, SCHEMA)
            .unwrap_err()
            .to_string()
    };
    let before = denied();
    let source = owner(&db, "garden.parent");
    let child = owner(&db, ns);
    let input = "garden.parent.Definition.v1.definition/tag.v1";
    let parent = tag("garden.parent");
    let spec = refinement(&standard::IDENTIFIER.key.address());
    let restricted = Applicant {
        writer: child,
        reads: &|_, _, _| false,
    };
    let refusal = || {
        db.create_for(restricted, tag(ns), refinement(input))
            .unwrap_err()
            .to_string()
    };
    let absent = refusal();
    db.create(source, parent.clone(), spec.clone()).unwrap();
    assert_eq!(refusal(), absent);
    db.create(child, tag(ns), refinement(input)).unwrap();
    assert_eq!(denied(), before);
    db.claim_described(viewer, &publication, SCHEMA).unwrap();
    db.release(source);
    assert!(db.claim_described(viewer, &publication, SCHEMA).is_err());
    let next = owner(&db, "garden.parent");
    assert!(
        db.create(
            next,
            parent.clone(),
            refinement(&standard::READING.key.address())
        )
        .is_err()
    );
    db.create(next, parent, spec).unwrap();
    db.claim_described(viewer, &publication, SCHEMA).unwrap();
}

#[test]
fn a_missing_unit_cannot_enter_by_another_schema_class() {
    let db = Store::new();
    let w = db.writer();
    let cols = [Collection::new("garden", "garden.Drop.v1.state")];
    let schema = "description: count\nfields:\n  - name: total\n    type: integer\n    description: total\n    value: measurement\n    unit: drops\n    unit-definition: garden.Definition.v1.definition/drops.v1\n";
    assert!(db.claim_secret_described(w, &cols, schema).is_err());
    assert!(db.claim_intent(w, &cols, None, schema).is_err());
    assert!(db.claim_unmarked_described(w, &cols, schema).is_err());
    assert_eq!(db.claimant(&cols[0]), None);
    assert_eq!(db.intent(&cols[0]), None);
}

#[test]
fn only_an_authorized_create_can_supply_a_live_definition() {
    let db = Store::new();
    let ns = "garden.labels";
    let key = tag(ns);
    let spec = refinement(&standard::IDENTIFIER.key.address());
    let plant = [Collection::new("garden", "garden.Plant.v1.state")];
    let writer = owner(&db, ns);
    assert!(db.persist(writer, &[library(ns)]).is_err());
    db.restore(vec![(key.clone(), spec.clone())]);
    assert!(db.get(&key).is_none());
    assert!(db.create(db.writer(), key.clone(), spec.clone()).is_err());
    assert!(
        db.create(
            writer,
            key.clone(),
            refinement("garden.labels.Definition.v1.definition/tag.v1")
        )
        .is_err()
    );
    assert!(db.claim_described(db.writer(), &plant, SCHEMA).is_err());
    db.create(writer, key.clone(), spec).unwrap();
    assert!(
        db.update(
            writer,
            &key,
            1,
            refinement(&standard::READING.key.address())
        )
        .is_err()
    );
    db.add_finalizer(&key, "cleanup").unwrap();
    db.delete(writer, &key, db.get(&key).unwrap().version)
        .unwrap();
    assert!(db.claim_described(db.writer(), &plant, SCHEMA).is_err());
}

#[test]
fn a_release_must_name_a_real_type_once_in_its_own_namespace() {
    let language = standard::catalog().vocabulary().unwrap();
    let meter = Collection::new("garden", "garden.Meter.v1.telemetry");
    for invalid in [
        meter.clone(),
        Collection::new("garden", "garden.Meter.v1.telemetry.schema"),
        Collection::new("garden", "garden.Meter.v1.missing"),
        Collection::new("garden", "garden.Meter.v00.telemetry"),
        Collection::new("garden", "garden.east.Meter.v1.telemetry"),
    ] {
        assert!(Store::from_vocabulary([], [meter.clone(), invalid], language).is_err());
    }
}

#[test]
fn a_release_binding_checks_the_operation_before_any_member_acquires_a_writer() {
    let language = standard::catalog().vocabulary().unwrap();
    let meter = Collection::new("garden", "garden.Meter.v1.telemetry");
    let action = Collection::new("garden", "garden.Pump.v1.action");
    let both = [meter.clone(), action.clone()];
    let db = Store::from_vocabulary([], both.clone(), language).unwrap();
    let report =
        "description: plant\nfields:\n  - name: tag\n    type: text\n    description: label\n";
    let writer = db.writer();
    // Both proposals are observations. The second declaration is a request.
    assert!(db.claim_described(writer, &both, report).is_err());
    for item in &both {
        assert_eq!(db.claimant(item), None);
        assert!(
            db.get(&Key::new(
                "garden",
                &format!("{}.schema", item.r#type),
                "default"
            ))
            .is_none()
        );
    }
    let other = db.writer();
    db.claim_described(other, std::slice::from_ref(&meter), report)
        .unwrap();
    assert_eq!(db.claimant(&meter), Some(other));
    assert!(
        db.claim_secret_described(writer, &[action], report)
            .is_err()
    );
}

#[test]
fn a_physical_record_must_keep_its_declared_partition() {
    let store = Store::new();
    let writer = owner(&store, "garden.labels");
    let key = tag("garden.labels");
    store
        .create(
            writer,
            key.clone(),
            refinement(&standard::IDENTIFIER.key.address()),
        )
        .unwrap();
    let mut row = store.get(&key).unwrap();
    let record = row.record().unwrap();
    assert_eq!(record.address, key.address().unwrap());
    assert_eq!(record.fields, &row.spec);
    row.key.namespace = "garden".into();
    assert!(row.record().is_none());
}
