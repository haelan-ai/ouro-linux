// SPDX-License-Identifier: MPL-2.0

use super::*;
use crate::split::Cause::*;
use protocol::history::{Header, History, Object};
use std::{fmt::Write as _, sync::mpsc::Receiver, time::Duration};

struct Run {
    db: Store,
    writer: Writer,
    plan: Plan,
    watch: Receiver<Event>,
    entries: Vec<Entry>,
    history: History,
}

fn boot() -> Run {
    Run::new(
        "boot",
        // The original admission predates the split into action and result.
        "boot.SecureBoot.v1",
        "boot.SecureBoot.v1.state",
        "boot.SecureBoot.v1.action",
        "boot.SecureBoot.v1.result",
    )
}

fn other() -> Run {
    Run::new(
        "lab.remote",
        "lab.remote.Lookup.v1",
        "lab.remote.Report.v2",
        "lab.remote.Inspect.v3.check",
        "lab.remote.Receipt.v7.result",
    )
}

impl Run {
    fn new(ns: &str, request: &str, mixed: &str, action: &str, result: &str) -> Self {
        Self::profile(ns, request, mixed, action, result, 3600, "the output")
    }

    fn profile(
        ns: &str,
        request: &str,
        mixed: &str,
        action: &str,
        result: &str,
        seconds: u64,
        output: &str,
    ) -> Self {
        let db = Store::new();
        let writer = db.writer();
        let collection = |ty| Collection::new(ns, ty);
        db.claim_intent(
            writer,
            &[collection(request)],
            Some(Duration::from_secs(seconds)),
            &format!("description: an operation\nresult: {mixed}\n"),
        )
        .unwrap();
        db.claim_described(
            writer,
            &[collection(mixed)],
            &format!("description: {output}\n"),
        )
        .unwrap();
        let plan = Plan::new(
            &db,
            &collection(request),
            &collection(action),
            &collection(result),
            &[],
        )
        .unwrap();
        let watch = db.watch_all();
        assert!(matches!(watch.recv().unwrap(), Event::Snapshot(_)));
        Self {
            db,
            writer,
            plan,
            watch,
            entries: vec![],
            history: History::new(),
        }
    }

    fn capture(&mut self, cause: Cause) {
        let event = self.watch.try_recv().unwrap();
        self.entries.push(Entry {
            writer: self.writer,
            event,
            cause: Some(cause),
            history: None,
        });
    }

