// SPDX-License-Identifier: MPL-2.0

//! Each bit grants one collection to one participant. The host has to
//! read the actual schema, mask each record and enforce both sets of grants.
use super::{Grant, Key, Service, grant, service};
use crate::api::store as wire;
use protocol::client::navigation::hosted::{Direction, Question, Role, Steps};
use std::fmt::Write;

fn key(kind: &str, id: &str) -> Key {
    Key::new("garden", &format!("garden.{kind}.v1.state"), id)
}

#[test]
fn a_judgment_can_cite_a_field_and_the_collection_without_expanding_it() {
    use protocol::client::navigation::hosted::Point;
    let s = service();
    let db = &s.store;
    let w = db.writer();
    let valve = key("Valve", "shared");
    db.claim_described(
        w,
        &[crate::Collection::in_namespace("garden")],
        "description: A garden.\n",
    )
    .unwrap();
    db.describe(
        w,
        "garden",
        "A garden.",
        &[("bright".into(), "The bed has light.".into())],
    )
    .unwrap();
    db.claim_described(w, &[valve.collection()], "description: A valve.\n")
        .unwrap();
    db.create(w, valve.clone(), b"open: yes\n".to_vec())
        .unwrap();
    db.set_condition_from(
        w,
        "garden",
        "bright",
        true,
        "sun",
        &[format!("{valve}#open"), "garden.Valve.v1.state/*".into()],
    )
    .unwrap();

    let why = Question {
        root: Point::Condition {
            namespace: "garden".into(),
            name: "bright".into(),
        },
        direction: Direction::Why,
    };
    let evidence = |held: &Grant| {
        let req = wire::Navigation {
            question: Some((&why).into()),
            after: None,
            limit: 8,
        };
        s.read_navigation(Some(held), "test", req)
            .unwrap()
            .checked()
            .unwrap()
            .rows
    };
    assert!(evidence(&grant(&["r:garden.Condition"])).is_empty());
    assert!(evidence(&grant(&["r:garden.Valve"])).is_empty());
    let held = grant(&["r:garden.Valve", "r:garden.Condition"]);
    let rows = evidence(&held);
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .all(|edge| edge.role == Role::Cause && edge.source == why.root)
    );
    assert!(
        rows.iter().any(|edge| edge.target == Point::from(&valve)
            && edge.target_field.as_deref() == Some("open"))
    );
    assert!(
        rows.iter()
            .any(|edge| edge.target == Point::Collection(valve.collection()))
    );
    assert_eq!(
        query(&s, &held, "Valve", "shared", Direction::References, 8).rows,
        rows
    );
}

#[test]
fn a_removed_document_still_has_a_history_under_its_own_permissions() {
    let s = service();
    let db = &s.store;
    let w = db.writer();
    let valve = key("Valve", "shared");
    db.claim_described(w, &[valve.collection()], "description: A valve.\n")
        .unwrap();
    let live = db
        .create(w, valve.clone(), b"open: yes\n".to_vec())
        .unwrap();
    db.delete(w, &valve, live.version).unwrap();
    let change = |id| key("Change", id);
    db.claim_described(w,&[change("2").collection()],"description: A change.\nfields:\n  - name: touched\n    type: list\n    items:\n      type: text\n    description: The documents affected.\n    link: record\n    relation: change\n").unwrap();
    for id in ["2", "10"] {
        db.create(
            w,
            change(id),
            format!("touched:\n  - {valve}\n").into_bytes(),
        )
        .unwrap();
    }
    let history = |held: &Grant| query(&s, held, "Valve", "shared", Direction::History, 8).rows;
    assert!(history(&grant(&["r:garden.Valve"])).is_empty());
    assert!(history(&grant(&["r:garden.Change"])).is_empty());
    let held = grant(&["r:garden.Valve", "r:garden.Change"]);
    let rows = history(&held);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].source, (&change("10")).into());
    assert_eq!(rows[1].source, (&change("2")).into());
    assert!(
        query(&s, &held, "Valve", "shared", Direction::References, 8)
            .rows
            .is_empty()
    );
}

#[test]
fn a_relationship_requires_a_compatible_link() {
    let check = |mark: &str| {
        crate::described::check(
            &format!(
                "description: A room.\nfields:\n  - name: item\n    type: text\n    description: A member.\n    relation: member\n{mark}"
            ),
            crate::described::Kind::State,
        )
    };
    assert!(check("").is_err());
    assert!(check("    link: condition\n").is_err());
    assert!(check("    link: record\n").is_ok());
}

