// SPDX-License-Identifier: MPL-2.0

//! Run each case against the public Engine. Keep the exact same field
//! values even when the writer reports again, so a comparison by value
//! alone would give the wrong result.

use super::{ABC, grant};
use ouro::{
    Address, Bearing, Change, Engine, Form, Record, Right, Schema, Shape, Value, VerifiedImage,
    standard,
};

const TYPE: &str = "garden.Note.v1.state";
const FIELDS: [&str; 3] = ["reading", "claim", "guess"];

pub fn compare() {
    println!("case\tclaim\tsource\tmask\tissued\tassessment");
    for case in [
        "live",
        "wait",
        "expired",
        "rewrite",
        "revoke",
        "absent",
        "hidden",
        "edited",
        "untracked",
    ] {
        let (mut engine, owner) =
            Engine::bootstrap(VerifiedImage::check(b"abc", ABC).unwrap()).unwrap();
        let from = Address::new(TYPE, "diagnosis");
        let to = Address::new(TYPE, "instrument");
        let schema = Schema::new(TYPE, "A report with three distinct statements.")
            .statement("reading", Shape::Flag, Form::Observation)
            .statement("claim", Shape::Flag, Form::Assertion)
            .statement("guess", Shape::Flag, Form::Hypothesis)
            .field("references", Shape::References)
            .fresh_for(3)
            .unwrap();
        let layout = schema.address();
        engine.apply(&[&owner], Change::Define(schema)).unwrap();
        for key in [&from, &to, &layout] {
            for right in [Right::See(key.clone()), Right::Inspect(key.clone())] {
                grant(&mut engine, &owner, &owner, right);
            }
        }
        for term in ["state", "observation", "assertion", "hypothesis", "change"] {
            grant(
                &mut engine,
                &owner,
                &owner,
                Right::Link(layout.clone(), standard::key(term).address()),
            );
        }
        let link = Right::Link(from.clone(), to.clone());
        grant(&mut engine, &owner, &owner, link.clone());
        let write = |engine: &mut Engine, key: &Address| {
            let mut refs = std::collections::BTreeMap::new();
            if key == &from && case != "absent" {
                refs.insert("meter".into(), to.clone());
            }
            let report = Record::new(key.clone()).with("references", Value::References(refs));
            let record = FIELDS
                .iter()
                .fold(report, |r, name| r.with(name, Value::Flag(true)));
            engine.apply(&[&owner], Change::put(record)).unwrap();
        };
        for key in [&to, &from] {
            grant(&mut engine, &owner, &owner, Right::Track(key.clone()));
            grant(&mut engine, &owner, &owner, Right::Operate(key.clone()));
            write(&mut engine, key);
        }

        // Keep the reader's citations before any change in access or revision.
        let chain = [&owner];
        let ring = engine.ring(&chain);
        let mut rows = Vec::new();
        for (i, field) in FIELDS.iter().enumerate() {
            let claim = ring.statement(&from, field).unwrap();
            for (j, source) in FIELDS.iter().enumerate() {
                let reading = ring.statement(&to, source).unwrap();
                let citations = [Bearing::Supports, Bearing::Challenges]
                    .map(|side| ring.evidence(&claim, &reading, side));
                rows.push((i, j, claim.clone(), citations));
            }
        }

        let revoke = |engine: &mut Engine, right| {
            engine
                .apply(&chain, Change::Revoke(owner.name().into(), right))
                .unwrap();
        };
        match case {
            "wait" => {
                engine.apply(&chain, Change::Advance(2)).unwrap();
            }
            "expired" => {
                engine.apply(&chain, Change::Advance(3)).unwrap();
            }
            "rewrite" => write(&mut engine, &to),
            "edited" => write(&mut engine, &from),
            "revoke" => revoke(&mut engine, link),
            "hidden" => revoke(&mut engine, Right::Inspect(to.clone())),
            "untracked" => revoke(&mut engine, Right::Track(to.clone())),
            _ => {}
        }
        let now = engine.ring(&chain);
        for (i, j, claim, [support, challenge]) in rows {
            for mask in 0..4 {
                let mut evidence = Vec::new();
                if mask & 1 != 0 {
                    evidence.extend(support.clone());
                }
                if mask & 2 != 0 {
                    evidence.extend(challenge.clone());
                }
                let answer = now.assess(&claim, &evidence);
                println!("{case}\t{i}\t{j}\t{mask}\t{}\t{answer:?}", evidence.len());
            }
        }
    }
}
