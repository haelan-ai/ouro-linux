// SPDX-License-Identifier: MPL-2.0

mod common;
use common::{grant, start};
use ouro::{
    Address, Behavior, Category, Change, Comparison, Definition, Engine, Identity, Key, Record,
    Refusal, Right, Schema, Shape, Value, library, standard,
};
use std::collections::BTreeSet;

fn publish(
    engine: &mut Engine,
    owner: &Identity,
    declarations: &[Definition],
) -> Result<(), Refusal> {
    for term in declarations {
        grant(engine, owner, owner, Right::Publish(term.key.clone()));
    }
    engine
        .apply(&[owner], Change::Publish(declarations.to_vec()))
        .map(|_| ())
}

fn disclose(engine: &mut Engine, owner: &Identity, term: &Definition) {
    let address = term.key.address();
    grant(engine, owner, owner, Right::See(address.clone()));
    grant(engine, owner, owner, Right::Inspect(address.clone()));
    for parent in &term.uses {
        grant(
            engine,
            owner,
            owner,
            Right::Link(address.clone(), parent.address()),
        );
    }
}

#[test]
fn standard_terms_are_reachable_and_match_their_authoritative_records() {
    let (engine, owner) = start();
    let all = engine
        .ring(&[&owner])
        .view()
        .below(&Address::new(standard::SYSTEM, "foundation"));
    let terms = standard::library();
    let keys: BTreeSet<_> = terms.iter().map(|d| &d.key).collect();
    assert_eq!(keys.len(), terms.len());
    let mut names = std::collections::BTreeMap::new();
    for d in &terms {
        let record = d.record();
        assert_eq!(all.get(&record.address).unwrap().fields(), &record.fields);
        *names.entry(d.category.name()).or_insert(0) += 1;
        for ancestor in &d.uses {
            assert!(keys.contains(ancestor));
        }
    }
    assert_eq!(names["rule"], 6);
    assert_eq!(names["question"], 4);
    assert_eq!(names["view"], 4);
    assert_eq!(names["facet"], 10);
    assert_eq!(
        standard::key("grant").address().to_string(),
        "foundation.Definition.v1.definition/grant.v1"
    );
    let fact = standard::fact().address();
    assert!(all.get(&fact).is_some());
    assert!(all.get(&standard::key("fact").address()).is_none());
}

#[test]
fn a_macro_and_direct_rust_produce_identical_records_without_grants() {
    let (mut engine, owner) = start();
    let key = Key::new("garden.water", "drops", 1);
    let declared = library! { "garden.water" {
        drops(1): Category::Unit, "Drops delivered.", [standard::count()];
    }};
    let direct =
        Definition::new(key.clone(), Category::Unit, "Drops delivered.").using(standard::count());
    assert_eq!(declared.as_slice(), std::slice::from_ref(&direct));
    assert_eq!(declared[0].record(), direct.record());
    assert_eq!(
        engine
            .apply(&[&owner], Change::Publish(declared.clone()))
            .unwrap_err(),
        Refusal::Denied
    );
    publish(&mut engine, &owner, &declared).unwrap();
    assert!(engine.ring(&[&owner]).view().get(&key.address()).is_none());
    disclose(&mut engine, &owner, &direct);
    assert_eq!(
        engine
            .ring(&[&owner])
            .view()
            .get(&key.address())
            .unwrap()
            .fields(),
        &direct.record().fields
    );
    assert_eq!(
        engine
            .apply(&[&owner], Change::put(direct.record()))
            .unwrap_err(),
        Refusal::Denied
    );
    let fake = Change::Grant(owner.name().into(), Right::Operate(key.address()));
    assert_eq!(
        engine.apply(&[&owner], fake).unwrap_err(),
        Refusal::InvalidGrant
    );
    let fake = Change::Grant(
        owner.name().into(),
        Right::Publish(standard::key("another")),
    );
    assert_eq!(
        engine.apply(&[&owner], fake).unwrap_err(),
        Refusal::InvalidGrant
    );
}