fn graph() -> Service {
    let s = service();
    let w = s.store.writer();
    let valve = key("Valve", "shared");
    let row = |kind: &str, id: &str, fields: &str, spec: &str| {
        let key = key(kind, id);
        s.store
            .claim_described(
                w,
                &[key.collection()],
                &format!("description: A {kind}.\n{fields}"),
            )
            .unwrap();
        s.store.create(w, key, spec.as_bytes().to_vec()).unwrap();
    };
    row("Valve", "shared", "", "open: yes\n");
    let address = |extra: &str| {
        format!(
            "fields:\n  - name: item\n    type: text\n    description: A valve.\n    link: record\n{extra}"
        )
    };
    let value = format!("item: {valve}\n");
    row("Room", "east", &address("    relation: member\n"), &value);
    row(
        "Note",
        "one",
        &address(""),
        &format!("{value}source: {valve}\n"),
    );
    row("Change", "2", &address("    relation: change\n"), &value);
    row(
        "Private",
        "masked",
        &address("    sensitive: true\n"),
        &value,
    );
    s
}

fn reader(mask: u32) -> Grant {
    let permissions = [
        "r:garden.Valve",
        "r:garden.Room",
        "r:garden.Note",
        "r:garden.Change",
    ];
    grant(
        &permissions
            .into_iter()
            .enumerate()
            .filter_map(|(bit, p)| (mask & (1 << bit) != 0).then_some(p))
            .collect::<Vec<_>>(),
    )
}

fn query(
    s: &Service,
    reader: &Grant,
    kind: &str,
    id: &str,
    direction: Direction,
    limit: u32,
) -> Steps {
    let question = Question {
        root: (&key(kind, id)).into(),
        direction,
    };
    let request = wire::Navigation {
        question: Some((&question).into()),
        after: None,
        limit,
    };
    s.read_navigation(Some(reader), "test", request)
        .unwrap()
        .checked()
        .unwrap()
}

#[test]
fn only_the_standard_source_implies_a_cause() {
    let s = service();
    let db = &s.store;
    let w = db.writer();
    let valve = key("Valve", "shared");
    db.claim_described(w, &[valve.collection()], "description: A valve.\n")
        .unwrap();
    db.create(w, valve.clone(), b"open: yes\n".to_vec())
        .unwrap();

    // All four links name the same valve. Only the store's own source
    // explains why an observation exists without an explicit role.
    let fields = "description: A source.\nfields:\n  - name: source\n    type: text\n    description: A valve.\n    link: record\n";
    let body = format!("source: {valve}\n").into_bytes();
    let config = Key::of("garden.Feed.v1.configuration", "west");
    db.claim_intent(w, &[config.collection()], None, fields)
        .unwrap();
    db.write_intents(&[config.collection()], &[(config.clone(), body.clone())])
        .unwrap();
    let group = key("Group", "west");
    db.claim_described(
        w,
        &[group.collection()],
        &format!("{fields}    relation: member\n"),
    )
    .unwrap();
    db.create(w, group.clone(), body).unwrap();
    let note = key("Note", "west");
    let nested = r#"description: A note.
fields:
  - name: input
    description: Feed settings.
    type: map
    fields:
      - name: source
        type: text
        description: A valve.
        link: record
"#;
    db.claim_described(w, &[note.collection()], nested).unwrap();
    db.create(
        w,
        note.clone(),
        format!("input:\n  source: {valve}\nsource: {valve}\n").into_bytes(),
    )
    .unwrap();

    let held = grant(&[
        "r:garden.Valve",
        "r:garden.Note",
        "r:garden.Feed",
        "r:garden.Group",
    ]);
    let links = query(&s, &held, "Valve", "shared", Direction::References, 8).rows;
    assert_eq!(links.len(), 4, "{links:?}");
    for (from, field, role) in [
        (&config, "source", Role::Reference),
        (&group, "source", Role::Member),
        (&note, "input.source", Role::Reference),
        (&note, "source", Role::Cause),
    ] {
        assert!(
            links
                .iter()
                .any(|edge| edge.source == from.into() && edge.field == field && edge.role == role),
            "{links:?}"
        );
    }
    let why = query(&s, &held, "Note", "west", Direction::Why, 8).rows;
    assert_eq!(why.len(), 1);
    assert_eq!(why[0].field, "source");
}

