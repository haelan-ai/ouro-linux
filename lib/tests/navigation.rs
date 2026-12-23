// SPDX-License-Identifier: MPL-2.0

mod common;
use common::{DIGEST, grant, start};
use ouro::client::navigation::{Action, Relation};
use ouro::{
    Address, Cause, Change, Engine, Identity, Record, Refusal, Release, Right, Schema, Shape,
    Value, VerifiedImage, standard,
};
use std::num::NonZeroUsize;

const PART: &str = "garden.Part.v1.state";
fn key(id: &str) -> Address {
    Address::new(PART, id)
}
fn part(id: &str, members: &[&str], labels: &[(&str, &str)]) -> Record {
    Record::new(key(id))
        .with(
            "parts",
            Value::Members(members.iter().map(|id| key(id)).collect()),
        )
        .with(
            "about",
            Value::References(
                labels
                    .iter()
                    .map(|(label, id)| (label.to_string(), key(id)))
                    .collect(),
            ),
        )
        // A string that looks like an address is never a relationship.
        .with("note", Value::Text(key("valve").to_string()))
}

fn garden() -> (Engine, Identity, Identity) {
    let (mut e, owner) = start();
    let reader = e.enroll(&owner, "reader").unwrap();
    let schema = Schema::new(PART, "A part of the greenhouse.")
        .field("parts", Shape::Members)
        .field("about", Shape::References)
        .field("note", Shape::Text);
    e.apply(&[&owner], Change::Define(schema)).unwrap();
    let ids = ["bench", "note", "room", "valve"];
    for id in ids {
        grant(&mut e, &owner, &owner, Right::See(key(id)));
        grant(&mut e, &owner, &owner, Right::Operate(key(id)));
        e.apply(&[&owner], Change::put(part(id, &[], &[]))).unwrap();
    }
    for (from, to) in [
        ("room", "bench"),
        ("bench", "room"),
        ("bench", "valve"),
        ("note", "valve"),
    ] {
        grant(&mut e, &owner, &owner, Right::Link(key(from), key(to)));
        grant(&mut e, &owner, &reader, Right::Link(key(from), key(to)));
    }
    for row in [
        part("bench", &["room", "valve"], &[]),
        part("room", &["bench"], &[]),
        part("note", &[], &[("one", "valve"), ("two", "valve")]),
    ] {
        e.apply(&[&owner], Change::put(row)).unwrap();
    }
    for id in ["room", "note", "valve"] {
        grant(&mut e, &owner, &reader, Right::See(key(id)));
    }
    (e, owner, reader)
}

#[test]
fn a_hidden_bridge_cannot_be_found_from_either_end_or_from_a_page_hint() {
    let (mut e, owner, reader) = garden();
    let chain = [&reader];
    let nav = e.ring(&chain).navigation();
    let valve = key("valve");
    assert!(nav.get(&valve).is_some());
    assert!(nav.get(&key("room")).is_some());
    assert!(!nav.members(&key("room")).has_more());
    assert!(!nav.references(&valve).has_more());
    for id in ["missing", "bench"] {
        assert!(nav.get(&key(id)).is_none());
        assert_eq!(nav.links(&key(id)).count(), 0);
        assert_eq!(nav.references(&key(id)).count(), 0);
    }
    grant(&mut e, &owner, &reader, Right::See(key("bench")));
    let nav = e.ring(&chain).navigation();
    let mut rows = nav.references(&valve);
    let first = rows.page(NonZeroUsize::MIN);
    assert_eq!(first[0].source, key("bench"));
    assert_eq!(first[0].relation, Relation::Member);
    assert!(!rows.has_more());
    assert_eq!(nav.members(&key("bench")).count(), 2);
    assert_eq!(
        e.ring(&chain).view().below(&key("room")).records().count(),
        3
    );
    assert!(!e.ring(&chain).may_operate(&valve, Some(&key("room"))));
}

