// SPDX-License-Identifier: MPL-2.0

use super::*;
use crate::split::checkpoint::{Checkpoint, Display, Origin, Recovered, Refusal as Denial, View};
use protocol::history::{Hash, segment};

fn upgrade() -> Run {
    Run::new(
        "boot",
        // Keep the old admission and mixed state distinct from their successors.
        "boot.Upgrade.v1",
        "boot.Upgrade.v1.state",
        "boot.Upgrade.v1.action",
        "boot.Upgrade.v1.result",
    )
}

fn watch(run: &mut Run) {
    run.watch = run.db.watch_all();
    assert!(matches!(run.watch.recv().unwrap(), Event::Snapshot(_)));
}

fn persistent(mut run: Run) -> Run {
    run.db
        .persist(run.writer, std::slice::from_ref(&run.plan.before.result))
        .unwrap();
    watch(&mut run);
    run
}

fn listing(run: &Run) -> BTreeMap<String, String> {
    let c = &run.plan.before.result;
    let schema = Key::new(c.namespace(), &format!("{}.schema", c.r#type), "default");
    run.db
        .list(c)
        .into_iter()
        .chain([run.db.get(&schema).unwrap()])
        .map(|r| (r.key.to_string(), String::from_utf8(r.spec).unwrap()))
        .collect()
}

fn save(run: &mut Run) {
    run.history.record(
        &BTreeMap::new(),
        Header {
            records: Some(listing(run)),
            ..Default::default()
        },
    );
}

fn seal(run: &mut Run, prior: Option<&Recovered>) -> Result<Checkpoint, Denial> {
    run.plan
        .checkpoint(&mut run.db, &run.history, prior, &run.entries)
}

fn segment_bytes(h: &History) -> Vec<u8> {
    let mut bytes = segment::header(1, [0; 32]);
    for (hash, _) in h.changes() {
        for object in h.snapshot(&hash) {
            bytes.extend(segment::frame(&object));
        }
    }
    bytes
}

fn decode(bytes: &[u8]) -> History {
    let (1, _, objects, used) = segment::read(bytes).unwrap() else {
        panic!()
    };
    assert_eq!(used, bytes.len());
    let mut h = History::new();
    for object in objects {
        h.insert(&object).unwrap();
    }
    h
}

fn resume(run: &mut Run, h: &History, seal: &Checkpoint) -> Recovered {
    run.history = decode(&segment_bytes(h));
    let recovered = run
        .plan
        .recover(&mut run.db, &run.history, seal.pin, &seal.bytes)
        .unwrap();
    watch(run);
    recovered
}

fn change(run: &mut Run, prior: &mut Recovered, id: &str, phase: Option<&str>) {
    let key = run.plan.before.key(id);
    let version = run.db.get(&key).unwrap().version;
    match phase {
        Some(text) => {
            run.db
                .update(
                    run.writer,
                    &key,
                    version,
                    format!("phase: {text}\n").into_bytes(),
                )
                .unwrap();
        }
        None => run.db.delete(run.writer, &key, version).unwrap(),
    }
    prior.follow(&run.watch.try_recv().unwrap()).unwrap();
}

fn first(mut a: Run) -> (Run, Checkpoint, Hash) {
    a.put("held", Observation, "running");
    let pos = a.ask("7");
    a.put("7", Answer(pos), "running");
    assert!(a.db.delegated(&a.input("7"), |_| true).is_some());
    let cause = a.entries[pos].history.unwrap();
    save(&mut a);
    let pin = seal(&mut a, None).unwrap();
    (a, pin, cause)
}

fn closed(run: &Run) {
    let key = run.plan.before.key("7");
    assert!(run.db.get(&run.input("7")).is_none());
    assert!(run.db.request_for(&key).is_none());
    assert!(run.db.delegated(&run.input("7"), |_| true).is_none());
}

#[test]
fn rollback_keeps_trial_writes_deletions_and_the_original_admission() {
    for make in [upgrade, boot, other] {
        let (a, original, cause) = first(persistent(make()));
        let mut b = persistent(make());
        let mut trial = resume(&mut b, &a.history, &original);
        closed(&b);
        assert!(b.db.ask(b.input("7"), vec![]).is_err());
        change(&mut b, &mut trial, "7", Some("failed"));
        change(&mut b, &mut trial, "held", None);
        b.put("another", Observation, "failed");
        // A shutdown listing captured before the last writes is stale.
        assert_eq!(seal(&mut b, Some(&trial)).unwrap_err(), Denial::Incomplete);
        save(&mut b);
        let latest = seal(&mut b, Some(&trial)).unwrap();
        let mut back = persistent(make());
        assert_eq!(
            back.plan
                .recover(&mut back.db, &a.history, latest.pin, &original.bytes)
                .unwrap_err(),
            Denial::Untrusted
        );
        assert_eq!(
            back.plan
                .recover(&mut back.db, &a.history, latest.pin, &latest.bytes)
                .unwrap_err(),
            Denial::Untrusted
        );
        let restored = resume(&mut back, &b.history, &latest);
        closed(&back);
        let key = back.plan.before.key("7");
        assert_eq!(back.db.get(&key).unwrap().spec, b"phase: failed\n");
        assert_eq!(restored.origin(&key), Some(Origin::Answer(cause)));
        let held = back.plan.before.key("held");
        assert!(back.db.get(&held).is_none());
        assert_eq!(
            restored.origin(&back.plan.before.key("another")),
            Some(Origin::Observation)
        );
        assert_eq!(back.history.change(&cause).unwrap().requester, "9");
        assert!(segment_bytes(&back.history).starts_with(&segment_bytes(&a.history)));
        assert_eq!(
            seal(&mut back, Some(&restored)).unwrap().bytes,
            latest.bytes
        );
        // Counterexample. Trusting A's previous pin too would revive the deletion.
        let mut rewind = persistent(make());
        resume(&mut rewind, &a.history, &original);
        assert!(rewind.db.get(&held).is_some());
    }
}

fn reader(seconds: u64, output: &str) -> Run {
    persistent(Run::profile(
        "boot",
        // Keep the old admission and mixed state distinct from their successors.
        "boot.Upgrade.v1",
        "boot.Upgrade.v1.state",
        "boot.Upgrade.v1.action",
        "boot.Upgrade.v1.result",
        seconds,
        output,
    ))
}

#[test]
fn recovery_requires_a_complete_chain_exact_declarations_and_a_new_writer_claim() {
    let (a, original, _) = first(persistent(upgrade()));
    let mut b = persistent(upgrade());
    let mut prior = resume(&mut b, &a.history, &original);
    change(&mut b, &mut prior, "7", Some("done"));
    change(&mut b, &mut prior, "held", Some("done"));
    save(&mut b);
    let pin = seal(&mut b, Some(&prior)).unwrap();
    let key = b.plan.before.key("7");

    for mut bad in [
        reader(3601, "the output"),
        reader(3600, "changed"),
        upgrade(),
    ] {
        assert_eq!(
            bad.plan
                .recover(&mut bad.db, &b.history, pin.pin, &pin.bytes)
                .unwrap_err(),
            Denial::Contract
        );
        assert!(bad.db.get(&key).is_none());
    }
    let mut back = persistent(upgrade());
    let mut partial = History::new();
    for blob in b.history.snapshot(&b.history.head().unwrap()) {
        partial.insert(&blob).unwrap();
    }
    assert_eq!(partial.records(), b.history.records());
    assert_eq!(
        back.plan
            .recover(&mut back.db, &partial, pin.pin, &pin.bytes)
            .unwrap_err(),
        Denial::Incomplete
    );
    let mut missing = History::new();
    for object in segment::read(&segment_bytes(&b.history)).unwrap().2 {
        if object != Object::Blob("phase: running\n".to_owned()).encode() {
            missing.insert(&object).unwrap();
        }
    }
    assert_eq!(missing.records(), b.history.records());
    assert_eq!(
        back.plan
            .recover(&mut back.db, &missing, pin.pin, &pin.bytes)
            .unwrap_err(),
        Denial::Incomplete
    );
    // Every interrupted prefix, including one whose last complete
    // frame ends at the previous good checkpoint, must fail closed.
    let raw = segment_bytes(&b.history);
    for n in 0..raw.len() {
        let Some((_, _, _, end)) = segment::read(&raw[..n]) else {
            continue;
        };
        let prefix = decode(&raw[..end]);
        assert!(
            back.plan
                .recover(&mut back.db, &prefix, pin.pin, &pin.bytes)
                .is_err()
        );
    }
    for n in 0..pin.bytes.len() {
        assert_eq!(
            back.plan
                .recover(&mut back.db, &b.history, pin.pin, &pin.bytes[..n])
                .unwrap_err(),
            Denial::Untrusted
        );
    }
    assert!(back.db.get(&key).is_none());
    assert!(back.db.state().pending_restore.is_empty());
    resume(&mut back, &b.history, &pin);
    closed(&back);
}

#[test]
fn a_new_caller_needs_fresh_evidence_even_for_the_same_id_and_bytes() {
    let (a, pin, old) = first(persistent(other()));
    let mut b = persistent(other());
    let mut prior = resume(&mut b, &a.history, &pin);
    let key = b.plan.before.key("7");
    change(&mut b, &mut prior, "7", None);
    save(&mut b);
    let pos = b.ask("7");
    b.put("7", Answer(pos), "running");
    save(&mut b);
    let fresh = b.entries[pos].history.unwrap();
    assert_ne!(fresh, old);
    let correct = seal(&mut b, Some(&prior)).unwrap();
    for bad in [None, Some(old), b.history.head()] {
        b.entries[pos].history = bad;
        assert_eq!(seal(&mut b, Some(&prior)).unwrap_err(), Denial::Cause);
    }
    b.entries[pos].history = Some(fresh);
    let Event::Created(r) = &mut b.entries[pos].event else {
        panic!()
    };
    r.spec = b"requester: someone-else\npermissions: 3,5\n".to_vec();
    assert_eq!(seal(&mut b, Some(&prior)).unwrap_err(), Denial::Cause);
    let mut back = persistent(other());
    let final_rows = resume(&mut back, &b.history, &correct);
    assert_eq!(final_rows.origin(&key), Some(Origin::Answer(fresh)));
    assert_eq!(
        a.db.get(&key).unwrap().spec,
        back.db.get(&key).unwrap().spec
    );
    assert_eq!(
        back.history.change(&old).unwrap().intent,
        back.history.change(&fresh).unwrap().intent
    );
    closed(&back);
    let grants = ["r:lab.remote.Receipt".to_owned()];
    assert!(final_rows.read(&key, &grants, true).is_none());
    let grants = ["r:lab.remote.Report".to_owned()];
    assert_eq!(
        final_rows.read(&key, &grants, true).unwrap().address,
        back.plan.after.key("7")
    );
}

fn compare_recovery(out: &mut String) {
    let (a, old, _) = first(persistent(upgrade()));
    let mut b = persistent(upgrade());
    let mut prior = resume(&mut b, &a.history, &old);
    change(&mut b, &mut prior, "7", None);
    save(&mut b);
    let newest = seal(&mut b, Some(&prior)).unwrap();
    for compatible in [false, true] {
        for fresh in [false, true] {
            let (history, offered) = if fresh {
                (&b.history, &newest)
            } else {
                (&a.history, &old)
            };
            for intact in [false, true] {
                for empty in [false, true] {
                    let mut back = reader(if compatible { 3600 } else { 1 }, "the output");
                    if !empty {
                        back.put("local", Observation, "done");
                    }
                    let before = listing(&back);
                    let mut bytes = offered.bytes.clone();
                    if !intact {
                        bytes.push(0);
                    }
                    let ok = back
                        .plan
                        .recover(
                            &mut back.db,
                            &decode(&segment_bytes(history)),
                            newest.pin,
                            &bytes,
                        )
                        .is_ok();
                    assert_eq!(ok, compatible && fresh && intact && empty);
                    if !ok {
                        assert_eq!(listing(&back), before);
                    }
                    writeln!(
                        out,
                        "recover\t{compatible}\t{fresh}\t{intact}/{empty}\t{ok}"
                    )
                    .unwrap();
                }
            }
        }
    }
}

fn render(run: &Run, row: Option<View<'_>>, first: Hash, second: Option<Hash>) -> String {
    let Some(View {
        display,
        address,
        original,
        origin: why,
    }) = row
    else {
        return "-".into();
    };
    assert_eq!(run.db.get(&original.key).as_ref(), Some(original));
    let (label, expected) = match display {
        Display::Mixed => ("mixed", original.key.clone()),
        Display::Observation => ("observation", original.key.clone()),
        Display::Result => ("result", run.plan.after.key(&original.key.id)),
    };
    assert_eq!(address, expected);
    let cause = match why {
        Origin::Observation => "observed",
        Origin::Answer(h) if h == first => "first",
        Origin::Answer(h) if Some(h) == second => "second",
        _ => panic!("unrecognized admission"),
    };
    let phase = match original.spec.as_slice() {
        b"phase: running\n" => "running",
        b"phase: done\n" => "done",
        _ => panic!("unexpected contents"),
    };
    format!("{label}/{cause}/{phase}")
}

#[test]
fn compare_rollback() {
    let mut out = String::from("check\tcase\tinput\tcontext\tdecision\n");
    compare_recovery(&mut out);
    for (name, make) in [("upgrade", upgrade as fn() -> Run), ("other", other)] {
        let (a, original, cause) = first(persistent(make()));
        for edit in ["unchanged", "update", "remove", "reuse", "replace"] {
            let mut b = persistent(make());
            let mut prior = resume(&mut b, &a.history, &original);
            closed(&b);
            let mut second = None;
            match edit {
                "unchanged" => (),
                "update" => change(&mut b, &mut prior, "7", Some("done")),
                _ => {
                    change(&mut b, &mut prior, "7", None);
                    save(&mut b);
                    match edit {
                        "remove" => (),
                        "reuse" => {
                            let pos = b.ask("7");
                            second = b.entries[pos].history;
                            b.put("7", Answer(pos), "running");
                        }
                        "replace" => b.put("7", Observation, "running"),
                        _ => unreachable!(),
                    }
                }
            }
            save(&mut b);
            let newest = seal(&mut b, Some(&prior)).unwrap();
            let mut back = persistent(make());
            let rows = resume(&mut back, &b.history, &newest);
            closed(&back);
            for separate in [false, true] {
                for allowed in [false, true] {
                    let grants = if allowed {
                        vec!["r".to_owned()]
                    } else {
                        vec![]
                    };
                    for (id, key) in [(7, "7"), (8, "held")] {
                        let k = back.plan.before.key(key);
                        let row = rows.read(&k, &grants, separate);
                        assert_eq!(row.is_some(), allowed && back.db.get(&k).is_some());
                        let text = render(&back, row, cause, second);
                        writeln!(out, "{name}\t{edit}\t{id}\t{separate}/{allowed}\t{text}")
                            .unwrap();
                    }
                }
            }
        }
    }
    assert_eq!(out.lines().count(), 97);
    if let Some(file) = std::env::var_os("ROLLBACK_OUT") {
        std::fs::write(file, out).unwrap();
    }
}

#[test]
fn an_unclaimed_output_is_not_a_deletion() {
    let (mut a, original, _) = first(persistent(boot()));
    let mut b = persistent(boot());
    b.db.release(b.writer);
    assert_eq!(
        b.plan
            .recover(&mut b.db, &a.history, original.pin, &original.bytes)
            .unwrap_err(),
        Denial::Contract
    );
    assert!(b.db.get(&a.plan.before.key("held")).is_none());
    // A missing declaration in the listing cannot be supplied by the reader.
    let mut records = listing(&a);
    records.retain(|key, _| key.ends_with("/held") || key.ends_with("/7"));
    assert_eq!(records.len(), 2);
    a.history
        .record(
            &BTreeMap::new(),
            Header {
                records: Some(records),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(seal(&mut a, None).unwrap_err(), Denial::Incomplete);
    save(&mut a);
    a.db.release(a.writer);
    assert_eq!(seal(&mut a, None).unwrap_err(), Denial::Contract);
}
