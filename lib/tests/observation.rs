// SPDX-License-Identifier: MPL-2.0

mod common;
use common::{grant, start};
use ouro::{
    Address, Change, Engine, Identity, Notice, Record, Refusal, Right, Schema, Shape, Value,
    standard,
};

const TY: &str = "garden.Tray.v1.state";

fn key() -> Address {
    Address::new(TY, "orchids")
}
fn report(n: u64) -> Record {
    Record::new(key()).with("level", Value::Count(n))
}

fn setup() -> (Engine, Identity, Identity) {
    let (mut engine, owner) = start();
    let reader = engine.enroll(&owner, "reader").unwrap();
    let schema = Schema::new(TY, "A water level.")
        .field("level", Shape::Count)
        .fresh_for(5)
        .unwrap();
    engine.apply(&[&owner], Change::Define(schema)).unwrap();
    for right in [
        Right::Operate(key()),
        Right::See(key()),
        Right::Track(key()),
        Right::Remove(key()),
    ] {
        grant(&mut engine, &owner, &owner, right);
    }
    (engine, owner, reader)
}

#[test]
fn the_observer_gets_no_signal_for_disallowed_data_or_private_attempts() {
    let (mut engine, owner, reader) = setup();
    let mut watch = engine.ring(&[&reader]).watch().unwrap();
    engine.apply(&[&owner], Change::put(report(10))).unwrap();
    grant(&mut engine, &owner, &reader, Right::Inspect(key()));
    grant(&mut engine, &owner, &reader, Right::Track(key()));
    assert!(watch.poll(&engine.ring(&[&reader])).unwrap().is_empty());
    grant(&mut engine, &owner, &reader, Right::See(key()));
    let changes = watch.poll(&engine.ring(&[&reader])).unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].status.as_ref().unwrap().version.number(), 1);
    assert_eq!(
        changes[0].reading.as_ref().unwrap().fields(),
        &report(10).fields
    );
    // A fresh report can carry the same value. Tracking reveals precisely
    // this activity. A refusal under a different identity must stay private.
    engine.apply(&[&owner], Change::put(report(10))).unwrap();
    assert_eq!(watch.poll(&engine.ring(&[&reader])).unwrap().len(), 1);
    let intruder = engine.enroll(&owner, "other").unwrap();
    assert!(engine.apply(&[&intruder], Change::put(report(0))).is_err());
    assert!(watch.poll(&engine.ring(&[&reader])).unwrap().is_empty());
    for right in [Right::Track(key()), Right::Inspect(key())] {
        engine
            .apply(&[&owner], Change::Revoke(reader.name().into(), right))
            .unwrap();
    }
    // An intervening edit to now-private fields cannot appear in a notice.
    engine.apply(&[&owner], Change::put(report(222))).unwrap();
    let changes = watch.poll(&engine.ring(&[&reader])).unwrap();
    assert_eq!(changes.len(), 1);
    assert!(changes[0].status.is_none());
    assert!(changes[0].reading.as_ref().unwrap().fields().is_empty());
    engine.apply(&[&owner], Change::put(report(333))).unwrap();
    assert!(watch.poll(&engine.ring(&[&reader])).unwrap().is_empty());
}

#[test]
fn loss_of_visibility_has_one_shape_and_is_reported_once() {
    for action in ["expire", "revoke", "withdraw", "remove"] {
        let (mut engine, owner, reader) = setup();
        grant(&mut engine, &owner, &reader, Right::See(key()));
        engine.apply(&[&owner], Change::put(report(4))).unwrap();
        let mut watch = engine.ring(&[&reader]).watch().unwrap();
        let v = |engine: &Engine| engine.ring(&[&owner]).status(&key()).unwrap().version;
        match action {
            "expire" => {
                engine.apply(&[&owner], Change::Advance(5)).unwrap();
            }
            "revoke" => {
                engine
                    .apply(
                        &[&owner],
                        Change::Revoke(reader.name().into(), Right::See(key())),
                    )
                    .unwrap();
            }
            _ => {
                engine
                    .apply(&[&owner], Change::Withdraw(v(&engine)))
                    .unwrap();
                if action == "remove" {
                    engine.apply(&[&owner], Change::Remove(v(&engine))).unwrap();
                }
            }
        }
        assert_eq!(
            watch.poll(&engine.ring(&[&reader])).unwrap(),
            [Notice {
                address: key(),
                reading: None,
                status: None
            }]
        );
        assert!(watch.poll(&engine.ring(&[&reader])).unwrap().is_empty());
        assert_eq!(watch.view(), &engine.ring(&[&reader]).view());
    }
}

#[test]
fn watch_cannot_switch_engine_or_drop_a_participant_and_edits_coalesce() {
    let (mut engine, owner, reader) = setup();
    let (other, other_owner, twin) = setup();
    grant(&mut engine, &owner, &reader, Right::See(key()));
    grant(&mut engine, &owner, &reader, Right::Inspect(key()));
    grant(&mut engine, &owner, &owner, Right::Inspect(key()));
    assert!(engine.ring(&[]).watch().is_err());
    assert!(engine.ring(&[&twin]).watch().is_err());
    let mut watch = engine.ring(&[&reader, &owner]).watch().unwrap();
    for n in 1..=3 {
        engine.apply(&[&owner], Change::put(report(n))).unwrap();
    }
    for ring in [
        engine.ring(&[&owner]),
        engine.ring(&[&twin, &owner]),
        engine.ring(&[&owner, &reader]),
        other.ring(&[&twin, &other_owner]),
    ] {
        assert_eq!(watch.poll(&ring), Err(Refusal::Denied));
    }
    assert!(watch.view().get(&key()).is_none());
    let chain = [&reader, &owner];
    let changes = watch.poll(&engine.ring(&chain)).unwrap();
    assert_eq!(changes.len(), 1);
    assert_eq!(
        changes[0].reading.as_ref().unwrap().fields(),
        &report(3).fields
    );
    assert_eq!(watch.view(), &engine.ring(&chain).view());
}

