// SPDX-License-Identifier: MPL-2.0

//! Two vents and a single inspector.
//!
//! The gardener sets a target for each room. A target describes what
//! someone wants. To find out whether a vent actually moved, the gardener
//! asks the inspector to look. Accepting that question tells us nothing
//! about what the inspector will find.
use super::{
    Address, Change, Engine, Identity, Record, Refusal, Right, Schema, Shape, Value, give,
};
use ouro::client::submission::LocalReceipt;
use ouro::{Reply, RequestStage, Writer};

const TARGET: &str = "garden.Vent.v1.configuration";
const CHECK: &str = "garden.Vent.v1.check";
const RESULT: &str = "garden.Vent.v1.result";

// Each time we start the greenhouse we make the same kinds of inspections
// available. The check names its result destination and a two-tick lifetime.
// A label such as "check" alone would tell us neither of those things.
fn open(engine: &mut Engine, steward: &Identity) -> Result<(Identity, Writer), Refusal> {
    let answer = Schema::new(RESULT, "What the inspector reported.")
        .for_answers()
        .field("note", Shape::Text);
    let question = Schema::new(CHECK, "Inspect the vent in one room.")
        .request(RESULT, 2)
        .field("room", Shape::Text);
    engine.apply(&[steward], Change::Define(answer.clone()))?;
    // Even the steward needs to see the result declaration to refer to it.
    give(engine, steward, steward, Right::See(answer.address()))?;
    give(engine, steward, steward, Right::Inspect(answer.address()))?;
    engine.apply(&[steward], Change::Define(question))?;

    // One person takes responsibility for answers. That role alone
    // supplies no permission to see the question or to write its result.
    let inspector = engine.enroll(steward, "inspector")?;
    give(engine, steward, &inspector, Right::Claim(RESULT.into()))?;
    let writer = engine.claim(&inspector, RESULT)?;
    Ok((inspector, writer))
}

// Give each participant access only to the records needed for this visit.
// Submitting a question and following it require separate grants.
fn ask(
    engine: &mut Engine,
    steward: &Identity,
    gardener: &Identity,
    inspector: &Identity,
    id: &str,
    room: &str,
) -> Result<LocalReceipt, Refusal> {
    let key = Address::new(CHECK, id);
    let result = Address::new(RESULT, id);
    give(engine, steward, gardener, Right::Operate(key.clone()))?;
    for address in [&key, &result] {
        for right in [
            Right::See(address.clone()),
            Right::Inspect(address.clone()),
            Right::Track(address.clone()),
        ] {
            give(engine, steward, gardener, right)?;
        }
    }
    give(engine, steward, inspector, Right::See(key.clone()))?;
    give(engine, steward, inspector, Right::Inspect(key.clone()))?;
    give(engine, steward, inspector, Right::Operate(result))?;
    let receipt = engine
        .submitter(&[gardener])
        .ask(Record::new(key.clone()).with("room", Value::Text(room.into())))
        .into_result()?;
    assert_eq!(receipt.address(), &key);
    Ok(receipt)
}