    fn input(&self, id: &str) -> Key {
        let c = &self.plan.before.request;
        Key::new(&c.namespace, &c.r#type, id)
    }

    fn ask(&mut self, id: &str) -> usize {
        let key = self.input(id);
        let (_, reserved) = self
            .db
            .ask_with_result(key.clone(), b"requester: 9\npermissions: 3,5\n".to_vec())
            .unwrap();
        assert_eq!(reserved, self.plan.before.key(id));
        let pos = self.entries.len();
        self.capture(Admission);
        let header = Header {
            requester: "9".into(),
            intent: Some(format!("{}/{id}", key.r#type)),
            time: pos as u64,
            ..Default::default()
        };
        let (hash, _) = self.history.record(&BTreeMap::new(), header).unwrap();
        self.entries[pos].history = Some(hash);
        pos
    }

    fn put(&mut self, id: &str, cause: Cause, phase: &str) {
        let key = self.plan.before.key(id);
        // The two roles can carry identical fields.
        let spec = format!("phase: {phase}\n").into_bytes();
        if let Some(old) = self.db.get(&key) {
            self.db
                .update(self.writer, &key, old.version, spec)
                .unwrap();
        } else {
            self.db.create(self.writer, key.clone(), spec).unwrap();
        }
        let request = self.db.request_for(&key);
        match cause {
            Observation => {
                assert!(request.is_none());
                assert!(!self.db.state().answers.contains_key(&key));
            }
            Answer(n) => {
                assert_eq!(request, Some(self.input(id)));
                assert!(
                    matches!(&self.entries[n].event, Event::Created(r) if Some(&r.key) == request.as_ref())
                );
            }
            Admission => unreachable!(),
        }
        self.capture(cause);
    }

    fn expire(&mut self, id: &str, position: usize) {
        self.db.expire(Some(&self.input(id)));
        self.capture(Admission);
        self.capture(Answer(position));
        assert!(self.db.get(&self.plan.before.key(id)).is_none());
    }
}

#[test]
fn secure_boot_keeps_the_exact_admission_after_expiry_and_id_reuse() {
    let mut run = boot();
    run.put("held", Observation, "failed");
    // An independent status still blocks a colliding request.
    assert!(matches!(
        run.db.ask(run.input("held"), vec![]),
        Err(crate::Error::Exists(_))
    ));
    let first = run.ask("7");
    run.put("7", Answer(first), "failed");
    run.expire("7", first);
    let next = run.ask("7");
    run.put("7", Answer(next), "rebooting");
    run.expire("7", next);
    assert!(run.db.get(&run.plan.before.key("held")).is_some());

    let saved = run.entries.clone();
    let rows = run.plan.project(&run.entries).unwrap();
    assert!(rows.iter().map(|r| r.original).eq(saved.iter()));
    assert_eq!(
        rows[0].address,
        Key::new("boot", "boot.SecureBoot.v1.state", "held")
    );
    assert_eq!(rows[0].admission, None);
    let mut parent = None;
    for i in [first, next] {
        assert_eq!(
            rows[i].address,
            Key::new("boot", "boot.SecureBoot.v1.action", "7")
        );
        for j in [i + 1, i + 3] {
            assert_eq!(
                rows[j].address,
                Key::new("boot", "boot.SecureBoot.v1.result", "7")
            );
            assert_eq!(rows[j].admission, Some(i));
        }
        let hash = rows[i].original.history.unwrap();
        let change = run.history.change(&hash).unwrap();
        assert_eq!(change.intent.as_deref(), Some("boot.SecureBoot.v1/7"));
        assert_eq!(change.parent, parent);
        assert_eq!(Object::Change(Box::new(change.clone())).hash(), hash);
        parent = Some(hash);
    }
    assert_eq!(run.history.head(), parent);
    // Querying today's live request map would lose both historical edges.
    assert_eq!(run.db.request_for(&run.plan.before.key("7")), None);
    run.entries[next + 1].cause = Some(Answer(first));
    assert_eq!(
        run.plan.project(&run.entries).unwrap_err(),
        Refusal::Conflict(next + 1)
    );
}

#[test]
fn identical_bytes_and_names_are_insufficient() {
    let mut run = boot();
    // The usual status ID can instead be an answer if reserved first.
    let a = run.ask("held");
    run.put("held", Answer(a), "failed");
    run.expire("held", a);
    run.put("held", Observation, "failed");
    // An independent run can emit exactly the same event, including
    // its revision, under a different cause. A view must consult the
    // admission even when every byte of the event is identical.
    let mut independent = boot();
    independent.put("held", Observation, "failed");
    assert_eq!(run.entries[1].event, independent.entries[0].event);
    let independent_rows = independent.plan.project(&independent.entries).unwrap();
    assert_eq!(
        independent_rows[0].address.collection(),
        run.plan.before.result
    );
    assert_eq!(independent_rows[0].admission, None);

    // Within one run the same address and body must instead advance
    // exactly one revision. Replaying the old event must be refused.
    let mut replay = run.entries.clone();
    replay[4].event = replay[1].event.clone();
    assert_eq!(run.plan.project(&replay).unwrap_err(), Refusal::Conflict(4));
    let Event::Created(mut expected) = run.entries[1].event.clone() else {
        panic!()
    };
    expected.version += 1;
    assert_eq!(Event::Created(expected), run.entries[4].event);
    let rows = run.plan.project(&run.entries).unwrap();
    assert_eq!(rows[1].address.collection(), run.plan.after.result);
    assert_eq!(rows[4].address.collection(), run.plan.before.result);
    assert_eq!(
        run.plan.project(&run.entries[..3]).unwrap_err(),
        Refusal::Incomplete
    );

    for (n, why) in [
        (1, None),
        (1, Some(Observation)),
        (1, Some(Answer(3))),
        (4, Some(Answer(0))),
        (4, Some(Admission)),
    ] {
        let mut bad = run.entries.clone();
        bad[n].cause = why;
        assert!(run.plan.project(&bad).is_err());
    }
    let mut bad = run.entries.clone();
    bad[1].writer = run.db.writer();
    assert_eq!(run.plan.project(&bad).unwrap_err(), Refusal::Evidence(1));
    assert!(run.plan.project(&run.entries[1..]).is_err());
}

#[test]
fn a_split_cannot_take_a_neighbors_address() {
    let run = other();
    let action = &run.plan.after.request;
    let reply = &run.plan.after.result;
    let make = |a: &Collection, r: &Collection, inventory: &[Collection]| {
        Plan::new(&run.db, &run.plan.before.request, a, r, inventory).err()
    };
    for dest in [
        action.clone(),
        run.plan.before.request.clone(),
        run.plan.before.result.clone(),
        Collection::new("lab", "lab.Receipt.v1"),
        Collection::new("lab.remote", "lab.Receipt.v1"),
        Collection::new("lab.remote", "lab.remote.Other.v2.schema"),
        Collection::new("lab.remote", "lab.remote.Condition.v1.state"),
    ] {
        assert_eq!(make(action, &dest, &[]), Some(Refusal::Destination));
    }
    assert_eq!(
        make(action, reply, std::slice::from_ref(reply)),
        Some(Refusal::Destination)
    );
    run.db
        .claim_described(
            run.db.writer(),
            std::slice::from_ref(reply),
            "description: unrelated\n",
        )
        .unwrap();
    assert_eq!(make(action, reply, &[]), Some(Refusal::Destination));
    run.db.release(run.writer);
    assert_eq!(make(action, reply, &[]), Some(Refusal::Unbound));
}

#[test]
fn interleaving_and_finalizers_preserve_each_removal() {
    let mut run = other();
    let a = run.ask("A");
    let b = run.ask("B");
    run.put("B", Answer(b), "running");
    run.put("A", Answer(a), "running");
    let key = run.plan.before.key("A");
    run.db.add_finalizer(&key, "wait").unwrap();
    run.capture(Answer(a));
    run.db.delete(run.writer, &key, 2).unwrap();
    run.capture(Answer(a));
    run.db.remove_finalizer(&key, "wait").unwrap();
    run.capture(Answer(a));
    run.put("A", Answer(a), "running");
    assert!(run.db.delegated(&run.input("A"), |_| true).is_none());
    assert!(run.db.delegated(&run.input("B"), |_| true).is_some());
    let rows = run.plan.project(&run.entries).unwrap();
    assert_eq!(rows[2].admission, Some(b));
    assert!(rows[3..].iter().all(|r| r.admission == Some(a)));
    let mut bad = run.entries.clone();
    bad[3].cause = Some(Answer(b));
    assert!(run.plan.project(&bad).is_err());
    bad = run.entries.clone();
    bad.remove(4);
    assert!(run.plan.project(&bad).is_err());
}

fn name(slot: Option<Slot>) -> String {
    match slot {
        None => "refuse".into(),
        Some(Slot::Free) => "free".into(),
        Some(Slot::Observed) => "observed".into(),
        Some(Slot::Reserved(i, false)) => format!("reserved-{i}"),
        Some(Slot::Reserved(i, true)) => format!("answered-{i}"),
        Some(Slot::Retiring(i)) => format!("retiring-{i}"),
    }
}

#[test]
fn compare_split() {
    use Change::*;
    use Slot::*;
    let mut table = String::from("check\tcase\tinput\tcontext\tdecision\n");
    for s in [
        Free,
        Observed,
        Reserved(7, false),
        Reserved(7, true),
        Retiring(7),
    ] {
        for (op, label) in [(Create, "create"), (Update, "update"), (Delete, "delete")] {
            for (cause, kind) in [
                (Admission, "admission"),
                (Observation, "observation"),
                (Answer(7), "answer-7"),
                (Answer(8), "answer-8"),
            ] {
                let decision = name(s.advance(11, op, cause));
                writeln!(
                    table,
                    "slot\t{}\t{label}\t{kind}\t{decision}",
                    name(Some(s))
                )
                .unwrap();
            }
        }
    }
    for (case, phases) in [
        ("waiting", &[][..]),
        ("rebooting", &["rebooting"]),
        ("failed", &["failed"]),
        ("running", &["running"]),
        ("closed", &["running", "done"]),
        ("rewritten", &["running", "done", "running"]),
    ] {
        let mut run = if phases.first() == Some(&"running") {
            other()
        } else {
            boot()
        };
        run.put("held", Observation, "staged");
        let i = run.ask("7");
        for phase in phases {
            run.put("7", Answer(i), phase);
        }
        run.put("held", Observation, "failed");
        let p = &run.plan;
        let rows = p.project(&run.entries).unwrap();
        for (pos, row) in rows.iter().enumerate() {
            let displayed = row.address.collection();
            let role = if displayed == p.after.request {
                "action"
            } else if displayed == p.after.result {
                "result"
            } else {
                assert_eq!(displayed, p.before.result);
                "state"
            };
            let link = row.admission.map_or("-".into(), |i| i.to_string());
            writeln!(table, "row\t{case}\t{pos}\t{role}\t{link}").unwrap();
        }
        for a in [false, true] {
            for b in [false, true] {
                let key = run.input("7");
                let old = run.db.delegated(&key, |c| {
                    (a && *c == p.before.request) || (b && *c == p.before.result)
                });
                let via = run.db.delegated(&key, |c| {
                    (a && p.original(&p.after.request) == Some(c))
                        || (b && p.original(&p.after.result) == Some(c))
                });
                assert_eq!(old, via);
                let grant = via.map_or("-".into(), |r| {
                    let (caller, letters) = crate::server::vouched(&r.spec).unwrap();
                    format!("{caller}/{}", letters.unwrap().join(","))
                });
                writeln!(table, "delegate\t{case}\t{a}\t{b}\t{grant}").unwrap();
            }
        }
    }
    assert_eq!(table.lines().count(), 111);
    if let Some(path) = std::env::var_os("SPLIT_OUT") {
        std::fs::write(path, table).unwrap();
    }
}

#[path = "rollback.rs"]
mod rollback;
