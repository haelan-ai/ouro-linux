// SPDX-License-Identifier: MPL-2.0

//! Exercise both the decision and the resulting catalog. A refusal must
//! leave even the first perfectly valid definition unpublished.
use super::{ABC, grant};
use ouro::{Category, Change, Definition, Engine, Key, Right, VerifiedImage, standard};

pub fn compare() {
    println!("mask\taccepted\tquantity\tunit");
    // 1. Use one bit per choice. Start with the proposed quantity and unit absent
    // from a fresh catalog. Compare with proofs/Cases/Library.lean.
    for mask in 0u8..128 {
        let (mut engine, owner) =
            Engine::bootstrap(VerifiedImage::check(b"abc", ABC).unwrap()).unwrap();
        let author = engine.enroll(&owner, "author").unwrap();
        let volume = Key::new("garden", "volume", 1);
        let liter = Key::new("garden", "liter", 1);
        // 2. Bits 0 and 1 choose which editions the author may publish. Give the
        // steward independent discovery rights so we can inspect the result.
        for (bit, k) in [(1, &volume), (2, &liter)] {
            if mask & bit != 0 {
                grant(&mut engine, &owner, &author, Right::Publish(k.clone()));
            }
            grant(&mut engine, &owner, &owner, Right::See(k.address()));
        }
        // 3. Bit 2 controls access to the existing measurement. Bit 3 changes the
        // parent into a nature, a valid term that cannot serve as a quantity.
        let root = standard::measurement();
        grant(&mut engine, &owner, &author, Right::See(root.address()));
        if mask & 4 != 0 {
            grant(&mut engine, &owner, &author, Right::Inspect(root.address()));
        }
        let role = if mask & 8 != 0 {
            Category::Nature
        } else {
            Category::Quantity
        };
        let a = Definition::new(volume.clone(), role, "Volume").using(root);
        // 4. Bit 6 requests an edition we never supplied. Bits 4 and 5 below
        // reverse the order or repeat the first definition.
        let parent = if mask & 64 != 0 {
            Key::new("garden", "volume", 2)
        } else {
            volume.clone()
        };
        let b = Definition::new(liter.clone(), Category::Unit, "Liter").using(parent);
        let mut batch = vec![a.clone(), b];
        if mask & 16 != 0 {
            batch.reverse();
        }
        if mask & 32 != 0 {
            batch.push(a);
        }
        // 5. Compare both the decision and the resulting entries. An
        // implementation that refused the last row after installing the first
        // would be observable here.
        let accepted = engine.apply(&[&author], Change::Publish(batch)).is_ok();
        let view = engine.ring(&[&owner]).view();
        println!(
            "{mask}\t{accepted}\t{}\t{}",
            view.get(&volume.address()).is_some(),
            view.get(&liter.address()).is_some()
        );
    }
}
