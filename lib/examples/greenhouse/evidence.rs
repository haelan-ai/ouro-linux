// SPDX-License-Identifier: MPL-2.0

//! What can the gardener conclude from the moisture sensor? A dry tray
//! could mean a blocked pipe, a hot afternoon or a faulty instrument.
//! Follow the same reading as it bears on two different statements.

use super::{give, water::read};
use ouro::{
    Address, Assessment, Bearing, Change, Engine, Form, Identity, Record, Refusal, Right, Schema,
    Shape, Value, standard,
};

pub fn investigate(
    engine: &mut Engine,
    steward: &Identity,
    gardener: &Identity,
    meter: &Address,
) -> Result<(), Refusal> {
    // 1. A note records what the gardener says and one possible reason.
    // The instrument is an ordinary reference, visible only with permission.
    let kind = "garden.Diagnosis.v1.state";
    let schema = Schema::new(kind, "A gardener's assessment of a tray.")
        .statement("condition", Shape::Text, Form::Assertion)
        .statement("explanation", Shape::Text, Form::Hypothesis)
        .field("instruments", Shape::References);
    let description = schema.address();
    engine.apply(&[steward], Change::Define(schema))?;

    // 2. Give the gardener the vocabulary needed to interpret the note.
    // The water sensor already has a schema and an admitted unit for percent.
    let note = Address::new(kind, "sunflowers");
    for key in [
        standard::key("state"),
        standard::key("change"),
        standard::fact(),
        Form::Assertion.into(),
        Form::Hypothesis.into(),
    ] {
        read(engine, steward, gardener, &key.address())?;
        give(
            engine,
            steward,
            gardener,
            Right::Link(description.clone(), key.address()),
        )?;
    }
    give(
        engine,
        steward,
        gardener,
        Right::Link(
            standard::key("change").address(),
            standard::fact().address(),
        ),
    )?;
    read(engine, steward, gardener, &description)?;
    read(engine, steward, gardener, &note)?;
    for right in [
        Right::Operate(note.clone()),
        Right::Link(note.clone(), meter.clone()),
        Right::Track(note.clone()),
        Right::Track(meter.clone()),
    ] {
        give(engine, steward, gardener, right)?;
    }

    // 3. The gardener submits only the note. The sensor remains the writer
    // of the measurement, and the note cannot replace the sensor's report.
    let diagnosis = Record::new(note.clone())
        .with("condition", Value::Text("The tray is dry.".into()))
        .with(
            "explanation",
            Value::Text("The pipe may have been blocked since the meter was reset.".into()),
        )
        .with(
            "instruments",
            Value::References([("water".into(), meter.clone())].into()),
        );
    engine.apply(&[gardener], Change::put(diagnosis))?;

    // 4. A single reading can be relevant to both statements. The gardener
    // decides how to interpret it. The Ring checks the readings and link.
    let readers = [gardener];
    let ring = engine.ring(&readers);
    let dry = ring.statement(&note, "condition").unwrap();
    let blockage = ring.statement(&note, "explanation").unwrap();
    let moisture = ring.statement(meter, "percent").unwrap();
    assert_eq!(moisture.value(), &Value::Count(18));
    let support = ring.evidence(&dry, &moisture, Bearing::Supports).unwrap();
    let citations = [support];
    assert_eq!(ring.assess(&dry, &citations), Assessment::Supported);

    // 5. The citation belongs to the condition. It says nothing about
    // the proposed blockage, even though both fields share a record.
    assert_eq!(ring.assess(&blockage, &citations), Assessment::Unresolved);
    assert!(ring.evidence(&blockage, &dry, Bearing::Supports).is_none());
    println!("  The 18% reading supports the gardener's assertion that the tray is dry.");
    // 6. The meter counts drops at this pipe's outlet. A nonzero count
    // challenges a continuous blockage since reset. Water might still
    // have stopped after the last drop. We need a new check for that.
    let drops = ring.statement(meter, "delivered").unwrap();
    assert_eq!(drops.value(), &Value::Count(124));
    let challenge = ring
        .evidence(&blockage, &drops, Bearing::Challenges)
        .unwrap();
    assert_eq!(ring.assess(&blockage, &[challenge]), Assessment::Challenged);
    assert_eq!(blockage.form(), Form::Hypothesis);
    println!("  The meter counted 124 drops. That challenges a continuous blockage since reset.");
    Ok(())
}
