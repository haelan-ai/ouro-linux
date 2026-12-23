// SPDX-License-Identifier: MPL-2.0

//! Exercise the Engine exactly as a host would. Each case begins with
//! a fresh table. All revision numbers come back from accepted records.
use ouro::engine::records::{Expect, Mutation, Records, Removal, Stage};
use ouro::foundation::record::{ScopedAddress, Stored};

#[derive(Clone)]
struct Frozen(bool);

impl Stage for Frozen {
    fn from_withdrawal(withdrawn: bool) -> Self {
        Self(withdrawn)
    }
}

pub fn compare() {
    println!("mask\twithdrew\tfinished\trecreated\tedited\tversion\tfrozen\tpending");
    let key = ScopedAddress::of("garden.Light.v1.state", "bed");
    let write = |expected| Mutation::Write {
        value: Stored {
            key: key.clone(),
            spec: (),
            version: 0,
            phase: Frozen(false),
            finalizers: vec![],
        },
        expected,
        expires_at: None,
    };
    for mask in 0u32..512 {
        let bit = |n: u32| mask & (1u32 << n) != 0;
        let mut db = Records::<Stored<(), Frozen>, u32>::default();
        db.apply(&key, write(Expect::Vacant)).unwrap();

        // A previous occupant makes an edit naming revision one ambiguous
        // if a host ever reuses a revision after deletion.
        if bit(8) {
            db.apply(
                &key,
                Mutation::Withdraw(db[&key].version, Removal::WhenClear),
            )
            .unwrap();
            db.apply(&key, write(Expect::Vacant)).unwrap();
        }
        if bit(0) {
            db.apply(&key, Mutation::Hold(db[&key].version, "a".into(), 1))
                .unwrap();
        }
        if bit(1) {
            db.apply(&key, write(Expect::Version(db[&key].version)))
                .unwrap();
        }
        if bit(5) {
            db.apply(&key, Mutation::Hold(db[&key].version, "b".into(), 2))
                .unwrap();
        }

        // Either holder can be delayed. Only the first may finish "a".
        let v = if bit(2) { 0 } else { db[&key].version };
        let withdrew = db
            .apply(&key, Mutation::Withdraw(v, Removal::WhenClear))
            .is_ok();
        let finished = bit(0) && {
            let v = if bit(4) { 0 } else { db[&key].version };
            let actor = if bit(3) { 3 } else { 1 };
            db.apply(&key, Mutation::Finish(v, "a".into(), actor))
                .is_ok()
        };
        if bit(5) && bit(6) {
            let result = db.apply(&key, Mutation::Finish(db[&key].version, "b".into(), 2));
            assert_eq!(result.is_ok(), withdrew);
        }

        // Try occupying this address again, then try a delayed correction.
        let recreated = db.apply(&key, write(Expect::Vacant)).is_ok();
        let v = if bit(7) { 1 } else { db[&key].version };
        let edited = db.apply(&key, write(Expect::Version(v))).is_ok();
        let r = &db[&key];
        println!(
            "{mask}\t{withdrew}\t{finished}\t{recreated}\t{edited}\t{}\t{}\t{}",
            r.version,
            r.phase.0,
            r.finalizers.len()
        );
    }
}
