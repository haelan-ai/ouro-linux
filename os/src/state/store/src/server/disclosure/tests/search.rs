// SPDX-License-Identifier: MPL-2.0

use super::super::search::Documents;
use super::{PRIVATE, PUBLIC, grant, light, service};
use crate::{Collection, api::store::SearchRequest};
use protocol::client::search::{Query, Source};

#[test]
fn search_projects_before_matching_counting_and_reusing_a_document() {
    let s = service();
    let db = &s.store;
    let w = db.writer();
    let key = light();
    let c = key.collection();
    db.claim_described(w, std::slice::from_ref(&c), PUBLIC)
        .unwrap();
    db.create(w, key.clone(), b"note: private\n".to_vec())
        .unwrap();
    let run = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let lookup = |rights: &[&str]| {
        run.block_on(s.search_page(
            Some(grant(rights)),
            SearchRequest {
                namespace: Some("garden".into()),
                kind: Some(key.r#type.clone()),
                text: Some("private".into()),
                limit: 1,
                ..Default::default()
            },
        ))
        .unwrap()
    };
    assert!(lookup(&[]).hits.is_empty());
    let visible = lookup(&["r:garden.Light"]);
    assert_eq!(visible.hits.len(), 1);
    assert_eq!(visible.hits[0].path, "/note");
    assert_eq!(visible.next, None);
    assert!(lookup(&[]).hits.is_empty());
    // Another type changes the masks on documents carried by history.
    let hc = Collection::of("history.Blob.v1.state");
    let hw = db.writer();
    db.claim_described(hw, std::slice::from_ref(&hc), PUBLIC)
        .unwrap();
    let blob = crate::Key::new("history", &hc.r#type, "example");
    db.create(hw, blob, b"note: private\n".to_vec()).unwrap();
    let hist = || {
        run.block_on(s.search_page(
            Some(grant(&["r:history.Blob"])),
            SearchRequest {
                kind: Some(hc.r#type.clone()),
                field: Some("note".into()),
                value: Some("private".into()),
                limit: 1,
                ..Default::default()
            },
        ))
        .unwrap()
    };
    assert_eq!(hist().hits.len(), 1);
    db.claim_described(
        db.writer(),
        &[Collection::of("private.Soil.v1.state")],
        &format!("{PUBLIC}{PRIVATE}"),
    )
    .unwrap();
    assert!(hist().hits.is_empty());
    assert_eq!(hist().next, None);
}

#[test]
fn search_exact_nested_locations_and_short_literals() {
    let mut cache = Documents::default();
    let body = b"parts:\n  - note: alpha\n  - note: alphabet\n";
    let doc = cache.index(body).unwrap();
    let q = Query {
        field: Some("note".into()),
        value: Some("alphabet".into()),
        text: Some("et".into()),
        ..Query::default()
    };
    let mut page = q.page(0, 1).unwrap();
    page.visit(&light(), Source::Live(Some(2)), &doc);
    let hits = page.finish().hits;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].path, "/parts/1/note");
    assert_eq!(hits[0].offset, 6);
    assert!(std::sync::Arc::ptr_eq(&doc, &cache.index(body).unwrap()));
    assert!(q.page(0, 0).is_none());
    assert!(q.page(usize::MAX, 2).is_none());
}

#[test]
fn search_saved_values_require_the_original_type_and_mask_saved_secrets() {
    use crate::server::archive::Snapshot;
    use protocol::client::search::Scope;
    use protocol::history::Header;
    let s = service();
    let db = &s.store;
    db.claim_described(db.writer(), &[light().collection()], PUBLIC)
        .unwrap();
    let mut saved = Snapshot::default();
    let fields = "note: remembered\nnote-salt: 0123456789abcdef0123456789abcdef\n";
    let (hash, _) = saved
        .history
        .record(
            &Default::default(),
            Header {
                records: Some([("garden.Light.v1.state/bed".into(), fields.into())].into()),
                observed: Some("--- garden.Light.v1.state/bed\nnote: seen\n".into()),
                ..Default::default()
            },
        )
        .unwrap();
    saved.aside.insert(hash);
    let q = Query {
        scope: Scope::History,
        kind: Some("garden.Light.v1.state".into()),
        ..Query::default()
    };
    let read = |rights: &[&str]| {
        let held = grant(rights);
        let catalog = s.capture_catalog(Some(&held), None, |_| false);
        catalog.projected(|reader, _, known| {
            let mut rows = Vec::new();
            super::super::search::past(reader, known, &saved, &q, None, |record, source| {
                assert!(matches!(source, Source::Change(1, _, true, _)));
                rows.push(String::from_utf8(record.spec).unwrap());
                true
            });
            rows
        })
    };
    assert!(read(&["r:history"]).is_empty());
    let rows = read(&["r:history", "r:garden.Light"]);
    assert_eq!(rows.len(), 2);
    assert!(!rows[0].contains("remembered"));
    assert!(!rows[0].contains("note-salt"));
    assert!(rows[1].contains("seen"));
}