#[test]
fn navigation_cases() {
    let s = graph();
    let mut table = String::from("mask\tlinks\tmembers\treferences\tmore\twhy\thistory\n");
    for mask in 0..256u32 {
        let mut held = reader(mask);
        held.limits.push(reader(mask >> 4).permissions);
        let read = |kind, id, d| query(&s, &held, kind, id, d, 16).rows.len();
        let links = read("Note", "one", Direction::Links);
        let members = read("Room", "east", Direction::Members);
        let references = read("Valve", "shared", Direction::References);
        let more = query(&s, &held, "Valve", "shared", Direction::References, 1).more;
        let why = read("Note", "one", Direction::Why);
        let history = read("Valve", "shared", Direction::History);
        if mask == 255 {
            assert_eq!(
                (links, members, references, more, why, history),
                (2, 1, 4, true, 1, 1)
            );
        }
        if mask & 17 != 17 {
            assert_eq!(references, 0);
        }
        writeln!(
            table,
            "{mask}\t{links}\t{members}\t{references}\t{more}\t{why}\t{history}"
        )
        .unwrap();
    }
    if let Some(path) = std::env::var_os("NAVIGATION_OUT") {
        std::fs::write(path, table).unwrap()
    }
}

#[test]
fn a_saved_watch_reproduces_each_disclosed_page_under_both_grants() {
    use crate::{Event, client::navigation};

    let s = graph();
    for mask in 0..256 {
        let mut held = reader(mask);
        held.limits.push(reader(mask >> 4).permissions);
        let stream = super::watch(&s, held.clone(), None);
        let Event::Snapshot(snapshot) = stream.recv().unwrap() else {
            panic!("expected a snapshot");
        };
        let records: Vec<_> = snapshot
            .iter()
            .map(|r| (r.key.to_string(), r.spec.as_slice()))
            .collect();
        let mut saved =
            navigation::snapshot(records.iter().map(|(k, body)| (k.as_str(), *body)), []);
        for (kind, id, direction) in [
            ("Note", "one", Direction::Links),
            ("Room", "east", Direction::Members),
            ("Note", "one", Direction::Why),
            ("Valve", "shared", Direction::References),
            ("Valve", "shared", Direction::History),
        ] {
            let live = query(&s, &held, kind, id, direction, 1);
            let root = &live.question.root;
            let page = navigation::follow_from(&mut saved, direction, root, None, 1);
            if !snapshot.iter().any(|r| r.key == key(kind, id))
                || direction == Direction::History && live.rows.is_empty()
            {
                assert!(page.is_err(), "{mask} {direction:?}");
                continue;
            }
            let page = page.unwrap();
            assert_eq!(page.rows, live.rows, "{mask} {direction:?}");
            assert_eq!(page.next.is_some(), live.more);
            if let Some(next) = page.next {
                let position = navigation::decode_position(&next).unwrap();
                assert_eq!(position.snapshot, live.start.snapshot);
                assert_eq!(position.offset, 1);
            }
        }
    }
}

#[test]
fn a_private_reference_cannot_move_a_page_or_its_fingerprint() {
    let s = graph();
    let held = reader(15);
    let ordinary = query(&s, &held, "Valve", "shared", Direction::References, 1);
    let mut masked = held.clone();
    masked.permissions.push("r:garden.Private".into());
    let page = query(&s, &masked, "Valve", "shared", Direction::References, 1);
    assert_eq!(page.rows, ordinary.rows);
    assert_eq!(page.start, ordinary.start);
    assert!(page.more);
    assert!(
        query(&s, &held, "Note", "one", Direction::Members, 5)
            .rows
            .is_empty()
    );
    assert_eq!(
        query(&s, &held, "Note", "one", Direction::Why, 1).rows[0].role,
        Role::Cause
    );
    let mut restricted = held;
    restricted.limits.push(reader(3).permissions);
    let request = wire::Navigation {
        question: Some((&page.question).into()),
        after: Some(wire::Position {
            snapshot: page.start.snapshot.to_vec(),
            offset: 1,
        }),
        limit: 1,
    };
    assert_eq!(
        s.read_navigation(Some(&restricted), "test", request)
            .unwrap_err()
            .code(),
        tonic::Code::Aborted
    );
}

#[test]
fn invalid_requests_never_fall_back_to_an_unrestricted_lookup() {
    let s = graph();
    let q = Question {
        root: (&key("Valve", "shared")).into(),
        direction: Direction::References,
    };
    let valid = wire::Navigation {
        question: Some((&q).into()),
        limit: 1,
        after: None,
    };
    let mut bad = valid.clone();
    bad.question.as_mut().unwrap().direction = 0;
    for input in [
        bad,
        wire::Navigation {
            limit: 0,
            ..valid.clone()
        },
        wire::Navigation {
            after: Some(wire::Position::default()),
            ..valid
        },
    ] {
        assert_eq!(
            s.read_navigation(None, "test", input).unwrap_err().code(),
            tonic::Code::InvalidArgument
        );
    }
}
