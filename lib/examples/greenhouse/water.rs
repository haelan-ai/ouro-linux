// SPDX-License-Identifier: MPL-2.0

//! One observation contains two whole numbers. The gardener needs to
//! know that one is a proportion and the other counts events.
use super::give;
use ouro::{
    Address, Category, Change, Counter, CounterSample, Engine, Identity, Key, Record, Refusal,
    Right, Schema, Value, library, standard,
};
use std::time::Duration;

const WATER: &str = "garden.Water.v1.telemetry";

pub fn observe(
    engine: &mut Engine,
    steward: &Identity,
    gardener: &Identity,
    visitor: &Identity,
) -> Result<Address, Refusal> {
    // 1. Define a unit after startup. The grower supplies the garden's
    // meaning of a drop and refers to the existing quantity for events.
    // The macro constructs ordinary proposals. Nothing has been admitted.
    let terms = library! { "garden" {
        drops(1): Category::Unit, "Drops of water delivered.", [standard::count()];
    }};
    let drops = terms[0].key.clone();
    let author = engine.enroll(steward, "grower")?;
    let sensor = engine.enroll(steward, "sensor")?;
    // 2. Publishing one edition requires a grant for that edition and
    // a readable path through the prerequisites. Give both explicitly.
    give(engine, steward, &author, Right::Publish(drops.clone()))?;
    explain_count(engine, steward, &author)?;
    engine.apply(&[&author], Change::Publish(terms))?;

    // 3. The steward can inspect the new unit only after receiving the
    // corresponding grants. Bind a gauge and a counter to one record.
    // Only one sensor may supply this collection at a time.
    explain_unit(engine, steward, steward, &drops)?;
    let water = Schema::new(WATER, "Water observed in the sunflower room.")
        .exclusive()
        .measurement("percent", standard::measurement(), standard::percent())
        // The delivery meter reports a 32-bit count. A report can
        // contain only moisture when the meter missed a reading.
        .counter_with(
            "delivered",
            drops.clone(),
            Counter {
                optional: true,
                rate: Some("flow".into()),
                ..Counter::bounded(u32::MAX.into())
            },
        );
    let schema = water.address();
    engine.apply(&[steward], Change::Define(water))?;

    // 4. The sensor needs eligibility, the live claim and permission to
    // write the address. These are the same checks the light meters faced.
    give(engine, steward, &sensor, Right::Claim(WATER.into()))?;
    let writer = engine.claim(&sensor, WATER)?;
    let source = Address::new(WATER, "sunflowers");
    give(engine, steward, &sensor, Right::Operate(source.clone()))?;
    // 5. Let the gardener read the values, their schema and both chains
    // of meaning. Knowing that a unit exists never grants inspection.
    read(engine, steward, gardener, &source)?;
    read(engine, steward, gardener, &schema)?;
    explain_count(engine, steward, gardener)?;
    explain_unit(engine, steward, gardener, &drops)?;
    let ratio = standard::key("ratio");
    for term in [
        standard::key("telemetry"),
        standard::key("sample"),
        ratio.clone(),
        standard::percent(),
    ] {
        read(engine, steward, gardener, &term.address())?;
    }
    // Each edge within the explanation needs its own grant. Percent
    // measures a ratio. Drops count events. Both are measurements.
    for (from, to) in [
        (standard::key("sample"), standard::measurement()),
        (standard::percent(), ratio.clone()),
        (ratio, standard::measurement()),
    ] {
        give(
            engine,
            steward,
            gardener,
            Right::Link(from.address(), to.address()),
        )?;
    }
    // The schema's outgoing edges connect those terms to this instrument.
    for term in [
        standard::key("telemetry"),
        standard::key("sample"),
        standard::count(),
        standard::measurement(),
        standard::percent(),
        drops,
    ] {
        give(
            engine,
            steward,
            gardener,
            Right::Link(schema.clone(), term.address()),
        )?;
    }

    // 6. Simulate two reports. Time advances by two seconds between them.
    // Keep any missing sample in its place so a gap cannot disappear.
    let mut window = Vec::new();
    let percent = 18;
    let reports = [(0, 100), (2, 124)];
    for (second, delivered) in reports {
        let reading = Record::new(source.clone())
            .with("percent", Value::Count(percent))
            .with("delivered", Value::Count(delivered));
        writer.apply(engine, &[&sensor], Change::put(reading))?;
        let time = Duration::from_secs(second);
        let chain = [gardener];
        let reader = engine.ring(&chain);
        window.push(reader.sample(&source, "delivered", time));
        // The gardener can read the percentage, but a percentage is a
        // gauge. Also check that no other role gained the gardener's view.
        assert!(reader.sample(&source, "percent", time).is_none());
        for who in [visitor, &author, &sensor] {
            assert!(
                engine
                    .ring(&[who])
                    .sample(&source, "delivered", time)
                    .is_none()
            );
        }
    }
    // 7. Twenty-four new drops over two seconds gives twelve per second.
    // The five-second limit is the example's chosen tolerance for a gap.
    let limit = Duration::from_secs(5);
    let rate = engine
        .ring(&[gardener])
        .rate(&source, "flow", &window, limit)
        .expect("the gardener can read a rate over the live reports");
    assert_eq!(CounterSample::per_second(&window, limit), Some(rate));
    assert_eq!(
        engine
            .ring(&[visitor])
            .rate(&source, "flow", &window, limit),
        None
    );
    assert_eq!(rate, 12);
    // The unit comes from the same admitted field as the two samples.
    // Its short label is for display. Calculations compare exact editions.
    let first_sample = window[0].as_ref().expect("first report");
    let unit = first_sample.unit().name.as_str();
    assert_eq!(first_sample.rate_unit(), "drops/s");
    println!("\nWater delivered, read by the gardener");
    let [(start, first), (end, last)] = reports;
    println!(
        "  {first} to {last} {unit} in {} seconds → {rate} {unit} per second",
        end - start
    );
    println!("  The soil moisture reading is {percent} percent. It has no event rate.");
    Ok(source)
}

// Discovery and inspection are separate rights. Bundle them here only
// for participants who need both.
pub(super) fn read(
    engine: &mut Engine,
    steward: &Identity,
    reader: &Identity,
    address: &Address,
) -> Result<(), Refusal> {
    give(engine, steward, reader, Right::See(address.clone()))?;
    give(engine, steward, reader, Right::Inspect(address.clone()))
}

// The shared part of the explanation is count → measurement.
fn explain_count(
    engine: &mut Engine,
    steward: &Identity,
    reader: &Identity,
) -> Result<(), Refusal> {
    let count = standard::count().address();
    let measurement = standard::measurement().address();
    read(engine, steward, reader, &count)?;
    read(engine, steward, reader, &measurement)?;
    give(engine, steward, reader, Right::Link(count, measurement))
}

// Complete the chain by joining the grower's unit to the standard count.
fn explain_unit(
    engine: &mut Engine,
    steward: &Identity,
    reader: &Identity,
    unit: &Key,
) -> Result<(), Refusal> {
    read(engine, steward, reader, &unit.address())?;
    give(
        engine,
        steward,
        reader,
        Right::Link(unit.address(), standard::count().address()),
    )
}
