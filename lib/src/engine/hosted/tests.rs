// SPDX-License-Identifier: MPL-2.0

use super::*;
use crate::engine::records::Expect;
use crate::{Address, Record, Value};

type Service = Engine<Hosted<Record, Record, u32>>;

fn service(limit: usize) -> Service {
    Engine::hosted(std::num::NonZeroUsize::new(limit).unwrap())
}

fn write(id: &str, number: u64, expected: Expect) -> Edit<Record, u32> {
    let key = Address::new("garden.Vent.v1.configuration", id);
    let value = Record::new(key.clone()).with("level", Value::Count(number));
    let checked = crate::ring::enforcement::Writer::new(
        key,
        true,
        true,
        crate::ring::enforcement::Route::Ordinary,
    )
    .direct()
    .unwrap()
    .validate(|_| Ok::<_, ()>(value))
    .unwrap();
    Edit::report(checked, "set", expected)
}

fn judgment(id: &str, number: u64) -> Edit<Record, u32> {
    let edit = write(id, number, Expect::Report);
    Edit::service(
        edit.key,
        edit.action,
        edit.mutation,
        crate::ring::enforcement::Service::Judgment,
    )
}

#[test]
fn a_stale_last_edit_cannot_publish_or_age_its_neighbor() {
    let mut engine = service(8);
    let keys = ["east", "west"].map(|id| write(id, 0, Expect::Vacant).key);
    engine
        .transact(
            "day".into(),
            vec![
                write("east", 1, Expect::Vacant),
                write("west", 1, Expect::Vacant),
            ],
        )
        .unwrap();
    engine
        .transact("night".into(), vec![write("west", 2, Expect::Version(1))])
        .unwrap();
    let before = keys.each_ref().map(|key| engine.records()[key].clone());
    let result = engine.transact(
        "day".into(),
        vec![
            write("east", 3, Expect::Version(1)),
            write("west", 3, Expect::Version(1)),
        ],
    );
    assert_eq!(
        result.unwrap_err(),
        Failure::Refused(keys[1].clone(), Rejected::Conflict(2))
    );
    assert_eq!(
        before,
        keys.each_ref().map(|key| engine.records()[key].clone())
    );
    let trace: Vec<_> = engine.decisions().skip(3).collect();
    assert_eq!(trace.len(), 2);
    assert!(
        trace
            .iter()
            .all(|d| d.transaction == 4 && d.before == d.after && d.outcome == "conflict")
    );
    engine
        .transact(
            "retry".into(),
            vec![
                write("east", 4, Expect::Version(1)),
                write("west", 4, Expect::Version(2)),
            ],
        )
        .unwrap();
    assert_eq!(engine.decisions().last().unwrap().transaction, 6);
}

#[test]
fn the_sequence_cannot_wrap_or_reserve_a_partial_batch() {
    let mut engine = service(1);
    engine.sequence = u64::MAX - 1;
    assert_eq!(
        engine
            .transact(
                "day".into(),
                vec![
                    write("east", 1, Expect::Vacant),
                    write("west", 1, Expect::Vacant)
                ]
            )
            .unwrap_err(),
        Failure::Exhausted
    );
    assert!(engine.records().is_empty());
    assert_eq!(engine.decisions().count(), 0);
    engine
        .transact("day".into(), vec![write("east", 1, Expect::Vacant)])
        .unwrap();
    assert_eq!(
        engine
            .judge("inspector".into(), judgment("west", 1))
            .unwrap_err(),
        Failure::Exhausted
    );
    assert!(engine.judgments().is_empty());
    assert_eq!(engine.decisions().next().unwrap().sequence, u64::MAX);
}

#[test]
fn a_short_window_retains_the_original_transaction_and_no_secret_body() {
    let mut engine = service(2);
    engine
        .transact(
            "day".into(),
            vec![
                write("east", 10001, Expect::Vacant),
                write("west", 10002, Expect::Vacant),
            ],
        )
        .unwrap();
    engine.refuse(
        "evening".into(),
        vec![write("other", 0, Expect::Report).key],
        "set",
        false,
    );
    let kept: Vec<_> = engine.decisions().collect();
    assert_eq!(kept.len(), 2);
    assert_eq!((kept[0].sequence, kept[0].transaction), (2, 1));
    assert_eq!((kept[1].sequence, kept[1].outcome), (3, "refused"));
    assert!(!format!("{kept:?}").contains("10002"));
}

