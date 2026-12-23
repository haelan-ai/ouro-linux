// SPDX-License-Identifier: MPL-2.0

use ouro::client::{
    ScopedAddress,
    archive::{Archive, Entry},
    search::{Query, Scope},
};
use std::cell::Cell;

fn sample(id: &str, tray: &str, note: &str) -> Entry {
    Entry {
        key: ScopedAddress::of("garden.Sample.v1.state", id),
        fields: [("tray".into(), tray.into()), ("note".into(), note.into())].into(),
    }
}

#[test]
fn restart_preserves_occurrences_and_refuses_damage() {
    let a = sample("a", "one", "check 🌱");
    let b = sample("b", "one", "check 🌱");
    let snapshot = Archive::new("bench", vec![a.clone(), b.clone()])
        .unwrap()
        .encode();
    assert!(Archive::new("bench", vec![a.clone(), a.clone()]).is_err());
    let mut bad = a.clone();
    bad.key = ouro::client::ScopedAddress::new("other", &bad.key.r#type, &bad.key.id);
    assert!(Archive::new("bench", vec![bad]).is_err());
    assert!(Archive::decode("another", &snapshot).is_err());
    for i in 0..snapshot.len() {
        assert!(Archive::decode("bench", &snapshot[..i]).is_err());
        let mut damaged = snapshot.clone();
        damaged[i] ^= 1;
        assert!(Archive::decode("bench", &damaged).is_err());
    }
    let reopened = Archive::decode("bench", &snapshot).unwrap();
    assert_eq!(reopened.encode(), snapshot);
    let reader = reopened.reader(|_| true);
    assert_eq!(reader.get(&a.key), Some(&a));
    assert_eq!(reader.neighbors(&a.key), Some((None, Some(&b.key))));
    let q = Query {
        text: Some("🌱".into()),
        ..Query::default()
    };
    let first = reader.search(&q, &[], true, 0, 1).unwrap();
    assert_eq!(first.hits[0].offset, "check ".len());
    assert_eq!(first.hits[0].key, b.key);
    assert_eq!(first.next, Some(1));
    let next = reader
        .search(&q, &[], true, first.next.unwrap(), 1)
        .unwrap();
    assert_eq!(next.hits[0].key, a.key);
    assert_eq!(next.next, None);
}

#[test]
fn hidden_rows_never_contribute_a_neighbor_hit_or_continuation() {
    let a = sample("a", "one", "pale");
    let b = sample("b", "one", "pale");
    let c = sample("c", "two", "pale");
    let archive = Archive::new("bench", vec![a.clone(), b.clone(), c.clone()]).unwrap();
    let grant = Cell::new(true);
    let reader = archive.reader(|k| k != &b.key || grant.get());
    let mut q = Query {
        field: Some("note".into()),
        text: Some("pale".into()),
        ..Query::default()
    };
    let search = || reader.search(&q, &[("tray", "one")], false, 0, 1).unwrap();
    let locator = search();
    assert_eq!(locator.next, Some(1));
    let hit = reader.search(&q, &[], false, 1, 1).unwrap().hits.remove(0);
    grant.set(false);
    assert_eq!(reader.get(&hit.key), None);
    assert_eq!(reader.neighbors(&hit.key), None);
    assert_eq!(reader.neighbors(&a.key), Some((None, Some(&c.key))));
    assert_eq!(reader.neighbors(&c.key), Some((Some(&a.key), None)));
    assert_eq!(search().next, None);
    assert_eq!(search().hits, locator.hits);
    assert!(reader.search(&q, &[], false, 0, 0).is_none());
    q.scope = Scope::History;
    assert!(reader.search(&q, &[], false, 0, 1).is_none());
}

#[cfg(unix)]
#[test]
fn publication_is_private_idempotent_and_prefix_checked() {
    use std::fs::{self, File};
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    let dir = std::env::temp_dir().join(format!(
        "archive-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
    let a = sample("a", "one", "rain");
    let b = sample("b", "two", "sun");
    let first = Archive::new("weather", vec![a.clone()]).unwrap();
    let second = Archive::new("weather", vec![a, b.clone()]).unwrap();
    assert_eq!(first.publish(&dir).unwrap(), 1);
    let path = dir.join("records");
    let meta = path.metadata().unwrap();
    assert_eq!(meta.mode() & 0o777, 0o600);
    assert_eq!(first.publish(&dir).unwrap(), 0);
    assert_eq!(meta.ino(), path.metadata().unwrap().ino());
    let guard = File::open(&dir).unwrap();
    guard.try_lock().unwrap();
    assert!(second.publish(&dir).is_err());
    drop(guard);
    assert_eq!(second.publish(&dir).unwrap(), 1);
    assert!(first.publish(&dir).is_err());
    assert!(
        Archive::new("weather", vec![b])
            .unwrap()
            .publish(&dir)
            .is_err()
    );
    assert_eq!(
        Archive::open(&dir, "weather").unwrap().encode(),
        second.encode()
    );
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(Archive::open(&dir, "weather").is_err());
    fs::write(&path, b"broken").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(second.publish(&dir).is_err());
    fs::remove_file(path).unwrap();
    fs::remove_dir(dir).unwrap();
}

mod common;

#[test]
fn an_archive_can_retain_only_selected_disclosed_scalars() {
    use ouro::{Address, Change, Record, Right, Schema, Shape, Value};
    let (mut engine, owner) = common::start();
    let observer = engine.enroll(&owner, "observer").unwrap();
    let kind = "garden.Sample.v1.state";
    let key = Address::new(kind, "tray");
    let schema = Schema::new(kind, "A reading at a tray.")
        .field("note", Shape::Text)
        .field("count", Shape::Count)
        .field("wet", Shape::Flag);
    engine.apply(&[&owner], Change::Define(schema)).unwrap();
    for right in [Right::See(key.clone()), Right::Operate(key.clone())] {
        common::grant(&mut engine, &owner, &owner, right);
    }
    let row = Record::new(key.clone())
        .with("note", Value::Text("private".into()))
        .with("count", Value::Count(7))
        .with("wet", Value::Flag(true));
    engine.apply(&[&owner], Change::put(row)).unwrap();
    common::grant(&mut engine, &owner, &observer, Right::See(key.clone()));
    let view = engine.ring(&[&observer]).view();
    assert!(Entry::project(view.get(&key).unwrap(), &["count"]).is_none());
    common::grant(&mut engine, &owner, &observer, Right::Inspect(key.clone()));
    let view = engine.ring(&[&observer]).view();
    let reading = view.get(&key).unwrap();
    assert!(Entry::project(reading, &["count", "missing"]).is_none());
    let entry = Entry::project(reading, &["count", "wet"]).unwrap();
    assert_eq!(entry.fields["count"], "7");
    assert_eq!(entry.fields["wet"], "true");
    let archive = Archive::new("samples", vec![entry]).unwrap();
    assert!(!archive.encode().windows(7).any(|w| w == b"private"));
}