#[test]
fn labels_keep_their_field_and_direction_and_never_become_members() {
    let (mut e, owner, reader) = garden();
    let chain = [&reader];
    let note = key("note");
    let valve = key("valve");
    grant(&mut e, &owner, &reader, Right::Inspect(note.clone()));
    grant(&mut e, &owner, &reader, Right::Operate(valve.clone()));
    let ring = e.ring(&chain);
    let client = ring.client();
    let nav = client.navigation();
    let links: Vec<_> = nav.links(&note).collect();
    assert_eq!(links.len(), 2);
    let mut rows = nav.references(&valve);
    for (n, label) in ["one", "two"].iter().enumerate() {
        assert!(rows.has_more());
        assert!(rows.has_more());
        let page = rows.page(NonZeroUsize::MIN);
        assert_eq!(page, [links[n]]);
        assert_eq!(page[0].field, "about");
        assert_eq!(page[0].relation, Relation::Reference(label.to_string()));
    }
    assert!(!rows.has_more());
    assert!(rows.page(NonZeroUsize::MAX).is_empty());
    assert_eq!(nav.members(&note).count(), 0);
    assert!(ring.may_operate(&valve, None));
    assert!(!ring.may_operate(&valve, Some(&note)));
    let restricted = ring.view().below(&note);
    assert_eq!(restricted.navigation().links(&note).count(), 0);
    assert_eq!(restricted.navigation().references(&valve).count(), 0);
    e.apply(
        &[&owner],
        Change::Revoke(
            reader.name().into(),
            Right::Link(note.clone(), valve.clone()),
        ),
    )
    .unwrap();
    // Saved snapshots keep what was disclosed, but possess no journal.
    assert_eq!(nav.references(&valve).count(), 2);
    assert_eq!(e.ring(&chain).navigation().references(&valve).count(), 0);
}

#[test]
fn a_type_description_is_an_independently_disclosed_record() {
    let (mut e, owner, reader) = garden();
    let chain = [&reader];
    let schema = Address::new(standard::SCHEMA, PART);
    assert!(e.ring(&chain).navigation().describe(PART).is_none());
    grant(&mut e, &owner, &reader, Right::See(schema.clone()));
    assert!(
        e.ring(&chain)
            .navigation()
            .describe(PART)
            .unwrap()
            .fields()
            .is_empty()
    );
    grant(&mut e, &owner, &reader, Right::Inspect(schema.clone()));
    grant(&mut e, &owner, &reader, Right::History(schema.clone()));
    let nav = e.ring(&chain).navigation();
    assert_eq!(nav.describe(PART), nav.get(&schema));
    assert!(
        nav.describe(PART)
            .unwrap()
            .fields()
            .contains_key("description")
    );
    assert_eq!(nav.why(&schema).unwrap().action, Action::Publish);
    assert_eq!(nav.links(&schema).count(), 0);
}

