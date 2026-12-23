// SPDX-License-Identifier: MPL-2.0

//! Permission comes from real Engine decisions. The greenhouse's hoses
//! and the grower's priorities belong to this experiment alone.

use super::{ABC, grant};
use ouro::{Address, Change, Engine, Record, Refusal, Right, Schema, Shape, Value, VerifiedImage};

const VALVE: &str = "garden.Valve.v1.state";
const LEFT: u8 = 1;
const RIGHT: u8 = 2;

// Try each valve in its own installation. An observer can read the
// selector after the attempt, even when the controller cannot.
fn attempt(grants: u8, valve: u8) -> u8 {
    let (mut engine, owner) =
        Engine::bootstrap(VerifiedImage::check(b"abc", ABC).unwrap()).unwrap();
    let controller = engine.enroll(&owner, "irrigation").unwrap();
    let schema = Schema::new(VALVE, "A valve command.").field("open", Shape::Flag);
    engine.apply(&[&owner], Change::Define(schema)).unwrap();
    let keys = ["left", "right"].map(|id| Address::new(VALVE, id));
    for (side, key) in [LEFT, RIGHT].into_iter().zip(&keys) {
        for right in [Right::See(key.clone()), Right::Inspect(key.clone())] {
            grant(&mut engine, &owner, &owner, right);
        }
        if grants & side != 0 {
            grant(
                &mut engine,
                &owner,
                &controller,
                Right::Operate(key.clone()),
            );
        }
    }
    let key = &keys[usize::from(valve == RIGHT)];
    let allowed = engine.ring(&[&controller]).may_operate(key, None);
    let command = Record::new(key.clone()).with("open", Value::Flag(true));
    match engine.apply(&[&controller], Change::put(command)) {
        Ok(_) => assert!(allowed),
        Err(Refusal::Denied) => assert!(!allowed),
        Err(other) => panic!("unexpected refusal: {other:?}"),
    }
    let view = engine.ring(&[&owner]).view();
    let recorded = view.get(key).map(|row| &row.fields()["open"]);
    assert_eq!(recorded, allowed.then_some(&Value::Flag(true)));
    if allowed { valve } else { 0 }
}

// Effects use three bits: no delivery, left tray, right tray. The empty
// set supplies no prediction. Compute with sets rather than Lean's lists.
fn classify(effects: [u8; 2], wanted: u8) -> (u8, u8) {
    let mut possible = 0;
    let mut assured = 0;
    for (valve, outcomes) in [LEFT, RIGHT].into_iter().zip(effects) {
        if outcomes & wanted != 0 {
            possible |= valve;
        }
        if outcomes != 0 && outcomes & !wanted == 0 {
            assured |= valve;
        }
    }
    (possible, assured)
}

pub fn compare() {
    println!(
        "dry\taim\tleft\tright\tgrants\tpermitted\tpossible\tassured\tusable\tchoice\tenabling"
    );
    // Keep the decisions from all four fresh installations. A change in
    // grants can be checked against a second installation with the same
    // outcomes and aim, without giving extra rights to the first one.
    let observed =
        [0, LEFT, RIGHT, LEFT | RIGHT].map(|grants| attempt(grants, LEFT) | attempt(grants, RIGHT));
    for grants in 0..4 {
        let permitted = observed[usize::from(grants)];
        let left_tray = 1 << 1;
        let right_tray = 1 << 2;
        for (dry, target) in [("left", left_tray), ("right", right_tray)] {
            for (aim, wanted) in [target, left_tray, right_tray, left_tray | right_tray]
                .into_iter()
                .enumerate()
            {
                for l in 0..8 {
                    for r in 0..8 {
                        let (possible, assured) = classify([l, r], wanted);
                        let usable = permitted & assured;
                        let choice = match usable {
                            0 => "hold",
                            RIGHT => "right",
                            _ => "left",
                        };
                        let mut enabling = 0;
                        if usable == 0 {
                            for valve in [LEFT, RIGHT] {
                                if observed[usize::from(grants | valve)] & assured != 0 {
                                    enabling |= valve;
                                }
                            }
                        }
                        println!(
                            "{dry}\t{aim}\t{l}\t{r}\t{grants}\t{permitted}\t{possible}\t{assured}\t{usable}\t{choice}\t{enabling}"
                        );
                    }
                }
            }
        }
    }
}
