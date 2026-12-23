// SPDX-License-Identifier: MPL-2.0

//! A grower considers two explanations for a dry tray. The tests vary
//! what a reader can cite while keeping the observed value fixed.
mod common;

use common::{grant, start};
use ouro::{
    Address, Assessment, Bearing, Category, Change, Definition, Engine, Form, Identity, Key,
    Record, Refusal, Right, Schema, Shape, Value, standard,
};

const NOTE: &str = "garden.Note.v1.state";
const REPORT: &str = "garden.Meter.v1.state";

fn note() -> Address {
    Address::new(NOTE, "bed")
}
fn meter() -> Address {
    Address::new(REPORT, "probe")
}
fn report() -> Record {
    Record::new(meter())
        .with("reading", Value::Count(18))
        .with("observation", Value::Count(18))
        .with("status", Value::Text("Dry".into()))
}

#[test]
fn a_statement_needs_an_admitted_scalar_role() {
    let (mut engine, owner) = start();
    for schema in [
        Schema::new(NOTE, "Not a scalar.").statement("links", Shape::References, Form::Hypothesis),
        Schema::new(NOTE, "Not a scalar.").statement("room", Shape::Members, Form::Assertion),
        Schema::new(NOTE, "Wrong role.").statement("dry", Shape::Flag, standard::fact()),
        Schema::new(NOTE, "Wrong root.").fact("dry", Shape::Flag, Form::Assertion.into()),
        Schema::new(NOTE, "Wrong edition.").statement(
            "dry",
            Shape::Flag,
            Key::new("foundation", "observation", 2),
        ),
        Schema::new("garden.Goal.v1.configuration", "Desired moisture.").statement(
            "target",
            Shape::Count,
            Form::Observation,
        ),
    ] {
        assert!(engine.apply(&[&owner], Change::Define(schema)).is_err());
    }
}

fn garden(linked: bool) -> (Engine, Identity) {
    let (mut engine, owner) = start();
    let diagnosis = Key::new("garden", "diagnosis", 1);
    let term = Definition::new(
        diagnosis.clone(),
        Category::Nature,
        "A suspected problem in a bed.",
    )
    .using(Form::Hypothesis.into());
    grant(
        &mut engine,
        &owner,
        &owner,
        Right::Publish(diagnosis.clone()),
    );
    engine
        .apply(&[&owner], Change::Publish(vec![term]))
        .unwrap();
    let meters = Schema::new(REPORT, "Readings from one probe.")
        .statement("reading", Shape::Count, Form::Observation)
        .field("observation", Shape::Count)
        .fact("status", Shape::Text, standard::fact())
        .fresh_for(3)
        .unwrap();
    let notes = Schema::new(NOTE, "A report and two possible causes.")
        .statement("dry", Shape::Flag, Form::Assertion)
        .statement("pipe", Shape::Text, diagnosis.clone())
        .statement("heat", Shape::Text, Form::Hypothesis)
        .field("members", Shape::Members)
        .field("probes", Shape::References);
    let definition = diagnosis.address();
    for right in [
        Right::See(definition.clone()),
        Right::Inspect(definition.clone()),
        Right::Link(definition, standard::key("hypothesis").address()),
    ] {
        grant(&mut engine, &owner, &owner, right);
    }
    for (address, schema) in [(meter(), meters), (note(), notes)] {
        let layout = schema.address();
        let Value::References(links) = &schema.description_record().fields["references"] else {
            panic!("expected references to the definitions");
        };
        for key in links.values().collect::<std::collections::BTreeSet<_>>() {
            grant(
                &mut engine,
                &owner,
                &owner,
                Right::Link(layout.clone(), key.clone()),
            );
        }
        engine.apply(&[&owner], Change::Define(schema)).unwrap();
        for right in [
            Right::See(layout.clone()),
            Right::Inspect(layout),
            Right::See(address.clone()),
            Right::Inspect(address.clone()),
            Right::Track(address.clone()),
            Right::Operate(address),
        ] {
            grant(&mut engine, &owner, &owner, right);
        }
    }
    grant(&mut engine, &owner, &owner, Right::Link(note(), meter()));
    engine.apply(&[&owner], Change::put(report())).unwrap();
    let mut probes = std::collections::BTreeMap::new();
    if linked {
        probes.insert("sensor".into(), meter());
    }
    let record = Record::new(note())
        .with("dry", Value::Flag(true))
        .with("pipe", Value::Text("A blockage.".into()))
        .with("heat", Value::Text("High evaporation.".into()))
        .with("members", Value::Members([meter()].into()))
        .with("probes", Value::References(probes));
    let blank = record.clone().with("pipe", Value::Text("  ".into()));
    assert_eq!(
        engine.apply(&[&owner], Change::put(blank)).unwrap_err(),
        Refusal::InvalidRecord
    );
    engine.apply(&[&owner], Change::put(record)).unwrap();
    (engine, owner)
}

