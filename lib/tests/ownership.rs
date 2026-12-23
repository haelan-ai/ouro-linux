// SPDX-License-Identifier: MPL-2.0

mod common;
use common::{grant, start};
use ouro::{
    Address, Change, Engine, Identity, Record, Refusal, Right, Schema, Shape, Value, standard,
};

const TYPE: &str = "garden.bed.Meter.v1.telemetry";
const SIDE: &str = "garden.bed.Meter.v1.state";

fn garden() -> (Engine, Identity, Identity, Identity) {
    let (mut engine, steward) = start();
    let first = engine.enroll(&steward, "first").unwrap();
    let second = engine.enroll(&steward, "second").unwrap();
    for name in [TYPE, SIDE] {
        let schema = Schema::new(name, "Number of events.")
            .exclusive()
            .field("total", Shape::Count);
        engine.apply(&[&steward], Change::Define(schema)).unwrap();
    }
    for who in [&first, &second] {
        grant(&mut engine, &steward, who, Right::Claim(TYPE.into()));
        grant(&mut engine, &steward, who, Right::Operate(source()));
    }
    (engine, steward, first, second)
}

fn source() -> Address {
    Address::new(TYPE, "east")
}

fn report(n: u64) -> Record {
    Record::new(source()).with("total", Value::Count(n))
}

fn allow_read(engine: &mut Engine, steward: &Identity, key: &Address) {
    grant(engine, steward, steward, Right::See(key.clone()));
    grant(engine, steward, steward, Right::Inspect(key.clone()));
}

#[test]
fn competing_writers_cannot_bypass_the_claim_or_move_it_to_another_collection() {
    let (mut engine, steward, a, b) = garden();
    let write = Change::put(report(1));
    assert_eq!(
        engine.apply(&[&a], write.clone()).unwrap_err(),
        Refusal::Denied
    );
    assert_eq!(
        engine
            .apply(&[&a, &b], Change::Claim(TYPE.into()))
            .unwrap_err(),
        Refusal::Denied
    );
    let writer = engine.claim(&a, TYPE).unwrap();
    assert_eq!(engine.claim(&a, TYPE).unwrap_err(), Refusal::Denied);
    assert_eq!(engine.claim(&b, TYPE).unwrap_err(), Refusal::Denied);
    assert_eq!(
        engine.apply(&[&a], write.clone()).unwrap_err(),
        Refusal::Denied
    );
    assert_eq!(
        writer.apply(&mut engine, &[&b], write.clone()),
        Err(Refusal::Denied)
    );
    assert_eq!(
        writer.apply(&mut engine, &[&a, &b], write.clone()),
        Err(Refusal::Denied)
    );
    assert_eq!(writer.relinquish(&mut engine, &b), Err(Refusal::Denied));
    assert_eq!(
        engine
            .apply(&[&a], Change::Relinquish(TYPE.into()))
            .unwrap_err(),
        Refusal::Denied
    );
    let mut west = report(2);
    west.address.id = "west".into();
    assert_eq!(
        writer.apply(&mut engine, &[&a], Change::put(west)),
        Err(Refusal::Denied)
    );
    let mut other = report(3);
    other.address.type_name = SIDE.into();
    assert!(engine.claim(&a, SIDE).is_err());
    grant(&mut engine, &steward, &a, Right::Claim(SIDE.into()));
    grant(
        &mut engine,
        &steward,
        &a,
        Right::Operate(other.address.clone()),
    );
    let second = engine.claim(&a, SIDE).unwrap();
    assert_eq!(
        writer.apply(&mut engine, &[&a], Change::put(other.clone())),
        Err(Refusal::Denied)
    );
    second
        .apply(&mut engine, &[&a], Change::put(other))
        .unwrap();
    writer.apply(&mut engine, &[&a], write.clone()).unwrap();
    let (mut foreign, _, twin, _) = garden();
    let local = foreign.claim(&twin, TYPE).unwrap();
    assert_eq!(local.claim(), writer.claim());
    assert_eq!(
        writer.apply(&mut foreign, &[&twin], write.clone()),
        Err(Refusal::Denied)
    );
    assert_eq!(
        local.apply(&mut engine, &[&a], write.clone()),
        Err(Refusal::Denied)
    );
    assert_eq!(
        writer.apply(&mut engine, &[&twin], write),
        Err(Refusal::Denied)
    );
}