#[test]
fn disappearing_targets_leave_no_live_link_or_route_and_private_links_stay_quiet() {
    let (mut engine, owner, reader) = setup();
    let room = Address::new(standard::SYSTEM, "room");
    for who in [&owner, &reader] {
        grant(&mut engine, &owner, who, Right::See(room.clone()));
        grant(&mut engine, &owner, who, Right::See(key()));
    }
    let link = Right::Link(room.clone(), key());
    grant(&mut engine, &owner, &owner, link.clone());
    grant(&mut engine, &owner, &owner, Right::Operate(room.clone()));
    engine.apply(&[&owner], Change::put(report(1))).unwrap();
    engine
        .apply(
            &[&owner],
            Change::put(standard::system("room", "A room.", [])),
        )
        .unwrap();
    let mut watch = engine.ring(&[&reader]).watch().unwrap();
    engine
        .apply(
            &[&owner],
            Change::put(standard::system("room", "A room.", [key()])),
        )
        .unwrap();
    assert!(watch.poll(&engine.ring(&[&reader])).unwrap().is_empty());
    grant(&mut engine, &owner, &reader, link);
    assert_eq!(watch.poll(&engine.ring(&[&reader])).unwrap().len(), 1);
    assert!(watch.view().below(&room).get(&key()).is_some());
    engine.apply(&[&owner], Change::Advance(5)).unwrap();
    let notices = watch.poll(&engine.ring(&[&reader])).unwrap();
    assert_eq!(notices.len(), 2);
    assert!(notices[0].address < notices[1].address);
    assert!(watch.view().below(&room).get(&key()).is_none());
    let expected = engine.ring(&[&owner]).status(&key()).unwrap().version;
    let routed = Change::Edit {
        record: report(2),
        expected: Some(expected),
        via: Some(room.clone()),
    };
    assert_eq!(
        engine.apply(&[&owner], routed).unwrap_err(),
        Refusal::Denied
    );
    assert_eq!(
        engine
            .apply(
                &[&owner],
                Change::put(standard::system("room", "A room.", [key()]))
            )
            .unwrap_err(),
        Refusal::InvalidRecord
    );
    engine.apply(&[&owner], Change::put(report(2))).unwrap();
    assert_eq!(watch.poll(&engine.ring(&[&reader])).unwrap().len(), 2);
    assert!(watch.view().below(&room).get(&key()).is_some());
}

#[test]
fn tracking_and_cleanup_are_separate_from_editing_for_every_participant() {
    let (mut engine, owner, reader) = setup();
    grant(&mut engine, &owner, &reader, Right::Operate(key()));
    grant(&mut engine, &owner, &reader, Right::See(key()));
    engine.apply(&[&owner], Change::put(report(3))).unwrap();
    let v = engine.ring(&[&owner]).status(&key()).unwrap().version;
    assert_eq!(
        engine
            .apply(&[&reader, &owner], Change::replace(v.clone(), report(7)))
            .unwrap_err(),
        Refusal::Denied
    );
    grant(&mut engine, &owner, &reader, Right::Track(key()));
    assert_eq!(
        engine
            .apply(&[&reader, &owner], Change::Withdraw(v.clone()))
            .unwrap_err(),
        Refusal::Denied
    );
    assert_eq!(
        engine
            .apply(&[&reader], Change::Hold(v.clone()))
            .unwrap_err(),
        Refusal::Denied
    );
    engine
        .apply(&[&reader, &owner], Change::replace(v, report(7)))
        .unwrap();
    assert!(
        engine
            .ring(&[&reader])
            .view()
            .get(&key())
            .unwrap()
            .fields()
            .is_empty()
    );
}

#[test]
fn samples_bind_the_reader_recheck_grants_and_retain_status_only_rows() {
    use ouro::client::watch::{Event, Observe, Samples};
    let (mut engine, owner, reader) = setup();
    for right in [
        Right::See(key()),
        Right::Track(key()),
        Right::Inspect(key()),
    ] {
        grant(&mut engine, &owner, &reader, right);
    }
    engine.apply(&[&owner], Change::put(report(12))).unwrap();
    engine.apply(&[&owner], Change::Advance(5)).unwrap();
    let mut samples = Samples::default();
    let first = samples.observe(&engine.ring(&[&reader])).unwrap();
    assert!(
        matches!(first.as_slice(), [Event::Snapshot(rows)] if rows.len()==1 && rows[0].reading.is_none() && rows[0].status.is_some())
    );
    assert_eq!(
        samples.observe(&engine.ring(&[&owner])),
        Err(Refusal::Denied)
    );
    let (other, _, namesake) = setup();
    assert_eq!(
        samples.observe(&other.ring(&[&namesake])),
        Err(Refusal::Denied)
    );
    assert!(
        samples
            .observe(&engine.ring(&[&reader]))
            .unwrap()
            .is_empty()
    );
    engine
        .apply(
            &[&owner],
            Change::Revoke(reader.name().into(), Right::See(key())),
        )
        .unwrap();
    let changes = samples.observe(&engine.ring(&[&reader])).unwrap();
    assert!(
        matches!(changes.as_slice(),[Event::Deleted(row)] if row.address==key() && row.reading.is_none() && row.status.is_none())
    );
    assert!(
        samples
            .observe(&engine.ring(&[&reader]))
            .unwrap()
            .is_empty()
    );
}
