// SPDX-License-Identifier: MPL-2.0

//! Exercise the shared planner with a live revision clock. The two trays
//! can arrive in either order. Even a deletion leaves its own revision.
use ouro::engine::records::{Expect, Mutation, Records, Removal};
use ouro::engine::recovery::{Batch, Destination};
use ouro::{Address, Record, Value};

type Table = Records<Record, ()>;

fn write(db: &mut Table, key: &Address, count: u64, expected: Expect) {
    let value = Record::new(key.clone()).with("seeds", Value::Count(count));
    db.apply(
        key,
        Mutation::Write {
            value,
            expected,
            expires_at: None,
        },
    )
    .unwrap();
}

pub fn compare() {
    println!("mask\ta\tb");
    let a = Address::new("garden.Tray.v1.state", "a");
    let b = Address::new("garden.Tray.v1.state", "b");
    for mask in 0_u16..1024 {
        let bit = |i: u32| mask & (1 << i) != 0;
        let mut db = Table::default();
        if bit(0) && bit(5) {
            write(&mut db, &a, 9, Expect::Vacant);
            if bit(6) {
                db.apply(&a, Mutation::Withdraw(1, Removal::WhenClear))
                    .unwrap();
            }
        }
        let mut rows = vec![(&a, Some(1)), (&b, (!bit(3)).then_some(2))];
        if bit(4) {
            rows.push(rows[0]);
        }
        if bit(8) {
            rows.reverse();
        }
        let mut batch = Batch::default();
        batch.describe("planted");
        for (key, value) in rows {
            batch.insert(key.clone(), value);
        }
        let current = if bit(2) { "missing" } else { "planted" };
        let mut recover = |persistent| {
            let state = if bit(0) && persistent {
                Destination::Ready
            } else {
                Destination::Waiting
            };
            if let Ok(plan) = batch.prepare(
                &db,
                state,
                |old| old.copied() == Some(current),
                |key, value| value.map(|v| (key.clone(), v)),
            ) {
                for (key, value) in plan.into_changes() {
                    write(&mut db, &key, value, Expect::Unseen);
                    assert!(db.recovered(&key));
                }
            }
        };
        if bit(7) {
            recover(false);
        }
        recover(bit(1));
        if bit(9) {
            recover(bit(1));
        }
        let count = |key| match db.get(key).and_then(|r| r.fields.get("seeds")) {
            Some(Value::Count(n)) => *n,
            _ => 0,
        };
        println!("{mask}\t{}\t{}", count(&a), count(&b));
    }
}
