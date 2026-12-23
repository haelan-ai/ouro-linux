// SPDX-License-Identifier: MPL-2.0

mod common;

use common::{grant, start};
use ouro::{Address, Cause, Change, Refusal, Right, Value, standard};

#[test]
fn a_credential_has_one_issuer_and_can_never_enroll_itself() {
    let (mut engine, owner) = start();
    let (_, stranger) = start();
    assert_eq!(owner.name(), stranger.name());
    let change = Change::Enroll("guest".into());
    assert_eq!(
        engine.apply(&[&stranger], change.clone()).unwrap_err(),
        Refusal::Denied
    );
    assert_eq!(
        engine.history(&owner).unwrap().last().unwrap().cause,
        Cause::Call(vec![None])
    );
    assert!(engine.history(&stranger).is_none());
    assert_eq!(engine.ring(&[&stranger]).view().records().count(), 0);

    let guest = engine.enroll(&owner, "guest").unwrap();
    assert!(engine.history(&guest).is_none());
    assert_eq!(
        engine.apply(&[&owner], change).unwrap_err(),
        Refusal::InvalidPrincipal
    );
    let power = Change::Grant(
        "guest".into(),
        Right::Operate(Address::new(standard::SYSTEM, "beds")),
    );
    for chain in [
        vec![],
        vec![&guest],
        vec![&owner, &guest],
        vec![&guest, &owner],
    ] {
        assert_eq!(
            engine.apply(&chain, power.clone()).unwrap_err(),
            Refusal::Denied
        );
    }
}

#[test]
fn hiding_an_intermediate_record_hides_the_path_even_when_both_ends_are_known() {
    let (mut engine, owner) = start();
    let viewer = engine.enroll(&owner, "viewer").unwrap();
    let leaf = standard::system("leaf", "Grow.", []);
    let middle = standard::system("middle", "Support a leaf.", [leaf.address.clone()]);
    let root = standard::system("root", "Support the plant.", [middle.address.clone()]);
    for record in [&leaf, &middle, &root] {
        let key = &record.address;
        grant(&mut engine, &owner, &owner, Right::Operate(key.clone()));
        grant(&mut engine, &owner, &owner, Right::See(key.clone()));
        for to in record.members() {
            for who in [&owner, &viewer] {
                grant(
                    &mut engine,
                    &owner,
                    who,
                    Right::Link(key.clone(), to.clone()),
                );
            }
        }
        engine
            .apply(&[&owner], Change::put(record.clone()))
            .unwrap();
    }
    for address in [&root.address, &leaf.address] {
        grant(&mut engine, &owner, &viewer, Right::See(address.clone()));
    }
    grant(
        &mut engine,
        &owner,
        &viewer,
        Right::Inspect(middle.address.clone()),
    );
    let before = engine.ring(&[&viewer]).view();
    assert_eq!(before.records().count(), 2);
    assert_eq!(before.below(&root.address).records().count(), 1);
    assert!(
        before
            .get(&root.address)
            .unwrap()
            .members()
            .next()
            .is_none()
    );
    let changed = standard::system("middle", "A private revision.", []);
    engine.apply(&[&owner], Change::put(changed)).unwrap();
    assert_eq!(before, engine.ring(&[&viewer]).view());
    engine
        .apply(&[&owner], Change::put(middle.clone()))
        .unwrap();
    grant(
        &mut engine,
        &owner,
        &viewer,
        Right::See(middle.address.clone()),
    );
    let shown = engine.ring(&[&viewer]).view().below(&root.address);
    assert_eq!(shown.records().count(), 3);
    assert!(
        shown
            .get(&leaf.address)
            .unwrap()
            .fields()
            .get("purpose")
            .is_none()
    );
    assert_eq!(
        shown.get(&middle.address).unwrap().fields()["purpose"],
        Value::Text("Support a leaf.".into())
    );
}