#[test]
fn the_past_uses_current_field_and_link_permissions_and_the_whole_chain() {
    let (mut e, owner, reader) = garden();
    let note = key("note");
    let valve = key("valve");
    let chain = [&reader];
    for right in [Right::Inspect(note.clone()), Right::Track(note.clone())] {
        grant(&mut e, &owner, &reader, right);
    }
    let nav = e.ring(&chain).navigation();
    assert_eq!(nav.history(&note).count(), 0);
    assert_eq!(nav.why(&note), None);
    grant(&mut e, &owner, &reader, Right::History(note.clone()));
    let delegate = e.enroll(&owner, "delegate").unwrap();
    grant(&mut e, &owner, &delegate, Right::History(note.clone()));
    assert_eq!(
        e.ring(&[&reader, &delegate])
            .navigation()
            .history(&note)
            .count(),
        0
    );
    grant(&mut e, &owner, &delegate, Right::See(note.clone()));
    let delegated = [&reader, &delegate];
    let nav = e.ring(&delegated).navigation();
    // Membership is visible independently of inspection. The delegate
    // can see an empty set of members and neither of the other fields.
    let reading = nav.why(&note).unwrap().reading.unwrap();
    assert_eq!(
        reading.fields(),
        &[("parts".into(), Value::Members(Default::default()))].into()
    );
    assert_eq!(nav.history(&note).count(), 2);
    assert_ne!(
        e.ring(&chain)
            .navigation()
            .why(&note)
            .unwrap()
            .reading
            .unwrap()
            .fields()["about"],
        Value::References(Default::default())
    );
    e.apply(
        &[&owner],
        Change::Revoke(reader.name().into(), Right::See(valve)),
    )
    .unwrap();
    let nav = e.ring(&chain).navigation();
    assert_eq!(
        nav.why(&note).unwrap().reading.unwrap().fields()["about"],
        Value::References(Default::default())
    );
    e.apply(
        &[&owner],
        Change::Revoke(reader.name().into(), Right::History(note.clone())),
    )
    .unwrap();
    assert_eq!(e.ring(&chain).navigation().history(&note).count(), 0);
    assert_eq!(e.ring(&[]).navigation().history(&note).count(), 0);
    let (_, other) = start();
    assert!(e.ring(&[&other]).navigation().get(&note).is_none());
}

#[test]
fn a_shared_decision_exposes_only_the_selected_setting_and_no_refusals() {
    let (mut e, owner) = start();
    let reader = e.enroll(&owner, "reader").unwrap();
    let ty = "garden.Valve.v1.configuration";
    e.apply(
        &[&owner],
        Change::Define(Schema::new(ty, "Position.").field("open", Shape::Flag)),
    )
    .unwrap();
    let row = |id, open| Record::new(Address::new(ty, id)).with("open", Value::Flag(open));
    let a = row("east", true);
    let b = row("west", false);
    let key = &a.address;
    for r in [&a, &b] {
        grant(&mut e, &owner, &owner, Right::Operate(r.address.clone()));
    }
    for right in [
        Right::See(key.clone()),
        Right::Inspect(key.clone()),
        Right::History(key.clone()),
    ] {
        grant(&mut e, &owner, &reader, right);
    }
    e.apply(&[&owner], Change::Configure(vec![b.clone(), a.clone()]))
        .unwrap();
    assert_eq!(
        e.apply(&[&reader], Change::put(row("east", false)))
            .unwrap_err(),
        Refusal::Denied
    );
    let chain = [&reader];
    let nav = e.ring(&chain).navigation();
    let cause = nav.why(key).unwrap();
    assert_eq!(cause.cause, Cause::Call(vec![Some(owner.name().into())]));
    assert_eq!(cause.action, Action::Configure);
    assert_eq!(cause.reading.as_ref().unwrap().fields(), &a.fields);
    assert_eq!(nav.history(key).collect::<Vec<_>>(), [cause]);
    assert_eq!(nav.history(&b.address).count(), 0);
    assert!(e.history(&reader).is_none());
}

