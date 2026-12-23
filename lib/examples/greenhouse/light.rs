// SPDX-License-Identifier: MPL-2.0

//! Two light meters serve one room. The release authorizes both to
//! compete. The gardener needs to know which reports still count.
//!
//! Read `plan` before startup. Continue at `handoff` after the launch.
use super::{give, host};
use ouro::ring::authority::inventory::{Inventory, digest};
use ouro::{
    Address, Category, Change, CounterSample, Engine, Identity, Record, Refusal, Release, Right,
    Schema, Value, library, standard,
};
use std::time::Duration;

const LIGHT: &str = "garden.Light.v1.telemetry";

fn source() -> Address {
    Address::new(LIGHT, "sunflowers")
}

type Participant = (String, Vec<Right>);

// The greenhouse has two meters and a display. The steward can also
// install a display without a read grant. That is different from losing
// its declaration altogether. The byte strings stand in for files.
fn check(files: &[(&str, &[u8])]) -> Result<Inventory<Participant>, String> {
    // Keep the approved list independent of the deliveries below.
    let approved = [
        ("primary".into(), digest(b"report")),
        ("spare".into(), digest(b"report")),
        ("display".into(), digest(b"read")),
        ("standby".into(), digest(b"")),
    ];
    let actual = files
        .iter()
        .map(|(name, row)| (name.to_string(), row.to_vec()));
    Inventory::check(approved, actual, |name, row| {
        let rights = match row {
            b"report" => vec![Right::Claim(LIGHT.into()), Right::Operate(source())],
            b"read" => vec![Right::See(source()), Right::Inspect(source())],
            b"" => Vec::new(),
            _ => return Err("unrecognized meter permission".into()),
        };
        Ok((name.to_owned(), rights))
    })
}

pub fn plan() -> Result<Release, Refusal> {
    // 1. The detector emits a pulse each time it registers light. Counting
    // pulses is enough for this example. Converting them to a physical
    // intensity would require calibration data we haven't supplied.
    let terms = library! { "garden.light" {
        pulses(1): Category::Unit, "Pulses registered by a detector.", [standard::count()];
    }};
    let schema = Schema::new(LIGHT, "Light detected in a room.")
        .exclusive()
        .counter("pulses", terms[0].key.clone());

    // 2. The claim covers this collection across all rooms. The permission
    // to write covers only the sunflower room. No grant lets a meter read
    // the other meter's reports or assign itself a new room.
    let mut files: Vec<(&str, &[u8])> = vec![
        ("primary", b"report"),
        ("display", b"read"),
        ("spare", b"report"),
    ];
    // Without the standby's declaration we cannot know its permissions.
    // Nothing has been registered yet, so nobody benefits from the loss.
    assert!(check(&files).is_err());
    files.push(("standby", b""));
    let inventory = check(&files).map_err(|_| Refusal::ReleaseMismatch)?;
    println!(
        "Greenhouse startup: a missing declaration stopped launch. An empty grant was accepted."
    );
    let mut plan = Release::default().library(terms).schema(schema);
    for (name, rights) in inventory.entries() {
        plan = plan.participant(name, rights.clone());
    }
    Ok(plan)
}

fn report(pulses: u64) -> Change {
    Change::put(Record::new(source()).with("pulses", Value::Count(pulses)))
}

