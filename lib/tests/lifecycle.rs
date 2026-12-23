// SPDX-License-Identifier: MPL-2.0

mod common;
use common::{DIGEST, grant, start};
use ouro::{
    Address, Cause, Change, Engine, Identity, Phase, Record, Refusal, Release, Right, Schema,
    Shape, Value, VerifiedImage, Version, standard,
};

const TYPE: &str = "garden.Tray.v1.state";

fn key() -> Address {
    Address::new(TYPE, "east")
}
fn schema() -> Schema {
    Schema::new(TYPE, "Water level in a tray.").field("level", Shape::Count)
}
fn report(n: u64) -> Record {
    Record::new(key()).with("level", Value::Count(n))
}
fn version(engine: &Engine, who: &Identity) -> Version {
    engine.ring(&[who]).status(&key()).unwrap().version
}

fn grant_editor(engine: &mut Engine, owner: &Identity, actor: &Identity) {
    for right in [
        Right::Operate(key()),
        Right::Track(key()),
        Right::See(key()),
        Right::Remove(key()),
    ] {
        grant(engine, owner, actor, right);
    }
}

fn setup(declaration: Schema) -> (Engine, Identity, Identity) {
    let (mut engine, owner) = start();
    engine
        .apply(&[&owner], Change::Define(declaration))
        .unwrap();
    let editor = engine.enroll(&owner, "editor").unwrap();
    grant_editor(&mut engine, &owner, &editor);
    (engine, owner, editor)
}

#[test]
fn two_editors_can_never_both_replace_the_version_they_read() {
    let (mut engine, owner, a) = setup(schema().versioned());
    let b = engine.enroll(&owner, "second").unwrap();
    grant_editor(&mut engine, &owner, &b);
    engine.apply(&[&a], Change::create(report(1))).unwrap();
    let first = version(&engine, &a);
    assert_eq!(first, version(&engine, &b));
    assert_eq!(first.number(), 1);
    assert_eq!(
        engine.apply(&[&b], Change::create(report(1))).unwrap_err(),
        Refusal::Conflict
    );
    engine
        .apply(&[&b], Change::replace(first.clone(), report(2)))
        .unwrap();
    assert_eq!(
        engine
            .apply(&[&a], Change::replace(first, report(3)))
            .unwrap_err(),
        Refusal::Conflict
    );
    for change in [Change::put(report(4)), Change::through(key(), report(4))] {
        assert_eq!(engine.apply(&[&a], change).unwrap_err(), Refusal::Denied);
    }
    let current = version(&engine, &b);
    assert_eq!(current.number(), 2);
    let invalid = Record::new(key()).with("level", Value::Flag(false));
    assert_eq!(
        engine
            .apply(&[&b], Change::replace(current.clone(), invalid))
            .unwrap_err(),
        Refusal::InvalidRecord
    );
    grant(&mut engine, &owner, &a, Right::Inspect(key()));
    assert_eq!(
        engine.ring(&[&a]).view().get(&key()).unwrap().fields(),
        &report(2).fields
    );
    assert_eq!(current, version(&engine, &b));
}

#[test]
fn versions_bind_engine_address_and_incarnation_without_supplying_a_grant() {
    let (mut engine, owner, actor) = setup(schema().versioned());
    let (mut other, _, twin) = setup(schema().versioned());
    engine.apply(&[&actor], Change::create(report(1))).unwrap();
    other.apply(&[&twin], Change::create(report(1))).unwrap();
    let saved = version(&engine, &actor);
    let foreign = version(&other, &twin);
    assert_ne!(saved, foreign);
    assert_eq!(
        engine
            .apply(&[&actor], Change::Withdraw(foreign))
            .unwrap_err(),
        Refusal::Conflict
    );

    let mut west = report(2);
    west.address.id = "west".into();
    for right in [
        Right::Operate(west.address.clone()),
        Right::Track(west.address.clone()),
        Right::See(west.address.clone()),
    ] {
        grant(&mut engine, &owner, &actor, right);
    }
    engine
        .apply(&[&actor], Change::create(west.clone()))
        .unwrap();
    assert_eq!(
        engine
            .apply(&[&actor], Change::replace(saved.clone(), west))
            .unwrap_err(),
        Refusal::Conflict
    );
    assert_eq!(
        engine
            .apply(&[&twin], Change::Withdraw(saved.clone()))
            .unwrap_err(),
        Refusal::Denied
    );
    assert_eq!(
        engine
            .apply(&[&actor], Change::Remove(saved.clone()))
            .unwrap_err(),
        Refusal::Conflict
    );
    engine
        .apply(&[&actor], Change::Withdraw(saved.clone()))
        .unwrap();
    let pending = version(&engine, &actor);
    engine
        .apply(&[&actor], Change::Remove(pending.clone()))
        .unwrap();
    assert!(engine.ring(&[&actor]).status(&key()).is_none());
    engine.apply(&[&actor], Change::create(report(1))).unwrap();
    assert!(version(&engine, &actor).number() > pending.number());
    assert_eq!(
        engine
            .apply(&[&actor], Change::replace(saved, report(9)))
            .unwrap_err(),
        Refusal::Conflict
    );
    let history = engine.history(&owner).unwrap();
    let event = history
        .iter()
        .find(|e| e.change == Change::Remove(pending.clone()))
        .unwrap();
    assert_eq!(event.cause, Cause::Call(vec![Some(actor.name().into())]));
    assert!(event.decision.is_ok());
    assert_eq!(history.last().unwrap().decision, Err(Refusal::Conflict));
    assert_eq!(
        history
            .iter()
            .filter(|e| e.change == Change::create(report(1)) && e.decision.is_ok())
            .count(),
        2
    );
}

