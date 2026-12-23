// SPDX-License-Identifier: MPL-2.0

mod common;
use common::{grant, start};
use ouro::engine::admission::{Invalid, Item, Submission, classify};
use ouro::{
    Address, Change, Engine, Identity, Record, Refusal, Reply, RequestStage, Right, Schema, Shape,
    Value, Writer, standard,
};

const QUESTION: &str = "garden.Vent.v1.check";
const ANSWER: &str = "garden.Inspection.v2.result";
const SETTING: &str = "garden.Vent.v1.configuration";

fn key(name: &str) -> Address {
    Address::new(name, "east")
}
fn note(name: &str) -> Record {
    Record::new(key(name)).with("note", Value::Text("east room".into()))
}
fn schema(name: &str) -> Schema {
    Schema::new(name, "One room.").field("note", Shape::Text)
}
fn inspect_schema(e: &mut Engine, root: &Identity, ty: &str) {
    let address = Address::new(standard::SCHEMA, ty);
    grant(e, root, root, Right::See(address.clone()));
    grant(e, root, root, Right::Inspect(address.clone()));
    assert_eq!(
        e.apply(
            &[root],
            Change::Grant(root.name().into(), Right::Track(address))
        )
        .unwrap_err(),
        Refusal::InvalidGrant
    );
}

fn read(e: &mut Engine, root: &Identity, id: &Identity, address: Address) {
    grant(e, root, id, Right::See(address.clone()));
    grant(e, root, id, Right::Inspect(address.clone()));
    grant(e, root, id, Right::Track(address));
}
fn garden() -> (Engine, Identity, Identity, Writer) {
    let (mut e, root) = start();
    let inspector = e.enroll(&root, "inspector").unwrap();
    e.apply(&[&root], Change::Define(schema(ANSWER).for_answers()))
        .unwrap();
    inspect_schema(&mut e, &root, ANSWER);
    e.apply(
        &[&root],
        Change::Define(schema(QUESTION).request(ANSWER, 2)),
    )
    .unwrap();
    e.apply(&[&root], Change::Define(schema(SETTING))).unwrap();
    grant(&mut e, &root, &inspector, Right::Claim(ANSWER.into()));
    grant(&mut e, &root, &inspector, Right::See(key(QUESTION)));
    grant(&mut e, &root, &inspector, Right::Operate(key(ANSWER)));
    let writer = e.claim(&inspector, ANSWER).unwrap();
    for ty in [QUESTION, ANSWER, SETTING] {
        read(&mut e, &root, &root, key(ty));
    }
    grant(&mut e, &root, &root, Right::Operate(key(QUESTION)));
    grant(&mut e, &root, &root, Right::Operate(key(SETTING)));
    (e, root, inspector, writer)
}

fn answer(reply: Reply) -> Change {
    Change::Answer {
        request: key(QUESTION),
        report: note(ANSWER),
        reply,
    }
}

#[test]
fn following_an_answer_needs_the_link_and_both_sides_of_the_outcome() {
    let (mut engine, root, inspector, writer) = garden();
    engine.apply(&[&root], Change::Ask(note(QUESTION))).unwrap();
    writer
        .apply(&mut engine, &[&inspector], answer(Reply::Done))
        .unwrap();
    grant(&mut engine, &root, &root, Right::History(key(ANSWER)));
    let cause = |e: &Engine| {
        e.ring(&[&root])
            .navigation()
            .why(&key(ANSWER))
            .unwrap()
            .request
    };
    assert_eq!(cause(&engine), None);
    grant(
        &mut engine,
        &root,
        &root,
        Right::Link(key(ANSWER), key(QUESTION)),
    );
    assert_eq!(cause(&engine), Some(key(QUESTION)));
    engine
        .apply(
            &[&root],
            Change::Revoke(root.name().into(), Right::Track(key(QUESTION))),
        )
        .unwrap();
    assert_eq!(cause(&engine), None);
}

