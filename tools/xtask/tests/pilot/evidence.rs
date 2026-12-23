// SPDX-License-Identifier: MPL-2.0

//! The intake, claims and replies here are real store operations. A test
//! writer stands in for the hardware. Evidence stays inside the test.
use super::{
    catalog::{Catalog, Entry, Facet},
    declarations, grant, operations, save,
};
use std::{fmt::Write, thread, time::Duration};
use store::{Collection, Event, Key, Read, Record, Store, names, server::Caller};

#[derive(Debug, PartialEq)]
enum Outcome {
    Missing,
    Running,
    Failed(String),
    Done(Read),
}

/// The ID, exact request type, current writer, source and requester must
/// all agree. Re-reading an answer through another index adds no witness.
fn evidence(catalog: &Catalog, result: &Entry, request: &Record) -> Result<Outcome, &'static str> {
    let input = catalog.resolve(&result.related).ok_or("unknown request")?;
    let store = &catalog.store;
    if result.facet != Facet::Result
        || input.wire != request.key.collection()
        || store.get(&request.key).as_ref() != Some(request)
        || store.claimant(&input.wire) != Some(input.writer)
        || store.claimant(&result.wire) != Some(result.writer)
        || input.writer != result.writer
    {
        return Err("request or writer mismatch");
    }
    let Some(answer) = store.get(&result.key(&request.key.id)) else {
        return Ok(Outcome::Missing);
    };
    let read = Read::of(&answer.spec);
    let asked = Read::of(&request.spec);
    if read.source() != Some(request.key.to_string().as_str())
        || asked.get("requester").is_none()
        || read.get("requester") != asked.get("requester")
    {
        return Err("source or requester mismatch");
    }
    match read.get("phase") {
        Some("running") => Ok(Outcome::Running),
        Some("failed") => Ok(Outcome::Failed(
            read.get("reason").ok_or("missing reason")?.into(),
        )),
        Some("done") => Ok(Outcome::Done(read)),
        _ => Err("unknown phase"),
    }
}

fn caller(line: &str) -> Caller {
    Caller {
        permissions: Some(grant(line)),
        requester: "reader".into(),
        user: None,
        signed: None,
        memory: None,
        console: false,
        on_behalf: false,
        replays: false,
        only: None,
        member: None,
    }
}

fn document(ty: &str, body: &str) -> String {
    let (ns, kind, version, Some(facet)) = names::versioned(ty).unwrap() else {
        panic!("expected a request")
    };
    format!(
        "api:\n  namespace: {ns}\n  kind: {kind}\n  version: {version}\n  facet: {facet}\nspec:\n  {body}\n"
    )
}

