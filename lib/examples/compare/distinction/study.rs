// SPDX-License-Identifier: MPL-2.0

//! A synthetic instrument compares its private values before publishing.
//! Each run has a separate Engine and fixed attempt order. Only the first
//! three attempts have outcomes. The fourth has pre-lookup measurements.

use super::{ALL, Evidence, comparisons};
use crate::{ABC, grant, grant_statement_terms};
use ouro::{
    Address, Change, Engine, Form, Identity, Record, Right, Schema, Shape, Value, VerifiedImage,
    standard,
};

fn key(id: &str) -> Address {
    Address::new("lab.Comparison.v1.state", id)
}

fn read(engine: &Engine, reader: &Identity) -> Option<Evidence> {
    let chain = [reader];
    let ring = engine.ring(&chain);
    let bits = |id| {
        let s = ring.statement(&key(id), "bits")?;
        let Value::Count(n) = s.value() else {
            return None;
        };
        (s.form() == Form::Observation && *n <= u64::from(ALL)).then_some(*n as u8)
    };
    Some(Evidence {
        successes: bits("successes")?,
        past: [bits("route-past"), bits("space-past")],
        current: [bits("route-now"), bits("space-now")],
    })
}

fn study(route: [u64; 4], space: [u64; 4]) -> Vec<String> {
    let (mut engine, owner) =
        Engine::bootstrap(VerifiedImage::check(b"abc", ABC).unwrap()).unwrap();
    let reader = engine.enroll(&owner, "investigator").unwrap();
    grant_statement_terms(&mut engine, &owner, &reader, &[Form::Observation]);
    let schema = Schema::new(
        "lab.Comparison.v1.state",
        "Three comparisons or prior outcomes in attempt order.",
    )
    .statement("bits", Shape::Count, Form::Observation)
    .fresh_for(2)
    .unwrap()
    .versioned();
    let layout = schema.address();
    engine.apply(&[&owner], Change::Define(schema)).unwrap();
    for right in [Right::See(layout.clone()), Right::Inspect(layout.clone())] {
        grant(&mut engine, &owner, &reader, right);
    }
    for term in ["state", "observation", "change"] {
        grant(
            &mut engine,
            &owner,
            &reader,
            Right::Link(layout.clone(), standard::key(term).address()),
        );
    }

    // Publish six equality bits per instrument in two separately
    // disclosed records. The values themselves stay at the instrument.
    let [rp, rn] = comparisons(&route);
    let [sp, sn] = comparisons(&space);
    for (id, bits) in [
        ("successes", 0b101),
        ("route-past", rp),
        ("route-now", rn),
        ("space-past", sp),
        ("space-now", sn),
    ] {
        let address = key(id);
        for right in [
            Right::See(address.clone()),
            Right::Track(address.clone()),
            Right::Operate(address.clone()),
        ] {
            grant(&mut engine, &owner, &owner, right);
        }
        let report = Record::new(address.clone()).with("bits", Value::Count(bits.into()));
        engine.apply(&[&owner], Change::create(report)).unwrap();
        for right in [Right::See(address.clone()), Right::Track(address)] {
            grant(&mut engine, &owner, &reader, right);
        }
    }

    assert!(read(&engine, &reader).is_none());
    let mut stages = Vec::new();
    for id in [
        "successes",
        "route-past",
        "space-past",
        "route-now",
        "space-now",
    ] {
        grant(&mut engine, &owner, &reader, Right::Inspect(key(id)));
        let evidence = read(&engine, &reader).unwrap();
        assert_eq!(evidence.gaps(), 0b101);
        stages.push(evidence.assess());
    }

    engine
        .apply(
            &[&owner],
            Change::Revoke(reader.name().into(), Right::Inspect(key("space-now"))),
        )
        .unwrap();
    assert_eq!(read(&engine, &reader).unwrap().assess(), stages[3]);
    engine.apply(&[&owner], Change::Advance(2)).unwrap();
    assert!(read(&engine, &reader).is_none());
    stages
}

pub(super) fn exercise() {
    let route = [41, 93, 41, 41];
    let apart = study(route, [8, 9, 8, 9]);
    assert_eq!(
        apart,
        [
            "-\t-",
            "1=ask1\task1",
            "1=ask1,2=ask2\task3",
            "1=Y,2=ask2\task2",
            "1=Y,2=N\t?",
        ]
    );
    // Arbitrary renaming, including swapping numeric order.
    assert_eq!(study([900, 1, 900, 900], [7, 6, 7, 6]), apart);
    // Changing a withheld comparison has no effect before disclosure.
    let together = study(route, [8, 9, 8, 8]);
    assert_eq!(together[..4], apart[..4]);
    assert_eq!(together[4], "1=Y,2=Y\tY");

    // Both columns are needed. An unseen route already rules out every
    // prior match, even while the current namespace stays private.
    let novel = study([1, 2, 2, 3], [3, 3, 4, 3]);
    assert_eq!(novel[2], "3=ask3\task3");
    assert_eq!(novel[3], "3=?\t?");
    assert_eq!(novel[4], novel[3]);
}
