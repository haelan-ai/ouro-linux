// SPDX-License-Identifier: MPL-2.0

//! A meter reports level 2. A gardener asks what level is installed.
//! Vary the writer's evidence independently of the gardener's rights.
//! The case number selects inputs only. The Engine computes the outcomes.
use ouro::engine::{
    hosted::{Edit, Hosted},
    records::Expect,
};
use ouro::ring::{
    authority::Claims,
    disclosure::Disclosure,
    enforcement::{Route, Writer},
};
use ouro::{Address, Engine, Record, Value};

pub fn compare() {
    const METER: &str = "garden.Meter.v1.state";
    println!("mask\taccepted\tvisible\tlevel");
    for mask in 0..256u32 {
        let key = Address::new(METER, "north");
        let mut engine: Engine<Hosted<Record, Record, u32>> = Engine::hosted(4.try_into().unwrap());
        let mut claims = Claims::default();
        claims
            .acquire(&1, std::slice::from_ref(&key.type_name))
            .unwrap();
        let generation = claims.generation(&key.type_name);
        // Start at level 1, revision 2. The earlier report gives the
        // caller a real, obsolete revision to try to replace.
        for (number, expected) in [(0, Expect::Vacant), (1, Expect::Version(1))] {
            let writer =
                Writer::claimed(&claims, key.clone(), &1, generation, true, Route::Ordinary);
            let report = writer
                .direct()
                .unwrap()
                .validate(|address| {
                    Ok::<_, ()>(Record::new(address.clone()).with("level", Value::Count(number)))
                })
                .unwrap();
            engine
                .transact(
                    "meter".into(),
                    vec![Edit::report(report, "report", expected)],
                )
                .unwrap();
        }

        // The same credential can return to the same collection. A
        // request from before that handoff still names the old claim.
        if mask & 2 == 0 {
            claims.release(&1);
            claims
                .acquire(&1, std::slice::from_ref(&key.type_name))
                .unwrap();
        }
        let route = if mask & 4 != 0 {
            Route::Ordinary
        } else {
            Route::Managed
        };
        let writer = Writer::claimed(&claims, key.clone(), &1, generation, mask & 1 != 0, route);
        let max = if mask & 16 != 0 { 2 } else { 1 };
        let report = writer
            .authorize([true, mask & 8 != 0])
            .ok()
            .and_then(|permit| {
                permit
                    .validate(|address| {
                        if 2 > max {
                            return Err(());
                        }
                        Ok(Record::new(address.clone()).with("level", Value::Count(2)))
                    })
                    .ok()
            });
        let revision = if mask & 32 != 0 { 2 } else { 1 };
        let accepted = match report {
            Some(body) => engine
                .transact(
                    "meter".into(),
                    vec![Edit::report(body, "report", Expect::Version(revision))],
                )
                .is_ok(),
            None => {
                engine.refuse("meter".into(), vec![key.clone()], "report", false);
                false
            }
        };
        assert_eq!(engine.decisions().count(), 3);
        let reader = Disclosure::new(mask & 64 != 0, mask & 128 != 0, false);
        let visible = reader.field(false, false);
        let Value::Count(installed) = engine.records()[&key].fields["level"] else {
            panic!("meter level")
        };
        assert_eq!(installed, if accepted { 2 } else { 1 });
        let level = if visible { installed } else { 0 };
        println!("{mask}\t{accepted}\t{visible}\t{level}");
    }
}
