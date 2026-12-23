// SPDX-License-Identifier: MPL-2.0

//! Replay through the store, including both startup orders. The first
//! address may already have been reported and removed in the new run.
use super::*;
use std::fmt::Write;

const TY: &str = "garden.Tray.v1.state";
const SCHEMA: &str = "description: Seeds in a tray\ntype: map\nfields:\n  - name: seeds\n    type: integer\n    description: Number planted\n";

fn tray(id: &str) -> Key {
    Key::of(TY, id)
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
fn only_a_complete_snapshot_can_confirm_recovery() {
    use crate::{RESTORED, client::Restored};
    let db = Store::new();
    let ready = || Restored::check(&db.conditions(Some("node"))).is_ok();
    let writer = db.writer();
    db.claim(writer, &[Collection::in_namespace("node")])
        .unwrap();
    db.describe(writer, "node", "This machine", &[]).unwrap();
    assert!(
        db.set_condition(writer, "node", RESTORED, true, "fine")
            .is_err()
    );
    assert!(
        db.own_condition("node", RESTORED, true, "fine", &[])
            .is_err()
    );
    db.restore(Vec::new());
    assert!(!ready());
    db.restore_history(Vec::new());
    assert!(ready());
    let reports = db.conditions(Some("node"));
    assert!(Restored::check(&[reports.clone(), reports].concat()).is_err());

    db.restore_history(saved());
    assert!(!ready());
    let types = [tray("a").collection()];
    db.claim_described(writer, &types, SCHEMA).unwrap();
    assert!(!ready());
    db.persist(writer, &types).unwrap();
    assert!(ready());

    // Re-reporting a value does not authorize reinterpreting its history.
    let mut changed = saved();
    changed[0].1 = b"class: state\ndescription: unrelated\n".to_vec();
    db.restore_history(changed);
    assert!(!ready());
    db.restore_history(Vec::new());
    db.restore_history(saved());
    assert!(!ready());
}

#[test]
fn a_refused_batch_cannot_publish_an_empty_replacement() {
    for first in [false, true] {
        let db = Store::new();
        let w = db.writer();
        let types = [tray("a").collection()];
        let mut rows = saved();
        rows[2].1 = b"other: 3\n".to_vec();
        if first {
            db.restore_history(rows.clone());
        }
        db.claim_described(w, &types, SCHEMA).unwrap();
        db.persist(w, &types).unwrap();
        if !first {
            db.restore_history(rows);
        }
        db.persist(w, &types).unwrap();
        assert!(db.list(&types[0]).is_empty());
        let publication = db.get(&description()).unwrap();
        assert_eq!(crate::Read::of(&publication.spec).get("persist"), None);
        assert!(crate::client::Restored::check(&db.conditions(Some("node"))).is_err());
    }
}

#[test]
fn explicit_predecessors_do_not_authorize_changing_existing_fields() {
    let previous = String::from_utf8(saved()[0].1.clone()).unwrap();
    let id = Store::declaration_digest(previous.as_bytes());
    let current = previous.replace("type: map", &format!("predecessors: {id}\ntype: map"))
        .replace("  - name: source", "  - name: note\n    type: text\n    value: fact\n    description: Label\n  - name: source");
    let accepts = |new: &str| Store::preserves_declaration(previous.as_bytes(), new.as_bytes());
    assert!(accepts(&current));
    for changed in [
        current.replace(&id, &"0".repeat(64)),
        current.replace("type: integer", "type: text"),
        current.replace("name: seeds", "name: grains"),
        current.replace("Number planted", "Number missing"),
        current.replace("name: note", "name: seeds"),
        current.replace("description: Label", "required: true"),
        current.replace("description: Label", "link: record"),
        current.replace("description: Label", "unit: seconds"),
        current.replace("link: record", "link: condition"),
        current.replace("persist: yes", "persist: no"),
    ] {
        assert!(!accepts(&changed), "{changed}");
    }
    let private = previous.replace("name: seeds", "name: seeds\n    sensitive: true");
    let offered = current.replace(&id, &Store::declaration_digest(private.as_bytes()));
    assert!(!Store::preserves_declaration(
        private.as_bytes(),
        offered.as_bytes()
    ));
    for malformed in [format!("{id} {id}"), id.to_uppercase(), "*".into()] {
        let db = Store::new();
        let schema = format!("{SCHEMA}predecessors: {malformed}\n");
        assert!(
            db.claim_described(db.writer(), &[tray("a").collection()], &schema)
                .is_err()
        );
    }
}

#[test]
fn a_writer_may_change_how_its_kept_records_are_shown() {
    let previous = String::from_utf8(saved()[0].1.clone()).unwrap();
    let marked = SCHEMA
        .replace(
            "type: map",
            "line: Garden\ntab: Garden\nlabel: tray\ntype: map",
        )
        .replace(
            "type: integer",
            "type: integer\n    label: sown\n    shown: yes\n    good: 1,2\n    bad: 0",
        );
    let published = |schema: &str| {
        let db = Store::new();
        let types = [tray("a").collection()];
        let w = db.writer();
        db.claim_described(w, &types, schema).unwrap();
        db.persist(w, &types).unwrap();
        String::from_utf8(db.get(&description()).unwrap().spec).unwrap()
    };
    let current = published(&marked);
    let accepts =
        |old: &str, new: &str| Store::preserves_declaration(old.as_bytes(), new.as_bytes());
    assert!(accepts(&previous, &current));
    assert!(accepts(&current, &previous));
    // The same change of display cannot carry a change of what it holds,
    // nor can a word where it isn't one, or text the parser would alter.
    for changed in [
        current.replace("Number planted", "Number missing"),
        current.replace("type: integer", "type: text"),
        current.replace("name: seeds", "name: grains"),
        current.replace("persist: yes", "persist: no"),
        current.replace("    shown: yes", "    unit: seeds\n    shown: yes"),
        current.replace("    shown: yes", "    tab: Garden\n    shown: yes"),
        current.replace("tab: Garden", "tab:   Garden"),
    ] {
        assert_ne!(changed, current);
        assert!(!accepts(&previous, &changed), "{changed}");
    }
    // An added mask and an added word can arrive together.
    let masked = current.replace("    label: sown", "    sensitive: true\n    label: sown");
    assert!(accepts(&previous, &masked));
    assert!(!accepts(&masked, &previous));

    for first in [false, true] {
        let db = Store::new();
        let w = db.writer();
        let types = [tray("a").collection()];
        if first {
            db.restore_history(saved());
        }
        db.claim_described(w, &types, &marked).unwrap();
        db.persist(w, &types).unwrap();
        if !first {
            db.restore_history(saved());
        }
        assert_eq!(db.get(&tray("a")).unwrap().spec, b"seeds: 1\n");
        assert!(crate::client::Restored::check(&db.conditions(Some("node"))).is_ok());
        // The next writer shows them another way, and they stay.
        db.release(w);
        let next = db.writer();
        db.claim_described(next, &types, SCHEMA).unwrap();
        assert_eq!(db.get(&tray("b")).unwrap().spec, b"seeds: 2\n");
    }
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
