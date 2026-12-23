// SPDX-License-Identifier: MPL-2.0

use super::*;
use crate::Collection;

fn meter() -> (Store, Writer, Key) {
    let db = Store::new();
    let writer = db.writer();
    let key = Key::new("garden", "garden.Light.v1.state", "bed");
    db.claim_described(
        writer,
        &[Collection::new("garden", &key.r#type)],
        "description: Light.\n",
    )
    .unwrap();
    (db, writer, key)
}

#[test]
fn a_delayed_edit_cannot_reach_a_replacement() {
    let (db, writer, key) = meter();
    let old = db.create(writer, key.clone(), vec![]).unwrap();
    db.delete(writer, &key, old.version).unwrap();
    let next = db.create(writer, key.clone(), vec![]).unwrap();
    assert!(next.version > old.version);
    assert!(matches!(
        db.update(writer, &key, old.version, vec![]),
        Err(Error::Conflict { .. })
    ));
    assert!(matches!(
        db.delete(writer, &key, old.version),
        Err(Error::Conflict { .. })
    ));
    assert_eq!(db.get(&key), Some(next));
    let audit = db.decisions();
    let last = audit.last().unwrap();
    assert_eq!(last.outcome, "conflict");
    assert_eq!(last.before, last.after);
}

#[test]
fn disconnect_preserves_the_duty_and_schema_until_completion() {
    let (db, writer, key) = meter();
    let collection = key.collection();
    db.create(writer, key.clone(), vec![]).unwrap();
    db.add_finalizer(&key, "mirror").unwrap();
    db.release(writer);
    assert_eq!(db.get(&key).unwrap().phase, Phase::Deleting);
    assert!(db.state().published.schema(&collection).is_some());
    let next = db.writer();
    let claim = || {
        db.claim_described(
            next,
            std::slice::from_ref(&collection),
            "description: Sun.\n",
        )
    };
    assert!(claim().is_err());
    db.remove_finalizer(&key, "mirror").unwrap();
    assert_eq!(db.get(&key), None);
    assert!(db.state().published.schema(&collection).is_none());
    claim().unwrap();
}

#[test]
fn disconnect_hides_the_secret_even_in_the_deletion_event() {
    let db = Store::new();
    let writer = db.writer();
    let key = Key::new("garden", "garden.Code.v1", "door");
    let collection = key.collection();
    db.claim_secret_described(
        writer,
        std::slice::from_ref(&collection),
        "description: Door code.\n",
    )
    .unwrap();
    let watch = db.watch(&collection);
    let all = db.watch_all();
    watch.recv().unwrap();
    all.recv().unwrap();
    db.create(writer, key.clone(), b"private".to_vec()).unwrap();
    db.release(writer);
    assert!(matches!(watch.try_recv(), Ok(Event::Deleted(r)) if r.key == key && r.spec.is_empty()));
    for event in all.try_iter() {
        assert!(!matches!(event, Event::Deleted(r) if r.key == key));
    }
}

// Replay the Lean inputs through the Linux store, including actual claims,
// writer sessions, revision checks and withdrawal on the public writer path.
#[test]
fn mutation_cases() {
    use std::fmt::Write as _;
    let mut rows =
        String::from("mask\twithdrew\tfinished\trecreated\tedited\tversion\tfrozen\tpending\n");
    for mask in 0u32..512 {
        let bit = |n: u32| mask & (1u32 << n) != 0;
        let (db, writer, key) = meter();
        let first = db.writer();
        let second = db.writer();
        let stranger = db.writer();
        let version = || db.get(&key).unwrap().version;
        let cleanup = |who, label, v, finish| {
            db.cleanup(&key, label, Holder::Session(who), Some((who, v)), finish)
        };
        db.create(writer, key.clone(), vec![]).unwrap();
        if bit(8) {
            db.delete(writer, &key, version()).unwrap();
            db.create(writer, key.clone(), vec![]).unwrap();
        }
        if bit(0) {
            cleanup(first, "a", version(), false).unwrap();
        }
        if bit(1) {
            db.update(writer, &key, version(), vec![1]).unwrap();
        }
        if bit(5) {
            cleanup(second, "b", version(), false).unwrap();
        }
        let withdrew = db
            .delete(writer, &key, if bit(2) { 0 } else { version() })
            .is_ok();
        let finished = bit(0)
            && cleanup(
                if bit(3) { stranger } else { first },
                "a",
                if bit(4) { 0 } else { version() },
                true,
            )
            .is_ok();
        if bit(5) && bit(6) {
            assert_eq!(cleanup(second, "b", version(), true).is_ok(), withdrew);
        }
        let recreated = db.create(writer, key.clone(), vec![]).is_ok();
        let edited = db
            .update(writer, &key, if bit(7) { 1 } else { version() }, vec![2])
            .is_ok();
        let r = db.get(&key).unwrap();
        writeln!(
            rows,
            "{mask}\t{withdrew}\t{finished}\t{recreated}\t{edited}\t{}\t{}\t{}",
            r.version,
            r.phase == Phase::Deleting,
            r.finalizers.len()
        )
        .unwrap();
    }
    assert_eq!(rows.lines().count(), 513);
    if let Some(output) = std::env::var_os("MUTATION_OUT") {
        std::fs::write(output, rows).unwrap();
    }
}

#[test]
fn reports_judgments_and_refusals_share_one_sequence() {
    let (db, writer, key) = meter();
    db.describe(
        writer,
        "garden",
        "A garden",
        &[("bright".into(), "Enough light".into())],
    )
    .unwrap();
    db.create(writer, key.clone(), vec![]).unwrap();
    db.set_condition(writer, "garden", "bright", true, "sun")
        .unwrap();
    assert!(db.update(writer, &key, 0, vec![1]).is_err());
    db.set_condition(writer, "garden", "bright", false, "night")
        .unwrap();
    db.release(writer);

    let decisions = db.decisions();
    assert!(
        decisions
            .windows(2)
            .all(|w| w[0].sequence.checked_add(1) == Some(w[1].sequence))
    );
    let events: Vec<_> = decisions
        .iter()
        .filter(|d| d.key == key || d.key.id == "bright")
        .map(|d| (d.action, d.before, d.after, d.outcome))
        .collect();
    assert_eq!(
        events,
        [
            ("create", None, Some(1), "accepted"),
            ("condition", None, Some(1), "accepted"),
            ("replace", Some(1), Some(1), "conflict"),
            ("condition", Some(1), Some(2), "accepted"),
            ("withdraw", Some(1), None, "removed"),
            ("clear", Some(2), None, "removed"),
        ]
    );
}

#[test]
fn a_setting_keeps_its_class_between_writers() {
    let db = Store::new();
    let key = Key::new("garden", "garden.Vent.v1.configuration", "east");
    let types = [key.collection()];
    let schema = "description: Desired vent position.\ntype: map\nfields:\n  - name: position\n    type: text\n    description: Position.\n";
    let first = db.writer();
    db.claim_intent(first, &types, None, schema).unwrap();
    db.write_intents(&types, &[(key.clone(), b"position: closed\n".to_vec())])
        .unwrap();
    let saved = db.get(&key).unwrap();
    db.release(first);
    assert!(!db.is_claimed(&types[0]));
    assert!(db.add_finalizer(&key, "hold").is_err());
    let next = db.writer();
    assert!(db.claim_described(next, &types, schema).is_err());
    assert!(!db.is_claimed(&types[0]));
    db.claim_intent(next, &types, None, schema).unwrap();
    assert_eq!(db.get(&key), Some(saved));
    assert_eq!(db.delete(next, &key, 1), Err(Error::Intent(key)));
}

#[test]
fn a_stranger_cannot_use_bad_input_to_probe_the_schema() {
    let (db, writer, key) = meter();
    let stranger = db.writer();
    let invalid = crate::Written {
        raw: None,
        fields: vec![("leaf".into(), yaml::Value::Map(vec![])); 2],
    };
    let refused = || Error::Unclaimed(key.clone());
    assert_eq!(
        db.create(stranger, key.clone(), invalid.clone()),
        Err(refused())
    );
    assert!(matches!(
        db.create(writer, key.clone(), invalid.clone()),
        Err(Error::Denied(_))
    ));
    let before = db.create(writer, key.clone(), vec![]).unwrap();
    assert_eq!(db.update(stranger, &key, 0, invalid), Err(refused()));
    assert_eq!(db.get(&key), Some(before));
    let audit = db.decisions();
    assert_eq!(audit.last().unwrap().outcome, "refused");
}