#[test]
fn invalid_batches_cannot_leave_a_schema_or_rebind_a_version() {
    let (mut engine, owner) = start();
    let volume = Key::new("garden", "volume", 1);
    let liter = Key::new("garden", "liter", 1);
    let first = Definition::new(volume.clone(), Category::Quantity, "Volume.")
        .using(standard::measurement());
    let second = Definition::new(liter.clone(), Category::Unit, "Liter.").using(volume.clone());
    let shape = Address::new(standard::SCHEMA, "garden.Definition.v1.definition");
    for address in [volume.address(), liter.address(), shape.clone()] {
        grant(&mut engine, &owner, &owner, Right::See(address));
    }
    for batch in [
        vec![],
        vec![second.clone(), first.clone()],
        vec![first.clone(), first.clone()],
        vec![first.clone(), second.clone().using(standard::count())],
        vec![
            first.clone(),
            Definition::new(liter.clone(), Category::Unit, "Liter.").using(liter.clone()),
        ],
        vec![
            first.clone(),
            Definition::new(liter.clone(), Category::Unit, "  ").using(volume.clone()),
        ],
    ] {
        assert_eq!(
            publish(&mut engine, &owner, &batch),
            Err(Refusal::InvalidDefinition)
        );
        let view = engine.ring(&[&owner]).view();
        for address in [volume.address(), liter.address(), shape.clone()] {
            assert!(view.get(&address).is_none());
        }
    }
    publish(&mut engine, &owner, &[first.clone(), second.clone()]).unwrap();
    assert!(engine.ring(&[&owner]).view().get(&shape).is_some());
    for term in [&first, &second] {
        disclose(&mut engine, &owner, term);
    }
    let forged = Definition::new(liter.clone(), Category::Unit, "Rebind as an event.")
        .using(standard::count());
    assert_eq!(
        publish(&mut engine, &owner, &[forged]),
        Err(Refusal::InvalidDefinition)
    );
    let newer = Definition::new(
        Key::new("garden", "liter", 2),
        Category::Unit,
        "A later edition.",
    )
    .using(volume);
    publish(&mut engine, &owner, &[newer]).unwrap();
    assert_eq!(
        engine
            .ring(&[&owner])
            .view()
            .get(&liter.address())
            .unwrap()
            .fields(),
        &second.record().fields
    );

    let meter = Schema::new("garden.Meter.v1.telemetry", "Water delivery.");
    assert_eq!(
        engine
            .apply(
                &[&owner],
                Change::Define(meter.clone().counter("total", liter.clone()))
            )
            .unwrap_err(),
        Refusal::InvalidDefinition
    );
    engine
        .apply(
            &[&owner],
            Change::Define(meter.measurement("volume", standard::measurement(), liter)),
        )
        .unwrap();
}

#[test]
fn a_hidden_ancestor_blocks_publication_even_if_both_endpoints_are_known() {
    let (mut engine, owner) = start();
    let author = engine.enroll(&owner, "author").unwrap();
    let count = standard::count().address();
    let root = standard::measurement().address();
    let unit = Key::new("garden", "petals", 1);
    for right in [
        Right::Publish(unit.clone()),
        Right::See(count.clone()),
        Right::Inspect(count.clone()),
        Right::See(root.clone()),
        Right::Inspect(root.clone()),
    ] {
        grant(&mut engine, &owner, &author, right);
    }
    let term = Definition::new(unit.clone(), Category::Unit, "Petals.").using(standard::count());
    let batch = Change::Publish(vec![term]);
    let hidden = engine.ring(&[&author]).view();
    assert_eq!(
        hidden.get(&count).unwrap().fields()["uses"],
        Value::References(Default::default())
    );
    assert_eq!(
        engine.apply(&[&author], batch.clone()).unwrap_err(),
        Refusal::InvalidDefinition
    );
    let missing = Definition::new(unit.clone(), Category::Unit, "Petals.")
        .using(Key::new("unknown", "nothing", 3));
    assert_eq!(
        engine
            .apply(&[&author], Change::Publish(vec![missing]))
            .unwrap_err(),
        Refusal::InvalidDefinition
    );
    grant(
        &mut engine,
        &owner,
        &author,
        Right::Link(count.clone(), root.clone()),
    );
    assert_eq!(
        engine.apply(&[&owner, &author], batch.clone()).unwrap_err(),
        Refusal::Denied
    );
    engine.apply(&[&author], batch).unwrap();
    let public = engine.ring(&[&author]).view();
    assert!(public.get(&unit.address()).is_none());
    assert!(public.below(&count).get(&root).is_none());
    assert!(!engine.ring(&[&author]).may_operate(&unit.address(), None));
}