#[test]
fn admission_uses_the_real_intake_for_both_spellings() {
    let programs = declarations();
    let items = operations(&programs);
    let catalog = Catalog::checked(&items).unwrap();
    let store = &catalog.store;
    let intake = config::intake::intake_within(store.clone(), Duration::from_secs(3)).unwrap();
    let mut log = String::from(
        "caller\tgrant\tview\taddress\ttype\twriter\taccepted\trequest\treply\tversion\tverdict\n",
    );
    for (item, body) in items
        .iter()
        .zip(["host: example.com", "link: eth0", "server: example.com"])
    {
        let address = format!("{}.{}", names::family(item.kind), item.facet.name());
        let request = catalog.resolve(&address).unwrap();
        let result = catalog.resolve(&request.related).unwrap();
        for line in [
            "",
            "x:network.Resolve",
            "x:network.Reset",
            "x:network.Resolve x:network.Reset",
            "rx:time",
            "r",
        ] {
            let actor = caller(line);
            let allowed = request.may(actor.permissions.as_ref().unwrap(), 'x');
            let mut decisions = Vec::new();
            for (view, ty) in [("stored", item.kind), ("facet", address.as_str())] {
                let doc = document(ty, body);
                let watched = store.watch(&request.wire);
                assert!(matches!(watched.recv().unwrap(), Event::Snapshot(_)));
                let before = store.list(&request.wire).len();
                let (ok, verdicts) = thread::scope(|scope| {
                    if allowed {
                        scope.spawn(move || {
                            let Event::Created(asked) =
                                watched.recv_timeout(Duration::from_secs(3)).unwrap()
                            else {
                                panic!("expected the new request")
                            };
                            let read = Read::of(&asked.spec);
                            assert_eq!(read.get("requester"), Some("reader"));
                            let reply = item.answer.write_answer(
                                "running",
                                &[],
                                "reader",
                                &asked.key.to_string(),
                            );
                            store
                                .create(result.writer, result.key(&asked.key.id), reply)
                                .unwrap();
                        });
                    }
                    intake.apply(&doc, None, &actor)
                });
                assert_eq!(ok, allowed, "{line} for {ty} {verdicts:?}");
                assert_eq!(verdicts.len(), 1);
                let verdict = &verdicts[0];
                assert_eq!(store.list(&request.wire).len(), before + usize::from(ok));
                let (source, reply, version) = if ok {
                    let (actual, id) = verdict.document.split_once('/').unwrap();
                    assert_eq!(actual, item.kind);
                    let asked = store.get(&request.key(id)).unwrap();
                    let found = store.get(&result.key(id)).unwrap();
                    assert_eq!(evidence(&catalog, result, &asked), Ok(Outcome::Running));
                    (asked.key.to_string(), found.key.to_string(), found.version)
                } else {
                    assert!(verdict.rejection.is_some());
                    (String::new(), String::new(), 0)
                };
                let reason = verdict.rejection.as_deref().unwrap_or("running");
                writeln!(log,"reader\t{line}\t{view}\t{address}\t{ty}\t{}\t{ok}\t{source}\t{reply}\t{version}\t{reason}",result.owner).unwrap();
                decisions.push((ok, verdict.rejection.clone()));
            }
            assert_eq!(decisions[0], decisions[1]);
        }
    }
    save("Intake.tsv", &log);
}

#[test]
fn a_reset_can_complete_without_a_signal() {
    let programs = declarations();
    let items = operations(&programs);
    let c = Catalog::checked(&items).unwrap();
    let store = &c.store;
    let action = c.resolve("network.Reset.v1.action").unwrap();
    let result = c.resolve(&action.related).unwrap();
    let ask = |id: &str| {
        store
            .ask(action.key(id), b"requester: reader\nlink: eth0\n".to_vec())
            .unwrap()
    };
    let first = ask("a");
    let other = ask("b");
    let schema = items[1].answer;
    let key = result.key("a");
    let source = first.key.to_string();
    let running = || schema.write_answer("running", &[], "reader", &source);
    assert_eq!(evidence(&c, result, &first), Ok(Outcome::Missing));
    assert!(
        store
            .create(store.writer(), key.clone(), running())
            .is_err()
    );
    assert!(
        store
            .create(action.writer, first.key.clone(), running())
            .is_err()
    );
    assert_eq!(evidence(&c, result, &first), Ok(Outcome::Missing));
    let started = store.create(result.writer, key.clone(), running()).unwrap();
    assert_eq!(evidence(&c, result, &first), Ok(Outcome::Running));
    assert_eq!(evidence(&c, result, &other), Ok(Outcome::Missing));
    let done = schema.write_answer(
        "done",
        &[(schema.named("carrier").unwrap(), "0".into())],
        "reader",
        &source,
    );
    let finished = store
        .update(result.writer, &key, started.version, done)
        .unwrap();
    let Outcome::Done(facts) = evidence(&c, result, &first).unwrap() else {
        panic!("missing facts")
    };
    assert_eq!(facts.get("carrier"), Some("0"));
    assert_eq!(facts.source(), Some(source.as_str()));
    let wrong = c.resolve("network.Resolve.v1.result").unwrap();
    assert!(evidence(&c, wrong, &first).is_err());
    let mut invalid = store
        .create(result.writer, result.key("b"), running())
        .unwrap();
    assert!(evidence(&c, result, &other).is_err());
    invalid = store
        .update(
            result.writer,
            &invalid.key,
            invalid.version,
            schema.write_failed("down", "other", &other.key.to_string()),
        )
        .unwrap();
    assert!(evidence(&c, result, &other).is_err());
    store
        .update(
            result.writer,
            &invalid.key,
            invalid.version,
            schema.write_failed("down", "reader", &other.key.to_string()),
        )
        .unwrap();
    assert_eq!(
        evidence(&c, result, &other),
        Ok(Outcome::Failed("down".into()))
    );
    let mut distinct = std::collections::BTreeSet::new();
    for row in [result, c.resolve(&action.related).unwrap()] {
        let record = store.get(&row.key("a")).unwrap();
        distinct.insert((record.key, record.version));
    }
    assert_eq!(distinct.len(), 1);
    assert_eq!(finished.version, 2);
    let mut evidence_rows =
        String::from("record\tversion\twriter\tphase\tsource\trequester\tcarrier\treason\n");
    let failed = store.get(&result.key("b")).unwrap();
    for row in [started, finished, failed] {
        let data = Read::of(&row.spec);
        writeln!(
            evidence_rows,
            "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
            row.key,
            row.version,
            result.owner,
            data.get("phase").unwrap(),
            data.source().unwrap(),
            data.get("requester").unwrap(),
            data.get("carrier").unwrap_or(""),
            data.get("reason").unwrap_or("")
        )
        .unwrap();
    }
    save("Evidence.tsv", &evidence_rows);
    store.release(result.writer);
    assert!(evidence(&c, result, &first).is_err());
}

