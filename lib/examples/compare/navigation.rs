// SPDX-License-Identifier: MPL-2.0

//! Compare every combination of six grants alone and under delegation.
//! The member and the two labeled references point to the same address.
use super::{ABC, NODE, grant};
use ouro::{Address, Change, Engine, Identity, Record, Right, Schema, Shape, Value, VerifiedImage};
use std::num::NonZeroUsize;

fn actors(engine: &mut Engine, owner: &Identity, name: &str, grants: &[Right]) -> Vec<Identity> {
    (0..64)
        .map(|mask| {
            let actor = engine.enroll(owner, &format!("{name}{mask}")).unwrap();
            for (i, right) in grants.iter().enumerate() {
                if mask & (1 << i) != 0 {
                    grant(engine, owner, &actor, right.clone());
                }
            }
            actor
        })
        .collect()
}

pub fn compare() {
    let (mut engine, owner) =
        Engine::bootstrap(VerifiedImage::check(b"abc", ABC).unwrap()).unwrap();
    let a = Address::new(NODE, "a");
    let b = Address::new(NODE, "b");
    let schema = Schema::new(NODE, "Two kinds of relationship.")
        .field("members", Shape::Members)
        .field("notes", Shape::References);
    engine.apply(&[&owner], Change::Define(schema)).unwrap();
    let rights = [
        Right::See(a.clone()),
        Right::See(b.clone()),
        Right::Inspect(a.clone()),
        Right::Link(a.clone(), b.clone()),
        Right::Operate(b.clone()),
        Right::History(a.clone()),
    ];
    for right in rights.iter().cloned().chain([Right::Operate(a.clone())]) {
        grant(&mut engine, &owner, &owner, right);
    }
    let empty = |key: &Address| {
        Record::new(key.clone())
            .with("members", Value::Members(Default::default()))
            .with("notes", Value::References(Default::default()))
    };
    for key in [&a, &b] {
        engine.apply(&[&owner], Change::put(empty(key))).unwrap();
    }
    let row = Record::new(a.clone())
        .with("members", Value::Members([b.clone()].into()))
        .with(
            "notes",
            Value::References([("first".into(), b.clone()), ("second".into(), b.clone())].into()),
        );
    engine.apply(&[&owner], Change::put(row)).unwrap();
    let callers = actors(&mut engine, &owner, "caller", &rights);
    let delegates = actors(&mut engine, &owner, "delegate", &rights);
    assert!(
        engine
            .apply(&[&callers[0]], Change::put(empty(&a)))
            .is_err()
    );

    println!(
        "caller\tdelegate\tget\tlinks\treferences\tmore\tmembers\tdirect\trouted\thistory\twhy"
    );
    for (caller, actor) in callers.iter().enumerate() {
        for delegate in 0..=delegates.len() {
            let mut chain = vec![actor];
            chain.extend(delegates.get(delegate));
            let ring = engine.ring(&chain);
            let nav = ring.navigation();
            let get = nav.get(&a).is_some();
            let links = nav.links(&a).count();
            let mut incoming = nav.references(&b);
            let first = incoming.page(NonZeroUsize::MIN);
            let more = incoming.has_more();
            let back = first.len() + incoming.count();
            let members = nav.members(&a).count();
            let direct = ring.may_operate(&b, None);
            let routed = ring.may_operate(&b, Some(&a));
            let history = nav.history(&a).count();
            let why = nav.why(&a).is_some();
            println!(
                "{caller}\t{delegate}\t{get}\t{links}\t{back}\t{more}\t{members}\t{direct}\t{routed}\t{history}\t{why}"
            );
        }
    }
}