pub fn inspect(
    engine: &mut Engine,
    steward: &Identity,
    gardener: &Identity,
) -> Result<LocalReceipt, Refusal> {
    // 1. A setting lets the gardener choose a position for a vent.
    let settings = Schema::new(TARGET, "Should the vent be open?").field("open", Shape::Flag);
    engine.apply(&[steward], Change::Define(settings))?;

    // 2. Give the gardener only the first room. The two settings form one
    // decision, so a refusal on the second room must leave the first untouched.
    let east = Address::new(TARGET, "sunflowers");
    let west = Address::new(TARGET, "orchids");
    let both = vec![
        Record::new(east.clone()).with("open", Value::Flag(true)),
        Record::new(west.clone()).with("open", Value::Flag(false)),
    ];
    give(engine, steward, gardener, Right::Operate(east.clone()))?;
    give(engine, steward, gardener, Right::See(east.clone()))?;
    assert_eq!(
        engine
            .submitter(&[gardener])
            .configure(both.clone())
            .into_result()
            .unwrap_err(),
        Refusal::Denied
    );
    assert!(engine.ring(&[gardener]).view().get(&east).is_none());
    give(engine, steward, gardener, Right::Operate(west))?;
    // Reserve space in the greenhouse journal before accepting the settings.
    // The gardener receives a decision even if the journal is unavailable.
    let mut journal = ouro::engine::publication::Publications::default();
    let place = journal.begin().expect("the journal starts empty");
    engine
        .submitter(&[gardener])
        .configure(both.clone())
        .into_result()?;
    place.record(both.clone(), ());
    assert!(journal.publish(|_, _| Err("journal offline")).is_err());
    assert!(journal.begin().is_err());
    // A repair writes the original entry. It has no need to submit either
    // setting again or to borrow the gardener's authority a second time.
    let write = journal.publish(|number, settings| {
        assert_eq!(number, 1);
        assert_eq!(settings, &both);
        Ok::<_, ()>(())
    });
    assert_eq!(write, Ok(Some((1, ()))));
    println!("The journal caught up without asking for either vent setting again.");
    assert!(engine.ring(&[gardener]).view().get(&east).is_some());
    println!("Both vent settings were accepted together. We still need an observation.");

    // 3. Invite an inspector. Each visit gets its own question, even if
    // the room is the same. Keep the first receipt for tomorrow morning.
    let (inspector, writer) = open(engine, steward)?;
    let mut visit = |id: &str, room: &str, answer: Option<(Reply, &str)>| {
        let receipt = ask(engine, steward, gardener, &inspector, id, room)?;
        let result = Address::new(RESULT, id);

        // 4. The receipt identifies the accepted inspection. Each fresh
        // read checks that the gardener can still follow both records.
        let stage = |e: &Engine| e.ring(&[gardener]).follow(&receipt);
        assert_eq!(stage(engine), Some(RequestStage::Waiting));
        if let Some((outcome, note)) = answer {
            // 5. Acknowledgment and completion are separate reports. The
            // same writer must still hold the claim when each one arrives.
            for (reply, text) in [(Reply::Running, "On my way."), (outcome, note)] {
                let report = Record::new(result.clone()).with("note", Value::Text(text.into()));
                writer.apply(
                    engine,
                    &[&inspector],
                    Change::Answer {
                        request: receipt.address().clone(),
                        report,
                        reply,
                    },
                )?;
                assert_eq!(stage(engine), Some(RequestStage::Reported(reply)));
                println!("{id} inspection of {room} — {reply:?}. {text}");
            }
        } else {
            // 6. The tray example left the clock at tick three. At tick
            // five we still have no answer. Silence proves nothing about
            // whether the orchid room's vent is open or closed.
            engine.apply(&[steward], Change::Advance(5))?;
            assert_eq!(stage(engine), Some(RequestStage::Expired));
            println!("{id} inspection of {room} — expired without an answer.");
        }
        Ok::<_, Refusal>(receipt)
    };
    let first = visit(
        "first",
        "sunflowers",
        Some((Reply::Done, "The vent is open.")),
    )?;
    visit(
        "second",
        "orchids",
        Some((Reply::Failed, "The door is locked.")),
    )?;
    visit("third", "orchids", None)?;
    Ok(first)
}

pub fn next_morning(
    engine: &mut Engine,
    steward: &Identity,
    gardener: &Identity,
    yesterday: LocalReceipt,
) -> Result<(), Refusal> {
    // The gardener asks the same question after the restart. Both slips
    // say "first". Yesterday's success says nothing about today's visit.
    let (inspector, _writer) = open(engine, steward)?;
    let today = ask(engine, steward, gardener, &inspector, "first", "sunflowers")?;
    assert_eq!(today.address(), yesterday.address());
    let chain = [gardener];
    let reader = engine.ring(&chain);
    assert_eq!(
        reader.outcome(yesterday.address()),
        Some(RequestStage::Waiting)
    );
    assert_eq!(reader.follow(&yesterday), None);
    assert_eq!(reader.follow(&today), Some(RequestStage::Waiting));
    println!("Only today's receipt follows the new sunflower inspection.");
    Ok(())
}
