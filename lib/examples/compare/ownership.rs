// SPDX-License-Identifier: MPL-2.0

//! Try every combination of two claim grants, three operation grants,
//! delegation, voluntary departure and forced withdrawal. Compare the
//! live view as well as each decision with proofs/Cases/Ownership.lean.
use super::{ABC, grant};
use ouro::{
    Address, Change, Engine, Identity, Record, Right, Schema, Shape, Value, VerifiedImage, Writer,
};

const TYPE: &str = "garden.Flow.v1.telemetry";

pub fn compare() {
    println!("mask\tclaimed\twrote\tvisible\tsecond\tstale\treplaced\tlive");
    for mask in 0u16..256 {
        // 1. Each row begins with a new engine and a single exclusive
        // collection. The steward can tell whether a current report exists.
        let (mut engine, owner) =
            Engine::bootstrap(VerifiedImage::check(b"abc", ABC).unwrap()).unwrap();
        let schema = Schema::new(TYPE, "A flow meter.")
            .exclusive()
            .field("count", Shape::Count);
        engine.apply(&[&owner], Change::Define(schema)).unwrap();
        let address = Address::new(TYPE, "bed");
        grant(&mut engine, &owner, &owner, Right::See(address.clone()));
        let visible = |engine: &Engine| engine.ring(&[&owner]).view().get(&address).is_some();

        // 2. Bits 0 and 1 decide who can compete. Bits 2 through 4
        // independently decide who has permission to write this address.
        let [a, b, caller] = ["a", "b", "caller"].map(|name| engine.enroll(&owner, name).unwrap());
        for (i, who) in [&a, &b, &caller].into_iter().enumerate() {
            if i < 2 && mask & (1 << i) != 0 {
                grant(&mut engine, &owner, who, Right::Claim(TYPE.into()));
            }
            if mask & (4 << i) != 0 {
                grant(&mut engine, &owner, who, Right::Operate(address.clone()));
            }
        }

        // 3. Bit 5 inserts a caller before the writer. Both must have the
        // address grant. Only the writer supplies the claim.
        let write = |engine: &mut Engine, handle: &Option<Writer>, actor: &Identity| {
            let chain: &[&Identity] = if mask & 32 != 0 {
                &[&caller, actor]
            } else {
                &[actor]
            };
            let value = Record::new(address.clone()).with("count", Value::Count(1));
            handle
                .as_ref()
                .is_some_and(|h| h.apply(engine, chain, Change::put(value)).is_ok())
        };
        let first = engine.claim(&a, TYPE).ok();
        let wrote = write(&mut engine, &first, &a);

        // 4. Bits 6 and 7 end the first claim by different routes. If
        // neither is set, an incumbent must keep its place.
        if mask & 64 != 0
            && let Some(handle) = &first
        {
            handle.relinquish(&mut engine, &a).unwrap();
        }
        if mask & 128 != 0 {
            engine
                .apply(
                    &[&owner],
                    Change::Revoke(a.name().into(), Right::Claim(TYPE.into())),
                )
                .unwrap();
        }
        let before = visible(&engine);

        // 5. Try the original handle again after the competing request.
        // A high final count alone would hide which write succeeded.
        let second = engine.claim(&b, TYPE).ok();
        let retry = write(&mut engine, &first, &a);
        let replaced = write(&mut engine, &second, &b);
        println!(
            "{mask}\t{}\t{wrote}\t{before}\t{}\t{retry}\t{replaced}\t{}",
            first.is_some(),
            second.is_some(),
            visible(&engine)
        );
    }
}