#[test]
fn each_holder_must_finish_and_revocation_never_completes_work() {
    let (mut engine, owner, actor) = setup(schema());
    let [a, b, c] = ["a", "b", "c"].map(|name| engine.enroll(&owner, name).unwrap());
    engine.apply(&[&actor], Change::put(report(1))).unwrap();
    for worker in [&a, &b, &c] {
        for right in [
            Right::See(key()),
            Right::Track(key()),
            Right::Finalize(key()),
        ] {
            grant(&mut engine, &owner, worker, right);
        }
    }
    for worker in [&a, &b] {
        engine
            .apply(&[worker], Change::Hold(version(&engine, worker)))
            .unwrap();
        assert_eq!(
            engine
                .apply(&[worker], Change::Hold(version(&engine, worker)))
                .unwrap_err(),
            Refusal::Conflict
        );
    }
    assert!(
        engine
            .apply(&[&a, &b], Change::Hold(version(&engine, &a)))
            .is_err()
    );
    assert!(
        engine
            .apply(&[&a], Change::Finish(version(&engine, &a)))
            .is_err()
    );
    engine.apply(&[&actor], Change::put(report(2))).unwrap();
    engine
        .apply(&[&actor], Change::Withdraw(version(&engine, &actor)))
        .unwrap();
    let status = engine.ring(&[&a]).status(&key()).unwrap();
    assert_eq!((status.pending, status.phase), (2, Phase::Withdrawn));
    assert!(engine.ring(&[&actor]).view().get(&key()).is_none());
    for change in [
        Change::put(report(3)),
        Change::create(report(3)),
        Change::replace(status.version.clone(), report(3)),
    ] {
        assert!(engine.apply(&[&actor], change).is_err());
    }
    assert!(
        engine
            .apply(&[&c], Change::Hold(status.version.clone()))
            .is_err()
    );
    assert!(
        engine
            .apply(&[&c], Change::Finish(status.version.clone()))
            .is_err()
    );
    engine
        .apply(&[&a], Change::Finish(status.version.clone()))
        .unwrap();
    assert_eq!(
        engine
            .apply(&[&b], Change::Finish(status.version))
            .unwrap_err(),
        Refusal::Conflict
    );
    let last = version(&engine, &b);
    engine
        .apply(
            &[&owner],
            Change::Revoke("b".into(), Right::Finalize(key())),
        )
        .unwrap();
    assert_eq!(
        engine
            .apply(&[&b], Change::Finish(last.clone()))
            .unwrap_err(),
        Refusal::Denied
    );
    assert_eq!(
        engine
            .apply(&[&actor], Change::Remove(last.clone()))
            .unwrap_err(),
        Refusal::Pending
    );
    grant(&mut engine, &owner, &b, Right::Finalize(key()));
    engine.apply(&[&b], Change::Finish(last)).unwrap();
    engine
        .apply(&[&actor], Change::Remove(version(&engine, &actor)))
        .unwrap();
    assert!(engine.ring(&[&b]).status(&key()).is_none());
}