#[test]
fn a_host_can_distinguish_admissions_even_with_the_same_writer_and_deadline() {
    use ouro::engine::request::Request;
    let reserve =
        || Request::reserve(&key(QUESTION), key(ANSWER), "inspector", 1, 10, true).unwrap();
    let first = reserve().identified(1);
    let mut progress = first.clone();
    progress.observe(&key(ANSWER), true, true, Some(Reply::Running));
    progress.observe(&key(ANSWER), true, true, Some(Reply::Done));
    assert_eq!(
        progress.stage(&1, true),
        RequestStage::Reported(Reply::Done)
    );
    assert_eq!(progress.identity(), first.identity());
    assert_ne!(progress.identity(), reserve().identified(2).identity());
}

#[test]
fn identical_questions_after_restart_have_distinct_receipts() {
    let (mut engine, steward, inspector, writer) = garden();
    let first = engine
        .submitter(&[&steward])
        .ask(note(QUESTION))
        .into_result()
        .unwrap();
    writer
        .apply(&mut engine, &[&inspector], answer(Reply::Done))
        .unwrap();
    assert_eq!(
        engine.ring(&[&steward]).follow(&first),
        Some(RequestStage::Reported(Reply::Done))
    );
    drop((engine, steward, inspector, writer));

    // Recreate both the grants and the exact question. The steward can
    // follow today's work. Only the Engine instance differs at admission.
    let (mut engine, steward, _, _) = garden();
    let second = engine
        .submitter(&[&steward])
        .ask(note(QUESTION))
        .into_result()
        .unwrap();
    assert_eq!(first.address(), second.address());
    assert_ne!(first, second);
    assert_eq!(engine.ring(&[&steward]).follow(&first), None);
    assert_eq!(
        engine.ring(&[&steward]).follow(&second),
        Some(RequestStage::Waiting)
    );
}

#[test]
fn a_receipt_follows_an_admission_without_carrying_the_readers_grants() {
    let (mut e, root, _, _) = garden();
    let gardener = e.enroll(&root, "gardener").unwrap();
    grant(&mut e, &root, &gardener, Right::Operate(key(QUESTION)));
    // Even a submitter with no read access gets the address they supplied.
    let receipt = e
        .submitter(&[&gardener])
        .ask(note(QUESTION))
        .into_result()
        .unwrap();
    assert_eq!(receipt.address(), &key(QUESTION));
    assert_eq!(e.ring(&[&gardener]).follow(&receipt), None);
    assert_eq!(
        e.ring(&[&root]).follow(&receipt),
        Some(RequestStage::Waiting)
    );
    for ty in [QUESTION, ANSWER] {
        read(&mut e, &root, &gardener, key(ty));
    }
    for ty in [QUESTION, ANSWER] {
        for right in [
            Right::See(key(ty)),
            Right::Inspect(key(ty)),
            Right::Track(key(ty)),
        ] {
            e.apply(
                &[&root],
                Change::Revoke(gardener.name().into(), right.clone()),
            )
            .unwrap();
            assert_eq!(e.ring(&[&gardener]).follow(&receipt), None);
            assert_eq!(e.ring(&[&root, &gardener]).follow(&receipt), None);
            grant(&mut e, &root, &gardener, right);
            assert_eq!(
                e.ring(&[&gardener]).follow(&receipt),
                Some(RequestStage::Waiting)
            );
        }
    }
    e.apply(&[&root], Change::Advance(2)).unwrap();
    assert_eq!(
        e.ring(&[&gardener]).follow(&receipt),
        Some(RequestStage::Expired)
    );
}