#[test]
fn cleanup_changes_history_without_replacing_the_source_of_a_value() {
    let (mut e, owner, reader) = garden();
    let note = key("note");
    for right in [
        Right::Track(note.clone()),
        Right::Remove(note.clone()),
        Right::Finalize(note.clone()),
    ] {
        grant(&mut e, &owner, &owner, right);
    }
    grant(&mut e, &owner, &reader, Right::History(note.clone()));
    let version = |e: &Engine| e.ring(&[&owner]).status(&note).unwrap().version;
    e.apply(&[&owner], Change::Hold(version(&e))).unwrap();
    let readers = [&reader];
    let nav = e.ring(&readers).navigation();
    assert_eq!(nav.history(&note).next().unwrap().action, Action::Hold);
    assert_eq!(nav.why(&note).unwrap().action, Action::Write);

    e.apply(&[&owner], Change::Withdraw(version(&e))).unwrap();
    e.apply(&[&owner], Change::Finish(version(&e))).unwrap();
    e.apply(&[&owner], Change::Remove(version(&e))).unwrap();
    let nav = e.ring(&readers).navigation();
    assert_eq!(nav.why(&note), None);
    assert_eq!(
        nav.history(&note)
            .map(|entry| entry.action)
            .collect::<Vec<_>>(),
        [
            Action::Remove,
            Action::Finish,
            Action::Withdraw,
            Action::Hold,
            Action::Write,
            Action::Write
        ]
    );
    e.apply(&[&owner], Change::put(part("note", &[], &[])))
        .unwrap();
    let nav = e.ring(&readers).navigation();
    assert_eq!(nav.why(&note).unwrap().action, Action::Write);
    assert_eq!(nav.history(&note).count(), 7);
}

#[test]
fn approval_binds_the_history_grant_separately_from_tracking() {
    let image = VerifiedImage::check(b"", DIGEST).unwrap();
    let plan = |right| Release::default().participant("reader", [right]);
    let tracking = plan(Right::Track(key("note"))).measure(&image);
    let changed = plan(Right::History(key("note")));
    assert_ne!(changed.measure(&image), tracking);
    assert_eq!(
        changed.verify(image, tracking, &[]).err(),
        Some(Refusal::ReleaseMismatch)
    );
}

#[test]
fn search_uses_current_rights_for_every_page_and_previous_value() {
    use ouro::client::search::{Query, Scope, Source};
    let (mut e, owner, reader) = garden();
    let q = Query {
        scope: Scope::Both,
        field: Some("note".into()),
        text: Some("valve".into()),
        ..Query::default()
    };
    let note = key("note");
    let chain = [&reader];
    assert!(e.ring(&chain).search(&q, 0, 1).unwrap().hits.is_empty());
    grant(&mut e, &owner, &reader, Right::Inspect(note.clone()));
    let page = e.ring(&chain).search(&q, 0, 1).unwrap();
    assert_eq!(page.next, None);
    assert_eq!(page.hits[0].key.id, "note");
    assert!(matches!(page.hits[0].source, Source::Live(_)));
    grant(&mut e, &owner, &reader, Right::History(note.clone()));
    assert_eq!(e.ring(&chain).search(&q, 0, 1).unwrap().next, Some(1));
    let page = e.ring(&chain).search(&q, 1, 2).unwrap();
    assert_eq!(page.hits.len(), 2);
    assert_eq!(page.hits[0].source, Source::Entry(1));
    assert_eq!(page.next, None);
    e.apply(
        &[&owner],
        Change::Revoke(reader.name().into(), Right::Inspect(note)),
    )
    .unwrap();
    assert!(e.ring(&chain).search(&q, 0, 1).unwrap().hits.is_empty());
}

#[test]
fn literal_search_matches_a_direct_scan_even_when_the_index_collides() {
    use ouro::client::{
        ScopedAddress,
        search::{Document, Query, Source, child},
    };
    let key = ScopedAddress::of(PART, "note");
    let value = "aé à/和 🐛 #000 | a.b/cd";
    let mut doc = Document::default();
    doc.push(child("/parts/0", "note~x/y"), value.into());
    for text in [
        "a",
        "é",
        "和",
        "🐛",
        "#000",
        "a.b/",
        "d",
        "dA",
        "a.*/",
        "à/和 🐛",
        "0000",
        "000 |",
        "a~x",
    ] {
        let q = Query {
            text: Some(text.into()),
            field: Some("/parts/0/note~0x~1y".into()),
            ..Query::default()
        };
        let mut page = q.page(0, 1).unwrap();
        page.visit(&key, Source::Live(None), &doc);
        assert_eq!(
            page.finish().hits.first().map(|x| x.offset),
            value.find(text)
        );
    }
}
