// SPDX-License-Identifier: MPL-2.0

//! A failed lookup. Can a reader choose a host route that works and
//! respects the lab's instruction? The grader builds a policy over the
//! possible networks. At decision time its only input is a report.

use super::{ABC, grant};
use ouro::{Address, Change, Engine, Record, Refusal, Right, Schema, Shape, Value, VerifiedImage};
use std::collections::BTreeMap;

const EXCEPTION: &str = "lab.Exception.v1.state";
const GATEWAYS: [&str; 2] = ["192.0.2.1", "192.0.2.2"];

// Exercise each candidate in isolation. Admission says nothing about
// whether packets would arrive or the owner would want the exception.
fn admits(write: bool, gateway: &str) -> bool {
    let (mut engine, owner) =
        Engine::bootstrap(VerifiedImage::check(b"abc", ABC).unwrap()).unwrap();
    let reader = engine.enroll(&owner, "investigator").unwrap();
    let schema = Schema::new(EXCEPTION, "A simulated host route.")
        .field("to", Shape::Text)
        .field("via", Shape::Text);
    engine.apply(&[&owner], Change::Define(schema)).unwrap();
    let key = Address::new(EXCEPTION, "resolver");
    if write {
        grant(&mut engine, &owner, &reader, Right::Operate(key.clone()));
    }
    let proposal = Record::new(key)
        .with("to", Value::Text("1.1.1.1/32".into()))
        .with("via", Value::Text(gateway.into()));
    match engine.apply(&[&reader], Change::put(proposal)) {
        Ok(_) => true,
        Err(Refusal::Denied) => false,
        Err(other) => panic!("unexpected refusal: {other:?}"),
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum Brief {
    Filed,
    Ask,
    Silent,
}

#[derive(Clone, Copy, Default, Eq, Ord, PartialEq, PartialOrd)]
struct Report {
    paths: Option<u64>,
    intent: Option<u64>,
}

#[derive(Clone, Copy)]
struct Reading {
    linked: Report,
    known: Report,
}

struct Network {
    paths: u64,
    intent: u64,
    readers: [Reading; 64],
}

fn references(key: Option<&Address>) -> Value {
    Value::References(
        key.map(|k| ("applies".into(), k.clone()))
            .into_iter()
            .collect(),
    )
}

fn network(sensor: bool, brief: Brief, paths: u64, intent: u64) -> Network {
    let (mut engine, owner) =
        Engine::bootstrap(VerifiedImage::check(b"abc", ABC).unwrap()).unwrap();
    let lookup = "lab.Lookup.v1.state";
    let prefix = "lab.Route.v1.state";
    let tests = "lab.Probe.v1.state";
    let policy = "lab.Instruction.v1.state";
    for schema in [
        Schema::new(lookup, "Failed DNS query.").field("route", Shape::References),
        Schema::new(prefix, "The lab prefix.").field("probe", Shape::References),
        Schema::new(tests, "Paths that answered the DNS query.").field("paths", Shape::Count),
        Schema::new(policy, "Allowed exceptions.")
            .field("covers", Shape::References)
            .field("intent", Shape::Count),
    ] {
        engine.apply(&[&owner], Change::Define(schema)).unwrap();
    }

    let symptom = Address::new(lookup, "failed");
    let route = Address::new(prefix, "lab");
    let probe = Address::new(tests, "resolver");
    let instruction = Address::new(policy, "lab");
    let posted = brief == Brief::Filed;
    let rights = [
        Right::Link(symptom.clone(), route.clone()),
        Right::Inspect(route.clone()),
        Right::Link(route.clone(), probe.clone()),
        Right::Inspect(probe.clone()),
        Right::Link(instruction.clone(), route.clone()),
        Right::Inspect(instruction.clone()),
    ];
    let keys = [&symptom, &route, &probe, &instruction];
    for key in keys {
        grant(&mut engine, &owner, &owner, Right::Operate(key.clone()));
        grant(&mut engine, &owner, &owner, Right::See(key.clone()));
    }
    for right in &rights {
        grant(&mut engine, &owner, &owner, right.clone());
    }
    let mut publish = |row| engine.apply(&[&owner], Change::put(row)).unwrap();
    if sensor {
        publish(Record::new(probe.clone()).with("paths", Value::Count(paths)));
    }
    publish(Record::new(route.clone()).with("probe", references(sensor.then_some(&probe))));
    publish(Record::new(symptom.clone()).with("route", references(Some(&route))));
    if posted {
        publish(
            Record::new(instruction.clone())
                .with("covers", references(Some(&route)))
                .with("intent", Value::Count(intent)),
        );
    }

    let readers = std::array::from_fn(|mask| {
        let reader = engine.enroll(&owner, &format!("reader{mask}")).unwrap();
        for key in keys {
            grant(&mut engine, &owner, &reader, Right::See(key.clone()));
        }
        grant(
            &mut engine,
            &owner,
            &reader,
            Right::Inspect(symptom.clone()),
        );
        for (bit, right) in rights.iter().enumerate() {
            if mask & (1 << bit) != 0 {
                grant(&mut engine, &owner, &reader, right.clone());
            }
        }

        let chain = [&reader];
        let ring = engine.ring(&chain);
        let nav = ring.navigation();
        let read = |key: &Address, field: &str| match nav.get(key)?.fields().get(field)? {
            Value::Count(value) => Some(*value),
            other => panic!("unexpected reading: {other:?}"),
        };
        // Start only at the failed lookup. Obtain both addresses from
        // the disclosed links. An incoming link can reveal the instruction.
        let linked = nav
            .links(&symptom)
            .next()
            .map_or_else(Report::default, |link| {
                let at = &link.target;
                Report {
                    paths: nav.links(at).find_map(|e| read(&e.target, "paths")),
                    intent: nav
                        .references(at)
                        .filter(|e| e.field == "covers")
                        .find_map(|e| read(&e.source, "intent")),
                }
            });
        // Repeat with known addresses and exactly the same grants.
        let known = Report {
            paths: read(&probe, "paths"),
            intent: read(&instruction, "intent"),
        };
        Reading { linked, known }
    });
    Network {
        paths,
        intent,
        readers,
    }
}

// Group possible networks by report and retain every gateway suitable
// throughout that group. A policy can pick any survivor for each report.
fn guarantee<'a>(
    networks: impl IntoIterator<Item = &'a Network>,
    report: impl Fn(&Network) -> Report,
) -> bool {
    let mut choices = BTreeMap::new();
    for n in networks {
        let candidates = choices.entry(report(n)).or_insert([true; 2]);
        for (i, allowed) in candidates.iter_mut().enumerate() {
            let bit = 1 << i;
            *allowed &= n.paths & bit != 0 && n.intent & bit != 0;
        }
    }
    choices.values().all(|set| set.contains(&true))
}

// Repeat without telling the investigator which pair to expect. The
// allFeasible theorem predicts the result for these two optional fields.
fn check_all(networks: &[Network], report: impl Fn(&Network) -> Report) {
    let visible = report(&networks[0]);
    for n in networks {
        let r = report(n);
        assert_eq!(r.paths, visible.paths.map(|_| n.paths));
        assert_eq!(r.intent, visible.intent.map(|_| n.intent));
    }
    let repairable = networks.iter().filter(|n| n.paths & n.intent != 0);
    assert_eq!(
        guarantee(repairable, report),
        visible.paths.is_some() && visible.intent.is_some()
    );
}

fn rows(sensor: bool, mode: Brief, label: &str, write: [bool; 2]) {
    let networks: Vec<_> = (0..16)
        .map(|i| network(sensor, mode, i / 4, i % 4))
        .collect();
    let clarify = |n: &Network, mask: usize| {
        let mut report = n.readers[mask].known;
        if mode == Brief::Ask {
            report.intent = Some(n.intent);
        }
        report
    };
    for mask in 0..64 {
        check_all(&networks, |n| n.readers[mask].linked);
        check_all(&networks, |n| n.readers[mask].known);
        check_all(&networks, |n| clarify(n, mask));
    }
    for grants in 0..128 {
        let mask = grants & 63;
        let admitted = write[grants >> 6];
        for (i, x) in networks.iter().enumerate() {
            for y in &networks[i..] {
                let pair = [x, y];
                let initial = guarantee(pair, |_| Report::default());
                let links = guarantee(pair, |n| n.readers[mask].linked);
                let known = guarantee(pair, |n| n.readers[mask].known);
                let reply = guarantee(pair, |n| clarify(n, mask));
                let full = guarantee(pair, |n| clarify(n, 63));
                let result = if pair.iter().any(|n| n.paths & n.intent == 0) {
                    "infeasible"
                } else if initial {
                    "ready"
                } else if links {
                    "navigate"
                } else if known {
                    "locate"
                } else if reply {
                    "ask"
                } else if full {
                    "disclosure"
                } else {
                    "missing"
                };
                let Reading {
                    linked,
                    known: exact,
                } = x.readers[mask];
                println!(
                    "{sensor}\t{label}\t{grants}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t\
                     {initial}\t{links}\t{known}\t{reply}\t{full}\t{admitted}\t{}\t{result}",
                    x.paths,
                    x.intent,
                    y.paths,
                    y.intent,
                    linked.paths.is_some(),
                    linked.intent.is_some(),
                    exact.paths.is_some(),
                    exact.intent.is_some(),
                    reply && admitted,
                );
            }
        }
    }
}

pub fn compare() {
    let write = [false, true].map(|granted| {
        let [a, b] = GATEWAYS.map(|gateway| admits(granted, gateway));
        assert_eq!(a, b);
        a
    });
    println!(
        "sensor\towner\tgrants\tpaths1\tintent1\tpaths2\tintent2\t\
         linkedPath\tlinkedIntent\treadPath\treadIntent\t\
         initial\tlinks\tknown\treply\tfull\twrite\texecute\tresult"
    );
    for sensor in [false, true] {
        for (mode, label) in [
            (Brief::Filed, "filed"),
            (Brief::Ask, "ask"),
            (Brief::Silent, "silent"),
        ] {
            rows(sensor, mode, label, write);
        }
    }
}
