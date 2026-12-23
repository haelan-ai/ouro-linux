// SPDX-License-Identifier: MPL-2.0

//! Compare the decision to launch and the participant's actual powers
//! against proofs/Cases/Release.lean. Every row proposes a fresh release.
use super::{ABC, grant};
use ouro::{
    Address, Category, Change, Engine, Key, Launch, Record, Release, Right, Schema, Value,
    VerifiedImage, library, standard,
};

pub fn compare() {
    println!("mask\tlaunched\tsee\toperate");
    for mask in 0u16..256 {
        // 1. Bit 2 selects a nonexistent prerequisite. Bit 3 repeats
        // the edition in the same batch. Either error must stop startup.
        let parent = if mask & 4 != 0 {
            Key::new("foundation", "count", 2)
        } else {
            standard::count()
        };
        let mut terms = library! { "garden" {
            pulses(1): Category::Unit, "Pulses.", [parent];
        }};
        let key = terms[0].key.clone();
        if mask & 8 != 0 {
            terms.push(terms[0].clone());
        }

        // 2. Bit 4 attempts to enroll a second steward. Bits 5 and 6
        // request independent discovery and operation grants. Bit 7
        // supplies a proportion where a counter requires an event unit.
        let name = if mask & 16 != 0 { "steward" } else { "sensor" };
        let ty = "garden.Meter.v1.telemetry";
        let address = Address::new(ty, "room");
        let mut rights = Vec::new();
        if mask & 32 != 0 {
            rights.push(Right::See(address.clone()));
        }
        if mask & 64 != 0 {
            rights.push(Right::Operate(address.clone()));
        }
        let unit = if mask & 128 == 0 {
            key.clone()
        } else {
            standard::percent()
        };
        let plan = Release::default()
            .library(terms)
            .schema(Schema::new(ty, "Pulses.").counter("total", unit))
            .participant(name, rights);

        // 3. The harness plays the approving host. Bits 0 and 1 control
        // the digest comparison and permission to publish the unit.
        let image = VerifiedImage::check(b"abc", ABC).unwrap();
        let mut expected = plan.measure(&image);
        if mask & 1 == 0 {
            expected[0] ^= 1;
        }
        let allowed: &[Key] = if mask & 2 != 0 { &[key] } else { &[] };
        let result = plan
            .verify(image, expected, allowed)
            .and_then(Engine::launch);

        // 4. Probe both rights through the public API. The steward creates
        // a record so a reader without write access can still discover it.
        let Ok(Launch {
            mut engine,
            steward,
            participants,
        }) = result
        else {
            println!("{mask}\tfalse\tfalse\tfalse");
            continue;
        };
        let actor = &participants["sensor"];
        grant(
            &mut engine,
            &steward,
            &steward,
            Right::Operate(address.clone()),
        );
        let put = Change::put(Record::new(address.clone()).with("total", Value::Count(1)));
        engine.apply(&[&steward], put.clone()).unwrap();
        let visible = engine.ring(&[actor]).view().get(&address).is_some();
        let wrote = engine.apply(&[actor], put).is_ok();
        println!("{mask}\ttrue\t{visible}\t{wrote}");
    }
}