#[test]
fn repeated_keys_and_conflicting_representations_never_overwrite() {
    let mut engine = service(6);
    let key = write("east", 1, Expect::Vacant).key;
    assert_eq!(
        engine
            .transact(
                "day".into(),
                vec![
                    write("east", 1, Expect::Vacant),
                    write("east", 2, Expect::Report)
                ]
            )
            .unwrap_err(),
        Failure::Duplicate(key.clone())
    );
    assert!(engine.records().is_empty());
    engine
        .judge("inspector".into(), judgment("east", 3))
        .unwrap();
    assert_eq!(
        engine
            .transact("day".into(), vec![write("east", 1, Expect::Vacant)])
            .unwrap_err(),
        Failure::Occupied(key)
    );
    assert_eq!(engine.judgments().len(), 1);
    assert!(engine.records().is_empty());
}

#[test]
fn fresh_destinations_cannot_make_a_stale_verdict_current() {
    let mut engine = service(8);
    let key = write("vote", 1, Expect::Vacant).key;
    engine
        .transact("owner".into(), vec![write("vote", 1, Expect::Vacant)])
        .unwrap();
    let basis = vec![(key.clone(), 1)];
    engine
        .transact("owner".into(), vec![write("vote", 2, Expect::Version(1))])
        .unwrap();
    let set = || {
        vec![
            write("east", 1, Expect::Vacant),
            write("west", 1, Expect::Vacant),
        ]
    };
    assert_eq!(
        engine
            .based_on("review".into(), set(), basis.clone())
            .unwrap_err(),
        Failure::Stale(key.clone())
    );
    assert_eq!(engine.records().len(), 1);
    let last = engine.decisions().last().unwrap();
    assert_eq!(&*last.basis, basis);
    assert_eq!(last.outcome, "refused");
    engine
        .based_on("review".into(), set(), vec![(key, 2)])
        .unwrap();
    assert_eq!(engine.records().len(), 3);
}

#[test]
fn confirmation_needs_current_evidence_and_creates_no_event() {
    let mut engine = service(8);
    let key = write("vote", 1, Expect::Vacant).key;
    assert_eq!(
        engine.transact("review".into(), vec![]).unwrap_err(),
        Failure::Empty
    );
    engine
        .transact("owner".into(), vec![write("vote", 1, Expect::Vacant)])
        .unwrap();
    let basis = vec![(key.clone(), 1)];
    let confirmed = engine
        .based_on("review".into(), vec![], basis.clone())
        .unwrap();
    assert!(confirmed.is_empty());
    let receipt = engine.decisions().last().unwrap();
    assert_eq!(receipt.outcome, "unchanged");
    assert_eq!(&*receipt.basis, basis);
    assert_eq!((receipt.before, receipt.after), (Some(1), Some(1)));
    engine
        .transact("owner".into(), vec![write("vote", 2, Expect::Version(1))])
        .unwrap();
    assert_eq!(
        engine.based_on("review".into(), vec![], basis).unwrap_err(),
        Failure::Stale(key)
    );
    assert_eq!(engine.decisions().last().unwrap().outcome, "refused");
}

#[test]
fn the_label_of_a_system_operation_cannot_make_it_a_writer() {
    use crate::ring::enforcement::Service as Purpose;
    let mut engine = service(8);
    for purpose in [
        Purpose::Fetch,
        Purpose::Release,
        Purpose::Expiry,
        Purpose::Judgment,
        Purpose::Recovery,
        Purpose::Request,
    ] {
        let edit = write("east", 9, Expect::Report);
        let bogus = Edit::service(edit.key, "report", edit.mutation, purpose);
        assert_eq!(
            engine.transact("writer".into(), vec![bogus]).unwrap_err(),
            Failure::Denied
        );
        assert!(engine.records().is_empty());
        assert_eq!(engine.decisions().last().unwrap().outcome, "refused");
    }
    assert_eq!(
        engine
            .judge("owner".into(), write("east", 9, Expect::Report))
            .unwrap_err(),
        Failure::Denied
    );
    assert!(engine.judgments().is_empty());
}

#[test]
fn an_old_claim_cannot_authorize_even_the_returning_holder() {
    use crate::ring::{
        authority::Claims,
        enforcement::{Route, Writer},
    };
    let mut claims = Claims::default();
    claims.acquire(&7, &["meter".to_owned()]).unwrap();
    let first = claims.generation(&"meter".to_owned());
    claims.release(&7);
    claims.acquire(&7, &["meter".to_owned()]).unwrap();
    let claim = |turn| {
        Writer::claimed(
            &claims,
            Address::new("meter", "north"),
            &7,
            turn,
            true,
            Route::Ordinary,
        )
    };
    assert!(claim(first).direct().is_err());
    let second = claims.generation(&"meter".to_owned());
    let other = Writer::claimed(
        &claims,
        Address::new("elsewhere", "north"),
        &7,
        second,
        true,
        Route::Ordinary,
    );
    assert!(other.direct().is_err());
    assert!(claim(second).authorize([]).is_err());
    assert!(claim(second).authorize([true, false]).is_err());
    assert!(claim(second).authorize([true, true]).is_ok());
}