#[test]
fn standard_and_contributed_facets_require_the_exact_contract() {
    let (mut engine, owner) = start();
    for (facet, behavior) in [
        ("configuration", Behavior::Configuration),
        ("effective", Behavior::Observation),
        ("state", Behavior::Observation),
        ("condition", Behavior::Observation),
        ("telemetry", Behavior::Observation),
        ("definition", Behavior::Observation),
        ("action", Behavior::Request),
        ("check", Behavior::Request),
        ("result", Behavior::Observation),
        ("secret", Behavior::Secret),
    ] {
        let name = format!("garden.Bed.v1.{facet}");
        let schema = Schema::new(&name, "Test subject.").field("enabled", Shape::Flag);
        assert_eq!(schema.behavior(), Some(behavior));
        let wrong = if behavior == Behavior::Configuration {
            Behavior::Request
        } else {
            Behavior::Configuration
        };
        let conflicting = schema.clone().facet(standard::key(facet), wrong);
        assert_eq!(
            engine
                .apply(&[&owner], Change::Define(conflicting))
                .unwrap_err(),
            Refusal::InvalidDefinition
        );
        engine.apply(&[&owner], Change::Define(schema)).unwrap();
        let key = Address::new(&name, "east");
        assert!(!engine.ring(&[&owner]).may_operate(&key, None));
        if behavior == Behavior::Secret {
            assert_eq!(
                engine
                    .apply(
                        &[&owner],
                        Change::Grant(owner.name().into(), Right::Operate(key))
                    )
                    .unwrap_err(),
                Refusal::InvalidGrant
            );
        }
    }
    let custom = Key::new("garden", "forecast", 1);
    let term = Definition::new(
        custom.clone(),
        Category::Facet(Behavior::Observation),
        "An estimate of the next reading.",
    );
    publish(&mut engine, &owner, std::slice::from_ref(&term)).unwrap();
    disclose(&mut engine, &owner, &term);
    let schema =
        Schema::new("garden.Sun.v1.forecast", "Next reading.").field("hours", Shape::Count);
    for bad in [
        schema.clone(),
        schema.clone().facet(custom.clone(), Behavior::Request),
        schema
            .clone()
            .facet(standard::key("state"), Behavior::Observation),
    ] {
        assert_eq!(
            engine.apply(&[&owner], Change::Define(bad)).unwrap_err(),
            Refusal::InvalidDefinition
        );
    }
    engine
        .apply(
            &[&owner],
            Change::Define(schema.facet(custom, Behavior::Observation)),
        )
        .unwrap();
}

#[test]
fn field_meaning_and_comparison_can_vary_independently() {
    let (mut engine, owner) = start();
    let meanings = library! { "garden" {
        label(1): Category::Nature, "A bed label.", [standard::key("identifier")];
        stem(1): Category::Nature, "A stem label.", [Key::new("garden","label",1)];
        moisture(1): Category::Nature, "Moisture reading.", [standard::measurement()];
    }};
    publish(&mut engine, &owner, &meanings).unwrap();
    for d in &meanings {
        disclose(&mut engine, &owner, d);
    }
    let name = "garden.Plant.v1.telemetry";
    let base = Schema::new(name, "Plant observations.");
    let stem = meanings[1].key.clone();
    let moisture = meanings[2].key.clone();
    for invalid in [
        base.clone()
            .measurement("number", stem.clone(), standard::percent()),
        base.clone().fact("number", Shape::Count, moisture.clone()),
        base.clone().counter("number", standard::percent()),
    ] {
        assert_eq!(
            engine
                .apply(&[&owner], Change::Define(invalid))
                .unwrap_err(),
            Refusal::InvalidDefinition
        );
    }
    let schema = base.fact("number", Shape::Count, stem).measurement(
        "moisture",
        moisture,
        standard::percent(),
    );
    let a = Value::Count(1);
    let b = Value::Count(2);
    assert!(schema.comparison("number").unwrap().signals(&a, &b));
    assert!(!schema.comparison("moisture").unwrap().signals(&a, &b));
    let changed = schema.comparing("moisture", Comparison::Change).unwrap();
    assert!(changed.comparison("moisture").unwrap().signals(&a, &b));
    engine.apply(&[&owner], Change::Define(changed)).unwrap();
    let bad = Change::put(Record::new(Address::new(name, "fake")));
    assert_eq!(engine.apply(&[&owner], bad).unwrap_err(), Refusal::Denied);
}