#[test]
fn a_configuration_has_one_decision_and_cannot_contain_work() {
    let (mut e, root, _, _) = garden();
    let setting = note(SETTING);
    let other = Record::new(Address::new(SETTING, "west"));
    grant(&mut e, &root, &root, Right::Operate(other.address.clone()));
    for changes in [
        vec![],
        vec![setting.clone(), setting.clone()],
        vec![setting.clone(), other],
        vec![setting.clone(), note(QUESTION)],
    ] {
        assert!(e.apply(&[&root], Change::Configure(changes)).is_err());
        assert!(e.ring(&[&root]).status(&setting.address).is_none());
    }
    let before = e.history(&root).unwrap().len();
    let mut second = setting.clone();
    second.address.id = "west".into();
    e.apply(
        &[&root],
        Change::Configure(vec![setting.clone(), second.clone()]),
    )
    .unwrap();
    assert_eq!(e.history(&root).unwrap().len(), before + 1);
    // Writing the second room still discloses nothing about it.
    assert!(e.ring(&[&root]).view().get(&second.address).is_none());
    read(&mut e, &root, &root, second.address.clone());
    for row in [setting, second] {
        assert_eq!(
            e.ring(&[&root]).view().get(&row.address).unwrap().fields(),
            &row.fields
        );
    }
}

#[test]
fn only_one_bounded_request_can_be_delegated() {
    use Item::*;
    assert_eq!(classify([Request], true), Ok(Submission::Request));
    assert_eq!(
        classify([Setting, Setting], false),
        Ok(Submission::Configuration)
    );
    assert_eq!(
        classify([Setting], true),
        Err(Invalid::DelegatedConfiguration)
    );
    assert_eq!(classify([], false), Err(Invalid::Empty));
    assert_eq!(
        classify([DeleteRequest], false),
        Err(Invalid::DeleteRequest)
    );
    for mixed in [[Request, Setting], [Setting, Request], [Request, Request]] {
        assert_eq!(classify(mixed, false), Err(Invalid::Mixed));
    }
}

#[test]
fn a_binding_needs_an_opted_in_destination_and_a_positive_lifetime() {
    let (mut e, root) = start();
    for ty in [SETTING, ANSWER] {
        let candidate = if ty == ANSWER {
            schema(ty).for_answers()
        } else {
            schema(ty)
        };
        e.apply(&[&root], Change::Define(candidate)).unwrap();
        let declaration = Change::Define(schema(QUESTION).request(ty, 2));
        assert!(e.apply(&[&root], declaration.clone()).is_err());
        inspect_schema(&mut e, &root, ty);
        if ty == SETTING {
            assert!(e.apply(&[&root], declaration).is_err());
        }
    }
    for invalid in [
        schema(QUESTION).request(ANSWER, 0),
        schema(SETTING).request(ANSWER, 2),
        schema(QUESTION).request(ANSWER, 2).exclusive(),
    ] {
        assert!(e.apply(&[&root], Change::Define(invalid)).is_err());
    }
    e.apply(
        &[&root],
        Change::Define(schema(QUESTION).request(ANSWER, 2)),
    )
    .unwrap();
    assert!(
        e.apply(
            &[&root],
            Change::Define(schema("garden.Other.v1.action").request(ANSWER, 2))
        )
        .is_err()
    );
}

#[test]
fn neither_an_ordinary_write_nor_a_foreign_id_can_answer() {
    let (mut e, root, who, w) = garden();
    assert!(e.apply(&[&root], Change::put(note(QUESTION))).is_err());
    assert!(w.apply(&mut e, &[&who], Change::put(note(ANSWER))).is_err());
    assert!(w.apply(&mut e, &[&who], answer(Reply::Done)).is_err());
    e.apply(&[&root], Change::Ask(note(QUESTION))).unwrap();
    assert!(e.apply(&[&root], Change::Ask(note(QUESTION))).is_err());
    let mut other = note(ANSWER);
    other.address.id = "west".into();
    grant(&mut e, &root, &who, Right::Operate(other.address.clone()));
    assert!(
        w.apply(
            &mut e,
            &[&who],
            Change::Answer {
                request: key(QUESTION),
                report: other,
                reply: Reply::Done
            }
        )
        .is_err()
    );
    assert_eq!(
        e.ring(&[&root]).outcome(&key(QUESTION)),
        Some(RequestStage::Waiting)
    );
    assert!(w.apply(&mut e, &[&who], Change::put(note(ANSWER))).is_err());
    w.apply(&mut e, &[&who], answer(Reply::Failed)).unwrap();
    assert!(w.apply(&mut e, &[&who], answer(Reply::Running)).is_err());
    assert_eq!(
        e.ring(&[&root]).outcome(&key(QUESTION)),
        Some(RequestStage::Reported(Reply::Failed))
    );
}

