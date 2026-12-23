// SPDX-License-Identifier: MPL-2.0

mod common;

use common::{DIGEST, grant, start};
use ouro::{
    Address, Cause, Change, Record, Refusal, Right, Schema, Shape, Value, VerifiedImage, standard,
};
use std::collections::BTreeSet;

#[test]
fn the_expected_digest_is_checked_before_a_engine_can_exist() {
    assert!(matches!(
        VerifiedImage::check(b"changed", DIGEST),
        Err(Refusal::ImageMismatch)
    ));
    let mut wrong = DIGEST;
    wrong[31] ^= 1;
    assert!(matches!(
        VerifiedImage::check(b"", wrong),
        Err(Refusal::ImageMismatch)
    ));
}

#[test]
fn the_engine_describes_its_own_description_with_the_standard_system_record() {
    let (mut engine, owner) = start();
    let root = Address::new(standard::SYSTEM, "engine");
    let ring = Address::new(standard::SYSTEM, "ring");
    let foundation = Address::new(standard::SYSTEM, "foundation");
    let image = Address::new(standard::MEASUREMENT, "engine");
    let all = engine.ring(&[&owner]).view();
    let release = all.below(&root);
    assert_eq!(release, all);
    assert_eq!(
        release
            .get(&root)
            .unwrap()
            .members()
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([&ring, &foundation, &image])
    );
    assert_eq!(
        release.get(&image).unwrap().fields()["sha256"],
        Value::Text("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855".into())
    );
    let laws = release.get(&ring).unwrap().members().collect::<Vec<_>>();
    assert_eq!(laws.len(), 6);
    let expected = [
        "description",
        "grant",
        "intake",
        "record",
        "measured",
        "trace",
    ]
    .map(|name| standard::key(name).address());
    assert_eq!(
        laws.iter().copied().collect::<BTreeSet<_>>(),
        expected.iter().collect()
    );
    for address in laws {
        assert_eq!(address.type_name, standard::DEFINITION);
        assert_eq!(
            release.get(address).unwrap().fields()["category"],
            Value::Text("rule".into())
        );
        for field in ["description", "contract"] {
            assert!(matches!(release.get(address).unwrap().fields().get(field),
                Some(Value::Text(t)) if !t.is_empty()));
        }
    }

    // Check every field, including those describing the schema of a schema.
    for reading in release.records() {
        let schema = Address::new(standard::SCHEMA, &reading.address().type_name);
        let definition = release.below(&foundation);
        let declared = &definition.get(&schema).unwrap().fields()["fields"];
        let actual = reading
            .fields()
            .iter()
            .map(|(k, v)| (k.clone(), v.shape()))
            .collect();
        assert_eq!(*declared, Value::Layout(actual));
        assert!(!engine.ring(&[&owner]).may_operate(reading.address(), None));
    }
    assert!(
        engine
            .history(&owner)
            .unwrap()
            .iter()
            .all(|e| e.cause == Cause::Release && e.decision.is_ok())
    );
    let reader = engine.enroll(&owner, "reader").unwrap();
    assert_eq!(engine.ring(&[&reader]).view().records().count(), 0);
    grant(&mut engine, &owner, &reader, Right::See(root.clone()));
    assert_eq!(
        engine
            .ring(&[&reader])
            .view()
            .below(&root)
            .records()
            .count(),
        1
    );
}

#[test]
fn an_administrator_cannot_replace_the_interpreter_through_a_record() {
    let (mut engine, owner) = start();
    let before = engine.ring(&[&owner]).view();
    for reading in before.records() {
        let grant = Change::Grant(
            owner.name().into(),
            Right::Operate(reading.address().clone()),
        );
        assert_eq!(
            engine.apply(&[&owner], grant).unwrap_err(),
            Refusal::InvalidGrant
        );
        let write = Change::put(Record::new(reading.address().clone()));
        assert_eq!(engine.apply(&[&owner], write).unwrap_err(), Refusal::Denied);
    }
    for name in [
        standard::SCHEMA,
        standard::DEFINITION,
        standard::MEASUREMENT,
    ] {
        let target = Address::new(name, "another");
        assert_eq!(
            engine
                .apply(
                    &[&owner],
                    Change::Grant(owner.name().into(), Right::Operate(target))
                )
                .unwrap_err(),
            Refusal::InvalidGrant
        );
    }
    let replacement = Schema::new(standard::SYSTEM, "Replacement").field("granted", Shape::Flag);
    assert_eq!(
        engine
            .apply(&[&owner], Change::Define(replacement))
            .unwrap_err(),
        Refusal::InvalidDefinition
    );
    assert_eq!(engine.ring(&[&owner]).view(), before);
}

