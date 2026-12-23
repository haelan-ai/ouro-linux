// SPDX-License-Identifier: MPL-2.0

//! Two attempts to set the same pair of vents. The gardener for each
//! attempt can have a different set of grants. Read the final settings,
//! the steward's journal and a gardener's watch independently.
use super::{ABC, grant};
use ouro::{Address, Change, Engine, Record, Right, Schema, Shape, Value, VerifiedImage};

pub fn compare() {
    const TARGET: &str = "garden.Vent.v1.configuration";
    println!("mask\tfirst\tsecond\teast\twest\tdecisions\tnotices");
    for mask in 0..256u32 {
        let (mut engine, owner) =
            Engine::bootstrap(VerifiedImage::check(b"abc", ABC).unwrap()).unwrap();
        let vents = ["east", "west"].map(|id| Address::new(TARGET, id));
        let schema = Schema::new(TARGET, "Requested vent position.").field("level", Shape::Count);
        engine.apply(&[&owner], Change::Define(schema)).unwrap();
        let reader = engine.enroll(&owner, "reader").unwrap();
        for key in &vents {
            grant(&mut engine, &owner, &reader, Right::See(key.clone()));
            grant(&mut engine, &owner, &reader, Right::Inspect(key.clone()));
        }
        let mut watch = engine.ring(&[&reader]).watch().unwrap();
        let mut notices = 0;
        let [first, second] = [0, 1].map(|round| {
            let bits = (mask >> (4 * round)) & 15;
            let actor = engine.enroll(&owner, &format!("gardener{round}")).unwrap();
            let mut edits = Vec::new();
            for (index, key) in vents.iter().enumerate() {
                if bits & (1 << index) != 0 {
                    grant(&mut engine, &owner, &actor, Right::Operate(key.clone()));
                }
                let target = if bits & 4 != 0 { &vents[0] } else { key };
                edits.push(Record::new(target.clone()).with("level", Value::Count(round + 1)));
            }
            if bits & 8 != 0 {
                edits.reverse();
            }
            let applied = engine.apply(&[&actor], Change::Configure(edits)).is_ok();
            let count = watch.poll(&engine.ring(&[&reader])).unwrap().len();
            assert_eq!(count, if applied { 2 } else { 0 });
            notices += count;
            applied
        });
        let view = engine.ring(&[&reader]).view();
        let [east, west] = vents.each_ref().map(|key| {
            view.get(key).map_or(0, |r| {
                let Value::Count(level) = r.fields()["level"] else {
                    panic!("vent position")
                };
                level
            })
        });
        let history: Vec<_> = engine
            .history(&owner)
            .unwrap()
            .iter()
            .filter(|e| matches!(e.change, Change::Configure(_)))
            .map(|e| e.decision.is_ok())
            .collect();
        assert_eq!(history, [first, second]);
        let decisions = history.len();
        println!("{mask}\t{first}\t{second}\t{east}\t{west}\t{decisions}\t{notices}");
    }
}
