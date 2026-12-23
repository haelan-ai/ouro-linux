// SPDX-License-Identifier: MPL-2.0

//! Ask two independent questions of the same greenhouse. Can this
//! credential claim the light meter? Can three participants read the
//! moisture report together? Changing one answer must not change the other.
use super::{ABC, grant};
use ouro::ring::authority::permission;
use ouro::{Behavior, Change, Engine, Right, Schema, Shape, VerifiedImage};

const METER: &str = "garden.Light.v1.telemetry";
const REPORT: &str = "garden.Moisture.v1.state";

pub fn compare() {
    // Both stewards have the same name. Each belongs to one Engine.
    let start = || Engine::bootstrap(VerifiedImage::check(b"abc", ABC).unwrap()).unwrap();
    let (_, foreign) = start();
    println!("mask\tknown\tclaimed\tread");
    for mask in 0u16..1024 {
        let bit = |i: usize| mask & (1u16 << i) != 0;
        let (mut engine, steward) = start();
        let schema = Schema::new(METER, "Light at the canopy.")
            .exclusive()
            .field("level", Shape::Count);
        engine.apply(&[&steward], Change::Define(schema)).unwrap();
        let right = Right::Claim(METER.into());
        if !bit(1) {
            grant(&mut engine, &steward, &steward, right.clone());
        }
        if bit(2) {
            let first = engine.enroll(&steward, "first").unwrap();
            grant(&mut engine, &steward, &first, right);
            engine.claim(&first, METER).unwrap();
        }
        // History is available to the genuine steward even without a
        // claim grant. A foreign steward can do neither.
        let shown = if bit(0) { &foreign } else { &steward };
        let known = engine.history(shown).is_some();
        let claimed = engine.claim(shown, METER).is_ok();

        // The target spelling stays fixed while its contract varies.
        let behavior = if bit(5) {
            Behavior::Secret
        } else {
            Behavior::Observation
        };
        let scope = |missing, specific| {
            if bit(missing) {
                vec![]
            } else if bit(specific) {
                vec!["r:garden.Moisture".into()]
            } else {
                vec!["r:garden".into()]
            }
        };
        let chain = [scope(3, 6), scope(4, 7), scope(8, 9)];
        let read = permission::delegated(&chain[0], false, &chain[1..], |lines| {
            permission::may(lines, 'r', REPORT, behavior)
        });
        println!("{mask}\t{known}\t{claimed}\t{read}");
    }
}
