// SPDX-License-Identifier: MPL-2.0

use super::*;
use crate::parse;
use std::{
    fs,
    os::unix::{fs::MetadataExt, net::UnixListener},
    sync::{Arc, mpsc},
    thread,
};
use store::{Store, Written, api::store::ArchivePart, server};

fn connect(db: &Arc<Store>, suffix: &str, permission: Option<&str>) -> Client {
    let path = std::env::temp_dir().join(format!("read-{}-{suffix}.sock", std::process::id()));
    let listener = UnixListener::bind(&path).unwrap();
    let user = fs::metadata(&path).unwrap().uid();
    let config = server::Node {
        restorer: permission.is_none().then_some(user),
        permissions: permission.map(|grant| [(user, vec![grant.to_owned()])].into()),
        ..Default::default()
    };
    let db = db.clone();
    thread::spawn(move || server::serve_with(db, listener, config).unwrap());
    let client = Client::connect_once(&path).unwrap();
    fs::remove_file(path).unwrap();
    client
}

fn read(client: &mut Client, name: &str, args: &str) -> Json {
    let fragment =
        query(client, name, &parse(args).unwrap()).unwrap_or_else(|| panic!("failed {name}"));
    parse(&format!("{{{fragment}}}")).unwrap()
}

// A fixture writer supplies ordinary observations. The MCP adapter only reads.
#[test]
fn live_reads_follow_declared_fields_and_pin_revisions() {
    let db = Arc::new(Store::new());
    let writer = db.writer();
    let plot = Key::of("garden.Plot.v1.state", "south");
    db.claim_described(
        writer,
        &[plot.collection()],
        "description: Garden plot.\nfields:\n  - name: crop\n    type: text\n    description: Crop grown here.\n",
    ).unwrap();
    db.create(writer, plot, Written::sent(b"crop: squash\n".to_vec()))
        .unwrap();
    let key = Key::of("garden.Observation.v1.state", "rain");
    db.claim_described(
        writer,
        &[key.collection()],
        "description: Garden observation.\nfields:\n  - name: plot\n    type: text\n    description: Plot name.\n  - name: note\n    type: text\n    description: Observation.\n",
    ).unwrap();
    let observation =
        |note: &str| Written::sent(format!("plot: south\nnote: {note}\n").into_bytes());
    let row = db
        .create(
            writer,
            key.clone(),
            observation("humidity climbed after rain"),
        )
        .unwrap();
    let mut client = connect(&db, "garden", None);
    let plot = read(
        &mut client,
        "read_record",
        r#"{"kind":"garden.Plot.v1.state","id":"south","field":"crop"}"#,
    );
    assert_eq!(text(&plot, "text"), Some("squash"));
    let types = read(&mut client, "list_types", r#"{"namespace":"garden"}"#);
    assert!(
        types
            .get("types")
            .unwrap()
            .items()
            .iter()
            .any(|c| text(c, "kind") == Some("garden.Observation.v1.state"))
    );
    let kind = r#"{"kind":"garden.Observation.v1.state"}"#;
    let description = read(&mut client, "describe", kind);
    assert!(text(&description, "text").unwrap().contains("plot"));
    let before = read(&mut client, "list_records", kind);
    let entries = before.get("records").unwrap().items();
    assert_eq!(entries.len(), 1);
    let locator = &entries[0];
    let args = |plot: &str| {
        format!(
            r#"{{"kind":"garden.Observation.v1.state","text":"HUMIDITY","field":"note","where":{{"plot":"{plot}"}}}}"#
        )
    };
    let miss = read(&mut client, "recall", &args("north"));
    assert!(miss.get("hits").unwrap().items().is_empty());
    let page = read(&mut client, "recall", &args("south"));
    let injected = args("south").replacen('{', r#"{"encoder":"other","#, 1);
    assert!(query(&mut client, "recall", &parse(&injected).unwrap()).is_none());
    let mut denied = connect(&db, "denied", Some("r:garden.Plot"));
    assert!(
        read(&mut denied, "recall", &args("south"))
            .get("hits")
            .unwrap()
            .items()
            .is_empty()
    );
    let hit = &page.get("hits").unwrap().items()[0];
    assert_eq!(hit.get("id"), locator.get("id"));
    assert_eq!(hit.get("version"), locator.get("version"));
    let search = read(
        &mut client,
        "search_records",
        r#"{"kind":"garden.Observation.v1.state","field":"note","text":"climbed"}"#,
    );
    assert_eq!(
        search.get("hits").unwrap().items()[0].get("id"),
        hit.get("id")
    );
    let read_args = |version: &Json| {
        format!(
            r#"{{"kind":"garden.Observation.v1.state","id":{},"field":"note","version":{version}}}"#,
            hit.get("id").unwrap()
        )
    };
    let fresh = read(
        &mut client,
        "read_record",
        &read_args(hit.get("version").unwrap()),
    );
    assert_eq!(text(&fresh, "text"), Some("humidity climbed after rain"));
    assert_eq!(fresh.get("text"), hit.get("text"));
    let links = read(
        &mut client,
        "navigate",
        r#"{"root":"garden.Observation.v1.state","direction":"references"}"#,
    );
    assert!(matches!(links.get("edges"), Some(Json::List(_))));
    for (name, args) in [
        ("apply", kind),
        ("create", kind),
        ("read_retained", kind),
        ("list_types", r#"{"sensitive":true}"#),
    ] {
        assert!(query(&mut client, name, &parse(args).unwrap()).is_none());
    }
    assert_eq!(read(&mut client, "list_records", kind), before);

    db.update(writer, &key, row.version, observation("humidity fell"))
        .unwrap();
    let stale = parse(&read_args(hit.get("version").unwrap())).unwrap();
    assert!(query(&mut client, "read_record", &stale).is_none());
    let current = read(&mut client, "recall", &args("south"));
    let mut second = connect(&db, "second", Some("r:garden.Observation"));
    assert_eq!(read(&mut second, "recall", &args("south")), current);
    let updated = &current.get("hits").unwrap().items()[0];
    assert_ne!(updated.get("version"), hit.get("version"));
    assert_eq!(text(updated, "text"), Some("humidity fell"));
}

// Issue the citation with access to history, then present it on a
// connection that can only read the live type.
#[test]
fn retained_citation_requires_current_disclosure_and_exact_revision() {
    use protocol::history::{Header, History};
    let db = Arc::new(Store::new());
    let key = Key::of("garden.Light.v1.state", "bed");
    let writer = db.writer();
    db.claim_described(
        writer,
        &[key.collection()],
        "description: Light.\nfields:\n  - name: note\n    type: text\n    description: A note.\n",
    )
    .unwrap();
    let mut client = connect(&db, "open", None);
    let mut owner = connect(&db, "owner", None);
    let mut limited = connect(&db, "live", Some("r:garden.Light"));
    let mut history = History::new();
    let (_, objects) = history
        .record(
            &Default::default(),
            Header {
                records: Some([(key.to_string(), "note: blue light\n".to_owned())].into()),
                ..Default::default()
            },
        )
        .unwrap();
    let (ready, wait) = mpsc::channel();
    thread::spawn(move || {
        owner
            .serve_archive(
                || {
                    let _ = ready.send(());
                    true
                },
                |cached, send| {
                    if cached.is_none() {
                        assert!(send(ArchivePart {
                            objects: objects.clone(),
                            ..Default::default()
                        }));
                    }
                    Some(1)
                },
            )
            .unwrap()
    });
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    let page = read(
        &mut client,
        "search_records",
        r#"{"scope":"history","kind":"garden.Light.v1.state","field":"note","text":"blue"}"#,
    );
    let hit = &page.get("hits").unwrap().items()[0];
    let args = format!(
        r#"{{"kind":{},"id":{},"change":{},"hash":{},"section":{},"setAside":{},"field":"note"}}"#,
        hit.get("kind").unwrap(),
        hit.get("id").unwrap(),
        hit.get("change").unwrap(),
        hit.get("hash").unwrap(),
        hit.get("section").unwrap(),
        hit.get("setAside").unwrap()
    );
    assert_eq!(
        text(&read(&mut client, "read_retained", &args), "text"),
        Some("blue light")
    );
    assert!(query(&mut limited, "read_retained", &parse(&args).unwrap()).is_none());
    let stale = args.replace(text(hit, "hash").unwrap(), "old");
    assert!(query(&mut client, "read_retained", &parse(&stale).unwrap()).is_none());
    assert!(client.get(&key).unwrap().is_none());
}