#[test]
fn progress_does_not_extend_the_deadline_or_supply_observation_rights() {
    let (mut e, root, who, w) = garden();
    e.apply(&[&root], Change::Ask(note(QUESTION))).unwrap();
    e.apply(&[&root], Change::Advance(1)).unwrap();
    w.apply(&mut e, &[&who], answer(Reply::Running)).unwrap();
    assert_eq!(
        e.ring(&[&root]).status(&key(ANSWER)).unwrap().expires_at,
        Some(2)
    );
    for ty in [QUESTION, ANSWER] {
        for right in [
            Right::See(key(ty)),
            Right::Inspect(key(ty)),
            Right::Track(key(ty)),
        ] {
            e.apply(&[&root], Change::Revoke(root.name().into(), right.clone()))
                .unwrap();
            assert_eq!(e.ring(&[&root]).outcome(&key(QUESTION)), None);
            grant(&mut e, &root, &root, right);
        }
    }
    e.apply(&[&root], Change::Advance(2)).unwrap();
    assert_eq!(
        w.apply(&mut e, &[&who], answer(Reply::Done)),
        Err(Refusal::Denied)
    );
    assert_eq!(
        e.ring(&[&root]).outcome(&key(QUESTION)),
        Some(RequestStage::Expired)
    );
    for ty in [QUESTION, ANSWER] {
        assert!(e.ring(&[&root]).view().get(&key(ty)).is_none());
    }
}

#[test]
fn reacquiring_a_claim_cannot_resume_a_question() {
    let (mut e, root, who, w) = garden();
    e.apply(&[&root], Change::Ask(note(QUESTION))).unwrap();
    w.apply(&mut e, &[&who], answer(Reply::Running)).unwrap();
    w.relinquish(&mut e, &who).unwrap();
    let next = e.claim(&who, ANSWER).unwrap();
    for handle in [w, next] {
        assert_eq!(
            handle.apply(&mut e, &[&who], answer(Reply::Done)),
            Err(Refusal::Denied)
        );
    }
    assert_eq!(
        e.ring(&[&root]).outcome(&key(QUESTION)),
        Some(RequestStage::Closed)
    );
}
#[test]
fn acknowledging_a_request_cannot_reopen_delegation() {
    let (mut e, root, who, writer) = garden();
    e.apply(&[&root], Change::Ask(note(QUESTION))).unwrap();
    writer
        .apply(&mut e, &[&who], answer(Reply::Running))
        .unwrap();
    writer
        .apply(&mut e, &[&who], answer(Reply::Acknowledged))
        .unwrap();
    assert_eq!(
        writer.apply(&mut e, &[&who], answer(Reply::Running)),
        Err(Refusal::Denied)
    );
    assert_eq!(
        e.ring(&[&root]).outcome(&key(QUESTION)),
        Some(RequestStage::Reported(Reply::Acknowledged))
    );
    writer.apply(&mut e, &[&who], answer(Reply::Done)).unwrap();
    assert_eq!(
        e.ring(&[&root]).outcome(&key(QUESTION)),
        Some(RequestStage::Reported(Reply::Done))
    );
}

#[test]
fn revocation_during_inspection_blocks_the_next_report() {
    let (mut e, root, who, writer) = garden();
    e.apply(&[&root], Change::Ask(note(QUESTION))).unwrap();
    writer
        .apply(&mut e, &[&who], answer(Reply::Running))
        .unwrap();
    e.apply(
        &[&root],
        Change::Revoke(who.name().into(), Right::Operate(key(ANSWER))),
    )
    .unwrap();
    assert_eq!(
        writer.apply(&mut e, &[&who], answer(Reply::Done)),
        Err(Refusal::Denied)
    );
    assert_eq!(
        e.ring(&[&root]).outcome(&key(QUESTION)),
        Some(RequestStage::Reported(Reply::Running))
    );
}
