// SPDX-License-Identifier: MPL-2.0

//! Before opening a shared valve, what else uses it? A note about a
//! valve can be relevant even though the valve belongs to neither the
//! note nor its author. Start at the valve without knowing the note's ID.
use super::{Greenhouse, give};
use ouro::client::navigation::Relation;
use ouro::{
    Address, Change, Engine, Identity, Record, Refusal, Right, Schema, Shape, Value, standard,
};
use std::num::NonZeroUsize;

pub fn investigate(
    engine: &mut Engine,
    steward: &Identity,
    gardener: &Identity,
    visitor: &Identity,
    garden: &Greenhouse,
) -> Result<(), Refusal> {
    // 1. Give a maintenance note a place for text and a place for the
    // records the text concerns. Only the second field declares a link.
    let valve = &garden.valve;
    let note = Address::new("garden.Note.v1.state", "watering");
    let schema = Schema::new(&note.type_name, "What to check before watering.")
        .field("about", Shape::References)
        .field("text", Shape::Text);
    engine.apply(&[steward], Change::Define(schema))?;
    for right in [
        Right::Operate(note.clone()),
        Right::See(valve.clone()),
        Right::Link(note.clone(), valve.clone()),
    ] {
        give(engine, steward, steward, right)?;
    }
    let reminder = Record::new(note.clone())
        .with(
            "about",
            Value::References([("valve".into(), valve.clone())].into()),
        )
        .with(
            "text",
            Value::Text("Check both rooms before watering.".into()),
        );
    engine.apply(&[steward], Change::put(reminder))?;

    // 2. The gardener may read the note, follow its reference and see
    // the valve's schema. Permission to operate the valve comes later.
    let description = Address::new(standard::SCHEMA, &valve.type_name);
    for right in [
        Right::See(note.clone()),
        Right::Inspect(note.clone()),
        Right::Link(note.clone(), valve.clone()),
        Right::See(description.clone()),
        Right::Inspect(description),
        Right::History(valve.clone()),
    ] {
        give(engine, steward, gardener, right)?;
    }

    // 3. Start at one room and follow the membership to the valve.
    // Look back from the valve one page at a time. The incoming links
    // identify both rooms and tell us which note to open.
    println!("\nWhat else uses the shared valve?");
    let readers = [gardener];
    let nav = engine.ring(&readers).navigation();
    assert!(
        nav.members(&garden.flowers)
            .any(|link| link.target == *valve)
    );
    let schema = nav.describe(&valve.type_name).unwrap();
    let Value::Text(description) = &schema.fields()["description"] else {
        return Err(Refusal::InvalidDefinition);
    };
    println!("  {valve} — {description}");
    let mut incoming = nav.references(valve);
    let mut rooms = 0;
    let mut notes = 0;
    while incoming.has_more() {
        for link in incoming.page(NonZeroUsize::new(2).unwrap()) {
            match &link.relation {
                Relation::Member => {
                    rooms += 1;
                    println!("  Room using this valve — {}", link.source.id);
                }
                Relation::Reference(label) => {
                    let source = nav.get(&link.source).unwrap();
                    let Value::Text(text) = &source.fields()["text"] else {
                        return Err(Refusal::InvalidRecord);
                    };
                    println!("  The note about the {label} says “{text}”");
                    assert_eq!(nav.links(&link.source).next(), Some(link));
                    assert_eq!(nav.members(&link.source).count(), 0);
                    notes += 1;
                }
            }
        }
    }
    assert_eq!((rooms, notes), (2, 1));

    // 4. A visitor cannot discover the valve by asking the same question.
    // Even the indication that there is another page would reveal too much.
    let visitors = [visitor];
    assert!(
        !engine
            .ring(&visitors)
            .navigation()
            .references(valve)
            .has_more()
    );
    Ok(())
}

pub fn review(engine: &Engine, gardener: &Identity, garden: &Greenhouse) {
    // 5. The last attempt was refused. Who supplied the value that actually
    // stands? Look up that decision and the previous accepted settings.
    let readers = [gardener];
    let nav = engine.ring(&readers).navigation();
    let valve = &garden.valve;
    let latest = nav.why(valve).unwrap();
    assert_eq!(latest.reading.as_ref(), nav.get(valve));
    assert_eq!(
        latest.reading.as_ref().unwrap().fields()["open"],
        Value::Flag(true)
    );
    if let ouro::Cause::Call(chain) = &latest.cause {
        for name in chain.iter().flatten() {
            println!("  The accepted change came through {name}.");
        }
    }
    let mut changes = nav.history(valve);
    assert_eq!(changes.next(), Some(latest));
    let first = changes.last().unwrap().reading.unwrap();
    assert_eq!(first.fields()["open"], Value::Flag(false));
    println!("\nThe first setting was closed. The last accepted setting was open.");
}
