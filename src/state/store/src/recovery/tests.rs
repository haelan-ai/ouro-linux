// SPDX-License-Identifier: MPL-2.0

//! Replay through the store, including both startup orders. The first
//! address may already have been reported and removed in the new run.
use super::*;
use std::fmt::Write;

const TY: &str = "garden.Tray.v1.state";
const SCHEMA: &str = "description: Seeds in a tray\ntype: map\nfields:\n  - name: seeds\n    type: integer\n    description: Number planted\n";

fn tray(id: &str) -> Key {
    Key::new("garden", TY, id)
}
fn description() -> Key {
    Key::new("garden", &format!("{TY}.schema"), "default")
}

fn saved() -> Vec<(Key, Vec<u8>)> {
    let db = Store::new();
    let w = db.writer();
    let types = [tray("a").collection()];
    db.claim_described(w, &types, SCHEMA).unwrap();
    db.persist(w, &types).unwrap();
    vec![
        (description(), db.get(&description()).unwrap().spec),
        (tray("a"), b"seeds: 1\n".to_vec()),
        (tray("b"), b"seeds: 2\n".to_vec()),
    ]
}

#[test]
fn recovery_cases() {
    let original = saved();
    let mut table = String::from("mask\ta\tb\n");
    for mask in 0_u16..1024 {
        let bit = |i: u32| mask & (1 << i) != 0;
        let db = Store::new();
        let w = db.writer();
        let mut rows = original.clone();
        if bit(3) {
            rows[2].1 = b"other: 3\n".to_vec();
        }
        if bit(4) {
            rows.push(original[1].clone());
        }
        if bit(8) {
            rows.reverse();
        }
        let types = [tray("a").collection()];
        let schema = if bit(2) {
            SCHEMA.replace("Number planted", "Number missing")
        } else {
            SCHEMA.into()
        };
        if bit(0) {
            db.claim_described(w, &types, &schema).unwrap();
            if bit(5) {
                let latest = db.create(w, tray("a"), b"seeds: 9\n".to_vec()).unwrap();
                if bit(6) {
                    db.delete(w, &latest.key, latest.version).unwrap();
                }
            }
        }
        if bit(7) {
            db.restore_history(rows.clone());
        }
        if bit(0) && bit(1) {
            db.persist(w, &types).unwrap();
        }
        if !bit(7) || bit(9) {
            db.restore_history(rows.clone());
        }
        if !bit(7) && bit(9) {
            db.restore_history(rows);
        }
        let value = |id| {
            db.get(&tray(id)).map_or(0, |r| {
                crate::Read::of(&r.spec)
                    .get("seeds")
                    .unwrap()
                    .parse::<u64>()
                    .unwrap()
            })
        };
        let accepted = bit(0) && bit(1) && !bit(2) && !bit(3) && !bit(4);
        let first = if bit(0) && bit(5) {
            if bit(6) { 0 } else { 9 }
        } else {
            u64::from(accepted)
        };
        assert_eq!(
            (value("a"), value("b")),
            (first, 2 * u64::from(accepted)),
            "case {mask}"
        );
        writeln!(table, "{mask}\t{}\t{}", value("a"), value("b")).unwrap();
    }
    if let Some(path) = std::env::var_os("RECOVERY_OUT") {
        std::fs::write(path, table).unwrap();
    }
}

#[test]
fn a_new_claim_does_not_inherit_recovery_permission() {
    let db = Store::new();
    let types = [tray("a").collection()];
    let first = db.writer();
    db.claim_described(first, &types, SCHEMA).unwrap();
    db.persist(first, &types).unwrap();
    db.release(first);
    let second = db.writer();
    db.claim_described(second, &types, SCHEMA).unwrap();
    db.restore_history(saved());
    assert!(db.get(&tray("a")).is_none());
    db.persist(second, &types).unwrap();
    assert!(db.get(&tray("a")).is_some());
}