#[test]
fn a_name_a_membership_and_a_grant_cannot_supply_a_citation() {
    let (engine, owner) = garden(false);
    let chain = [&owner];
    let ring = engine.ring(&chain);
    assert!(ring.statement(&meter(), "observation").is_none());
    assert!(ring.statement(&meter(), "status").is_none());
    let claim = ring.statement(&note(), "dry").unwrap();
    let reading = ring.statement(&meter(), "reading").unwrap();
    assert!(ring.evidence(&claim, &reading, Bearing::Supports).is_none());
}

#[test]
fn a_citation_is_specific_to_one_field_and_does_not_certify_its_truth() {
    let (engine, owner) = garden(true);
    let chain = [&owner];
    let ring = engine.ring(&chain);
    let pipe = ring.statement(&note(), "pipe").unwrap();
    let heat = ring.statement(&note(), "heat").unwrap();
    let dry = ring.statement(&note(), "dry").unwrap();
    let reading = ring.statement(&meter(), "reading").unwrap();
    assert_eq!(pipe.version(), heat.version());
    assert_eq!(pipe.form(), Form::Hypothesis);
    assert!(ring.evidence(&pipe, &dry, Bearing::Supports).is_none());
    assert!(ring.evidence(&dry, &pipe, Bearing::Supports).is_none());
    assert!(
        ring.evidence(&reading, &reading, Bearing::Supports)
            .is_none()
    );
    let yes = ring.evidence(&pipe, &reading, Bearing::Supports).unwrap();
    let no = ring.evidence(&pipe, &reading, Bearing::Challenges).unwrap();
    assert_eq!(yes.observation().field(), "reading");
    assert_eq!(
        ring.assess(&pipe, &[yes.clone(), yes.clone()]),
        Assessment::Supported
    );
    assert_eq!(
        ring.assess(&heat, std::slice::from_ref(&yes)),
        Assessment::Unresolved
    );
    assert_eq!(
        ring.assess(&dry, std::slice::from_ref(&yes)),
        Assessment::Unresolved
    );
    assert_eq!(
        ring.assess(&pipe, &[yes.clone(), no.clone()]),
        Assessment::Conflicting
    );
    assert_eq!(ring.assess(&pipe, &[no, yes]), Assessment::Conflicting);
    assert_eq!(ring.statement(&note(), "pipe").unwrap(), pipe);
}

#[test]
fn a_reader_must_still_be_able_to_interpret_and_track_both_exact_reports() {
    let (mut engine, owner) = garden(true);
    let chain = [&owner];
    let ring = engine.ring(&chain);
    let claim = ring.statement(&note(), "pipe").unwrap();
    let observation = ring.statement(&meter(), "reading").unwrap();
    let cs = [ring
        .evidence(&claim, &observation, Bearing::Challenges)
        .unwrap()];
    let other = engine.enroll(&owner, "visitor").unwrap();
    assert_eq!(
        engine.ring(&[&other]).assess(&claim, &cs),
        Assessment::Unresolved
    );
    let (second, steward) = garden(true);
    let second_chain = [&steward];
    let foreign = second.ring(&second_chain);
    let copy = foreign.statement(&note(), "pipe").unwrap();
    assert_eq!(copy.version().number(), claim.version().number());
    assert!(
        foreign
            .evidence(&copy, &observation, Bearing::Challenges)
            .is_none()
    );
    assert_eq!(foreign.assess(&claim, &cs), Assessment::Unresolved);

    for right in [
        Right::Link(note(), meter()),
        Right::Track(note()),
        Right::Inspect(meter()),
        Right::Link(
            Key::new("garden", "diagnosis", 1).address(),
            standard::key("hypothesis").address(),
        ),
    ] {
        engine
            .apply(&chain, Change::Revoke(owner.name().into(), right.clone()))
            .unwrap();
        assert_eq!(
            engine.ring(&chain).assess(&claim, &cs),
            Assessment::Unresolved
        );
        grant(&mut engine, &owner, &owner, right);
        assert_eq!(
            engine.ring(&chain).assess(&claim, &cs),
            Assessment::Challenged
        );
    }
    engine.apply(&chain, Change::put(report())).unwrap();
    let ring = engine.ring(&chain);
    let replacement = ring.statement(&meter(), "reading").unwrap();
    assert_eq!(replacement.value(), observation.value());
    assert_ne!(replacement.version(), observation.version());
    assert_eq!(ring.assess(&claim, &cs), Assessment::Unresolved);
    let updated = [ring
        .evidence(&claim, &replacement, Bearing::Supports)
        .unwrap()];
    engine.apply(&chain, Change::Advance(3)).unwrap();
    assert_eq!(
        engine.ring(&chain).assess(&claim, &updated),
        Assessment::Unresolved
    );
}
