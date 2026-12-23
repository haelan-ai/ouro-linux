// SPDX-License-Identifier: MPL-2.0

//! A gardener counts the seeds in a tray and shows a visitor the count.
//! That night the greenhouse loses power. We want the count in the
//! morning. Should the visitor still be able to see it?
//!
//! A checkpoint is a collection of records saved together. Here the host
//! holds the bytes in memory across two independent Engine launches. The
//! file round trip lives in tests/recovery.rs.
use super::{give, host, orders};
use ouro::client::submission::LocalReceipt;
use ouro::{
    Address, Change, Engine, Identity, Record, Refusal, Right, Schema, Shape, Value, Writer,
};

const TRAY: &str = "garden.Inventory.v1.state";

// This is what the gardener is allowed to report on each launch. Calling
// it twice makes the source of today's authority visible in the example.
fn open(
    engine: &mut Engine,
    steward: &Identity,
    gardener: &Identity,
    tray: &Address,
) -> Result<Writer, Refusal> {
    let counts = Schema::new(TRAY, "How many seeds the gardener counted.")
        .field("seeds", Shape::Count)
        .exclusive()
        .persistent();
    engine.apply(&[steward], Change::Define(counts))?;
    give(engine, steward, gardener, Right::Claim(TRAY.into()))?;
    give(engine, steward, gardener, Right::Operate(tray.clone()))?;
    engine.claim(gardener, TRAY)
}

fn invite(
    engine: &mut Engine,
    steward: &Identity,
    visitor: &Identity,
    tray: &Address,
) -> Result<(), Refusal> {
    give(engine, steward, visitor, Right::See(tray.clone()))?;
    give(engine, steward, visitor, Right::Inspect(tray.clone()))
}

pub fn overnight(
    mut engine: Engine,
    steward: Identity,
    gardener: Identity,
    visitor: Identity,
    inspection: LocalReceipt,
) -> Result<(), Refusal> {
    // 1. Count twelve seeds. Give this visitor permission to see the tray
    // and to read the value in it. Neither right lets them change it.
    let tray = Address::new(TRAY, "sunflowers");
    let writer = open(&mut engine, &steward, &gardener, &tray)?;
    let count = Record::new(tray.clone()).with("seeds", Value::Count(12));
    writer.apply(&mut engine, &[&gardener], Change::put(count.clone()))?;
    invite(&mut engine, &steward, &visitor, &tray)?;
    assert_eq!(
        engine.ring(&[&visitor]).view().get(&tray).unwrap().fields(),
        &count.fields
    );

    // 2. The steward saves the inventory. Keep the expected fingerprint
    // separately so we know which bytes the steward chose. A real host
    // must protect both the private data and the choice of checkpoint.
    let saved = engine.checkpoint(&steward, TRAY)?;
    let expected = saved.digest();
    drop((engine, steward, gardener, visitor, writer));

    // 3. Start again. The new Engine verifies the program, admits its
    // declarations and issues fresh credentials. No claim crosses over.
    let ouro::Launch {
        mut engine,
        steward,
        ..
    } = host::start()?;
    let gardener = engine.enroll(&steward, "gardener")?;
    let visitor = engine.enroll(&steward, "visitor")?;
    let writer = open(&mut engine, &steward, &gardener, &tray)?;
    engine.recover(&steward, &gardener, &writer, saved.bytes(), expected)?;

    // 4. Try both sides of the question. Yesterday's invitation expired
    // with yesterday's Engine. Only a fresh invitation reveals the count.
    assert!(engine.ring(&[&visitor]).view().get(&tray).is_none());
    println!("After restart the visitor cannot see the tray.");
    invite(&mut engine, &steward, &visitor, &tray)?;
    assert_eq!(
        engine.ring(&[&visitor]).view().get(&tray).unwrap().fields(),
        &count.fields
    );
    println!("With a new invitation the visitor sees all twelve sunflower seeds.");
    // 5. The gardener kept the receipt separately. It survived the
    // restart, so try it against the new greenhouse's first inspection.
    orders::next_morning(&mut engine, &steward, &gardener, inspection)
}
