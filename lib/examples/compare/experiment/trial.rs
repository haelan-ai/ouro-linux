// SPDX-License-Identifier: MPL-2.0

//! Can an interrupted test leave the shared route changed?
use super::{lab, read, record};
use crate::grant;
use ouro::{Address, Change, Engine, Identity, Refusal, Right, Schema, Shape};

#[derive(Clone, Copy)]
enum Ending {
    Normal,
    Interrupt,
    Revoke,
    Supersede,
}

// Try a versioned edit at the shared or private address. Stop after
// the first edit, remove authority, or let another writer get there
// before the undo. A clean undo still leaves a new revision and history.
fn trial(private: bool, granted: bool, gateway: u64, ending: Ending) -> Option<bool> {
    let ty = "lab.Route.v1.state";
    let schema = Schema::new(ty, "Selected route in one table.")
        .field("value", Shape::Count)
        .versioned();
    let (mut engine, owner, actor) = lab(schema);
    let shared = Address::new(ty, "shared");
    let scratch = Address::new(ty, "private");
    for key in [&shared, &scratch] {
        for right in [
            Right::See(key.clone()),
            Right::Track(key.clone()),
            Right::Inspect(key.clone()),
            Right::Operate(key.clone()),
        ] {
            grant(&mut engine, &owner, &owner, right);
        }
        engine
            .apply(&[&owner], Change::create(record(key, 0)))
            .unwrap();
    }
    let target = if private { &scratch } else { &shared };
    let operate = Right::Operate(target.clone());
    for right in [
        Right::See(target.clone()),
        Right::Track(target.clone()),
        Right::Inspect(target.clone()),
    ] {
        grant(&mut engine, &owner, &actor, right);
    }
    if granted {
        grant(&mut engine, &owner, &actor, operate.clone());
    }
    let revision = |engine: &Engine, who: &Identity, key: &Address| {
        engine.ring(&[who]).status(key).unwrap().version
    };
    let baseline = revision(&engine, &owner, &shared);
    let before = revision(&engine, &actor, target);
    let old = read(&engine, &actor, target).unwrap();
    let change = Change::replace(before, record(target, gateway));
    let start = engine.history(&owner).unwrap().len();
    match engine.apply(&[&actor], change) {
        Ok(_) => {}
        Err(Refusal::Denied) => {
            assert_eq!(revision(&engine, &owner, &shared), baseline);
            assert_eq!(read(&engine, &owner, target), Some(old));
            return None;
        }
        Err(reason) => panic!("unexpected trial refusal: {reason:?}"),
    }
    let installed = revision(&engine, &actor, target);
    assert_eq!(read(&engine, &actor, target), Some(gateway));
    let protected = revision(&engine, &owner, &shared) == baseline;
    let undo = Change::replace(installed.clone(), record(target, old));
    let expected = match ending {
        Ending::Normal => {
            engine.apply(&[&actor], undo).unwrap();
            assert_ne!(revision(&engine, &actor, target), installed);
            old
        }
        Ending::Interrupt => gateway,
        Ending::Revoke => {
            engine
                .apply(&[&owner], Change::Revoke(actor.name().into(), operate))
                .unwrap();
            assert_eq!(engine.apply(&[&actor], undo).unwrap_err(), Refusal::Denied);
            gateway
        }
        Ending::Supersede => {
            engine
                .apply(&[&owner], Change::replace(installed, record(target, 3)))
                .unwrap();
            assert_eq!(
                engine.apply(&[&actor], undo).unwrap_err(),
                Refusal::Conflict
            );
            3
        }
    };
    assert_eq!(read(&engine, &owner, target), Some(expected));
    if private {
        assert_eq!(revision(&engine, &owner, &shared), baseline);
        assert_eq!(read(&engine, &owner, &shared), Some(0));
    }
    let edits = engine.history(&owner).unwrap()[start..]
        .iter()
        .filter(|event| matches!(event.change, Change::Edit { .. }))
        .count();
    assert_eq!(
        edits,
        match ending {
            Ending::Normal | Ending::Revoke => 2,
            Ending::Interrupt => 1,
            Ending::Supersede => 3,
        }
    );
    Some(protected)
}

// Probe both addresses independently of the policy. The trial must
// preserve the shared route at the cut even if the actor can never undo.
pub(super) struct Trial {
    pub(super) admitted: [bool; 2],
    pub(super) protected: bool,
}

pub(super) fn exercise(private: bool) -> Trial {
    let mut protected = true;
    let admitted = [false, true].map(|granted| {
        let [a, b] = [1, 2].map(|g| trial(private, granted, g, Ending::Normal).is_some());
        assert_eq!(a, b);
        a
    });
    for gateway in [1, 2] {
        for end in [
            Ending::Normal,
            Ending::Interrupt,
            Ending::Revoke,
            Ending::Supersede,
        ] {
            protected &= trial(private, true, gateway, end).unwrap();
        }
    }
    Trial {
        admitted,
        protected,
    }
}
