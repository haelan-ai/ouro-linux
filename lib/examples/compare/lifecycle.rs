// SPDX-License-Identifier: MPL-2.0

//! Give two participants different permissions and ask what happens
//! to one report. Each bit of the input selects a choice below. Lean
//! makes the same choices using its own transition and observation models.
use super::{ABC, grant};
use ouro::{
    Address, Change, Engine, Identity, Phase, Record, Right, Schema, Shape, Value, VerifiedImage,
    Watch,
};

const TYPE: &str = "garden.Tray.v1.state";

fn read(engine: &Engine, reader: &Identity, key: &Address, watch: &mut Watch) -> String {
    // The observer gets no access to the private journal. Compare the
    // notice, visible value and tracked progress independently.
    let changed = !watch.poll(&engine.ring(&[reader])).unwrap().is_empty();
    let reading = watch.view().get(key);
    let visible = reading.is_some();
    let data = match reading.and_then(|r| r.fields().get("level")) {
        Some(Value::Count(n)) => n.to_string(),
        _ => "-".into(),
    };
    let tracking = watch.status(key).map_or_else(
        || "-".into(),
        |s| {
            format!(
                "{}/{}/{}/{}",
                s.version.number(),
                s.pending,
                s.phase == Phase::Expired,
                s.phase == Phase::Withdrawn
            )
        },
    );
    format!("{changed}/{visible}/{data}/{tracking}")
}

pub fn compare() {
    println!("mask\thold\tedit\tupdate\tclock\twithdraw\tfrozen\tfinish\tremove\tend\treuse\told");
    for mask in 0u16..2048 {
        let bit = |n: u32| mask & (1u16 << n) != 0;
        let (mut engine, editor) =
            Engine::bootstrap(VerifiedImage::check(b"abc", ABC).unwrap()).unwrap();
        let [worker, alternate, reader, guest] = ["worker", "alternate", "reader", "guest"]
            .map(|name| engine.enroll(&editor, name).unwrap());
        let key = Address::new(TYPE, "east");
        let report = |n| Record::new(key.clone()).with("level", Value::Count(n));
        let version = |engine: &Engine| engine.ring(&[&editor]).status(&key).unwrap().version;

        // 1. Compare a guarded editor with a source allowed to post
        // unconditional reports. Both reports expire at tick two.
        let schema = Schema::new(TYPE, "Water level in a tray.")
            .field("level", Shape::Count)
            .fresh_for(2)
            .unwrap();
        let schema = if bit(1) { schema.versioned() } else { schema };
        engine.apply(&[&editor], Change::Define(schema)).unwrap();
        for actor in [&editor, &worker, &alternate, &guest] {
            grant(&mut engine, &editor, actor, Right::See(key.clone()));
            grant(&mut engine, &editor, actor, Right::Track(key.clone()));
        }
        grant(&mut engine, &editor, &editor, Right::Operate(key.clone()));
        if bit(4) {
            grant(&mut engine, &editor, &editor, Right::Remove(key.clone()));
        }
        if bit(0) {
            for actor in [&worker, &alternate] {
                grant(&mut engine, &editor, actor, Right::Finalize(key.clone()));
            }
        }
        // 2. A separate reader can see, inspect or track in any combination.
        for (flag, right) in [
            (7, Right::See(key.clone())),
            (8, Right::Inspect(key.clone())),
            (9, Right::Track(key.clone())),
        ] {
            if bit(flag) {
                grant(&mut engine, &editor, &reader, right);
            }
        }
        engine.apply(&[&editor], Change::create(report(1))).unwrap();
        let start = version(&engine);
        let mut watch = engine.ring(&[&reader]).watch().unwrap();

        // 3. Register cleanup. An old copy of the version may now be stale.
        // A guest can see that version but has no permission to edit.
        let hold = engine
            .apply(&[&worker], Change::Hold(start.clone()))
            .is_ok();
        let expected = if bit(3) {
            start.clone()
        } else {
            version(&engine)
        };
        let change = if bit(2) {
            Change::put(report(2))
        } else {
            Change::replace(expected, report(2))
        };
        let actor = if bit(10) { &editor } else { &guest };
        let edit = engine.apply(&[actor], change).is_ok();
        let update = read(&engine, &reader, &key, &mut watch);
        engine
            .apply(&[&editor], Change::Advance(if bit(6) { 2 } else { 1 }))
            .unwrap();
        let clock = read(&engine, &reader, &key, &mut watch);

        // 4. Try both the original worker and a substitute. Finally reuse
        // the address and retry the edit based on the very first report.
        let withdrawn = engine
            .apply(&[&editor], Change::Withdraw(version(&engine)))
            .is_ok();
        let frozen = read(&engine, &reader, &key, &mut watch);
        let closer = if bit(5) { &worker } else { &alternate };
        let done = engine
            .apply(&[closer], Change::Finish(version(&engine)))
            .is_ok();
        let removed = engine
            .apply(&[&editor], Change::Remove(version(&engine)))
            .is_ok();
        let end = read(&engine, &reader, &key, &mut watch);
        let reused = engine.apply(&[&editor], Change::create(report(3))).is_ok();
        let delayed = engine
            .apply(&[&editor], Change::replace(start, report(4)))
            .is_ok();
        println!(
            "{mask}\t{hold}\t{edit}\t{update}\t{clock}\t{withdrawn}\t{frozen}\t{done}\t{removed}\t{end}\t{reused}\t{delayed}"
        );
    }
}