#[test]
fn waits_see_state_and_an_answer_never_becomes_configuration() {
    let programs = declarations();
    let items = operations(&programs);
    let c = Catalog::checked(&items).unwrap();
    let store: &Store = &c.store;
    for e in c.all() {
        let wait = format!("{}/a#phase", e.wire.r#type);
        let observed = |ty: &str| store.observes(&Collection::new(store::names::namespace(ty), ty));
        let reference = config::expression::record_with(&wait, observed);
        if e.facet == Facet::Result {
            let field = reference.unwrap();
            assert_eq!(field.r#type, e.wire.r#type);
            assert_eq!(field.id, "a");
            assert_eq!(field.field, "phase");
            assert!(
                config::expression::record_with(
                    &format!("{}.state/a#phase", e.subject()),
                    observed
                )
                .is_err()
            );
        } else {
            assert!(reference.is_err());
        }
    }
    // Exercise both sides of the owner's actual collection filter.
    let owner = controllers::network::owner();
    let writer = store.writer();
    for (ty, schema) in owner.described() {
        store.claim_described(writer, &[ty], &schema).unwrap();
    }
    for (ty, schema) in owner.intents() {
        store.claim_intent(writer, &[ty], None, &schema).unwrap();
    }
    let link = Collection::new("network", "network.Link.v1.configuration");
    store
        .write_intents(
            &[link],
            &[(
                Key::new("network", "network.Link.v1.configuration", "eth0"),
                b"name: eth0\nup: true\n".to_vec(),
            )],
        )
        .unwrap();
    let before = config::intake::documents(store, None);
    assert_eq!(before.len(), 1);
    let answer = items[1].answer;
    let separate = Collection::new("network", answer.r#type());
    store.release(c.resolve("network.Reset.v1.result").unwrap().writer);
    store
        .claim_unmarked_described(writer, &[separate], &answer.published(&[], &[]))
        .unwrap();
    store
        .create(
            writer,
            Key::new("network", answer.r#type(), "a"),
            answer.write_answer(
                "running",
                &[],
                "reader",
                "network/network.Reset.v1.action/a",
            ),
        )
        .unwrap();
    assert_eq!(config::intake::documents(store, None), before);
}