#[test]
fn claims_never_replace_address_or_route_checks_and_only_a_live_grant_works() {
    let (mut engine, steward, a, b) = garden();
    let writer = engine.claim(&a, TYPE).unwrap();
    let write = Change::put(report(10));
    writer.apply(&mut engine, &[&b, &a], write.clone()).unwrap();
    let via = Change::through(source(), report(11));
    assert_eq!(
        writer.apply(&mut engine, &[&b, &a], via.clone()),
        Err(Refusal::Denied)
    );
    for who in [&a, &b] {
        grant(&mut engine, &steward, who, Right::See(source()));
    }
    writer.apply(&mut engine, &[&b, &a], via.clone()).unwrap();
    for actor in [&b, &a] {
        engine
            .apply(
                &[&steward],
                Change::Revoke(actor.name().into(), Right::Operate(source())),
            )
            .unwrap();
        for change in [write.clone(), via.clone()] {
            assert_eq!(
                writer.apply(&mut engine, &[&b, &a], change),
                Err(Refusal::Denied)
            );
        }
        assert!(!writer.ring(&engine, &[&b, &a]).may_operate(&source(), None));
        grant(&mut engine, &steward, actor, Right::Operate(source()));
    }
    engine
        .apply(
            &[&steward],
            Change::Revoke(b.name().into(), Right::Claim(TYPE.into())),
        )
        .unwrap();
    writer.apply(&mut engine, &[&a], write.clone()).unwrap();
    let start = engine.history(&steward).unwrap().len();
    engine
        .apply(
            &[&steward],
            Change::Revoke(a.name().into(), Right::Claim(TYPE.into())),
        )
        .unwrap();
    assert_eq!(
        writer.apply(&mut engine, &[&a], write),
        Err(Refusal::Denied)
    );
    assert_eq!(engine.claim(&a, TYPE).unwrap_err(), Refusal::Denied);
    let history = &engine.history(&steward).unwrap()[start..];
    assert_eq!(history.len(), 3);
    assert_eq!(history[1].claim.as_ref(), Some(writer.claim()));
    assert_eq!(history[1].decision, Err(Refusal::Denied));
}

#[test]
fn withdrawal_hides_the_former_report_and_reenrollment_cannot_revive_it() {
    let (mut engine, steward, a, b) = garden();
    let owner = standard::ownership(TYPE);
    let old = engine.claim(&a, TYPE).unwrap();
    old.apply(&mut engine, &[&a], Change::put(report(3)))
        .unwrap();
    assert!(engine.ring(&[&a]).view().get(&owner).is_none());
    assert!(engine.ring(&[&b]).view().get(&source()).is_none());
    allow_read(&mut engine, &steward, &owner);
    allow_read(&mut engine, &steward, &source());
    let before = engine.ring(&[&steward]).view();
    assert_eq!(
        before.get(&owner).unwrap().fields()["writer"],
        Value::Text(a.name().into())
    );
    assert!(before.get(&source()).is_some());
    old.relinquish(&mut engine, &a).unwrap();
    let empty = engine.ring(&[&steward]).view();
    assert!(empty.get(&source()).is_none());
    assert_eq!(
        empty.get(&owner).unwrap().fields()["writer"],
        Value::Text(String::new())
    );
    let next = engine.claim(&a, TYPE).unwrap();
    assert!(engine.ring(&[&steward]).view().get(&source()).is_none());
    assert_eq!(old.relinquish(&mut engine, &a), Err(Refusal::Denied));
    assert_eq!(
        old.apply(&mut engine, &[&a], Change::put(report(4))),
        Err(Refusal::Denied)
    );
    next.apply(&mut engine, &[&a], Change::put(report(5)))
        .unwrap();
    engine
        .apply(
            &[&steward],
            Change::Revoke(a.name().into(), Right::Claim(TYPE.into())),
        )
        .unwrap();
    let new = engine.claim(&b, TYPE).unwrap();
    assert_eq!(new.claim().generation, 3);
    assert!(engine.ring(&[&steward]).view().get(&source()).is_none());
    new.apply(&mut engine, &[&b], Change::put(report(9)))
        .unwrap();
    let now = engine.ring(&[&steward]).view();
    assert_eq!(
        now.get(&source()).unwrap().fields()["total"],
        Value::Count(9)
    );
    assert_eq!(
        before.get(&source()).unwrap().fields()["total"],
        Value::Count(3)
    );
    assert_eq!(
        now.get(&owner).unwrap().fields()["generation"],
        Value::Count(3)
    );
}

#[test]
fn only_explicit_exclusive_writable_collections_can_be_claimed() {
    let (mut engine, steward, a, _) = garden();
    for name in [
        standard::SYSTEM,
        standard::OWNERSHIP,
        standard::DEFINITION,
        "garden.bed",
        "garden.Meter.v1.telemetry",
    ] {
        let claim = Change::Grant(a.name().into(), Right::Claim(name.into()));
        assert_eq!(
            engine.apply(&[&steward], claim).unwrap_err(),
            Refusal::InvalidGrant
        );
    }
    let address = standard::ownership(TYPE);
    let forged = Change::Grant(steward.name().into(), Right::Operate(address.clone()));
    assert_eq!(
        engine.apply(&[&steward], forged).unwrap_err(),
        Refusal::InvalidGrant
    );
    assert_eq!(
        engine
            .apply(&[&steward], Change::put(Record::new(address)))
            .unwrap_err(),
        Refusal::Denied
    );
    let secret = Schema::new("garden.Code.v1.secret", "Locked.")
        .exclusive()
        .field("value", Shape::Text);
    assert_eq!(
        engine
            .apply(&[&steward], Change::Define(secret))
            .unwrap_err(),
        Refusal::InvalidDefinition
    );
}
