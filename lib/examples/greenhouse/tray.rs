// SPDX-License-Identifier: MPL-2.0

//! Two people have copies of the same note. One corrects it. What should
//! happen when the other hands in the older copy with a different correction?
//!
//! The note in this exercise says which bench holds a tray of orchids.
//! The tray can move. A note nobody has checked recently is of little
//! use to someone carrying a watering can.
use ouro::client::review::Review;
use ouro::client::watch::{Event, Observe, Samples};
use ouro::{
    Address, Change, Engine, Identity, Phase, Record, Refusal, Right, Schema, Shape, Value,
    Version, standard,
};

const TRAY: &str = "garden.Tray.v1.state";

// Read the version from the Engine each time a new decision is needed.
// A version belongs to one address in this particular greenhouse.
fn version(engine: &Engine, actor: &Identity, tray: &Address) -> Result<Version, Refusal> {
    engine
        .ring(&[actor])
        .status(tray)
        .map(|s| s.version)
        .ok_or(Refusal::Denied)
}

/// The gardener and the steward both check the benches. An assistant
/// collects the tray's tag when the orchids leave. The visitor can see
/// the current location and has no part in editing or cleanup.
pub fn follow(
    engine: &mut Engine,
    steward: &Identity,
    gardener: &Identity,
    visitor: &Identity,
) -> Result<(), Refusal> {
    println!("\nWhich bench holds the orchids?");

    // 1. Give this note two rules. Every correction must identify the
    // version it started from. After three ticks without a fresh report
    // the location is too old to use. We move the clock by hand below.
    let tray = Address::new(TRAY, "orchids");
    let declaration = Schema::new(TRAY, "The last confirmed location of a tray.")
        .fact("bench", Shape::Text, standard::fact())
        .versioned()
        .fresh_for(3)
        .ok_or(Refusal::InvalidDefinition)?;
    engine.apply(&[steward], Change::Define(declaration))?;
    let note = |bench: &str| Record::new(tray.clone()).with("bench", Value::Text(bench.into()));

    // 2. Decide who can do each job. Even the steward needs an explicit
    // grant to edit. The assistant can follow cleanup progress without
    // being allowed to change the location or remove the note.
    let assistant = engine.enroll(steward, "assistant")?;
    let allow = |engine: &mut Engine, person: &Identity, right| {
        engine.apply(&[steward], Change::Grant(person.name().into(), right))
    };
    for person in [gardener, steward, visitor, &assistant] {
        allow(engine, person, Right::See(tray.clone()))?;
    }
    for person in [gardener, steward, visitor] {
        allow(engine, person, Right::Inspect(tray.clone()))?;
    }
    for person in [gardener, steward, &assistant] {
        allow(engine, person, Right::Track(tray.clone()))?;
    }
    for person in [gardener, steward] {
        allow(engine, person, Right::Operate(tray.clone()))?;
    }
    allow(engine, gardener, Right::Remove(tray.clone()))?;
    allow(engine, &assistant, Right::Finalize(tray.clone()))?;

    // 3. Begin with the visitor's current view. Polling compares it with
    // the view now allowed. The visitor will learn only the new location.
    let mut tour = engine.ring(&[visitor]).watch()?;
    assert!(tour.view().get(&tray).is_none());
    // Imagine the visitor also keeping a notebook, checking it much
    // less often. Begin with a full page of all they can see. A missing
    // tray here says nothing about whether someone else can see it.
    let mut notebook = Samples::default();
    let opening = notebook.observe(&engine.ring(&[visitor]))?;
    assert!(
        matches!(opening.as_slice(), [Event::Snapshot(rows)] if rows.iter().all(|row| row.address != tray))
    );
    engine.apply(&[gardener], Change::create(note("east")))?;
    let first = tour.poll(&engine.ring(&[visitor]))?;
    assert_eq!(first.len(), 1);
    assert_eq!(
        first[0].reading.as_ref().unwrap().fields(),
        &note("east").fields
    );
    println!("  The visitor sees a new note. The tray is on the east bench.");

    // 4. Both editors start from the same revision. The gardener's
    // correction arrives first. The steward's delayed correction must
    // leave it intact, even though both people have permission to edit.
    let early = version(engine, steward, &tray)?;
    let current = version(engine, gardener, &tray)?;
    assert_eq!(early, current);
    // Each editor sees the proposed bench from the very note they will
    // submit. Approval consumes that note and the version the editor saw.
    // Neither person can supply a different version at confirmation.
    let propose = |actor, base, bench| {
        Review::new(actor, base, note(bench), |_, _, record| {
            match record.fields.get("bench") {
                Some(Value::Text(place)) => Ok(format!("Move the orchids to {place}")),
                _ => Err(Refusal::InvalidDefinition),
            }
        })
    };
    let waiting = propose(steward, early, "north")?;
    let immediate = propose(gardener, current, "west")?;
    assert_eq!(waiting.preview(), "Move the orchids to north");
    assert_eq!(immediate.preview(), "Move the orchids to west");

    let mut deliver = |editor, base, record| engine.apply(&[editor], Change::replace(base, record));
    immediate.approve().submit(&mut deliver)?;
    let delayed = waiting.approve().submit(deliver);
    assert_eq!(delayed.unwrap_err(), Refusal::Conflict);
    let changed = tour.poll(&engine.ring(&[visitor]))?;
    assert_eq!(changed.len(), 1);
    assert_eq!(
        changed[0].reading.as_ref().unwrap().fields(),
        &note("west").fields
    );
    println!("  The gardener updates it to west. A correction based on the old note is refused.");

    // This is the notebook's first check since the opening. It saw
    // neither the east bench nor the refused correction. The first
    // visible location in the notebook is already the west bench.
    let latest = notebook.observe(&engine.ring(&[visitor]))?;
    assert!(
        matches!(latest.as_slice(),[Event::Created(row)] if row.address == tray && row.reading == changed[0].reading)
    );
    println!("  Two checks saw east and then west. The notebook checked once and saw only west.");

    // 5. The assistant promises to collect the tag before the note can be
    // removed. This changes cleanup responsibilities. The visitor still
    // sees the same bench, so the watch stays quiet.
    let seen = version(engine, &assistant, &tray)?;
    engine.apply(&[&assistant], Change::Hold(seen))?;
    assert!(tour.poll(&engine.ring(&[visitor]))?.is_empty());

    // 6. Advance to the exact deadline. The gardener can tell the note
    // expired. The visitor only knows the location is no longer available.
    engine.apply(&[steward], Change::Advance(3))?;
    let lost = tour.poll(&engine.ring(&[visitor]))?;
    assert_eq!(lost.len(), 1);
    assert!(lost[0].reading.is_none() && lost[0].status.is_none());
    // Forgetting the location is one event. The visitor cannot tell
    // from its contents whether it expired or access was withdrawn.
    let gone = notebook.observe(&engine.ring(&[visitor]))?;
    assert!(matches!(gone.as_slice(),[Event::Deleted(row)] if row == &lost[0]));
    let old = engine.ring(&[gardener]).status(&tray).unwrap();
    assert_eq!(old.phase, Phase::Expired);
    println!("  Three ticks pass. Nobody has confirmed the location. The visitor sees no bench.");

    // 7. The orchids leave. Withdrawal freezes the note. The gardener
    // tries to remove it before the assistant has returned the tag.
    engine.apply(&[gardener], Change::Withdraw(old.version))?;
    let frozen = version(engine, gardener, &tray)?;
    let too_soon = engine.apply(&[gardener], Change::Remove(frozen));
    assert_eq!(too_soon.unwrap_err(), Refusal::Pending);
    println!("  The gardener withdraws the note. Removal waits for the tray tag.");

    // 8. The assistant reports completion. The gardener sees the new
    // version and requests removal again. The note leaves the store.
    // The steward can still find both attempts in the private journal.
    let obligation = version(engine, &assistant, &tray)?;
    engine.apply(&[&assistant], Change::Finish(obligation))?;
    let ready = version(engine, gardener, &tray)?;
    engine.apply(&[gardener], Change::Remove(ready))?;
    assert!(engine.ring(&[gardener]).status(&tray).is_none());
    assert!(tour.poll(&engine.ring(&[visitor]))?.is_empty());
    let attempts: Vec<_> = engine
        .history(steward)
        .unwrap()
        .iter()
        .filter_map(|event| match &event.change {
            Change::Remove(v) if v.address() == &tray => Some(event.decision),
            _ => None,
        })
        .collect();
    assert_eq!(attempts, [Err(Refusal::Pending), Ok(())]);
    println!(
        "  The assistant returns the tag. The note is removed. Both attempts remain in history."
    );
    Ok(())
}