#[test]
fn each_writer_needs_permission_to_publish_the_link_and_see_its_target() {
    let (mut engine, owner) = start();
    let writer = engine.enroll(&owner, "writer").unwrap();
    let child = standard::system("child", "Grow.", []);
    let parent = standard::system("parent", "Sustain growth.", [child.address.clone()]);
    let put = Change::put(parent.clone());
    grant(
        &mut engine,
        &owner,
        &writer,
        Right::Operate(parent.address.clone()),
    );
    assert_eq!(
        engine.apply(&[&writer], put.clone()).unwrap_err(),
        Refusal::Denied
    );
    grant(
        &mut engine,
        &owner,
        &writer,
        Right::Link(parent.address.clone(), child.address.clone()),
    );
    assert_eq!(
        engine.apply(&[&writer], put.clone()).unwrap_err(),
        Refusal::Denied
    );
    grant(
        &mut engine,
        &owner,
        &writer,
        Right::See(child.address.clone()),
    );
    assert_eq!(
        engine.apply(&[&writer], put.clone()).unwrap_err(),
        Refusal::InvalidRecord
    );
    grant(
        &mut engine,
        &owner,
        &owner,
        Right::Operate(child.address.clone()),
    );
    engine.apply(&[&owner], Change::put(child.clone())).unwrap();
    engine.apply(&[&writer], put).unwrap();
    assert_eq!(
        engine.apply(&[&writer], Change::put(child)).unwrap_err(),
        Refusal::Denied
    );
}

#[test]
fn both_delegates_need_current_grants_even_after_a_successful_write() {
    let (mut engine, owner) = start();
    let a = engine.enroll(&owner, "iris").unwrap();
    let b = engine.enroll(&owner, "rose").unwrap();
    let record = standard::system("bed", "Grow.", []);
    let op = Right::Operate(record.address.clone());
    grant(&mut engine, &owner, &a, op.clone());
    grant(&mut engine, &owner, &a, Right::See(record.address.clone()));
    grant(
        &mut engine,
        &owner,
        &a,
        Right::Inspect(record.address.clone()),
    );
    let put = Change::put(record.clone());
    let start = engine.history(&owner).unwrap().len();
    assert_eq!(
        engine.apply(&[&a, &b], put.clone()).unwrap_err(),
        Refusal::Denied
    );
    grant(&mut engine, &owner, &b, op.clone());
    engine.apply(&[&a, &b], put).unwrap();
    let remembered = engine.ring(&[&a]).view();
    engine
        .apply(&[&owner], Change::Revoke(a.name().into(), op))
        .unwrap();
    let next = Change::put(standard::system("bed", "Different purpose.", []));
    assert_eq!(
        engine.apply(&[&a, &b], next.clone()).unwrap_err(),
        Refusal::Denied
    );
    assert_eq!(engine.ring(&[&a]).view(), remembered);
    let events = &engine.history(&owner).unwrap()[start..];
    assert_eq!(events.len(), 5);
    assert_eq!(events[0].decision, Err(Refusal::Denied));
    assert_eq!(events[2].decision, Ok(()));
    assert_eq!(events[4].decision, Err(Refusal::Denied));
    assert_eq!(events[4].change, next);
    assert_eq!(
        events[4].cause,
        Cause::Call(vec![Some("iris".into()), Some("rose".into())])
    );
}

#[test]
fn cycles_and_shared_members_do_not_duplicate_records_or_convey_authority() {
    let (mut engine, owner) = start();
    let parts = ["a", "b", "c"].map(|name| standard::system(name, "Grow.", []));
    for part in &parts {
        grant(
            &mut engine,
            &owner,
            &owner,
            Right::Operate(part.address.clone()),
        );
        grant(
            &mut engine,
            &owner,
            &owner,
            Right::See(part.address.clone()),
        );
        engine.apply(&[&owner], Change::put(part.clone())).unwrap();
    }
    for part in &parts {
        for target in &parts {
            grant(
                &mut engine,
                &owner,
                &owner,
                Right::Link(part.address.clone(), target.address.clone()),
            );
        }
        let connected = standard::system(
            &part.address.id,
            "Grow.",
            parts.iter().map(|p| p.address.clone()),
        );
        engine.apply(&[&owner], Change::put(connected)).unwrap();
    }
    let target = &parts[2];
    let root = &parts[0].address;
    engine
        .apply(
            &[&owner],
            Change::Revoke(owner.name().into(), Right::Operate(target.address.clone())),
        )
        .unwrap();
    let shown = engine.ring(&[&owner]).view().below(root);
    assert_eq!(shown.records().count(), 3);
    assert_eq!(
        shown.records().map(|r| r.members().count()).sum::<usize>(),
        9
    );
    assert_eq!(
        engine
            .apply(&[&owner], Change::through(root.clone(), target.clone()))
            .unwrap_err(),
        Refusal::Denied
    );
}