#[test]
fn an_ordinary_definition_uses_the_same_schema_and_supplies_no_grant() {
    let (mut engine, owner) = start();
    let reader = engine.enroll(&owner, "reader").unwrap();
    let ty = "garden.bed.Water.v1.configuration";
    let definition = Schema::new(ty, "Requested volume.").field("amount", Shape::Count);
    let subject = Address::new(ty, "north");
    let write = Change::put(Record::new(subject.clone()).with("amount", Value::Count(22)));
    assert_eq!(
        engine
            .apply(&[&reader], Change::Define(definition.clone()))
            .unwrap_err(),
        Refusal::Denied
    );
    for bad in [
        Schema::new(ty, "empty"),
        definition.clone().field("amount", Shape::Text),
        Schema::new("garden.Water.v1", "Missing facet.").field("amount", Shape::Count),
        Schema::new("garden.Water.v01.state", "Ambiguous version.").field("amount", Shape::Count),
        Schema::new(ty, "  ").field("amount", Shape::Count),
    ] {
        assert_eq!(
            engine.apply(&[&owner], Change::Define(bad)).unwrap_err(),
            Refusal::InvalidDefinition
        );
    }
    engine
        .apply(&[&owner], Change::Define(definition.clone()))
        .unwrap();
    assert_eq!(
        engine.apply(&[&owner], write.clone()).unwrap_err(),
        Refusal::Denied
    );
    assert_eq!(
        engine.apply(&[&reader], write.clone()).unwrap_err(),
        Refusal::Denied
    );
    let address = definition.address();
    for right in [
        Right::See(address.clone()),
        Right::Inspect(address.clone()),
        Right::Operate(subject.clone()),
    ] {
        grant(&mut engine, &owner, &reader, right);
    }
    let restricted = engine.ring(&[&reader]).view();
    let mut visible = definition.description_record().fields;
    visible.insert("references".into(), Value::References(Default::default()));
    assert_eq!(restricted.get(&address).unwrap().fields(), &visible);
    let facet = standard::key("configuration").address();
    grant(&mut engine, &owner, &reader, Right::See(facet.clone()));
    grant(
        &mut engine,
        &owner,
        &reader,
        Right::Link(address.clone(), facet),
    );
    let view = engine.ring(&[&reader]).view();
    assert_eq!(
        view.get(&address).unwrap().fields(),
        &definition.description_record().fields
    );
    engine.apply(&[&reader], write).unwrap();
    assert!(engine.ring(&[&reader]).view().get(&subject).is_none());
    for bad in [
        Record::new(subject.clone()),
        Record::new(subject.clone()).with("amount", Value::Flag(true)),
        Record::new(subject.clone())
            .with("amount", Value::Count(0))
            .with("surplus", Value::Count(1)),
    ] {
        assert_eq!(
            engine.apply(&[&reader], Change::put(bad)).unwrap_err(),
            Refusal::InvalidRecord
        );
    }
}

#[test]
fn the_definition_of_explanation_describes_its_own_description() {
    let (engine, steward) = start();
    let view = engine.ring(&[&steward]).view();
    let explanation = standard::key("explanation").address();
    let term = view.get(&explanation).unwrap();
    assert_eq!(term.fields()["category"], Value::Text("nature".into()));
    for name in [standard::SCHEMA, &term.address().type_name] {
        let schema = view.get(&Address::new(standard::SCHEMA, name)).unwrap();
        let Value::References(bindings) = &schema.fields()["references"] else {
            panic!("a schema must disclose its bindings to the steward");
        };
        assert_eq!(bindings["description.nature"], explanation);
        assert_eq!(
            bindings["description.comparison"],
            standard::key("change").address()
        );
    }
    let Value::References(uses) = &term.fields()["uses"] else {
        panic!("the definition must declare its root");
    };
    assert_eq!(
        uses.values().collect::<Vec<_>>(),
        vec![&standard::fact().address()]
    );
}

#[test]
fn a_release_reader_and_the_engine_see_the_same_schema_of_a_schema() {
    let language = ouro::foundation::Vocabulary::bootstrap(&standard::library(), |_| true).unwrap();
    let (engine, owner) = start();
    let actual = engine.ring(&[&owner]).view();
    for ty in [standard::SCHEMA, standard::DEFINITION] {
        let description = language.description(ty).unwrap();
        assert_eq!(
            actual.get(&description.address).unwrap().fields(),
            &description.fields
        );
    }
    for term in standard::library() {
        let record = term.record();
        assert_eq!(
            actual.get(&record.address).unwrap().fields(),
            &record.fields
        );
    }
}
