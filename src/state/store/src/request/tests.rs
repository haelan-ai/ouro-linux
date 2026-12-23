// SPDX-License-Identifier: MPL-2.0

use super::*;
use std::fmt::Write as _;

const NS: &str = "lab.remote";
const NEW: &str = "lab.remote.Lookup.v1.check";
const RECEIPT: &str = "lab.remote.Receipt.v7.result";
const ABOUT: &str = "description: a reply\n";
const LIFE: Option<Duration> = Some(Duration::from_secs(10));

fn claim(store: &Store, writer: Writer, request: &str, result: Option<&str>) -> Result<()> {
    let mut schema = "description: a request\n".to_owned();
    if let Some(ty) = result {
        writeln!(schema, "result: {ty}").unwrap();
    }
    store.claim_intent(writer, &[Collection::new(NS, request)], LIFE, &schema)
}

fn put(store: &Store, writer: Writer, key: &Key, phase: &str) {
    let spec = format!("phase: {phase}\nrequester: 12\npermissions: all\n").into_bytes();
    match store.get(key) {
        None => {
            store.create(writer, key.clone(), spec).unwrap();
        }
        Some(record) => {
            store.update(writer, key, record.version, spec).unwrap();
        }
    }
}

#[test]
fn authority_follows_the_admission_across_catalogs() {
    let mut table = String::from("catalog\thistory\ttime\twriter\tallowed\tcaller\tgrant\n");
    let mut grants = 0;
    for (catalog, (name, reply)) in [
        ("lab.remote.Lookup.v1", Some("lab.remote.Lookup.v1.state")),
        (NEW, Some(RECEIPT)),
    ]
    .into_iter()
    .enumerate()
    {
        for history in [
            "waiting",
            "running",
            "progress",
            "other-type",
            "other-id",
            "foreign",
            "unrelated",
            "done",
            "finished",
            "rewritten",
            "recreated",
            "reconnected",
        ] {
            let store = Store::new();
            let owner = store.writer();
            let other = store.writer();
            let request = Key::new(NS, name, "7");
            let output = Key::new(NS, reply.unwrap(), "7");
            let unrelated = Key::new(NS, "lab.remote.Decoy.v1.state", "7");
            let register = |writer| {
                claim(&store, writer, name, reply).unwrap();
                store
                    .claim_described(
                        writer,
                        &[output.collection(), unrelated.collection()],
                        ABOUT,
                    )
                    .unwrap();
            };
            register(owner);
            let spec = b"requester: 9\npermissions: 3,5\n".to_vec();
            let (_, key) = store.ask_with_result(request.clone(), spec).unwrap();
            assert_eq!(key, output);
            let start = store.state().asked[&request].until - LIFE.unwrap();
            let run = || put(&store, owner, &key, "running");
            let done = || put(&store, owner, &key, "done");
            match history {
                "waiting" => (),
                "running" => run(),
                "progress" => {
                    run();
                    run();
                }
                "other-type" => put(&store, owner, &unrelated, "running"),
                "other-id" => put(&store, owner, &Key::new(NS, &key.r#type, "8"), "running"),
                "foreign" => assert!(
                    store
                        .create(other, key.clone(), b"phase: running\n".to_vec())
                        .is_err()
                ),
                "unrelated" => {
                    run();
                    put(&store, owner, &unrelated, "done");
                }
                "done" => done(),
                "finished" => {
                    run();
                    done();
                }
                "rewritten" => {
                    run();
                    done();
                    run();
                }
                "recreated" => {
                    run();
                    store.delete(owner, &key, 1).unwrap();
                    run();
                }
                "reconnected" => {
                    run();
                    store.release(owner);
                    register(other);
                    put(&store, other, &key, "running");
                }
                _ => unreachable!(),
            }
            for time in [9, 10, 11] {
                for writer in [owner, other] {
                    for allowed in [false, true] {
                        let now = start + Duration::from_secs(time);
                        let state = store.state();
                        let decision = state.delegated_at(&request, now, |c| {
                            allowed && state.claims.get(c) == Some(&writer)
                        });
                        let (caller, grant) = match decision {
                            Some(record) => {
                                grants += 1;
                                let (who, permissions) =
                                    crate::server::vouched(&record.spec).unwrap();
                                (who, permissions.unwrap().join(","))
                            }
                            None => ("-".to_owned(), "-".to_owned()),
                        };
                        writeln!(
                            table,
                            "{catalog}\t{history}\t{time}\t{}\t{allowed}\t{caller}\t{grant}",
                            writer.0
                        )
                        .unwrap();
                    }
                }
            }
            if history == "reconnected" {
                assert_eq!(store.request_for(&key), None);
            }
            store.expire(Some(&request));
            assert!(store.get(&request).is_none());
            assert_eq!(store.get(&key).is_some(), history == "reconnected");
        }
    }
    assert_eq!(grants, 6);
    assert_eq!(table.lines().count(), 289);
    if let Some(out) = std::env::var_os("REQUEST_OUT") {
        std::fs::write(out, table).unwrap();
    }
}

#[test]
fn both_ends_are_checked_before_either_claim_changes() {
    let store = Store::new();
    let owner = store.writer();
    let other = store.writer();
    let input = Collection::new(NS, NEW);
    let output = Collection::new(NS, RECEIPT);
    let pair = |ty| claim(&store, owner, NEW, Some(ty));
    for ty in [
        NEW,
        "lab.Answer.v1",
        "lab.remote.child.Answer.v1",
        "lab.remote.Bad",
        "lab.remote.Bad.v1.",
        "lab.remote.Bad.v1.schema",
        "lab.remote.Condition.v1.state",
        "lab.remote.Verdict.v1.state",
    ] {
        assert!(pair(ty).is_err(), "{ty}");
    }
    let schema = format!("description: an action\nresult: {RECEIPT}\n");
    let inputs = [input.clone(), Collection::new(NS, "lab.remote.Other.v1")];
    assert!(store.claim_intent(owner, &inputs, LIFE, &schema).is_err());
    assert!(
        store
            .claim_intent(owner, &inputs[..1], None, &schema)
            .is_err()
    );
    assert!(
        store
            .claim_intent_for(owner, &inputs[..1], LIFE, &schema, |_| false)
            .is_err()
    );
    assert_eq!(store.claimant(&input), None);
    store
        .claim_described(other, std::slice::from_ref(&output), ABOUT)
        .unwrap();
    assert!(pair(RECEIPT).is_err());
    store.release(other);
    store
        .claim_secret_described(other, std::slice::from_ref(&output), ABOUT)
        .unwrap();
    assert!(claim(&store, other, NEW, Some(RECEIPT)).is_err());
    store.release(other);
    pair(RECEIPT).unwrap();
    let outputs = std::slice::from_ref(&output);
    assert!(store.claim_described(other, outputs, ABOUT).is_err());
    assert!(store.claim_secret_described(owner, outputs, ABOUT).is_err());
    assert!(store.claim_intent(owner, outputs, None, ABOUT).is_err());
    assert!(claim(&store, owner, "lab.remote.Other.v1", Some(RECEIPT)).is_err());
    assert!(pair("lab.remote.New.v1").is_err());
    assert_eq!(store.result_collection(&input), Some(output));
}

#[test]
fn expiration_removes_only_the_reply_at_the_pinned_id() {
    let store = Store::new();
    let writer = store.writer();
    let status = Key::new(NS, RECEIPT, "held");
    let req = Key::new(NS, NEW, "7");
    store
        .claim_described(writer, &[status.collection()], ABOUT)
        .unwrap();
    put(&store, writer, &status, "running");
    claim(&store, writer, NEW, Some(RECEIPT)).unwrap();
    assert!(store.ask(Key::new(NS, NEW, "held"), vec![]).is_err());
    let (_, key) = store.ask_with_result(req.clone(), vec![]).unwrap();
    assert_eq!(store.request_for(&key), None);
    assert_eq!(store.request_for(&status), None);
    assert!(store.delegated(&req, |_| true).is_none());
    put(&store, writer, &key, "running");
    assert_eq!(store.request_for(&key), Some(req.clone()));
    assert!(store.delegated(&req, |c| c == &req.collection()).is_none());
    assert!(store.delegated(&req, |_| true).is_some());
    store.expire(Some(&req));
    assert_eq!(store.request_for(&key), None);
    assert!(store.get(&status).is_some());
    assert!(store.get(&key).is_none());
    assert!(store.delegated(&req, |_| true).is_none());
}

#[test]
fn configuration_observations_require_both_grants_and_one_source() {
    let db = Store::new();
    let owner = db.writer();
    let reader = db.writer();
    let kind = Collection::new(NS, "lab.remote.Limit.v1.configuration");
    let source = std::slice::from_ref(&kind);
    let output = Collection::new(NS, RECEIPT);
    let target = std::slice::from_ref(&output);
    let doc = |ty| format!("{ABOUT}observed-by: {ty}\n");
    let schema = doc(RECEIPT);
    for wrong in [
        "lab.Receipt.v7.result",
        "lab.remote.B.v1.schema",
        "lab.remote.B.v1.series",
        "lab.remote.B",
        "lab.remote.Condition.v1.state",
        &kind.r#type,
    ] {
        assert!(
            db.claim_intent(owner, source, None, &doc(wrong)).is_err(),
            "{wrong}"
        );
    }
    assert!(
        db.claim_intent_for(owner, source, None, &schema, |_| false)
            .is_err()
    );
    assert!(db.claim_intent(owner, source, LIFE, &schema).is_err());
    assert!(db.claim_described(owner, source, &schema).is_err());
    assert!(!db.is_claimed(&kind));
    db.claim_intent_for(owner, source, None, &schema, |c| c == &output)
        .unwrap();
    assert!(!db.is_claimed(&output));
    assert!(db.claim_secret_described(reader, target, ABOUT).is_err());
    assert!(db.claim_intent(reader, target, None, ABOUT).is_err());
    assert!(claim(&db, owner, NEW, Some(RECEIPT)).is_err());
    assert!(
        db.claim_intent(owner, &[Collection::new(NS, NEW)], None, &schema)
            .is_err()
    );
    db.claim_described(reader, target, ABOUT).unwrap();
    db.release(owner);
    db.claim_intent(db.writer(), source, None, &schema).unwrap();
    let secret = Store::new();
    secret
        .claim_secret_described(secret.writer(), target, ABOUT)
        .unwrap();
    assert!(
        secret
            .claim_intent(secret.writer(), source, None, &schema)
            .is_err()
    );
}

#[test]
fn only_a_single_declared_route_can_be_read_back() {
    let request = Collection::new(NS, NEW);
    let ok = format!("class: intent\nlifetime: 5\nresult: {RECEIPT}\n");
    assert_eq!(
        Binding::read(&request, ok.as_bytes())
            .unwrap()
            .result
            .r#type,
        RECEIPT
    );
    assert!(Binding::read(&Collection::new("lab", NEW), ok.as_bytes()).is_none());
    for bad in [
        format!("{ok}result: lab.remote.Other.v1\n"),
        format!("{ok}---\n{ok}"),
        format!("{ok}class: state\n"),
        format!("class: intent\nlifetime: 5\nresult:\n  - {RECEIPT}\n"),
    ] {
        assert!(Binding::read(&request, bad.as_bytes()).is_none(), "{bad}");
    }
}

#[test]
fn a_returning_writer_does_not_inherit_an_old_request_or_its_cleanup() {
    let store = Store::new();
    let writer = store.writer();
    let request = Key::new(NS, NEW, "bed");
    let register = || {
        store
            .claim_described(writer, &[Collection::new(NS, RECEIPT)], ABOUT)
            .unwrap();
        claim(&store, writer, NEW, Some(RECEIPT)).unwrap();
    };
    register();
    let (_, result) = store.ask_with_result(request.clone(), vec![]).unwrap();
    put(&store, writer, &result, "running");
    assert!(store.delegated(&request, |_| true).is_some());
    store.release(writer);
    register();
    put(&store, writer, &result, "running");
    assert_eq!(store.request_for(&result), None);
    assert!(store.delegated(&request, |_| true).is_none());
    store.expire(Some(&request));
    assert!(store.get(&request).is_none());
    assert!(store.get(&result).is_some());
}
#[test]
fn a_question_can_arrive_between_the_two_claims() {
    let store = Store::new();
    let writer = store.writer();
    let input = Key::new(NS, NEW, "early");
    claim(&store, writer, NEW, Some(RECEIPT)).unwrap();
    let (_, output) = store
        .ask_with_result(input.clone(), b"name: morning\n".to_vec())
        .unwrap();
    assert!(store.response(&input).unwrap().is_none());
    assert!(store.delegated(&input, |_| true).is_none());
    store
        .claim_described(writer, &[output.collection()], ABOUT)
        .unwrap();
    assert!(store.response(&input).unwrap().is_none());
    put(&store, writer, &output, "running");
    assert_eq!(store.response(&input).unwrap().unwrap().0, Reply::Running);
    assert!(store.delegated(&input, |_| true).is_some());
    store.release(writer);
    assert!(store.response(&input).is_err());
}

#[test]
fn expiry_orders_the_request_and_its_reply_together() {
    let store = Store::new();
    let writer = store.writer();
    let input = Key::new(NS, NEW, "afternoon");
    claim(&store, writer, NEW, Some(RECEIPT)).unwrap();
    let (_, output) = store
        .ask_with_result(input.clone(), b"name: inspection\n".to_vec())
        .unwrap();
    store
        .claim_described(writer, &[output.collection()], ABOUT)
        .unwrap();
    put(&store, writer, &output, "running");
    store.expire(Some(&input));
    assert!(store.get(&input).is_none());
    assert!(store.get(&output).is_none());
    assert!(store.delegated(&input, |_| true).is_none());
    let gone: Vec<_> = store
        .decisions()
        .into_iter()
        .filter(|d| d.cause == "expiry")
        .collect();
    assert_eq!(gone.len(), 2);
    assert_eq!(gone[0].key, input);
    assert_eq!(gone[1].key, output);
    assert_eq!(gone[0].transaction, gone[1].transaction);
    assert!(gone.iter().all(|r| r.after.is_none()));
}