#[test]
fn the_deadline_is_exclusive_and_only_a_new_report_restores_freshness() {
    assert!(schema().fresh_for(0).is_none());
    let (mut engine, owner, actor) = setup(schema().fresh_for(5).unwrap());
    engine.apply(&[&actor], Change::put(report(10))).unwrap();
    assert_eq!(
        engine.apply(&[&actor], Change::Advance(5)).unwrap_err(),
        Refusal::Denied
    );
    engine.apply(&[&owner], Change::Advance(4)).unwrap();
    assert!(engine.ring(&[&actor]).view().get(&key()).is_some());
    engine.apply(&[&owner], Change::Advance(5)).unwrap();
    let at_five = engine.ring(&[&actor]).status(&key()).unwrap();
    assert_eq!(
        (at_five.phase, at_five.expires_at),
        (Phase::Expired, Some(5))
    );
    assert!(engine.ring(&[&actor]).view().get(&key()).is_none());
    for tick in [4, 5] {
        assert_eq!(
            engine.apply(&[&owner], Change::Advance(tick)).unwrap_err(),
            Refusal::InvalidTime
        );
    }
    assert_eq!(
        engine
            .apply(&[&actor], Change::create(report(11)))
            .unwrap_err(),
        Refusal::Conflict
    );
    engine
        .apply(&[&actor], Change::replace(at_five.version, report(11)))
        .unwrap();
    assert_eq!(
        engine.ring(&[&actor]).status(&key()).unwrap().expires_at,
        Some(10)
    );
    engine.apply(&[&owner], Change::Advance(30)).unwrap();
    engine.apply(&[&owner], Change::Advance(u64::MAX)).unwrap();
    let last = version(&engine, &actor);
    assert_eq!(
        engine
            .apply(&[&actor], Change::put(report(12)))
            .unwrap_err(),
        Refusal::InvalidTime
    );
    assert_eq!(version(&engine, &actor), last);
    let losses: Vec<_> = engine
        .history(&owner)
        .unwrap()
        .iter()
        .filter(|e| !e.expired.is_empty())
        .map(|e| (e.tick, e.expired.clone()))
        .collect();
    assert_eq!(losses, [(5, vec![key()]), (30, vec![key()])]);
}

#[test]
fn protected_records_and_managed_schemas_cannot_acquire_cleanup_or_edit_rights() {
    let (mut engine, owner) = start();
    for target in [
        Address::new(standard::SYSTEM, "engine"),
        Address::new(standard::SCHEMA, standard::SYSTEM),
        standard::ownership(TYPE),
        standard::count().address(),
    ] {
        for right in [
            Right::Track(target.clone()),
            Right::Remove(target.clone()),
            Right::Finalize(target.clone()),
        ] {
            assert_eq!(
                engine
                    .apply(&[&owner], Change::Grant(owner.name().into(), right))
                    .unwrap_err(),
                Refusal::InvalidGrant
            );
        }
    }
}

#[test]
fn the_release_binds_every_lifecycle_policy_and_grant() {
    let image = VerifiedImage::check(b"", DIGEST).unwrap();
    let release = |s, right| Release::default().schema(s).participant("worker", [right]);
    let approved = release(
        schema().versioned().fresh_for(2).unwrap(),
        Right::Track(key()),
    )
    .measure(&image);
    let options = [
        release(schema().fresh_for(2).unwrap(), Right::Track(key())),
        release(
            schema().versioned().fresh_for(3).unwrap(),
            Right::Track(key()),
        ),
        release(
            schema().versioned().fresh_for(2).unwrap(),
            Right::Finalize(key()),
        ),
        release(
            schema().versioned().fresh_for(2).unwrap(),
            Right::Remove(key()),
        ),
    ];
    for edited in options {
        assert_ne!(edited.measure(&image), approved);
    }
    let declaration = schema().versioned().fresh_for(2).unwrap();
    let description = declaration.description_record();
    assert_eq!(description.fields["versioned"], Value::Flag(true));
    assert_eq!(description.fields["fresh_ticks"], Value::Count(2));
}

#[test]
fn writer_turnover_does_not_transfer_the_old_handle_or_unfreeze_a_record() {
    let (mut engine, owner, primary) = setup(schema().exclusive().versioned());
    let spare = engine.enroll(&owner, "spare").unwrap();
    grant_editor(&mut engine, &owner, &spare);
    for who in [&primary, &spare] {
        grant(&mut engine, &owner, who, Right::Claim(TYPE.into()));
    }
    let writer = engine.claim(&primary, TYPE).unwrap();
    writer
        .apply(&mut engine, &[&primary], Change::create(report(1)))
        .unwrap();
    let v = version(&engine, &primary);
    writer.relinquish(&mut engine, &primary).unwrap();
    let next = engine.claim(&spare, TYPE).unwrap();
    assert_eq!(
        engine.ring(&[&spare]).status(&key()).unwrap().phase,
        Phase::WriterGone
    );
    assert_eq!(
        writer.apply(&mut engine, &[&primary], Change::Withdraw(v.clone())),
        Err(Refusal::Denied)
    );
    next.apply(&mut engine, &[&spare], Change::replace(v, report(2)))
        .unwrap();
    let v = version(&engine, &spare);
    next.apply(&mut engine, &[&spare], Change::Withdraw(v))
        .unwrap();
    next.relinquish(&mut engine, &spare).unwrap();
    let current = engine.claim(&primary, TYPE).unwrap();
    let v = version(&engine, &primary);
    assert_eq!(
        current.apply(
            &mut engine,
            &[&primary],
            Change::replace(v.clone(), report(3))
        ),
        Err(Refusal::Denied)
    );
    current
        .apply(&mut engine, &[&primary], Change::Remove(v))
        .unwrap();
}
