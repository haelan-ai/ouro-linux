// SPDX-License-Identifier: MPL-2.0

//! Ask the same questions as the Lean model of a single snapshot.
//! All three trays exist. Vary what the visitor can see, where they
//! left off and how many records they want at a time.
use super::{ABC, grant};
use ouro::client::{Collection, ScopedAddress};
use ouro::{Address, Change, Engine, Record, Right, Schema, Shape, Value, VerifiedImage};

pub fn compare() {
    const TRAY: &str = "garden.beds.Tray.v1.state";
    const POT: &str = "garden.beds.Pot.v1.state";
    let trays = Collection::of(TRAY);
    println!("mask\tget\tids\tnext");
    for mask in 0..256u32 {
        let (mut engine, owner) =
            Engine::bootstrap(VerifiedImage::check(b"abc", ABC).unwrap()).unwrap();
        let visitor = engine.enroll(&owner, "visitor").unwrap();
        for ty in [TRAY, POT] {
            let schema = Schema::new(ty, "Water remaining.").field("level", Shape::Count);
            engine.apply(&[&owner], Change::Define(schema)).unwrap();
        }
        // The pot and a tray share an ID. Permission to read the pot
        // must never make the tray appear in a lookup or on a page.
        for (bit, (ty, id)) in [(TRAY, "a"), (TRAY, "b"), (TRAY, "c"), (POT, "b")]
            .into_iter()
            .enumerate()
        {
            let key = Address::new(ty, id);
            grant(&mut engine, &owner, &owner, Right::Operate(key.clone()));
            let row = Record::new(key.clone()).with("level", Value::Count(1));
            engine.apply(&[&owner], Change::put(row)).unwrap();
            if mask & (1 << bit) != 0 {
                grant(&mut engine, &owner, &visitor, Right::See(key.clone()));
                grant(&mut engine, &owner, &visitor, Right::Inspect(key));
            }
        }

        let mut client = engine.ring(&[&visitor]).client();
        let found = client.read(&Address::new(TRAY, "b")).unwrap().is_some();
        let start = ["", "a", "b", "c"][((mask >> 4) & 3) as usize];
        let cursor = (!start.is_empty()).then(|| ScopedAddress::of(TRAY, start).to_string());
        let page = client.page(&trays, cursor.as_deref(), mask >> 6).unwrap();
        let ids: Vec<_> = page.rows.iter().map(|r| r.address().id.as_str()).collect();
        let next = page.next.map_or("-", |_| *ids.last().unwrap());
        let items = if ids.is_empty() {
            "-".to_owned()
        } else {
            ids.join(",")
        };
        println!("{mask}\t{found}\t{items}\t{next}");
    }
}
