// SPDX-License-Identifier: MPL-2.0

//! Exercise the listener, signed assignment, claim table and disclosure
//! decision against the same cases as the Engine. Both programs produce
//! their own answers. The build compares each table to Lean.
use super::{Node, Service, store_api};
use crate::{Collection, Store, server::Grant};
use std::{fmt::Write, sync::Arc};

const USER: u32 = 101;
const METER: &str = "garden.Light.v1.telemetry";
const REPORT: &str = "garden.Moisture.v1.state";
const ABOUT: &str = "description: Reading at the canopy.\n";

#[test]
fn claim_and_read() {
    let mut rows = String::from("mask\tknown\tclaimed\tread\n");
    for mask in 0u16..1024 {
        let bit = |i: usize| mask & (1u16 << i) != 0;
        let assigned = if bit(1) { USER + 1 } else { USER };
        let service = Service {
            node: Node {
                writers: Some([(("garden".into(), METER.into()), assigned)].into()),
                ..Node::default()
            },
            store: Arc::new(Store::new()),
            writers: Arc::default(),
        };
        let db = &service.store;
        let meter = Collection::new("garden", METER);
        let key = std::slice::from_ref(&meter);
        if bit(2) {
            db.claim_described(db.writer(), key, ABOUT).unwrap();
        }
        // A matching number and Unix user at another listener cannot
        // resume this session. A live session still needs an assignment.
        let session = db.connect(&service.writers, Some(USER)).unwrap();
        let foreign = Arc::default();
        let endpoint = if bit(0) { &foreign } else { &service.writers };
        let shown = db.resume(endpoint, Some(USER), session.0);
        let known = shown.is_some();
        let claimed = shown.is_some_and(|writer| {
            service.may_claim(USER, "garden", METER, &store_api::ClaimRequest::default())
                && db.claim_described(writer, key, ABOUT).is_ok()
        });
        assert_eq!(claimed, db.claimant(&meter) == Some(session));

        // Change the behavior behind one spelling without changing the
        // request. All three original reaches must survive delegation.
        let report = [Collection::new("garden", REPORT)];
        if bit(5) {
            db.claim_secret_described(db.writer(), &report, ABOUT)
                .unwrap();
        } else {
            db.claim_described(db.writer(), &report, ABOUT).unwrap();
        }
        let lines = |missing, specific| {
            if bit(missing) {
                vec![]
            } else if bit(specific) {
                vec!["r:garden.Moisture".into()]
            } else {
                vec!["r:garden".into()]
            }
        };
        let held = Grant {
            evidence: Default::default(),
            who: Some(USER),
            permissions: lines(3, 6),
            limits: vec![lines(4, 7), lines(8, 9)],
        };
        let read = service.reads(&held, "garden", REPORT);
        writeln!(rows, "{mask}\t{known}\t{claimed}\t{read}").unwrap();
    }
    if let Some(path) = std::env::var_os("SHARED_AUTHORITY_OUT") {
        std::fs::write(path, rows).unwrap();
    }
}

// A Linux report has a live session and a current claim. Supply the
// modeled delegation and route as independent inputs to that same Ring.
// Use the store's actual schema decoder, edit path and filtered reader.
#[test]
fn enforcement_cases() {
    use protocol::{
        enforcement::{Route, Writer},
        records::Expect,
    };
    let mut rows = String::from("mask\taccepted\tvisible\tlevel\n");
    for mask in 0u16..256 {
        let bit = |i: usize| mask & (1u16 << i) != 0;
        let service = Service {
            node: Node::default(),
            store: Arc::new(Store::new()),
            writers: Arc::default(),
        };
        let db = &service.store;
        let writer = db.writer();
        let col = Collection::new("garden", METER);
        let key = crate::Key::new("garden", METER, "north");
        db.claim_described(writer, std::slice::from_ref(&col),
            "description: Light.\ntype: map\nfields:\n  - name: level\n    type: text\n    description: Reading.\n").unwrap();
        let first = db
            .create(writer, key.clone(), b"level: low\n".to_vec())
            .unwrap();
        let second = db
            .update(writer, &key, first.version, b"level: medium\n".to_vec())
            .unwrap();
        let actor = if bit(0) {
            writer
        } else {
            Store::new().writer()
        };
        let mut state = db.state();
        let generation = state.claims.generation(&col).unwrap();
        let turn = if bit(1) { generation } else { generation - 1 };
        let route = if bit(2) {
            Route::Ordinary
        } else {
            Route::Managed
        };
        let permit = Writer::claimed(
            &state.claims,
            key.clone(),
            &actor,
            Some(turn),
            state.writers.active(actor),
            route,
        )
        .authorize([true, bit(3)])
        .map_err(|_| crate::Error::Unclaimed(key.clone()));
        let body = if bit(4) {
            b"level: high\n".to_vec()
        } else {
            b"unknown: high\n".to_vec()
        };
        let proposal = permit
            .and_then(|permit| {
                permit.validate(|address| {
                    state.check_described(address, &body)?;
                    Ok(crate::lifecycle::body(address, body))
                })
            })
            .map(|checked| (checked, None));
        let revision = if bit(5) {
            second.version
        } else {
            first.version
        };
        let accepted = state
            .write_report(actor, &key, "replace", proposal, Expect::Version(revision))
            .is_ok();
        let grant = |allowed: bool| {
            if allowed {
                vec!["r:garden.Light".into()]
            } else {
                vec![]
            }
        };
        // Both grants are required to project the field. The disclosure
        // rule applies even when the update was refused.
        let held = Grant {
            evidence: Default::default(),
            who: None,
            permissions: grant(bit(6)),
            limits: vec![grant(bit(7))],
        };
        let reader = service.reader(&mut state, Some(&held));
        let report = reader.record(&reader.state.records[&key], None);
        let visible = report.is_some();
        let level = match report.as_ref().map(|r| r.spec.as_slice()) {
            None => 0,
            Some(b"level: medium\n") => 1,
            Some(b"level: high\n") => 2,
            _ => panic!("unexpected meter report"),
        };
        writeln!(rows, "{mask}\t{accepted}\t{visible}\t{level}").unwrap();
    }
    assert_eq!(rows.lines().count(), 257);
    if let Some(path) = std::env::var_os("ENFORCEMENT_OUT") {
        std::fs::write(path, rows).unwrap();
    }
}