pub fn handoff(
    engine: &mut Engine,
    steward: &Identity,
    primary: &Identity,
    spare: &Identity,
    gardener: &Identity,
    displays: [&Identity; 2],
) -> Result<Address, Refusal> {
    // 3. The steward already sees the startup schemas and terms. Two new
    // records will appear at run time. Allow inspection of the instrument
    // reading and its owner. The gardener only needs the reading itself.
    let ownership = standard::ownership(LIGHT);
    for address in [source(), ownership.clone()] {
        give(engine, steward, steward, Right::See(address.clone()))?;
        give(engine, steward, steward, Right::Inspect(address))?;
    }
    give(engine, steward, gardener, Right::See(source()))?;
    give(engine, steward, gardener, Right::Inspect(source()))?;

    // 4. Start an audit just before the competition. The spare has the
    // same eligibility as the primary. The first accepted claim decides
    // who can report. Even that participant must present its handle.
    let start = engine.history(steward).unwrap().len();
    // An open collection lets us test each display's lack of authority
    // independently of the rule that prevents a second writer.
    for reader in displays {
        assert_eq!(engine.claim(reader, LIGHT).unwrap_err(), Refusal::Denied);
    }
    let first = engine.claim(primary, LIGHT)?;
    assert_eq!(engine.claim(spare, LIGHT).unwrap_err(), Refusal::Denied);
    assert_eq!(
        engine.apply(&[primary], report(40)).unwrap_err(),
        Refusal::Denied
    );
    first.apply(engine, &[primary], report(40))?;

    // Both displays are present. Only the first one can see the light
    // reading, and neither was given the right to publish a replacement.
    let [display, standby] = displays;
    assert!(engine.ring(&[display]).view().get(&source()).is_some());
    assert!(engine.ring(&[standby]).view().get(&source()).is_none());
    println!("The display sees the reading. The standby has no rights.");
    // Capture what the gardener can see at this moment. The client has
    // the disclosed values, so the gardener can finish reading this
    // snapshot even if the instrument changes during the tour.
    let mut morning = engine.ring(&[gardener]).client();
    let old = engine
        .ring(&[steward])
        .sample(&source(), "pulses", Duration::ZERO)
        .unwrap();

    // 5. Imagine the primary disconnected. The steward withdraws its
    // eligibility. A previously disclosed report is still in the journal,
    // but a fresh query must no longer present it as a current reading.
    engine.apply(
        &[steward],
        Change::Revoke(primary.name().into(), Right::Claim(LIGHT.into())),
    )?;
    assert!(engine.ring(&[gardener]).view().get(&source()).is_none());

    // 6. The spare now wins a fresh generation. Its predecessor's handle
    // cannot write, and the spare must produce its own first observation.
    let second = engine.claim(spare, LIGHT)?;
    assert_eq!(
        first.apply(engine, &[primary], report(41)),
        Err(Refusal::Denied)
    );
    assert!(engine.ring(&[gardener]).view().get(&source()).is_none());
    second.apply(engine, &[spare], report(47))?;
    // The old snapshot still answers 40. Asking the Ring again gives
    // the gardener a fresh snapshot with the spare's reading of 47.
    let mut now = engine.ring(&[gardener]).client();
    for (client, expected) in [(&mut morning, 40), (&mut now, 47)] {
        let reading = client
            .read(&source())
            .expect("exact address")
            .expect("visible reading");
        assert_eq!(reading.fields()["pulses"], Value::Count(expected));
    }
    println!("The gardener's snapshot shows 40 pulses. A fresh read shows 47.");
    let current = engine.ring(&[steward]).view();
    assert_eq!(
        current.get(&ownership).unwrap().fields()["writer"],
        Value::Text(spare.name().into())
    );

    // 7. Forty and forty-seven look like a seven-pulse increase. They
    // came from different instruments. A rate starts with two reports
    // from the same generation, so the first possible interval starts now.
    let sample = |engine: &Engine, t| {
        engine
            .ring(&[steward])
            .sample(&source(), "pulses", Duration::from_secs(t))
    };
    let initial = sample(engine, 1).unwrap();
    let limit = Duration::from_secs(5);
    assert_eq!(
        CounterSample::per_second(&[Some(old), Some(initial.clone())], limit),
        None
    );
    second.apply(engine, &[spare], report(53))?;
    let rate = CounterSample::per_second(&[Some(initial), sample(engine, 3)], limit).unwrap();
    assert_eq!(rate, 3);

    // 8. Let the reader compare the observed rate with the exact order
    // of accepted and refused changes that made this handoff possible.
    println!("\nThe sunflower room changes light meters");
    host::audit(&engine.history(steward).unwrap()[start..]);
    println!("  No rate spans the handoff. The spare now reports {rate} pulses per second.");
    Ok(source())
}
