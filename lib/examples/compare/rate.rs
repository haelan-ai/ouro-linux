// SPDX-License-Identifier: MPL-2.0

//! Sample the public engine. A missing observation and a source switch
//! must break a window even when its endpoints appear comparable.
use super::{ABC, grant};
use ouro::{
    Address, Category, Change, Counter, CounterSample, Engine, Key, Record, Right, Schema, Value,
    VerifiedImage, library, standard,
};
use std::time::Duration;

fn meters(policy: Counter) -> (Engine, ouro::Identity, Address, Address) {
    // 1. Define a counter with a local unit. Two addresses use the same schema so
    // switching between them tests source identity alone.
    let (mut engine, owner) =
        Engine::bootstrap(VerifiedImage::check(b"abc", ABC).unwrap()).unwrap();
    let unit = Key::new("garden", "drops", 1);
    let ty = "garden.Delivery.v1.telemetry";
    let schema =
        Schema::new(ty, "Cumulative delivery.").counter_with("total", unit.clone(), policy);
    let description = schema.address();
    let a = Address::new(ty, "first");
    let b = Address::new(ty, "second");

    // 2. Even the steward needs grants for the new unit. Give the reader every
    // edge from the schema through the unit to its underlying quantity.
    for right in [
        Right::Publish(unit.clone()),
        Right::See(unit.address()),
        Right::Inspect(unit.address()),
        Right::Link(unit.address(), standard::count().address()),
    ] {
        grant(&mut engine, &owner, &owner, right);
    }
    engine
        .apply(
            &[&owner],
            Change::Publish(library! { "garden" {
                drops(1): Category::Unit, "Drops delivered.", [standard::count()];
            }}),
        )
        .unwrap();
    engine.apply(&[&owner], Change::Define(schema)).unwrap();
    for key in [
        standard::key("telemetry"),
        standard::measurement(),
        standard::key("sample"),
        standard::count(),
        unit,
    ] {
        grant(
            &mut engine,
            &owner,
            &owner,
            Right::Link(description.clone(), key.address()),
        );
    }
    for address in [&a, &b, &description] {
        grant(&mut engine, &owner, &owner, Right::See(address.clone()));
        grant(&mut engine, &owner, &owner, Right::Inspect(address.clone()));
    }
    for address in [&a, &b] {
        grant(&mut engine, &owner, &owner, Right::Operate(address.clone()));
    }
    (engine, owner, a, b)
}

/// Report two consecutive chances to count drops from a single instrument.
/// Report the absence of a field just as we would report a present count.
pub fn pairs() {
    let (mut engine, owner, address, _) = meters(Counter {
        optional: true,
        rate: Some("flow".into()),
        ..Counter::default()
    });
    let report = |engine: &mut Engine, value: Option<u64>, nanos| {
        let mut observation = Record::new(address.clone());
        if let Some(drops) = value {
            observation = observation.with("total", Value::Count(drops));
        }
        engine.apply(&[&owner], Change::put(observation)).unwrap();
        let reading = engine
            .ring(&[&owner])
            .sample(&address, "total", Duration::from_nanos(nanos));
        assert_eq!(reading.as_ref().map(CounterSample::value), value);
        reading
    };
    let inputs = [None, Some(0), Some(1), Some(3), Some(30), Some(u64::MAX)];
    let show = |v: Option<u64>| v.map_or_else(|| "-".to_owned(), |n| n.to_string());
    println!("before\tafter\tnanos\tperSecond");
    for before in inputs {
        for after in inputs {
            for nanos in [
                0,
                1,
                500_000_000,
                1_000_000_000,
                1_500_000_000,
                1_999_999_999,
                2_000_000_000,
                3_000_000_000,
            ] {
                let pair = [
                    report(&mut engine, before, 0),
                    report(&mut engine, after, nanos),
                ];
                let limit = Duration::from_secs(2);
                let rate = engine.ring(&[&owner]).rate(&address, "flow", &pair, limit);
                assert_eq!(rate, CounterSample::per_second(&pair, limit));
                println!("{}\t{}\t{nanos}\t{}", show(before), show(after), show(rate));
            }
        }
    }
}

pub fn compare() {
    let (mut engine, owner, a, b) = meters(Counter::default());
    // 3. Write a real observation before each sample. The Engine will attach its
    // journal evidence to the disclosed value.
    let mut observe = |address: &Address, time, count| {
        let record = Record::new(address.clone()).with("total", Value::Count(count));
        engine.apply(&[&owner], Change::put(record)).unwrap();
        engine
            .ring(&[&owner])
            .sample(address, "total", Duration::from_nanos(time))
            .expect("disclosed counter")
    };
    println!("case\trate");
    let mut index = 0;
    // 4. Compare with proofs/Cases/Rate.lean. Vary the gap threshold, clock order
    // and counts. The middle report is missing, from the expected address, or from
    // the second address. The largest count exercises overflow handling.
    for limit in [2_000_000_000, 5_000_000_000] {
        for time in [0, 1, 500_000_000, 1_000_000_000, 3_000_000_000] {
            for elapsed in [1, 1_000_000_000, 2_000_000_000, 4_000_000_000] {
                for count in [0, 1, 2, 7, u64::MAX] {
                    for end in [1, 2, 6, 9, u64::MAX] {
                        for mid in [None, Some(&a), Some(&b)] {
                            let samples = [
                                Some(observe(&a, 0, 1)),
                                mid.map(|address| observe(address, time, count)),
                                Some(observe(&a, elapsed, end)),
                            ];
                            let rate =
                                CounterSample::per_second(&samples, Duration::from_nanos(limit));
                            let output = rate.map_or_else(|| "-".to_string(), |n| n.to_string());
                            println!("{index}\t{output}");
                            index += 1;
                        }
                    }
                }
            }
        }
    }
    // 5. Finish with four pairs of observations. Two equal numbers mean different
    // things if the meter did not submit a second report.
    let other = engine.enroll(&owner, "second-writer").unwrap();
    grant(&mut engine, &owner, &other, Right::Operate(a.clone()));
    for case in 0..4 {
        let write = |engine: &mut Engine, author: &ouro::Identity, count| {
            let record = Record::new(a.clone()).with("total", Value::Count(count));
            engine.apply(&[author], Change::put(record)).unwrap();
        };
        write(&mut engine, &owner, 10);
        let first = engine.ring(&[&owner]).sample(&a, "total", Duration::ZERO);
        // In order, read the original again, skip a reset, change the writer, then
        // accept an equal value in a fresh report.
        match case {
            0 => {}
            1 => {
                write(&mut engine, &owner, 1);
                write(&mut engine, &owner, 15);
            }
            2 => write(&mut engine, &other, 15),
            _ => write(&mut engine, &owner, 10),
        }
        let last = engine
            .ring(&[&owner])
            .sample(&a, "total", Duration::from_secs(1));
        let rate = CounterSample::per_second(&[first, last], Duration::from_secs(2));
        let output = rate.map_or_else(|| "-".to_string(), |n| n.to_string());
        println!("{index}\t{output}");
        index += 1;
    }
}