#[test]
fn a_restorer_cannot_opt_another_writer_into_persistence() {
    let db = Store::new();
    let w = db.writer();
    let types = [tray("a").collection()];
    db.claim_described(w, &types, SCHEMA).unwrap();
    db.restore_history(vec![saved().remove(0), (tray("a"), b"seeds: 4\n".to_vec())]);
    assert!(!db.persists(&types[0]));
    assert!(db.get(&tray("a")).is_none());
    db.persist(w, &types).unwrap();
    assert_eq!(db.get(&tray("a")).unwrap().spec, b"seeds: 4\n");
}

#[test]
fn a_deletion_while_history_waits_beats_both_delivery_and_replay() {
    let db = Store::new();
    let w = db.writer();
    let types = [tray("a").collection()];
    db.restore_history(saved());
    db.claim_described(w, &types, SCHEMA).unwrap();
    let r = db.create(w, tray("a"), b"seeds: 9\n".to_vec()).unwrap();
    db.delete(w, &r.key, r.version).unwrap();
    db.persist(w, &types).unwrap();
    let b = db.get(&tray("b")).unwrap();
    db.delete(w, &b.key, b.version).unwrap();
    db.restore_history(saved());
    assert!(db.list(&types[0]).is_empty());
}

#[test]
fn yesterday_is_not_a_new_sample() {
    let db = Store::new();
    db.bound_series(crate::series::Bound {
        window: std::time::Duration::from_secs(3600),
        points: 100,
    });
    let w = db.writer();
    let types = [tray("a").collection()];
    let schema = format!("{SCHEMA}    value: measurement\n    unit: seeds\n");
    db.claim_described(w, &types, &schema).unwrap();
    db.persist(w, &types).unwrap();
    db.restore_history(vec![
        (description(), db.get(&description()).unwrap().spec),
        (tray("a"), b"seeds: 1\n".to_vec()),
    ]);
    let series = Key::new("garden", &format!("{TY}.series"), "a");
    let recovered = db.get(&tray("a")).unwrap();
    assert!(db.get(&series).is_none());
    db.add_finalizer(&tray("a"), "mirror").unwrap();
    assert!(db.get(&series).is_none());
    assert!(db.remove_finalizer(&tray("a"), "mirror").is_err());
    assert!(db.get(&series).is_none());
    let newer = db.get(&tray("a")).unwrap();
    assert!(newer.version > recovered.version);
    let recovered = db
        .update(w, &tray("a"), newer.version, b"seeds: 1\n".to_vec())
        .unwrap();
    assert!(
        String::from_utf8(db.get(&series).unwrap().spec)
            .unwrap()
            .contains("value: 1")
    );
    db.update(w, &tray("a"), recovered.version, b"seeds: 3\n".to_vec())
        .unwrap();
    assert!(
        String::from_utf8(db.get(&series).unwrap().spec)
            .unwrap()
            .contains("value: 3")
    );
}

#[test]
fn socket_history_cannot_omit_the_old_mask_or_meaning() {
    let db = Store::new();
    let w = db.writer();
    let types = [tray("a").collection()];
    db.claim_described(w, &types, SCHEMA).unwrap();
    db.persist(w, &types).unwrap();
    db.restore_history(vec![(tray("a"), b"seeds: 4\n".to_vec())]);
    assert!(db.get(&tray("a")).is_none());
    db.restore_history(saved());
    assert_eq!(db.get(&tray("a")).unwrap().spec, b"seeds: 1\n");
}

#[test]
fn one_recovered_collection_has_one_engine_decision() {
    let db = Store::new();
    let writer = db.writer();
    let types = [tray("a").collection()];
    db.claim_described(writer, &types, SCHEMA).unwrap();
    db.persist(writer, &types).unwrap();
    db.restore_history(saved());
    let recovered: Vec<_> = db
        .decisions()
        .into_iter()
        .filter(|d| d.cause == "recovery")
        .collect();
    assert_eq!(recovered.len(), 2);
    assert_eq!(recovered[0].transaction, recovered[1].transaction);
    for receipt in recovered {
        assert!(db.state().records.recovered(&receipt.key));
        assert_eq!((receipt.before, receipt.after), (None, Some(1)));
    }
}
