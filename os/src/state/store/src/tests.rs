// SPDX-License-Identifier: MPL-2.0

use std::{sync::Arc, thread, time::Duration};

use super::*;

/// `event` without the classes the store publishes for each claimed type,
/// which these tests don't follow.
fn plain(event: Event) -> Event {
    let mine = |r: &Record| !r.key.r#type.ends_with(".schema");
    match event {
        Event::Snapshot(records) => Event::Snapshot(records.into_iter().filter(mine).collect()),
        other => other,
    }
}

fn eth(id: &str) -> Key {
    Key::of("network.Link.v1.configuration", id)
}

fn interfaces() -> Collection {
    Collection::of("network.Link.v1.configuration")
}

/// A writer that has claimed every type these tests write.
fn claimed(store: &Store) -> Writer {
    let writer = store.writer();
    let claims = [
        interfaces(),
        Collection::of("network.Route.v1.configuration"),
        Collection::of("storage.Link.v1"),
    ];
    store
        .claim_described(writer, &claims, "description: a type for the test\n")
        .unwrap();
    writer
}

#[test]
fn held_types_are_published_holding_once() {
    let store = Store::new();
    let files = Collection::of("inference.File.v1.state");
    let w = store.writer();
    assert!(store.hold(w, std::slice::from_ref(&files)).is_err());
    store
        .claim_described(
            w,
            std::slice::from_ref(&files),
            "description: a type for the test\n",
        )
        .unwrap();
    store.hold(w, std::slice::from_ref(&files)).unwrap();
    store.hold(w, std::slice::from_ref(&files)).unwrap();
    let schema = store
        .get(&Key::only("inference.File.v1.state.schema"))
        .unwrap();
    let class = String::from_utf8_lossy(&schema.spec).into_owned();
    assert_eq!(class.matches(HOLDING).count(), 1, "{class}");
}

#[test]
fn persisted_records_stay_past_their_writer_and_come_back_restored() {
    let store = Store::new();
    let memories = Collection::of("inference.Memory.v1.state");
    let kept = Key::of("inference.Memory.v1.state", "a");
    let w = store.writer();
    store
        .claim_described(
            w,
            std::slice::from_ref(&memories),
            "description: a type for the test\n",
        )
        .unwrap();
    store.persist(w, std::slice::from_ref(&memories)).unwrap();
    assert!(store.persists(&memories));
    let schema = store
        .get(&Key::only("inference.Memory.v1.state.schema"))
        .unwrap();
    assert!(String::from_utf8_lossy(&schema.spec).contains("persist: yes"));
    store.create(w, kept.clone(), b"episode".to_vec()).unwrap();
    // Its writer goes; the record stays, as state that persists.
    store.release(w);
    assert_eq!(store.get(&kept).unwrap().spec, b"episode");

    // After a reboot: the history's records put back, a newer one kept.
    let store = Store::new();
    let w = store.writer();
    store
        .claim_described(
            w,
            std::slice::from_ref(&memories),
            "description: a type for the test\n",
        )
        .unwrap();
    let newer = Key::of("inference.Memory.v1.state", "b");
    store.create(w, newer.clone(), b"since".to_vec()).unwrap();
    store.restore(vec![
        (kept.clone(), b"episode".to_vec()),
        (newer.clone(), b"older".to_vec()),
    ]);
    assert_eq!(store.get(&kept).unwrap().spec, b"episode");
    assert_eq!(store.get(&newer).unwrap().spec, b"since");
    assert!(store.persists(&memories));
    // Another writer may not make a type it doesn't claim persist.
    let other = store.writer();
    assert!(
        store
            .persist(other, std::slice::from_ref(&memories))
            .is_err()
    );
}

/// A persisted type keeps its schema while its records stay past their
/// writer, still saying persist; the writer's next claim replaces it, and
/// what the new one says of a field holds from then on.
#[test]
fn a_persisted_types_schema_stays_with_its_records_until_its_writer_claims_again() {
    let store = Store::new();
    let memories = Collection::of("inference.Memory.v1.state");
    let schema = Key::only("inference.Memory.v1.state.schema");
    let kept = Key::of("inference.Memory.v1.state", "a");
    let described = |sensitive: &str| {
        format!(
            "description: a type for the test\nfields:\n  - name: text\n    type: text\n{sensitive}    value: fact\n    description: what is remembered\n"
        )
    };
    let w = store.writer();
    store
        .claim_described(w, std::slice::from_ref(&memories), &described(""))
        .unwrap();
    store.persist(w, std::slice::from_ref(&memories)).unwrap();
    store
        .create(w, kept.clone(), b"text: episode\n".to_vec())
        .unwrap();
    store.release(w);

    let said = |store: &Store| {
        store
            .get(&schema)
            .map(|record| String::from_utf8(record.spec).unwrap())
    };
    let left = said(&store).expect("the schema of records that stay");
    assert!(left.contains("persist: yes"), "{left}");
    assert!(left.contains("name: text"), "{left}");
    assert_eq!(store.get(&kept).unwrap().spec, b"text: episode\n");

    // Back, now saying the field is sensitive: the schema says so, and
    // it is masked.
    let w = store.writer();
    store
        .claim_described(
            w,
            std::slice::from_ref(&memories),
            &described("    sensitive: true\n"),
        )
        .unwrap();
    let back = said(&store).unwrap();
    assert!(back.contains("sensitive: true"), "{back}");
    assert!(back.contains("persist: yes"), "{back}");
    assert!(
        store
            .sensitive()
            .of("inference", "inference.Memory.v1.state")
            .is_some_and(|names| names.contains("text"))
    );
}

/// A plain state type's schema goes with its writer and its records.
#[test]
fn a_state_types_schema_goes_with_its_writer() {
    let store = Store::new();
    let links = Collection::of("network.Link.v1.state");
    let w = store.writer();
    store
        .claim_described(
            w,
            std::slice::from_ref(&links),
            "description: a type for the test\n",
        )
        .unwrap();
    store
        .create(
            w,
            Key::of("network.Link.v1.state", "eth0"),
            b"x: 1\n".to_vec(),
        )
        .unwrap();
    store.release(w);
    assert!(
        store
            .get(&Key::only("network.Link.v1.state.schema"))
            .is_none()
    );
    assert!(store.list(&links).is_empty());
}

#[test]
fn create_then_get() {
    let store = Store::new();
    let w = claimed(&store);
    let created = store.create(w, eth("eth0"), b"up".to_vec()).unwrap();

    assert_eq!(created.version, 1);
    assert_eq!(store.get(&eth("eth0")), Some(created));
    assert_eq!(store.get(&eth("eth1")), None);
}

#[test]
fn a_secret_is_only_fetched_once_and_never_read() {
    let store = Store::new();
    let phrase = Collection::of("recovery.Phrase.v1");
    let key = Key::only("recovery.Phrase.v1");
    let w = store.writer();
    store
        .claim_secret_described(
            w,
            std::slice::from_ref(&phrase),
            "description: a type for the test\n",
        )
        .unwrap();
    assert!(store.secret(&phrase));
    let everything = store.watch_all();
    let mine = store.watch(&phrase);
    store.create(w, key.clone(), b"ABCD".to_vec()).unwrap();

    assert_eq!(store.get(&key), None);
    assert!(store.list(&phrase).is_empty());
    // Which secrets wait can be listed, never what they hold.
    let waiting = store.waiting(&phrase);
    assert!(waiting.len() == 1 && waiting[0].key == key && waiting[0].spec.is_empty());
    assert!(matches!(plain(everything.recv().unwrap()), Event::Snapshot(s) if s.is_empty()));
    assert!(matches!(mine.recv().unwrap(), Event::Snapshot(s) if s.is_empty()));

    let taken = store.fetch(&key).unwrap().unwrap();
    assert_eq!(taken.spec, b"ABCD");
    assert_eq!(store.fetch(&key).unwrap(), None);
    assert!(store.waiting(&phrase).is_empty());
    // Its writer hears it go, and learns nothing else; the rest hear
    // nothing at all.
    match mine.recv_timeout(Duration::from_secs(1)).unwrap() {
        Event::Deleted(gone) => assert!(gone.key == key && gone.spec.is_empty()),
        other => panic!("{other:?}"),
    }
    assert!(everything.try_recv().is_err());

    assert_eq!(
        store.fetch(&eth("eth0")),
        Err(Error::NotSecret(eth("eth0")))
    );
}

/// Rule 1 at the store's door: a type is claimed only with a schema that
/// describes it and every field, and a record names only described fields.
#[test]
fn the_store_takes_only_described_types_and_fields() {
    let store = Store::new();
    let w = store.writer();
    let links = Collection::of("network.Link.v1.state");
    let schema = "description: a network link the kernel has\ntype: map\nfields:\n  - name: carrier\n    type: bool\n    value: fact\n    description: whether it has a signal\n";
    assert!(matches!(
        store.claim(w, std::slice::from_ref(&links)),
        Err(Error::Denied(why)) if why.contains("isn't described")
    ));
    assert!(matches!(
        store.claim_described(w, std::slice::from_ref(&links), "type: map\n"),
        Err(Error::Denied(why)) if why.contains("the type has no description")
    ));
    assert!(matches!(
        store.claim_described(
            w,
            std::slice::from_ref(&links),
            &schema.replace("    description: whether it has a signal\n", ""),
        ),
        Err(Error::Denied(why)) if why.contains("carrier has no description")
    ));
    store
        .claim_described(w, std::slice::from_ref(&links), schema)
        .unwrap();
    let key = Key::of("network.Link.v1.state", "eth0");
    let first = store
        .create(w, key.clone(), b"carrier: true\nsource: kernel\n".to_vec())
        .unwrap();
    assert!(matches!(
        store.update(w, &key, first.version, b"carrier: true\nspeed: 1000\n".to_vec()),
        Err(Error::Denied(why)) if why.contains("unknown field `speed`")
    ));
    // And the store says so, as the namespace's own unmet condition.
    let described = store
        .conditions(Some("network"))
        .into_iter()
        .find(|c| c.name == crate::DESCRIBED)
        .expect("a refusal of rule 1 is a condition");
    assert!(!described.status);
    assert!(
        described.reason.contains("unknown field `speed`"),
        "{described:?}"
    );
    // A value its field refuses is refused too, naming the field; text
    // with line breaks in a text field is a value like any.
    assert!(matches!(
        store.update(w, &key, first.version, b"carrier: maybe\n".to_vec()),
        Err(Error::Denied(why)) if why.contains("spec.carrier")
    ));
    store
        .update(w, &key, first.version, b"carrier: true\n".to_vec())
        .unwrap();
    // A namespace alone is claimed plainly; a `.schema` type is the store's
    // own and no writer claims it.
    store
        .claim(w, &[Collection::in_namespace("network")])
        .unwrap();
    match store.claim(w, &[Collection::of("network.Link.v1.configuration.schema")]) {
        Err(Error::Denied(why)) => {
            assert!(
                why.contains("network.Link.v1.configuration.schema"),
                "{why}"
            );
            assert!(why.contains("schema type"), "{why}");
        }
        other => panic!("expected refusal for .schema claim, got {other:?}"),
    }
}

#[test]
fn each_class_is_kept_its_own_way() {
    let store = Store::new();
    let links = interfaces();
    let state = Collection::of("network.Link.v1.state");
    let w = store.writer();
    let link_schema = "description: a network link\ntype: map\nfields:\n  - name: name\n    type: text\n    description: which link\n";
    store
        .claim_intent(w, std::slice::from_ref(&links), None, link_schema)
        .unwrap();
    store
        .claim_described(
            w,
            std::slice::from_ref(&state),
            "description: a type for the test\n",
        )
        .unwrap();

    // An intent is the intake's to write, never its owner's.
    assert_eq!(
        store.create(w, eth("eth0"), b"up".to_vec()),
        Err(Error::Intent(eth("eth0")))
    );
    store
        .write_intents(
            std::slice::from_ref(&links),
            &[(eth("eth0"), b"up".to_vec())],
        )
        .unwrap();
    let observed = Key::of("network.Link.v1.state", "eth0");
    store
        .create(w, observed.clone(), b"up: true\n".to_vec())
        .unwrap();

    // The store publishes the class and checked schema of every claimed
    // type right at the claim, config kinds included.
    let class = |r#type: &str| {
        store
            .get(&Key::new("network", &format!("{type}.schema"), "default"))
            .map(|schema| String::from_utf8_lossy(&schema.spec).into_owned())
    };
    assert_eq!(
        class("network.Link.v1.state").as_deref(),
        Some("class: state\ndescription: a type for the test\n")
    );
    assert_eq!(
        class("network.Link.v1.configuration").as_deref(),
        Some(format!("class: intent\n{link_schema}").as_str())
    );
    // State described publishes its fields after its class.
    let described = store.writer();
    store
        .claim_described(
            described,
            &[Collection::of("network.DescribedLink.v1.state")],
            "description: a link\ntype: map\n",
        )
        .unwrap();
    assert_eq!(
        class("network.DescribedLink.v1.state").as_deref(),
        Some("class: state\ndescription: a link\ntype: map\n")
    );
    // State marks leave out says so.
    let busy = store.writer();
    store
        .claim_unmarked_described(
            busy,
            &[Collection::of("network.Counter.v1.state")],
            "description: a type for the test\n",
        )
        .unwrap();
    assert_eq!(
        class("network.Counter.v1.state").as_deref(),
        Some("class: state\nmark: no\ndescription: a type for the test\n")
    );

    // Its writer gone, its state and that state's schema go, and its
    // intents stay with theirs.
    store.release(w);
    assert_eq!(store.get(&observed), None);
    assert_eq!(class("network.Link.v1.state"), None);
    assert_eq!(
        class("network.Link.v1.configuration").as_deref(),
        Some(format!("class: intent\n{link_schema}").as_str())
    );
    assert!(store.get(&eth("eth0")).is_some());
}

#[test]
fn an_intent_with_a_lifetime_publishes_it() {
    let store = Store::new();
    let reboot = Collection::of("node.Reboot.v1.action");
    let w = store.writer();
    store
        .claim_intent(
            w,
            std::slice::from_ref(&reboot),
            Some(Duration::from_secs(3600)),
            "description: restarts the node\nresult: node.Reboot.v1.result\n",
        )
        .unwrap();
    let schema = store
        .get(&Key::only("node.Reboot.v1.action.schema"))
        .unwrap();
    assert_eq!(
        schema.spec,
        b"class: intent\nlifetime: 3600\ndescription: restarts the node\nresult: node.Reboot.v1.result\n"
    );
    store
        .ask(Key::of("node.Reboot.v1.action", "1.1"), Vec::new())
        .unwrap();
    assert!(
        store
            .ask(Key::of("network.Link.v1.configuration", "x"), Vec::new())
            .is_err()
    );
}

/// An answer's schema for the chat tests: `reply` among its fields, or
/// not.
fn answer_schema(reply: bool) -> String {
    let mut schema = "description: how an ask went\nfields:\n  - name: phase\n    type: text\n    description: where it is\n".to_owned();
    if reply {
        schema.push_str("  - name: reply\n    type: text\n    description: what was said back\n");
    }
    schema
}

/// A kind's schema for the chat tests, with `fields` (each a text field)
/// and `chat: yes`.
fn chat_schema(fields: &[&str]) -> String {
    let mut schema = "description: talks with someone\nchat: yes\nfields:\n".to_owned();
    for field in fields {
        schema.push_str(&format!(
            "  - name: {field}\n    type: text\n    description: the {field}\n"
        ));
    }
    schema
}

#[test]
fn a_kind_that_says_chat_carries_text_and_conversation() {
    let store = Store::new();
    let w = store.writer();
    let talk = Collection::of("lab.Talk.v1");
    store
        .claim_described(
            w,
            &[Collection::of("lab.Talk.v1.state")],
            &answer_schema(true),
        )
        .unwrap();
    for (fields, missing) in [
        (&["text"][..], "conversation"),
        (&["conversation"][..], "text"),
    ] {
        let refused = store
            .claim_intent(
                w,
                std::slice::from_ref(&talk),
                Some(Duration::from_secs(60)),
                &chat_schema(fields),
            )
            .unwrap_err()
            .to_string();
        assert!(
            refused.contains(&format!("chat needs a {missing} field")),
            "{refused}"
        );
    }
    let refused = store
        .claim_intent(
            w,
            &[Collection::of("lab.Setting.v1")],
            None,
            &chat_schema(&["text", "conversation"]),
        )
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("chat is only allowed on an intent with a lifetime"),
        "{refused}"
    );
    // Nor on a state type.
    let refused = store
        .claim_described(
            w,
            &[Collection::of("lab.Said.v1.state")],
            &chat_schema(&["text", "conversation"]),
        )
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("chat is only allowed on an intent with a lifetime"),
        "{refused}"
    );
    store
        .claim_intent(
            w,
            std::slice::from_ref(&talk),
            Some(Duration::from_secs(60)),
            &format!(
                "result: lab.Talk.v1.state\n{}",
                chat_schema(&["text", "conversation"])
            ),
        )
        .unwrap();
    let schema = store.get(&Key::only("lab.Talk.v1.schema")).unwrap();
    assert!(
        String::from_utf8_lossy(&schema.spec).contains("\nchat: yes\n"),
        "{}",
        String::from_utf8_lossy(&schema.spec)
    );
}

#[test]
fn chat_checks_the_declared_reply_in_both_claim_orders() {
    let store = Store::new();
    let writer = store.writer();
    let answer = Collection::of("lab.Answer.v2.result");
    let claim = || {
        store.claim_intent(
            writer,
            &[Collection::of("lab.Talk.v1")],
            Some(Duration::from_secs(60)),
            &format!(
                "result: lab.Answer.v2.result\n{}",
                chat_schema(&["text", "conversation"])
            ),
        )
    };
    let output =
        |reply| store.claim_described(writer, std::slice::from_ref(&answer), &answer_schema(reply));
    store
        .claim_described(
            writer,
            &[Collection::of("lab.Talk.v1.state")],
            &answer_schema(true),
        )
        .unwrap();
    assert!(claim().is_err());
    output(false).unwrap();
    assert!(claim().is_err());
    output(true).unwrap();
    claim().unwrap();
    assert!(output(false).is_err());
}

#[test]
fn a_kind_that_says_chat_needs_its_answer_to_carry_reply() {
    let store = Store::new();
    let w = store.writer();
    let talk = Collection::of("lab.Talk.v1");
    let answer = Collection::of("lab.Talk.v1.state");
    let chat = format!(
        "result: lab.Talk.v1.state\n{}",
        chat_schema(&["text", "conversation"])
    );
    let claim = |store: &Store| {
        store.claim_intent(
            w,
            std::slice::from_ref(&talk),
            Some(Duration::from_secs(60)),
            &chat,
        )
    };
    // The namespace's own condition says why, after each refusal.
    let described = |store: &Store| {
        store
            .conditions(Some("lab"))
            .into_iter()
            .find(|c| c.name == crate::DESCRIBED)
    };
    // No answer claimed yet.
    let refused = claim(&store).unwrap_err().to_string();
    assert!(
        refused.contains("claim its answer, lab.Talk.v1.state, first, with a reply field"),
        "{refused}"
    );
    let unmet = described(&store).expect("a refusal of rule 1 is a condition");
    assert!(!unmet.status);
    assert!(unmet.reason.contains("claim its answer"), "{unmet:?}");
    // An answer with no reply.
    store
        .claim_described(w, std::slice::from_ref(&answer), &answer_schema(false))
        .unwrap();
    let refused = claim(&store).unwrap_err().to_string();
    assert!(
        refused.contains("claim its answer, lab.Talk.v1.state, first, with a reply field"),
        "{refused}"
    );
    assert!(!described(&store).unwrap().status);
    assert!(store.get(&Key::only("lab.Talk.v1.schema")).is_none());
    // With one, it's taken.
    store
        .claim_described(w, std::slice::from_ref(&answer), &answer_schema(true))
        .unwrap();
    claim(&store).unwrap();
    // And the answer can't lose it while the kind says chat.
    let refused = store
        .claim_described(w, std::slice::from_ref(&answer), &answer_schema(false))
        .unwrap_err()
        .to_string();
    assert!(
        refused.contains("lab.Talk.v1 says chat, so its answer keeps a reply field"),
        "{refused}"
    );
    let unmet = described(&store).unwrap();
    assert!(!unmet.status);
    assert!(unmet.reason.contains("keeps a reply field"), "{unmet:?}");
    let published = store.get(&Key::only("lab.Talk.v1.state.schema")).unwrap();
    assert!(String::from_utf8_lossy(&published.spec).contains("name: reply"));
}

#[test]
fn a_secret_goes_with_its_writer() {
    let store = Store::new();
    let phrase = Collection::of("recovery.Phrase.v1");
    let key = Key::only("recovery.Phrase.v1");
    let w = store.writer();
    store
        .claim_secret_described(
            w,
            std::slice::from_ref(&phrase),
            "description: a type for the test\n",
        )
        .unwrap();
    store.create(w, key.clone(), b"ABCD".to_vec()).unwrap();
    store.release(w);

    // Unclaimed, the type is an ordinary one: nothing of the secret is left
    // for a read to find.
    assert!(!store.secret(&phrase));
    assert_eq!(store.get(&key), None);
}

#[test]
fn create_twice_fails() {
    let store = Store::new();
    let w = claimed(&store);
    store.create(w, eth("eth0"), b"up".to_vec()).unwrap();

    assert_eq!(
        store.create(w, eth("eth0"), b"down".to_vec()),
        Err(Error::Exists(eth("eth0")))
    );
    assert_eq!(store.get(&eth("eth0")).unwrap().spec, b"up");
}

#[test]
fn list_keeps_to_namespace_and_type() {
    let store = Store::new();
    let w = claimed(&store);
    store.create(w, eth("eth1"), vec![]).unwrap();
    store.create(w, eth("eth0"), vec![]).unwrap();
    store
        .create(w, Key::only("network.Route.v1.configuration"), vec![])
        .unwrap();
    store
        .create(w, Key::of("storage.Link.v1", "eth9"), vec![])
        .unwrap();

    let ids: Vec<String> = store
        .list(&interfaces())
        .into_iter()
        .map(|record| record.key.id)
        .collect();
    assert_eq!(ids, ["eth0", "eth1"]);
}

#[test]
fn update_moves_to_next_version() {
    let store = Store::new();
    let w = claimed(&store);
    let v1 = store.create(w, eth("eth0"), b"up".to_vec()).unwrap();
    let v2 = store
        .update(w, &eth("eth0"), v1.version, b"down".to_vec())
        .unwrap();

    assert_eq!(v2.version, 2);
    assert_eq!(v2.spec, b"down");
    assert_eq!(store.get(&eth("eth0")), Some(v2));
}

#[test]
fn update_from_old_version_fails() {
    let store = Store::new();
    let w = claimed(&store);
    let v1 = store.create(w, eth("eth0"), b"up".to_vec()).unwrap();
    store
        .update(w, &eth("eth0"), v1.version, b"down".to_vec())
        .unwrap();

    assert_eq!(
        store.update(w, &eth("eth0"), v1.version, b"up".to_vec()),
        Err(Error::Conflict {
            key: eth("eth0"),
            current: 2
        })
    );
    assert_eq!(store.get(&eth("eth0")).unwrap().spec, b"down");
}

#[test]
fn update_missing_fails() {
    let store = Store::new();
    let w = claimed(&store);
    assert_eq!(
        store.update(w, &eth("eth0"), 1, vec![]),
        Err(Error::NotFound(eth("eth0")))
    );
}

#[test]
fn delete_checks_version() {
    let store = Store::new();
    let w = claimed(&store);
    store.create(w, eth("eth0"), vec![]).unwrap();

    assert_eq!(
        store.delete(w, &eth("eth0"), 7),
        Err(Error::Conflict {
            key: eth("eth0"),
            current: 1
        })
    );
    assert_eq!(store.delete(w, &eth("eth0"), 1), Ok(()));
    assert_eq!(store.get(&eth("eth0")), None);
    assert_eq!(
        store.delete(w, &eth("eth0"), 1),
        Err(Error::NotFound(eth("eth0")))
    );
}

#[test]
fn watch_starts_with_snapshot_then_changes() {
    let store = Store::new();
    let w = claimed(&store);
    let eth0 = store.create(w, eth("eth0"), b"up".to_vec()).unwrap();

    let events = store.watch(&interfaces());
    let eth1 = store.create(w, eth("eth1"), b"up".to_vec()).unwrap();
    let eth0 = store
        .update(w, &eth("eth0"), eth0.version, b"down".to_vec())
        .unwrap();
    store.delete(w, &eth("eth1"), eth1.version).unwrap();
    // Another type, and another namespace: not this watch's business.
    store
        .create(w, Key::only("network.Route.v1.configuration"), vec![])
        .unwrap();
    store
        .create(w, Key::of("storage.Link.v1", "eth9"), vec![])
        .unwrap();
    drop(store);

    let seen: Vec<Event> = events.iter().collect();
    let first = Record {
        version: 1,
        spec: b"up".to_vec(),
        ..eth0.clone()
    };
    assert_eq!(
        seen,
        [
            Event::Snapshot(vec![first]),
            Event::Created(eth1.clone()),
            Event::Updated(eth0),
            Event::Deleted(eth1),
        ]
    );
}

#[test]
fn dropped_watch_is_forgotten() {
    let store = Store::new();
    let w = claimed(&store);
    drop(store.watch(&interfaces()));
    store.create(w, eth("eth0"), vec![]).unwrap();

    assert!(store.state().watches.is_empty());
}

#[test]
fn watcher_that_falls_behind_is_dropped() {
    let store = Store::new();
    let w = claimed(&store);
    let events = store.watch(&interfaces());
    let mut eth0 = store.create(w, eth("eth0"), vec![]).unwrap();
    // The snapshot and the create fill two places; these fill the rest and
    // then one more.
    for _ in 0..WATCH_QUEUE - 1 {
        eth0 = store.update(w, &eth("eth0"), eth0.version, vec![]).unwrap();
    }

    assert!(store.state().watches.is_empty());
    // It still gets every event that fit, then its watch ends.
    assert_eq!(events.iter().count(), WATCH_QUEUE);
}

/// A writer and a watcher on different threads: the watcher sees every
/// version, in order, with none missed and none repeated.
#[test]
fn watch_sees_every_change_in_order() {
    const UPDATES: u64 = 1000;

    let store = Arc::new(Store::new());
    let w = claimed(&store);
    let mut record = store.create(w, eth("eth0"), vec![]).unwrap();

    let writer = {
        let store = Arc::clone(&store);
        thread::spawn(move || {
            for _ in 0..UPDATES {
                let spec = record.version.to_be_bytes().to_vec();
                record = store.update(w, &eth("eth0"), record.version, spec).unwrap();
            }
        })
    };

    // Starts while the writer runs, wherever the writer has got to.
    thread::sleep(Duration::from_micros(200));
    let events = store.watch(&interfaces());

    let Ok(Event::Snapshot(snapshot)) = events.recv() else {
        panic!("a watch starts with a snapshot");
    };
    let mut version = snapshot[0].version;
    while version < UPDATES + 1 {
        match events.recv() {
            Ok(Event::Updated(record)) => {
                assert_eq!(record.version, version + 1);
                version = record.version;
            }
            other => panic!("expected the next update, got {other:?}"),
        }
    }

    writer.join().unwrap();
}

#[test]
fn writes_need_a_claim() {
    let store = Store::new();
    let w = claimed(&store);
    let eth0 = store.create(w, eth("eth0"), vec![]).unwrap();

    let other = store.writer();
    assert_eq!(
        store.create(other, eth("eth1"), vec![]),
        Err(Error::Unclaimed(eth("eth1")))
    );
    assert_eq!(
        store.update(other, &eth("eth0"), eth0.version, vec![]),
        Err(Error::Unclaimed(eth("eth0")))
    );
    assert_eq!(
        store.delete(other, &eth("eth0"), eth0.version),
        Err(Error::Unclaimed(eth("eth0")))
    );
    assert_eq!(store.get(&eth("eth0")), Some(eth0));
}

#[test]
fn second_claim_is_refused_whole() {
    let store = Store::new();
    claimed(&store);

    let other = store.writer();
    let addresses = Collection::of("network.Address.v1.configuration");
    assert_eq!(
        store.claim_described(
            other,
            &[addresses.clone(), interfaces()],
            "description: a type for the test\n"
        ),
        Err(Error::Claimed(interfaces()))
    );
    // Nothing was taken, not even the free claim before the refused one.
    assert_eq!(
        store.create(
            other,
            Key::of("network.Address.v1.configuration", "eth0"),
            vec![]
        ),
        Err(Error::Unclaimed(Key::of(
            "network.Address.v1.configuration",
            "eth0"
        )))
    );
    assert_eq!(
        store.claim_described(other, &[addresses], "description: a type for the test\n"),
        Ok(())
    );
}

#[test]
fn released_claims_can_be_taken_again() {
    let store = Store::new();
    let first = claimed(&store);
    // Claiming again what it already holds is fine.
    assert_eq!(
        store.claim_described(first, &[interfaces()], "description: a type for the test\n"),
        Ok(())
    );

    store.release(first);
    assert_eq!(
        store.create(first, eth("eth0"), vec![]),
        Err(Error::Unclaimed(eth("eth0")))
    );

    let second = store.writer();
    assert_eq!(
        store.claim_described(
            second,
            &[interfaces()],
            "description: a type for the test\n"
        ),
        Ok(())
    );
    assert!(store.create(second, eth("eth0"), vec![]).is_ok());
}

#[test]
fn delete_without_finalizers_removes_at_once() {
    let store = Store::new();
    let w = claimed(&store);
    let eth0 = store.create(w, eth("eth0"), vec![]).unwrap();
    assert_eq!(eth0.phase, Phase::Active);

    store.delete(w, &eth("eth0"), eth0.version).unwrap();
    assert_eq!(store.get(&eth("eth0")), None);
}

#[test]
fn delete_waits_for_every_finalizer() {
    let store = Store::new();
    let w = claimed(&store);
    store.create(w, eth("eth0"), b"up".to_vec()).unwrap();
    let events = store.watch(&interfaces());

    // Anyone may hold a finalizer, not only the writer, and they stay in
    // name order.
    store.add_finalizer(&eth("eth0"), "network").unwrap();
    store.add_finalizer(&eth("eth0"), "mirror").unwrap();
    store.add_finalizer(&eth("eth0"), "mirror").unwrap();
    let held = store.get(&eth("eth0")).unwrap();
    assert_eq!(held.finalizers, ["mirror", "network"]);
    assert_eq!(held.version, 3);

    // A delete only moves it to deleting, where it can't be updated or
    // take a new finalizer, and deleting again changes nothing.
    store.delete(w, &eth("eth0"), held.version).unwrap();
    let deleting = store.get(&eth("eth0")).unwrap();
    assert_eq!((deleting.phase, deleting.version), (Phase::Deleting, 4));
    assert_eq!(
        store.update(w, &eth("eth0"), deleting.version, vec![]),
        Err(Error::Deleting(eth("eth0")))
    );
    assert_eq!(
        store.add_finalizer(&eth("eth0"), "late"),
        Err(Error::Deleting(eth("eth0")))
    );
    store.delete(w, &eth("eth0"), deleting.version).unwrap();
    assert_eq!(store.get(&eth("eth0")), Some(deleting.clone()));

    // Releasing one it doesn't hold changes nothing; the last release
    // removes it.
    store.remove_finalizer(&eth("eth0"), "nobody").unwrap();
    store.remove_finalizer(&eth("eth0"), "network").unwrap();
    assert!(store.get(&eth("eth0")).is_some());
    store.remove_finalizer(&eth("eth0"), "mirror").unwrap();
    assert_eq!(store.get(&eth("eth0")), None);

    drop(store);
    let kinds: Vec<&str> = events
        .iter()
        .map(|event| match event {
            Event::Snapshot(_) => "snapshot",
            Event::Created(_) => "created",
            Event::Updated(r) if r.phase == Phase::Deleting => "deleting",
            Event::Updated(_) => "updated",
            Event::Deleted(_) => "deleted",
            Event::Condition(_) | Event::Cleared(_) => "condition",
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "snapshot", "updated", "updated", "deleting", "deleting", "deleted"
        ]
    );
}

#[test]
fn finalizers_on_a_missing_record_fail() {
    let store = Store::new();
    assert_eq!(
        store.add_finalizer(&eth("eth0"), "mirror"),
        Err(Error::NotFound(eth("eth0")))
    );
    assert_eq!(
        store.remove_finalizer(&eth("eth0"), "mirror"),
        Err(Error::NotFound(eth("eth0")))
    );
}

#[test]
fn conditions_belong_to_namespaces_their_writers_claim_in() {
    let store = Store::new();
    let network = store.writer();
    let stranger = store.writer();
    store
        .claim_described(
            network,
            &[interfaces()],
            "description: a type for the test\n",
        )
        .unwrap();
    store
        .describe(
            network,
            "network",
            "a namespace for the test",
            &[("online".to_owned(), "it says so".to_owned())],
        )
        .unwrap();

    assert!(matches!(
        store.set_condition(stranger, "network", "online", true, ""),
        Err(Error::Unclaimed(_))
    ));
    // A condition nobody declared isn't set.
    assert!(matches!(
        store.set_condition(network, "network", "offline", true, ""),
        Err(Error::Denied(why)) if why.contains("isn't a condition network declares")
    ));
    // A second writer describes the namespace alike, or not at all.
    assert!(matches!(
        store.describe(network, "network", "another namespace", &[]),
        Err(Error::Denied(why)) if why.contains("is described already")
    ));
    assert!(matches!(
        store.describe(
            network,
            "network",
            "a namespace for the test",
            &[("online".to_owned(), "something else".to_owned())]
        ),
        Err(Error::Denied(why)) if why.contains("is declared already")
    ));
    assert_eq!(
        store
            .get(&Key::only("network.schema"))
            .map(|r| String::from_utf8(r.spec).unwrap()),
        Some(format!(
            "class: namespace\ndescription: a namespace for the test\nconditions:\n  - name: described\n    description: \"{}\"\n  - name: online\n    description: it says so\n  - name: satisfied\n    description: {}\n",
            crate::published::OWN[0].description,
            crate::published::OWN[1].description,
        ))
    );
    let first = store
        .set_condition(network, "network", "online", false, "no route")
        .unwrap();
    // A new reason keeps `since`; only a new status moves it.
    let again = store
        .set_condition(network, "network", "online", false, "no link")
        .unwrap();
    assert_eq!(again.since, first.since);
    assert_eq!(store.conditions(Some("network")), vec![again]);
    assert!(store.conditions(Some("time")).is_empty());

    // A claim of the namespace alone is enough.
    let node = store.writer();
    store
        .claim_described(
            node,
            &[Collection::in_namespace("node")],
            "description: a type for the test\n",
        )
        .unwrap();
    store
        .describe(
            node,
            "node",
            "a namespace for the test",
            &[("ready".to_owned(), "it says so".to_owned())],
        )
        .unwrap();
    store
        .set_condition(node, "node", "ready", true, "")
        .unwrap();
    assert_eq!(store.conditions(None).len(), 2);
}

#[test]
fn watch_all_sees_conditions_and_their_writer_going() {
    let store = Store::new();
    let network = store.writer();
    store
        .claim_described(
            network,
            &[interfaces()],
            "description: a type for the test\n",
        )
        .unwrap();
    store
        .describe(
            network,
            "network",
            "a namespace for the test",
            &[("online".to_owned(), "it says so".to_owned())],
        )
        .unwrap();
    store
        .set_condition(network, "network", "online", true, "")
        .unwrap();

    let events = store.watch_all();
    assert!(matches!(events.recv().unwrap(), Event::Snapshot(_)));
    let Event::Condition(online) = events.recv().unwrap() else {
        panic!("the snapshot's conditions follow it");
    };
    assert!(online.status);

    // A watch of one type doesn't see conditions.
    let one = store.watch(&interfaces());
    assert!(matches!(one.recv().unwrap(), Event::Snapshot(_)));
    store
        .set_condition(network, "network", "online", false, "no route")
        .unwrap();
    assert!(matches!(events.recv().unwrap(), Event::Condition(c) if !c.status));
    assert!(one.try_recv().is_err());

    store.release(network);
    // Its state goes first, then its conditions.
    let cleared = events
        .iter()
        .find(|event| !matches!(event, Event::Deleted(_)))
        .unwrap();
    assert!(matches!(cleared, Event::Cleared(c) if c.name == "online"));
    assert!(store.conditions(None).is_empty());
}

#[test]
fn times_are_written_in_utc() {
    use std::time::{Duration, UNIX_EPOCH};

    assert_eq!(utc(UNIX_EPOCH), "1970-01-01T00:00:00Z");
    assert_eq!(
        utc(UNIX_EPOCH + Duration::from_secs(1_797_049_833)),
        "2026-12-12T04:30:33Z"
    );
    assert_eq!(
        utc(UNIX_EPOCH + Duration::from_secs(1_709_164_800)),
        "2024-02-29T00:00:00Z"
    );
}

#[test]
fn watch_all_sees_every_namespace_and_type() {
    let store = Store::new();
    let w = claimed(&store);
    let eth0 = store.create(w, eth("eth0"), vec![]).unwrap();

    let events = store.watch_all();
    let route = store
        .create(w, Key::only("network.Route.v1.configuration"), vec![])
        .unwrap();
    let disk = store
        .create(w, Key::of("storage.Link.v1", "eth9"), vec![])
        .unwrap();
    store.delete(w, &eth0.key, eth0.version).unwrap();
    drop(store);

    let seen: Vec<Event> = events.iter().map(plain).collect();
    assert_eq!(
        seen,
        [
            Event::Snapshot(vec![eth0.clone()]),
            Event::Created(route),
            Event::Created(disk),
            Event::Deleted(eth0),
        ]
    );
}

#[test]
fn watch_all_snapshot_is_in_key_order() {
    let store = Store::new();
    let w = claimed(&store);
    store
        .create(w, Key::of("storage.Link.v1", "b"), vec![])
        .unwrap();
    store.create(w, eth("z"), vec![]).unwrap();
    store
        .create(w, Key::of("network.Route.v1.configuration", "a"), vec![])
        .unwrap();

    let Ok(Event::Snapshot(snapshot)) = store.watch_all().recv().map(plain) else {
        panic!("a watch starts with a snapshot");
    };
    let keys: Vec<String> = snapshot.iter().map(|r| r.key.to_string()).collect();
    assert_eq!(
        keys,
        [
            "network.Link.v1.configuration/z",
            "network.Route.v1.configuration/a",
            "storage.Link.v1/b",
        ]
    );
}

mod api {
    use crate::api::{refusal, refused};

    use super::*;

    /// Every refusal comes back as itself, through a gRPC status.
    #[test]
    fn refusals_round_trip_through_a_status() {
        let refusals = [
            Error::Exists(eth("eth0")),
            Error::NotFound(eth("eth0")),
            Error::Conflict {
                key: eth("eth0"),
                current: 7,
            },
            Error::Unclaimed(eth("eth0")),
            Error::Claimed(interfaces()),
            Error::Deleting(eth("eth0")),
            Error::Denied("no".into()),
        ];
        for err in refusals {
            assert_eq!(refused(&refusal(err.clone())), Some(err));
        }
    }

    #[test]
    fn events_round_trip() {
        let record = Record {
            key: eth("eth0"),
            version: 3,
            spec: b"up".to_vec(),
            phase: Phase::Deleting,
            finalizers: vec!["mirror".into()],
        };
        let condition = Condition {
            namespace: "network".into(),
            name: "online".into(),
            status: true,
            reason: String::new(),
            since: "2026-12-12T00:00:00Z".into(),
            source: Vec::new(),
        };
        let events = [
            Event::Snapshot(vec![record.clone()]),
            Event::Created(record.clone()),
            Event::Updated(record.clone()),
            Event::Deleted(record),
            Event::Condition(condition.clone()),
            Event::Cleared(condition),
        ];
        for event in events {
            let message = crate::api::store::Event::from(event.clone());
            assert_eq!(Event::try_from(message).unwrap(), event);
        }
    }
}

mod socket {
    use std::{fs, os::unix::net::UnixListener, path::PathBuf, process};

    use crate::{
        client::{self, Client},
        server,
    };

    use super::*;

    /// Serves a fresh store on a socket of its own, and returns its path.
    fn serve(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("store-{}-{name}.sock", process::id()));
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        thread::spawn(move || server::serve(Arc::new(Store::new()), listener));
        path
    }

    #[test]
    fn search_reads_past_the_window_and_never_installs_old_records() {
        use crate::api::store::{ArchivePart, SearchRequest};
        use protocol::history::{Header, History};
        use std::os::unix::fs::MetadataExt;
        let path = std::env::temp_dir().join(format!("store-{}-search.sock", process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        let me = fs::metadata(&path).unwrap().uid();
        let db = Arc::new(Store::new());
        let key = Key::of("garden.Light.v1.state", "bed");
        let w = db.writer();
        db.claim_described(w,&[key.collection()],"description: Light.\nfields:\n  - name: note\n    type: text\n    description: A note.\n").unwrap();
        let node = server::Node {
            restorer: Some(me),
            ..Default::default()
        };
        let served = db.clone();
        thread::spawn(move || server::serve_with(served, listener, node));
        let mut client = Client::connect(&path).unwrap();
        let query = SearchRequest {
            scope: 1,
            kind: Some(key.r#type.clone()),
            field: Some("note".into()),
            text: Some("value ".into()),
            limit: 2,
            ..Default::default()
        };
        assert!(!client.search(query.clone()).unwrap().complete);
        let mut history = History::new();
        let mut objects = Vec::new();
        for n in 1..=70 {
            let records = Some(
                [(
                    "garden.Light.v1.state/bed".into(),
                    format!("note: value {n}\n"),
                )]
                .into(),
            );
            let (_, new) = history
                .record(
                    &Default::default(),
                    Header {
                        records,
                        ..Default::default()
                    },
                )
                .unwrap();
            objects.extend(new);
        }
        let source_path = path.clone();
        let (ready, wait) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let mut owner = Client::connect(&source_path).unwrap();
            let mut first = true;
            owner
                .serve_archive(
                    || {
                        let _ = ready.send(());
                        true
                    },
                    |cached, send| {
                        if first {
                            assert!(cached.is_none());
                            first = false;
                            assert!(send(ArchivePart {
                                objects: std::mem::take(&mut objects),
                                ..Default::default()
                            }));
                        } else {
                            assert_eq!(cached, Some(2));
                        }
                        Some(2)
                    },
                )
                .unwrap();
        });
        wait.recv_timeout(std::time::Duration::from_secs(5))
            .unwrap();
        let page = client.search(query.clone()).unwrap();
        assert!(page.complete);
        assert_eq!(page.next, Some(2));
        assert_eq!(page.hits[0].change, Some(70));
        let last = client.search(SearchRequest { skip: 68, ..query }).unwrap();
        assert_eq!(last.hits[1].change, Some(1));
        let mut hit = last.hits[1].clone();
        assert_eq!(hit.section, "saved");
        assert_eq!(
            client.read_retained(hit.clone()).unwrap().unwrap(),
            b"note: value 1\n"
        );
        hit.hash.clear();
        assert!(client.read_retained(hit).unwrap().is_none());
        assert_eq!(last.next, None);
        assert!(client.get(&key).unwrap().is_none());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn navigation_over_a_socket_pins_the_answer_and_keeps_the_original_direction() {
        use crate::client::navigation::{Point, Role};
        use std::num::NonZeroU32;
        let path = serve("navigate");
        let mut writer = Client::connect(&path).unwrap();
        let mut connection = Client::connect(&path).unwrap();
        let mut reader = connection.reader();
        let ns = "garden.east";
        let valve = Key::new(ns, "garden.east.Valve.v1.state", "shared");
        let room = |id: &str| Key::new(ns, "garden.east.Room.v1.state", id);
        writer
            .claim_described(&[valve.collection()], "description: A valve.\n")
            .unwrap();
        writer.claim_described(&[room("a").collection()],"description: A room.\nfields:\n  - name: watering\n    type: text\n    description: Its valve.\n    link: garden.east.Valve.v1.state\n    relation: member\n").unwrap();
        writer
            .create(valve.clone(), b"open: yes\n".to_vec())
            .unwrap();
        for id in ["a", "b"] {
            writer
                .create(room(id), b"watering: shared\n".to_vec())
                .unwrap();
        }
        assert!(reader.describe(&room("a").collection()).unwrap().is_some());
        let one = NonZeroU32::MIN;
        let forward = reader.members(&room("a")).page(one).unwrap();
        assert_eq!(forward[0].role, Role::Member);
        assert_eq!(forward[0].target, Point::from(&valve));
        let mut rows = reader.references(&valve);
        assert_eq!(rows.page(one).unwrap(), forward);
        assert!(!rows.finished());
        assert_eq!(rows.page(one).unwrap()[0].source, Point::from(&room("b")));
        assert!(rows.finished());
        let mut rows = reader.references(&valve);
        assert_eq!(rows.page(one).unwrap(), forward);
        writer
            .create(room("c"), b"watering: shared\n".to_vec())
            .unwrap();
        assert!(rows.page(one).is_err());
        assert_eq!(
            reader
                .references(&valve)
                .page(NonZeroU32::MAX)
                .unwrap()
                .len(),
            3
        );
        fs::remove_file(path).unwrap();
    }

    /// Compare the shared reader over a real socket with the model in
    /// Client/Query. Each bed contains one of the sixteen possible sets of
    /// disclosed rows. The Engine example varies grants to get those same
    /// sets. This test exercises the wire encoding and the server's paging.
    #[test]
    fn query_cases() {
        use std::fmt::Write;

        let path = serve("query");
        let mut writer = Client::connect(&path).unwrap();
        let mut connection = Client::connect(&path).unwrap();
        let mut reader = connection.reader();
        let mut output = String::from("mask\tget\tids\tnext\n");
        for mask in 0..256u32 {
            let ns = format!("garden.bed{}", mask & 15);
            let tray = format!("{ns}.Tray.v1.state");
            let pot = format!("{ns}.Pot.v1.state");
            let trays = Collection::new(&ns, &tray);
            if mask < 16 {
                for ty in [&tray, &pot] {
                    writer
                        .claim_described(
                            &[Collection::new(&ns, ty)],
                            "description: water remaining\n",
                        )
                        .unwrap();
                }
                for (bit, (ty, id)) in [(&tray, "a"), (&tray, "b"), (&tray, "c"), (&pot, "b")]
                    .into_iter()
                    .enumerate()
                {
                    if mask & (1 << bit) != 0 {
                        writer
                            .create(Key::new(&ns, ty, id), b"level: 1\n".to_vec())
                            .unwrap();
                    }
                }
                // Exact namespace filtering also applies to nested beds.
                let catalog = reader.catalog(Some(&ns)).unwrap();
                let count = catalog
                    .iter()
                    .find(|item| item.collection == trays)
                    .map_or(0, |item| item.records);
                assert_eq!(count, (mask & 7).count_ones() as u64);
                assert_eq!(reader.list(&trays).unwrap().len() as u64, count);
            }

            let found = reader.get(&Key::new(&ns, &tray, "b")).unwrap().is_some();
            let start = ["", "a", "b", "c"][((mask >> 4) & 3) as usize];
            let cursor = (!start.is_empty()).then(|| Key::new(&ns, &tray, start).to_string());
            let page = reader.page(&trays, cursor.as_deref(), mask >> 6).unwrap();
            let ids: Vec<_> = page.rows.iter().map(|r| r.key.id.as_str()).collect();
            let next = page.next.map_or("-", |_| *ids.last().unwrap());
            let items = if ids.is_empty() {
                "-".to_owned()
            } else {
                ids.join(",")
            };
            writeln!(output, "{mask}\t{found}\t{items}\t{next}").unwrap();
        }
        if let Some(file) = std::env::var_os("QUERY_OUT") {
            fs::write(file, output).unwrap();
        }
        fs::remove_file(path).unwrap();
    }

    /// A watch's opening snapshot comes in parts. A wait that runs out
    /// between parts gives the timeout and keeps the parts read so far, and
    /// the next call goes on to the whole snapshot: never a part of it
    /// passed off as all.
    #[test]
    fn a_timeout_between_a_snapshots_parts_loses_none_of_it() {
        let path = serve("parts");
        let blobs = Collection::of("history.Blob.v1.state");
        let mut plugin = Client::connect(&path).unwrap();
        plugin
            .claim_described(std::slice::from_ref(&blobs), "description: a big record\n")
            .unwrap();
        // Some parts: a part is about `crate::PAGE` bytes.
        let big = "y".repeat(crate::PAGE / 2);
        for n in 0..12 {
            plugin
                .create(
                    Key::of("history.Blob.v1.state", &format!("big{n}")),
                    crate::door::text(big.clone()),
                )
                .unwrap();
        }
        let mut watch = Client::connect(&path).unwrap().watch(&blobs).unwrap();
        // No wait at all: every part not yet arrived is a timeout.
        watch.set_timeout(Some(std::time::Duration::ZERO));
        let mut timeouts = 0;
        let records = loop {
            match watch.next_event() {
                Ok(Event::Snapshot(records)) => break records,
                Ok(other) => panic!("{other:?}"),
                Err(err) if err.kind() == std::io::ErrorKind::TimedOut => timeouts += 1,
                Err(err) => panic!("{err}"),
            }
        };
        assert!(timeouts > 0);
        assert_eq!(records.len(), 12);
        assert!(records.iter().all(|record| record.spec == big.as_bytes()));
        fs::remove_file(path).unwrap();
    }

    /// A program on the node reads its own namespaces and what its
    /// declaration permits; anything else is, to it, not there: not found,
    /// an empty list, left out of the types, the schemas and the
    /// conditions, with the refusal kept by the node.
    #[test]
    fn a_program_sees_only_what_it_may_read() {
        use std::os::unix::fs::MetadataExt;

        use crate::server::Node;

        let probe = std::env::temp_dir().join(format!("store-{}-me-sees", process::id()));
        fs::write(&probe, b"").unwrap();
        let me = fs::metadata(&probe).unwrap().uid();
        let _ = fs::remove_file(&probe);
        if me == 0 {
            return; // Root reads everything.
        }
        let store = Arc::new(Store::new());
        let writer = store.writer();
        for (namespace, r#type) in [
            ("own", "own.Thing.v1.state"),
            ("seen", "seen.Thing.v1.state"),
            ("hidden", "hidden.Thing.v1.state"),
        ] {
            store
                .claim_described(
                    writer,
                    &[Collection::new(namespace, r#type)],
                    "description: a type for the test\n",
                )
                .unwrap();
            store
                .create(writer, Key::new(namespace, r#type, "a"), b"x: 1\n".to_vec())
                .unwrap();
            store
                .describe(
                    writer,
                    namespace,
                    "a namespace for the test",
                    &[("fine".to_owned(), "it says so".to_owned())],
                )
                .unwrap();
            store
                .set_condition(writer, namespace, "fine", true, "")
                .unwrap();
        }
        // An intent it may run, one it may only read about, and one it
        // may do neither with.
        for intent in ["seen.Act.v1", "seen.Halt.v1", "hidden.Act.v1"] {
            store
                .claim_intent(
                    writer,
                    &[Collection::of(intent)],
                    Some(std::time::Duration::from_secs(60)),
                    &format!("description: an intent for the test\nresult: {intent}.state\n"),
                )
                .unwrap();
            store.ask(Key::of(intent, "1"), b"x: 1\n".to_vec()).unwrap();
        }
        // Two of its own, caused by what it can and can't see.
        for (id, source) in [
            ("from-seen", "seen.Thing.v1.state/a"),
            ("from-hidden", "hidden.Thing.v1.state/a"),
        ] {
            store
                .create(
                    writer,
                    Key::of("own.Thing.v1.state", id),
                    format!("x: 1\nsource: {source}\n").into_bytes(),
                )
                .unwrap();
        }
        // A secret waiting to be fetched, which it may not fetch.
        let secrets = Collection::of("seen.Phrase.v1");
        store
            .claim_secret_described(
                writer,
                std::slice::from_ref(&secrets),
                "description: a type for the test\n",
            )
            .unwrap();
        store
            .create(writer, Key::only("seen.Phrase.v1"), b"phrase: x\n".to_vec())
            .unwrap();
        let path = std::env::temp_dir().join(format!("store-{}-sees.sock", process::id()));
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let node = Node {
            owners: Some([("own".to_owned(), vec![me])].into_iter().collect()),
            permissions: Some(
                [(me, vec!["r:seen".to_owned(), "x:seen.Act".to_owned()])]
                    .into_iter()
                    .collect(),
            ),
            ..Node::default()
        };
        let served = Arc::clone(&store);
        thread::spawn(move || server::serve_with(served, listener, node));
        let mut client = Client::connect(&path).unwrap();
        let key =
            |namespace: &str| Key::new(namespace, &format!("{namespace}.Thing.v1.state"), "a");
        assert!(client.get(&key("own")).unwrap().is_some());
        assert!(client.get(&key("seen")).unwrap().is_some());
        assert!(client.get(&key("hidden")).unwrap().is_none());
        assert!(
            client
                .list(&Collection::of("hidden.Thing.v1.state"))
                .unwrap()
                .is_empty()
        );
        let types: Vec<String> = client
            .types(None)
            .unwrap()
            .into_iter()
            .map(|(collection, _, _)| collection.r#type)
            .collect();
        assert!(types.iter().all(|t| !t.starts_with("hidden.")), "{types:?}");
        assert!(types.iter().any(|t| t.starts_with("seen.")), "{types:?}");
        // A type it may only run, it sees: its name and its schema. One
        // it may only read about, its schema alone. What anyone asked of
        // either, it doesn't.
        for (intent, runs, described) in [
            ("seen.Act.v1", true, true),
            ("seen.Halt.v1", false, true),
            ("hidden.Act.v1", false, false),
        ] {
            let schema = format!("{intent}.schema");
            assert_eq!(types.iter().any(|t| t == intent), runs, "{types:?}");
            assert_eq!(types.contains(&schema), described, "{types:?}");
            let schema = client.get(&Key::only(&schema)).unwrap();
            assert_eq!(schema.is_some(), described, "{intent}");
            assert!(client.get(&Key::of(intent, "1")).unwrap().is_none());
            assert!(client.list(&Collection::of(intent)).unwrap().is_empty());
        }
        let schema = Key::only("hidden.Thing.v1.state.schema");
        assert!(client.get(&schema).unwrap().is_none());
        let namespaces: Vec<String> = client
            .conditions(None)
            .unwrap()
            .into_iter()
            .map(|condition| condition.namespace)
            .collect();
        assert_eq!(namespaces, ["own", "seen"]);
        // Nothing waits, to it: a secret is seen only with r naming its kind.
        assert!(client.list(&secrets).unwrap().is_empty());
        // A cause it can't see isn't named to it: its chain ends there.
        let mut spec = |id: &str| {
            let record = client
                .get(&Key::of("own.Thing.v1.state", id))
                .unwrap()
                .unwrap();
            String::from_utf8(record.spec).unwrap()
        };
        assert_eq!(spec("from-seen"), "x: 1\nsource: seen.Thing.v1.state/a\n");
        assert_eq!(spec("from-hidden"), "x: 1\n");
        let _ = fs::remove_file(path);
    }

    /// A program claims exactly the types its declaration names, their
    /// schemas, and, where it judges a namespace's config, that config;
    /// nothing else, not even another type in a namespace it writes in.
    #[test]
    fn a_program_claims_only_the_types_it_declares() {
        use std::os::unix::fs::MetadataExt;

        use crate::server::Node;

        let probe = std::env::temp_dir().join(format!("store-{}-me-types", process::id()));
        fs::write(&probe, b"").unwrap();
        let me = fs::metadata(&probe).unwrap().uid();
        let _ = fs::remove_file(&probe);
        if me == 0 {
            return; // Root claims anything.
        }
        let path = std::env::temp_dir().join(format!("store-{}-types.sock", process::id()));
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let typed = |namespace: &str, r#type: &str| (namespace.to_owned(), r#type.to_owned());
        let node = Node {
            owners: Some([("lab".to_owned(), vec![me])].into_iter().collect()),
            judges: [("lab".to_owned(), me)].into_iter().collect(),
            writers: Some(
                [
                    (typed("lab", "lab.Lamp.v1"), me),
                    (typed("lab", "lab.Lamp.v1.state"), me),
                    (typed("lab", &crate::configuration::verdict_type("lab")), me),
                    (typed("lab", "lab.Bulb.v1.state"), me + 1),
                    (typed("lab", "lab.Bulb.v1.telemetry"), me + 1),
                    (typed("lab", "lab.Measure.v1"), me + 1),
                ]
                .into_iter()
                .collect(),
            ),
            ..Node::default()
        };
        thread::spawn(move || server::serve_with(Arc::new(Store::new()), listener, node));
        let mut client = Client::connect(&path).unwrap();
        let claims = |client: &mut Client, r#type: &str| {
            client
                .claim_described(
                    &[Collection::new("lab", r#type)],
                    "description: a type for the test\n",
                )
                .is_ok()
        };
        assert!(claims(&mut client, "lab.Lamp.v1.state"));
        assert!(claims(&mut client, ""));
        // Both Lamp addresses are assigned. Neither spelling of an
        // unassigned observation is covered by the judge grant.
        assert!(!claims(&mut client, "lab.Socket.v1"));
        assert!(!claims(&mut client, "lab.Socket.v1.telemetry"));
        assert!(claims(&mut client, "lab.Lamp.v1"));
        assert!(claims(&mut client, "lab.Rule.v1.condition"));
        assert!(!claims(&mut client, "lab.Rule.v1.state"));
        let schema = "description: a setting\n";
        client
            .claim_intent(&[Collection::of("lab.Lamp.v1.configuration")], schema)
            .unwrap();
        // A judge cannot reserve another writer's type, even before that
        // program connects, or use a different claim class to take it.
        for ty in ["lab.Bulb.v1.telemetry", "lab.Measure.v1"] {
            assert!(!claims(&mut client, ty));
            assert!(
                client
                    .claim_intent(&[Collection::new("lab", ty)], schema)
                    .is_err()
            );
        }
        // A rejected batch grants no partial claim.
        let first = Collection::of("lab.Dimmer.v1");
        assert!(
            client
                .claim_intent(&[first.clone(), Collection::of("lab.Measure.v1")], schema)
                .is_err()
        );
        client.claim_intent(&[first], schema).unwrap();
        assert!(!claims(&mut client, "lab.Dimmer.v1.result"));
        assert!(!claims(&mut client, "lab.Proposal.v1.state"));
        assert!(!claims(&mut client, "lab.Expanded.v1.state"));
        assert!(!claims(&mut client, "lab.Proposal.v1"));
        assert!(!claims(&mut client, "lab.Expanded.v1"));
        assert!(
            client
                .claim_intent_described(
                    &[Collection::of("lab.Unknown.v1")],
                    std::time::Duration::from_secs(10),
                    schema
                )
                .is_err()
        );
        // Another's type in the same namespace, or one no one declares.
        assert!(!claims(&mut client, "lab.Bulb.v1.state"));
        assert!(!claims(&mut client, "lab.Socket.v1.state"));
        assert!(
            client
                .claim_described(
                    &[Collection::of("other.Thing.v1.state")],
                    "description: a type for the test\n"
                )
                .is_err()
        );
        let _ = fs::remove_file(path);
    }

    /// An agent reads only what its own signed lines and its asker's
    /// both allow: the rest, to it, isn't there; and an agent whose
    /// document isn't there reads nothing.
    #[test]
    fn an_agent_reads_only_within_its_own_lines() {
        let store = Arc::new(Store::new());
        let writer = store.writer();
        for namespace in ["seen", "hidden"] {
            let r#type = format!("{namespace}.Thing.v1.state");
            store
                .claim_described(
                    writer,
                    &[Collection::new(namespace, &r#type)],
                    "description: a type for the test\n",
                )
                .unwrap();
            store
                .create(
                    writer,
                    Key::new(namespace, &r#type, "a"),
                    b"x: 1\n".to_vec(),
                )
                .unwrap();
        }
        let agents = Collection::of("lab.Agent.v1");
        store
            .claim_intent(
                writer,
                std::slice::from_ref(&agents),
                None,
                "description: an agent for the test\n",
            )
            .unwrap();
        let agent = Key::of("lab.Agent.v1", "keeper");
        store
            .write_intents(
                std::slice::from_ref(&agents),
                &[(
                    agent.clone(),
                    b"name: keeper\npermissions:\n  - r:seen\n".to_vec(),
                )],
            )
            .unwrap();
        let path = std::env::temp_dir().join(format!("store-{}-agent.sock", process::id()));
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let served = Arc::clone(&store);
        thread::spawn(move || server::serve(served, listener));
        let mut client = Client::connect(&path).unwrap();
        let thing =
            |namespace: &str| Key::new(namespace, &format!("{namespace}.Thing.v1.state"), "a");
        client.read_for(&server::OnBehalf::Node, Some(&agent));
        assert!(client.get(&thing("seen")).unwrap().is_some());
        assert!(client.get(&thing("hidden")).unwrap().is_none());
        let mut stranger = Client::connect(&path).unwrap();
        stranger.read_for(
            &server::OnBehalf::Node,
            Some(&Key::of("lab.Agent.v1", "nobody")),
        );
        assert!(stranger.get(&thing("seen")).unwrap().is_none());
        let _ = fs::remove_file(path);
    }

    /// The count belongs to this reader and the same instant as the rows.
    /// A condition on another namespace cannot keep this opening pending.
    #[test]
    fn a_watch_counts_only_the_conditions_in_its_own_opening() {
        let store = Arc::new(Store::new());
        let writer = store.writer();
        for namespace in ["seen", "hidden"] {
            let ty = format!("{namespace}.Thing.v1.state");
            store
                .claim_described(
                    writer,
                    &[Collection::new(namespace, &ty)],
                    "description: test row\n",
                )
                .unwrap();
            store
                .describe(
                    writer,
                    namespace,
                    "test room",
                    &[("ready".into(), "ready now".into())],
                )
                .unwrap();
            store
                .set_condition(writer, namespace, "ready", true, "")
                .unwrap();
        }
        let agents = Collection::of("lab.Agent.v1");
        store
            .claim_intent(
                writer,
                std::slice::from_ref(&agents),
                None,
                "description: an agent for the test\n",
            )
            .unwrap();
        let agent = Key::of("lab.Agent.v1", "keeper");
        store
            .write_intents(
                &[agents],
                &[(
                    agent.clone(),
                    b"name: keeper\npermissions:\n  - r:seen\n".to_vec(),
                )],
            )
            .unwrap();
        let path = std::env::temp_dir().join(format!("store-{}-opening.sock", process::id()));
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let served = store.clone();
        thread::spawn(move || server::serve(served, listener));
        let mut client = Client::connect(&path).unwrap();
        client.read_for(&server::OnBehalf::Node, Some(&agent));
        client.set_timeout(Some(Duration::from_secs(5)));
        let mut watch = client.watch_all().unwrap();
        assert!(!watch.opening_complete());
        assert!(matches!(watch.next_event().unwrap(), Event::Snapshot(_)));
        assert!(!watch.opening_complete());
        assert_eq!(watch.pending_conditions(), Some(1));
        store
            .set_condition(writer, "seen", "ready", false, "changed after opening")
            .unwrap();
        assert!(
            matches!(watch.next_event().unwrap(),Event::Condition(c) if c.namespace=="seen" && c.status)
        );
        assert!(watch.opening_complete());
        assert!(
            matches!(watch.next_event().unwrap(),Event::Condition(c) if c.namespace=="seen" && !c.status)
        );
        assert!(watch.opening_complete());
        fs::remove_file(path).unwrap();
    }

    /// A config document is served as it was applied, byte for byte, by
    /// Get, List and Watch, to a reader that may not read what it names; a
    /// state record naming the same loses that link.
    #[test]
    fn a_config_document_is_served_as_applied_even_where_it_names_what_the_reader_cant_read() {
        let store = Arc::new(Store::new());
        let writer = store.writer();
        for namespace in ["lab", "hidden"] {
            let r#type = format!("{namespace}.Thing.v1.state");
            store
                .claim_described(
                    writer,
                    &[Collection::new(namespace, &r#type)],
                    "description: a type for the test\n",
                )
                .unwrap();
        }
        let hidden = "hidden.Thing.v1.state/a";
        store
            .create(
                writer,
                Key::of("hidden.Thing.v1.state", "a"),
                b"x: 1\n".to_vec(),
            )
            .unwrap();
        store
            .create(
                writer,
                Key::of("lab.Thing.v1.state", "a"),
                format!("x: 1\nsource: {hidden}\n").into_bytes(),
            )
            .unwrap();
        let documents = Collection::of("lab.Pointer.v1");
        let asks = Collection::of("lab.Ask.v1");
        let agents = Collection::of("lab.Agent.v1");
        for config in [&documents, &agents] {
            store
                .claim_intent(
                    writer,
                    std::slice::from_ref(config),
                    None,
                    "description: a config kind for the test\n",
                )
                .unwrap();
        }
        store
            .claim_intent(
                writer,
                std::slice::from_ref(&asks),
                Some(Duration::from_secs(3600)),
                "description: an ask for the test\nresult: lab.Ask.v1.state\n",
            )
            .unwrap();
        let pointer = format!("name: p\ntarget: {hidden}\nsource: {hidden}\n").into_bytes();
        let asked = format!("target: {hidden}\nsource: {hidden}\n").into_bytes();
        store
            .write_intents(
                std::slice::from_ref(&documents),
                &[(Key::of("lab.Pointer.v1", "p"), pointer.clone())],
            )
            .unwrap();
        store
            .ask(Key::of("lab.Ask.v1", "1"), asked.clone())
            .unwrap();
        let agent = Key::of("lab.Agent.v1", "keeper");
        store
            .write_intents(
                std::slice::from_ref(&agents),
                &[(
                    agent.clone(),
                    // An intent with a lifetime is read with x.
                    b"name: keeper\npermissions:\n  - r:lab\n  - x:lab\n".to_vec(),
                )],
            )
            .unwrap();
        let path = std::env::temp_dir().join(format!("store-{}-asapplied.sock", process::id()));
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let served = Arc::clone(&store);
        thread::spawn(move || server::serve(served, listener));
        let reader = || {
            let mut client = Client::connect(&path).unwrap();
            client.read_for(&server::OnBehalf::Node, Some(&agent));
            client
        };
        let mut client = reader();
        // It may not read what they name.
        assert!(
            client
                .get(&Key::of("hidden.Thing.v1.state", "a"))
                .unwrap()
                .is_none()
        );
        let pointer_key = Key::of("lab.Pointer.v1", "p");
        // An intent with a lifetime reads with x, which no read asks for:
        // only its owner and readers held to nothing see one, and the store
        // hides nothing from those. `unsourced` leaves it as applied all
        // the same (server.rs's own test).
        assert!(client.get(&Key::of("lab.Ask.v1", "1")).unwrap().is_none());
        // Get.
        assert_eq!(client.get(&pointer_key).unwrap().unwrap().spec, pointer);
        let state = client
            .get(&Key::of("lab.Thing.v1.state", "a"))
            .unwrap()
            .unwrap();
        assert_eq!(state.spec, b"x: 1\n");
        // Knowing a hidden address from the document cannot reveal a
        // page, a continuation or a count for that collection. The byte
        // count for a visible record measures only what survived masking.
        {
            let mut restricted = client.reader();
            let unseen = Collection::of("hidden.Thing.v1.state");
            let page = restricted.page(&unseen, None, 1).unwrap();
            assert!(page.rows.is_empty() && page.next.is_none());
            let catalog = restricted.catalog(None).unwrap();
            assert!(catalog.iter().all(|entry| entry.collection != unseen));
            let summary = catalog
                .iter()
                .find(|entry| entry.collection == state.key.collection())
                .unwrap();
            assert_eq!(summary.records, 1);
            assert_eq!(summary.bytes, Some(state.spec.len() as u64));
        }
        // List.
        let listed = client.list(&documents).unwrap();
        assert_eq!(listed[0].spec, pointer);
        // Watch.
        let mut watch = reader().watch(&documents).unwrap();
        match watch.next_event().unwrap() {
            Event::Snapshot(records) => assert_eq!(records[0].spec, pointer),
            other => panic!("{other:?}"),
        }
        // And a document written after the watch began.
        let later = format!("name: q\ntarget: {hidden}\nsource: {hidden}\n").into_bytes();
        store
            .write_intents(
                std::slice::from_ref(&documents),
                &[
                    (pointer_key.clone(), pointer.clone()),
                    (Key::of("lab.Pointer.v1", "q"), later.clone()),
                ],
            )
            .unwrap();
        loop {
            match watch.next_event().unwrap() {
                Event::Created(record) | Event::Updated(record) if record.key.id == "q" => {
                    assert_eq!(record.spec, later);
                    break;
                }
                Event::Created(_) | Event::Updated(_) | Event::Deleted(_) => {}
                other => panic!("{other:?}"),
            }
        }
        let _ = fs::remove_file(path);
    }

    /// A schema given with an unmarked or a secret claim over the socket
    /// is published after its class, as one with a plain claim is.
    #[test]
    fn an_unmarked_or_secret_claim_over_the_socket_keeps_its_schema() {
        let path = serve("described");
        let mut writer = Client::connect(&path).unwrap();
        let answers = Collection::of("fixture.Ask.v1.state");
        let phrases = Collection::of("fixture.Phrase.v1");
        writer
            .claim_unmarked_described(std::slice::from_ref(&answers), "description: an answer\n")
            .unwrap();
        writer
            .claim_secret_described(std::slice::from_ref(&phrases), "description: a phrase\n")
            .unwrap();
        let mut schema = |r#type: &str| {
            let key = Key::new("fixture", &format!("{type}.schema"), "default");
            String::from_utf8(writer.get(&key).unwrap().unwrap().spec).unwrap()
        };
        assert_eq!(
            schema("fixture.Ask.v1.state"),
            "class: state\nmark: no\ndescription: an answer\n"
        );
        assert_eq!(
            schema("fixture.Phrase.v1"),
            "class: secret\ndescription: a phrase\n"
        );
        let _ = fs::remove_file(path);
    }

    /// A store larger than one message carries: a watch's opening snapshot
    /// comes in parts, put back together as one; a listing comes in pages;
    /// the types are counted without their records; and a record over the
    /// bound is refused.
    #[test]
    fn a_large_store_is_read_in_parts_and_pages() {
        let path = serve("large");
        let blobs = Collection::of("fixture.Blob.v1.state");
        let mut writer = Client::connect(&path).unwrap();
        writer
            .claim_described(
                std::slice::from_ref(&blobs),
                "description: a type for the test\n",
            )
            .unwrap();
        for n in 0..6 {
            let key = Key::of("fixture.Blob.v1.state", &format!("{n}"));
            writer.create(key, vec![b'x'; 1 << 20]).unwrap();
        }
        // Six MiB: more than one part, one snapshot.
        let mut watch = Client::connect(&path).unwrap().watch(&blobs).unwrap();
        let Event::Snapshot(records) = watch.next_event().unwrap() else {
            panic!("the watch didn't open with its snapshot");
        };
        assert_eq!(records.len(), 6);
        // Pages of two, by ID, then the rest by bytes.
        let mut reader = Client::connect(&path).unwrap();
        let (page, next) = reader.list_page(&blobs, None, 2).unwrap();
        assert_eq!(page.len(), 2);
        let (rest, _) = reader.list_page(&blobs, next.as_deref(), 0).unwrap();
        assert!(!rest.is_empty() && rest.len() <= 4);
        assert_eq!(reader.list(&blobs).unwrap().len(), 6);
        // Counted, without the records.
        let types = reader.types(Some("fixture")).unwrap();
        assert!(types.contains(&(blobs.clone(), 6, 6 << 20)), "{types:?}");
        // One record past the bound: refused.
        let key = Key::of("fixture.Blob.v1.state", "huge");
        assert!(writer.create(key, vec![b'x'; crate::PAGE + 1]).is_err());
    }

    /// The agent reads the node as every reader does: a sensitive value of
    /// the inference plugin's own type is masked even on the plugin's own
    /// connection, which the agent's reads share; only the explicit
    /// sensitive read, on a client holding a claim in the namespace, gives
    /// it as it is, and nobody else's.
    #[test]
    fn a_sensitive_value_is_masked_for_every_reader_but_its_owner_asking() {
        let path = serve("sensitive");
        let tokens = Collection::of("inference.Token.v1.state");
        let mut plugin = Client::connect(&path).unwrap();
        plugin
            .claim_described(
                std::slice::from_ref(&tokens),
                "description: a token a model is fetched with\nfields:\n  - name: name\n    type: text\n    description: what it is for\n  - name: token\n    type: text\n    sensitive: true\n    description: the token\n",
            )
            .unwrap();
        let key = Key::of("inference.Token.v1.state", "hub");
        plugin
            .create(key.clone(), b"name: hub\ntoken: hunter2\n".to_vec())
            .unwrap();
        let masked = format!("name: hub\ntoken: {}\n", crate::sensitive::MASK);

        // The owner's plain reads: masked, get, list and watch alike.
        let spec = |record: Option<Record>| String::from_utf8(record.unwrap().spec).unwrap();
        assert_eq!(spec(plugin.get(&key).unwrap()), masked);
        assert_eq!(
            String::from_utf8(plugin.list(&tokens).unwrap().remove(0).spec).unwrap(),
            masked
        );
        let mut watch = Client::connect(&path).unwrap().watch(&tokens).unwrap();
        match watch.next_event().unwrap() {
            Event::Snapshot(records) => {
                assert_eq!(String::from_utf8(records[0].spec.clone()).unwrap(), masked);
            }
            other => panic!("{other:?}"),
        }
        // A watch of the whole store too, as the history reads it for a
        // known-good mark's observed blob.
        let mut whole = Client::connect(&path).unwrap().watch_all().unwrap();
        match whole.next_event().unwrap() {
            Event::Snapshot(records) => {
                let token = records.iter().find(|r| r.key == key).unwrap();
                assert_eq!(String::from_utf8(token.spec.clone()).unwrap(), masked);
            }
            other => panic!("{other:?}"),
        }
        // Its explicit read: as it is.
        assert_eq!(
            spec(plugin.get_sensitive(&key).unwrap()),
            "name: hub\ntoken: hunter2\n"
        );
        // Another program, though it opens a writer: masked.
        let mut other = Client::connect(&path).unwrap();
        other
            .claim_described(
                &[Collection::of("network.Link.v1.state")],
                "description: a type for the test\n",
            )
            .unwrap();
        assert_eq!(spec(other.get_sensitive(&key).unwrap()), masked);
        fs::remove_file(path).unwrap();
    }

    /// An intent's records stay past the program that claimed their kind,
    /// and so does its schema: a sensitive value in them is still masked
    /// for every reader, by get, list and watch, while that program is
    /// gone.
    #[test]
    fn an_intents_sensitive_value_stays_masked_while_its_owner_is_gone() {
        let store = Arc::new(Store::new());
        let tokens = Collection::of("inference.Token.v1");
        let owner = store.writer();
        store
            .claim_intent(
                owner,
                std::slice::from_ref(&tokens),
                None,
                "description: a token a model is fetched with\nfields:\n  - name: token\n    type: text\n    sensitive: true\n    description: the token\n",
            )
            .unwrap();
        let key = Key::of("inference.Token.v1", "hub");
        store
            .write_intents(
                std::slice::from_ref(&tokens),
                &[(key.clone(), b"name: hub\ntoken: hunter2\n".to_vec())],
            )
            .unwrap();
        store.release(owner);

        let path = std::env::temp_dir().join(format!("store-{}-gone.sock", process::id()));
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let served = Arc::clone(&store);
        thread::spawn(move || server::serve(served, listener));
        let masked = format!("name: hub\ntoken: {}\n", crate::sensitive::MASK);
        let mut reader = Client::connect(&path).unwrap();
        let record = reader.get(&key).unwrap().expect("the intent stays");
        assert_eq!(String::from_utf8(record.spec).unwrap(), masked);
        assert_eq!(
            String::from_utf8(reader.list(&tokens).unwrap().remove(0).spec).unwrap(),
            masked
        );
        let mut watch = Client::connect(&path).unwrap().watch(&tokens).unwrap();
        match watch.next_event().unwrap() {
            Event::Snapshot(records) => {
                assert_eq!(String::from_utf8(records[0].spec.clone()).unwrap(), masked);
            }
            other => panic!("{other:?}"),
        }
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn calls_work_over_the_socket() {
        let path = serve("calls");
        let mut client = Client::connect(&path).unwrap();
        client
            .claim_described(&[interfaces()], "description: a type for the test\n")
            .unwrap();

        let v1 = client.create(eth("eth0"), b"up".to_vec()).unwrap();
        assert_eq!(client.get(&eth("eth0")).unwrap(), Some(v1.clone()));
        assert_eq!(
            client.list(&interfaces()).unwrap(),
            std::slice::from_ref(&v1)
        );

        let v2 = client.update(&eth("eth0"), 1, b"down".to_vec()).unwrap();
        assert_eq!(v2.version, 2);
        assert!(matches!(
            client.update(&eth("eth0"), 1, vec![]),
            Err(client::Error::Store(Error::Conflict { current: 2, .. }))
        ));
        assert!(matches!(
            client.create(eth("eth0"), vec![]),
            Err(client::Error::Store(Error::Exists(_)))
        ));

        client.delete(&eth("eth0"), 2).unwrap();
        assert_eq!(client.get(&eth("eth0")).unwrap(), None);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn watch_over_the_socket_sees_another_clients_writes() {
        let path = serve("watch");
        let mut writer = Client::connect(&path).unwrap();
        writer
            .claim_described(&[interfaces()], "description: a type for the test\n")
            .unwrap();
        let eth0 = writer.create(eth("eth0"), b"up".to_vec()).unwrap();

        let mut watch = Client::connect(&path)
            .unwrap()
            .watch(&interfaces())
            .unwrap();
        assert_eq!(
            watch.next_event().unwrap(),
            Event::Snapshot(vec![eth0.clone()])
        );

        let eth0 = writer
            .update(&eth("eth0"), eth0.version, b"down".to_vec())
            .unwrap();
        assert_eq!(watch.next_event().unwrap(), Event::Updated(eth0.clone()));
        writer.delete(&eth("eth0"), eth0.version).unwrap();
        assert_eq!(watch.next_event().unwrap(), Event::Deleted(eth0));
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn claim_lasts_until_its_client_goes() {
        let path = serve("claims");
        let mut first = Client::connect(&path).unwrap();
        first
            .claim_described(&[interfaces()], "description: a type for the test\n")
            .unwrap();

        let mut second = Client::connect(&path).unwrap();
        assert!(matches!(
            second.claim_described(&[interfaces()], "description: a type for the test\n"),
            Err(client::Error::Store(Error::Claimed(_)))
        ));
        assert!(matches!(
            second.create(eth("eth0"), vec![]),
            Err(client::Error::Store(Error::Unclaimed(_)))
        ));

        // The server releases the claim once it sees the connection close.
        drop(first);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while second
            .claim_described(&[interfaces()], "description: a type for the test\n")
            .is_err()
        {
            assert!(
                std::time::Instant::now() < deadline,
                "the claim was never released"
            );
            thread::sleep(Duration::from_millis(5));
        }
        assert!(second.create(eth("eth0"), vec![]).is_ok());
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn a_cleanup_label_is_not_a_credential_or_a_revision() {
        let path = serve("cleanup-owner");
        let mut writer = Client::connect(&path).unwrap();
        writer
            .claim_described(&[interfaces()], "description: test\n")
            .unwrap();
        let mut holder = Client::connect(&path).unwrap();
        let mut other = Client::connect(&path).unwrap();
        let key = eth("eth0");
        writer.create(key.clone(), vec![]).unwrap();
        let initial = writer.get(&key).unwrap().unwrap();
        holder.hold_at(&initial, "mirror").unwrap();
        let held = writer.get(&key).unwrap().unwrap();
        writer.delete(&key, held.version).unwrap();
        let frozen = writer.get(&key).unwrap().unwrap();
        assert!(other.finish_at(&frozen, "mirror").is_err());
        assert!(holder.finish_at(&held, "mirror").is_err());
        assert_eq!(writer.get(&key).unwrap(), Some(frozen.clone()));
        holder.finish_at(&frozen, "mirror").unwrap();
        writer.create(key.clone(), vec![]).unwrap();
        let next = writer.get(&key).unwrap().unwrap();
        assert!(next.version > frozen.version);
        assert!(holder.finish_at(&frozen, "mirror").is_err());
        assert_eq!(writer.get(&key).unwrap(), Some(next));
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn finalizers_work_over_the_socket() {
        let path = serve("finalizers");
        let mut writer = Client::connect(&path).unwrap();
        writer
            .claim_described(&[interfaces()], "description: a type for the test\n")
            .unwrap();
        let mut holder = Client::connect(&path).unwrap();

        writer.create(eth("eth0"), vec![]).unwrap();
        holder.add_finalizer(&eth("eth0"), "mirror").unwrap();
        let held = writer.get(&eth("eth0")).unwrap().unwrap();
        writer.delete(&eth("eth0"), held.version).unwrap();

        let deleting = writer.get(&eth("eth0")).unwrap().unwrap();
        assert_eq!(deleting.phase, Phase::Deleting);
        assert_eq!(deleting.finalizers, ["mirror"]);

        holder.remove_finalizer(&eth("eth0"), "mirror").unwrap();
        assert_eq!(writer.get(&eth("eth0")).unwrap(), None);
        fs::remove_file(path).unwrap();
    }

    /// A store over TCP that pings each connection every 200 ms and drops
    /// one that doesn't answer within 200 ms, as `tls::server` does with
    /// its 30 s and 20 s: its address, and how many connections it took.
    fn pinging() -> (String, Arc<std::sync::atomic::AtomicUsize>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let taken = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = Arc::clone(&taken);
        let ping = (Duration::from_millis(200), Duration::from_millis(200));
        thread::spawn(move || {
            server::serve_pinging(Arc::new(Store::new()), listener, ping, counted)
        });
        (address, taken)
    }

    /// Longer than a ping and its answer, several times over.
    const QUIET: Duration = Duration::from_millis(1500);

    /// A client across the network that says nothing for longer than the
    /// server waits for an answer to its ping is still there: its next
    /// call goes over the same connection.
    #[test]
    fn a_quiet_client_keeps_its_connection() {
        let (address, taken) = pinging();
        let mut client = Client::connect_tcp(&address, Some(Duration::from_secs(5))).unwrap();
        assert_eq!(client.get(&eth("eth0")).unwrap(), None);
        thread::sleep(QUIET);
        assert_eq!(client.get(&eth("eth0")).unwrap(), None);
        assert_eq!(taken.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    /// A stream left unread for as long still brings its next event.
    #[test]
    fn a_stream_left_unread_still_brings_its_next_event() {
        let (address, _) = pinging();
        let timeout = Some(Duration::from_secs(5));
        let mut watching = Client::connect_tcp(&address, timeout)
            .unwrap()
            .watch(&interfaces())
            .unwrap();
        assert!(matches!(watching.next_event().unwrap(), Event::Snapshot(_)));
        thread::sleep(QUIET);
        let mut writer = Client::connect_tcp(&address, timeout).unwrap();
        writer
            .claim_described(&[interfaces()], "description: a type for the test\n")
            .unwrap();
        writer.create(eth("eth0"), vec![]).unwrap();
        assert!(matches!(watching.next_event().unwrap(), Event::Created(_)));
    }

    /// A peer that never answers a ping is still dropped, within the
    /// ping and its answer: here, one that opens HTTP/2 and then says
    /// nothing at all.
    #[test]
    fn a_peer_that_never_answers_is_dropped() {
        use std::io::{Read, Write};
        let (address, _) = pinging();
        let mut peer = std::net::TcpStream::connect(&address).unwrap();
        // HTTP/2's preface and an empty SETTINGS frame, then silence.
        peer.write_all(b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n\0\0\0\x04\0\0\0\0\0")
            .unwrap();
        peer.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let start = std::time::Instant::now();
        let mut buffer = [0; 1024];
        // What the server sends (its settings, its pings), unanswered, until
        // it closes the connection.
        while peer.read(&mut buffer).unwrap() > 0 {}
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "{:?}",
            start.elapsed()
        );
    }

    /// A client waits for a server that isn't up yet, as for a booting
    /// node, until its timeout, rather than failing at once.
    #[test]
    fn a_client_waits_for_the_server_until_its_timeout() {
        // A port nothing listens on: every connection is refused.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let start = std::time::Instant::now();
        let waited = Client::connect_tcp(
            &format!("127.0.0.1:{port}"),
            Some(Duration::from_millis(500)),
        );
        assert!(matches!(waited, Err(ref err) if err.kind() == std::io::ErrorKind::TimedOut));
        assert!(start.elapsed() >= Duration::from_millis(500));
    }

    #[test]
    fn logs_are_read_and_followed_over_the_socket() {
        use crate::server::Node;

        let dir = std::env::temp_dir().join(format!("store-{}-logs", process::id()));
        let _ = fs::remove_dir_all(&dir);
        let mut network = journal::Writer::new(&dir, "network");
        let mut time = journal::Writer::new(&dir, "time");
        network
            .write(Duration::from_micros(1), journal::Stream::Out, "eth0 up")
            .unwrap();
        time.write(Duration::from_micros(2), journal::Stream::Err, "no server")
            .unwrap();

        let path = std::env::temp_dir().join(format!("store-{}-logs.sock", process::id()));
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let node = Node {
            logs: Some(dir.clone()),
            ..Node::default()
        };
        thread::spawn(move || server::serve_with(Arc::new(Store::new()), listener, node));

        // Every program's, merged by time; then the last one alone.
        let mut client = Client::connect(&path).unwrap();
        let all = client.logs(None, 0).unwrap();
        let texts: Vec<&str> = all.iter().map(|record| record.text.as_str()).collect();
        assert_eq!(texts, ["eth0 up", "no server"]);
        assert_eq!(client.logs(None, 1).unwrap()[0].program, "time");

        // A follow sends what's kept, then each new line.
        let mut follow = Client::connect(&path)
            .unwrap()
            .follow_logs(Some("network"), 0)
            .unwrap();
        assert_eq!(follow.next_entry().unwrap().unwrap().text, "eth0 up");
        network
            .write(Duration::from_micros(3), journal::Stream::Out, "eth0 down")
            .unwrap();
        assert_eq!(follow.next_entry().unwrap().unwrap().text, "eth0 down");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn watch_all_works_over_the_socket() {
        let path = serve("watch-all");
        let mut writer = Client::connect(&path).unwrap();
        writer
            .claim_described(&[interfaces()], "description: a type for the test\n")
            .unwrap();
        let eth0 = writer.create(eth("eth0"), vec![]).unwrap();

        let mut watch = Client::connect(&path).unwrap().watch_all().unwrap();
        assert_eq!(
            plain(watch.next_event().unwrap()),
            Event::Snapshot(vec![eth0])
        );
        let eth1 = writer.create(eth("eth1"), vec![]).unwrap();
        assert_eq!(watch.next_event().unwrap(), Event::Created(eth1));
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn only_a_namespaces_declared_owner_claims_in_it() {
        use std::os::unix::fs::MetadataExt;

        use crate::server::Node;

        // This test's own user, as the server sees it: whoever made this
        // file.
        let probe = std::env::temp_dir().join(format!("store-{}-me", process::id()));
        fs::write(&probe, b"").unwrap();
        let user = fs::metadata(&probe).unwrap().uid();
        let _ = fs::remove_file(&probe);
        if user == 0 {
            return; // Root may claim anything.
        }
        let path = std::env::temp_dir().join(format!("store-{}-owners.sock", process::id()));
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let owners = [
            ("mine".to_owned(), vec![user]),
            ("theirs".to_owned(), vec![user + 1]),
        ];
        let node = Node {
            owners: Some(owners.into_iter().collect()),
            ..Node::default()
        };
        thread::spawn(move || server::serve_with(Arc::new(Store::new()), listener, node));
        let mut client = Client::connect(&path).unwrap();
        client
            .claim_described(
                &[Collection::of("mine.Thing.v1")],
                "description: a type for the test\n",
            )
            .unwrap();
        for namespace in ["theirs", "nobody's"] {
            let refused = client
                .claim_described(
                    &[Collection::new(namespace, "x.Thing.v1")],
                    "description: a type for the test\n",
                )
                .unwrap_err()
                .to_string();
            assert!(refused.contains("may not claim"), "{namespace}: {refused}");
        }
    }

    /// Keep the real client, socket and server. Only the intake decides
    /// which answers arrive and when the caller gets to see them.
    fn serve_intake(name: &str, intake: impl server::Intake + 'static) -> PathBuf {
        let path = std::env::temp_dir().join(format!("store-{}-{name}.sock", process::id()));
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        thread::spawn(move || {
            server::serve_with_intake(Arc::new(Store::new()), listener, Some(Arc::new(intake)))
        });
        path
    }

    #[test]
    fn submission_preserves_the_signed_text_and_all_document_verdicts() {
        use protocol::client::submission::{Decision, Failure};
        use std::{collections::VecDeque, sync::Mutex};

        const DOCUMENTS: &str = concat!(
            "api:\n  namespace: garden\n  kind: Bed\n  version: v1\n  facet: configuration\n",
            "spec:\n  name: north\n---\n# Keep this comment in the signed text.\n",
            "api:\n  namespace: garden\n  kind: Bed\n  version: v1\n  facet: configuration\n",
            "spec:\n  name: south\n",
        );
        struct Batches(Mutex<VecDeque<(bool, Vec<Verdict>)>>);
        const BASE: &str = concat!(
            "api:\n  namespace: garden\n  kind: Bed\n  version: v1\n  facet: configuration\n",
            "spec:\n  name: east\n",
        );
        impl server::Intake for Batches {
            fn apply(
                &self,
                text: &str,
                base: Option<&server::Base>,
                caller: &server::Caller,
            ) -> (bool, Vec<Verdict>) {
                let reply = self.0.lock().unwrap().pop_front().unwrap();
                assert_eq!(text, DOCUMENTS);
                let base = base.unwrap();
                assert_eq!(base.namespace.as_deref(), Some("garden"));
                assert_eq!(base.parent, crate::parent(BASE));
                let signed = caller.signed.as_ref().unwrap();
                assert_eq!(signed.signer, "test signer");
                assert_eq!(
                    signed.signature,
                    format!("parent garden {}\n{DOCUMENTS}", base.parent).as_bytes()
                );
                reply
            }

            fn config(&self, scope: server::EditScope<'_>) -> String {
                assert_eq!(scope.namespace(), Some("garden"));
                BASE.to_owned()
            }
        }

        // The owner judges the whole garden, including the existing
        // east bed. Preserve even the verdict that has no submitted row.
        let accepted: Vec<_> = ["east", "north", "south"]
            .map(|name| Verdict {
                document: format!("garden.Bed.v1.configuration/{name}"),
                rejection: None,
            })
            .into();
        let mut refused = accepted.clone();
        refused[2].rejection = Some("the south bed is occupied".into());
        let replies = [(false, refused.clone()), (true, accepted.clone())];
        let path = serve_intake("batches", Batches(Mutex::new(replies.into())));
        let mut client = Client::connect(&path).unwrap();
        client.set_timeout(Some(Duration::from_secs(5)));

        // Invalid metadata stops the call before the intake can see it.
        client.set_permissions(&["w\n"]);
        assert!(matches!(client.submit(DOCUMENTS), Err(Failure::NotSent(_))));

        // Echo the bytes to check exactly what the signer received. A
        // single refusal prevents the entire change from taking effect.
        client.set_permissions(&["w"]);
        client.sign_with(<[u8]>::to_vec, "test signer");
        assert_eq!(
            client.submit(DOCUMENTS).unwrap(),
            Decision::Refused(refused)
        );
        assert_eq!(
            client.submit(DOCUMENTS).unwrap(),
            Decision::Accepted(accepted)
        );
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn losing_the_reply_after_a_write_leaves_the_decision_unknown() {
        use protocol::client::submission::Failure;
        use std::{
            io::ErrorKind,
            sync::{Mutex, mpsc},
        };

        struct Delayed {
            writes: Mutex<String>,
            release: Mutex<mpsc::Receiver<()>>,
        }
        impl server::Intake for Delayed {
            fn apply(
                &self,
                text: &str,
                _: Option<&server::Base>,
                _: &server::Caller,
            ) -> (bool, Vec<Verdict>) {
                // Make each write visible immediately. Hold the reply
                // until the client has given up waiting for it.
                self.writes.lock().unwrap().push_str(text);
                self.release
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(15))
                    .unwrap();
                (true, Vec::new())
            }

            fn config(&self, _: server::EditScope<'_>) -> String {
                self.writes.lock().unwrap().clone()
            }
        }

        let (release, wait) = mpsc::channel();
        let path = serve_intake(
            "delayed",
            Delayed {
                writes: Mutex::new(String::new()),
                release: Mutex::new(wait),
            },
        );
        let mut client = Client::connect(&path).unwrap();
        client.set_timeout(Some(Duration::from_secs(5)));
        assert_eq!(client.config(None).unwrap(), "");
        client.set_timeout(Some(Duration::from_secs(1)));
        let text = concat!(
            "api:\n  namespace: garden\n  kind: Bed\n  version: v1\n  facet: configuration\n",
            "spec:\n  name: north\n",
        );
        let answer = client.submit(text);
        assert!(matches!(
            answer,
            Err(Failure::Unknown(client::Error::Io(err))) if err.kind() == ErrorKind::TimedOut
        ));

        // An independent reader finds exactly one write. Replaying a
        // timed-out submission would have performed it twice.
        let mut reader = Client::connect(&path).unwrap();
        reader.set_timeout(Some(Duration::from_secs(5)));
        assert_eq!(reader.config(None).unwrap(), text);
        release.send(()).unwrap();
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn power_requests_send_the_declared_action_to_the_intake() {
        use crate::server::{Base, Caller, Intake, Node};

        struct Capture(std::sync::mpsc::Sender<String>);
        impl Intake for Capture {
            fn apply(&self, text: &str, _: Option<&Base>, _: &Caller) -> (bool, Vec<Verdict>) {
                self.0.send(text.to_owned()).unwrap();
                (true, Vec::new())
            }
            fn config(&self, _: server::EditScope<'_>) -> String {
                String::new()
            }
        }

        let (send, receive) = std::sync::mpsc::channel();
        let path = std::env::temp_dir().join(format!("store-{}-power.sock", process::id()));
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let node = Node {
            intake: Some(Arc::new(Capture(send))),
            ..Node::default()
        };
        thread::spawn(move || server::serve_with(Arc::new(Store::new()), listener, node));
        let mut client = Client::connect(&path).unwrap();
        client.reboot().unwrap();
        client.shutdown().unwrap();
        for kind in ["Reboot", "Shutdown"] {
            assert_eq!(
                receive.try_recv().unwrap(),
                format!(
                    "api:\n  namespace: node\n  kind: {kind}\n  version: v1\n  facet: action\nspec:\n"
                )
            );
        }
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn a_program_on_the_node_may_do_what_it_declares() {
        use std::{os::unix::fs::MetadataExt, sync::Mutex};

        use crate::{
            Verdict,
            server::{Base, Caller, Intake, Node},
        };

        /// Keeps the permissions each apply came with.
        struct Seen(Arc<Mutex<Vec<Option<Vec<String>>>>>);
        impl Intake for Seen {
            fn apply(&self, _: &str, _: Option<&Base>, caller: &Caller) -> (bool, Vec<Verdict>) {
                self.0.lock().unwrap().push(caller.permissions.clone());
                (true, vec![])
            }
            fn config(&self, _: server::EditScope<'_>) -> String {
                String::new()
            }
        }

        let probe = std::env::temp_dir().join(format!("store-{}-me-declared", process::id()));
        fs::write(&probe, b"").unwrap();
        let user = fs::metadata(&probe).unwrap().uid();
        let _ = fs::remove_file(&probe);
        if user == 0 {
            return; // Root may do everything.
        }
        let seen = Arc::new(Mutex::new(Vec::new()));
        for (n, (declared, said, expected)) in [
            // What it declares.
            (
                vec![(user, vec!["w".to_owned()])],
                None,
                vec!["w".to_owned()],
            ),
            // What it says it holds narrows that, and never widens it.
            (
                vec![(user, vec!["w".to_owned()])],
                Some(&["w", "x:node.Reboot"][..]),
                vec!["w".to_owned()],
            ),
            (
                vec![(user, vec!["rw:network".to_owned()])],
                Some(&["w:network.Link", "w"][..]),
                vec!["w:network.Link".to_owned()],
            ),
            (vec![(user, vec!["w".to_owned()])], Some(&["r"][..]), vec![]),
            (
                vec![(user + 1, vec!["x:node.Reboot".to_owned()])],
                Some(&["x:node.Reboot"][..]),
                vec![],
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let path =
                std::env::temp_dir().join(format!("store-{}-declared-{n}.sock", process::id(),));
            let _ = fs::remove_file(&path);
            let listener = UnixListener::bind(&path).unwrap();
            let node = Node {
                intake: Some(Arc::new(Seen(Arc::clone(&seen)))),
                permissions: Some(declared.into_iter().collect()),
                ..Node::default()
            };
            thread::spawn(move || server::serve_with(Arc::new(Store::new()), listener, node));
            let mut client = Client::connect(&path).unwrap();
            if let Some(said) = said {
                client.set_permissions(said);
            }
            client.apply("").unwrap();
            assert_eq!(seen.lock().unwrap().pop(), Some(Some(expected)));
            let _ = fs::remove_file(path);
        }
    }

    #[test]
    fn a_delegate_acts_only_for_whom_a_grant_or_an_intent_vouches() {
        use std::{os::unix::fs::MetadataExt, sync::Mutex};

        use crate::{
            Verdict,
            server::{Base, Caller, Intake, Node},
        };

        type Seen = Arc<Mutex<Vec<(Option<Vec<String>>, String, bool)>>>;
        struct Keep(Seen);
        impl Intake for Keep {
            fn apply(&self, _: &str, _: Option<&Base>, caller: &Caller) -> (bool, Vec<Verdict>) {
                self.0.lock().unwrap().push((
                    caller.permissions.clone(),
                    caller.requester.clone(),
                    caller.on_behalf,
                ));
                (true, vec![])
            }
            fn config(&self, _: server::EditScope<'_>) -> String {
                String::new()
            }
        }

        let probe = std::env::temp_dir().join(format!("store-{}-me-delegate", process::id()));
        fs::write(&probe, b"").unwrap();
        let user = fs::metadata(&probe).unwrap().uid();
        let _ = fs::remove_file(&probe);
        if user == 0 {
            return;
        }
        use crate::server::OnBehalf;

        // What vouches: apid's grant for a call, and an ask the intake wrote.
        let store = Arc::new(Store::new());
        let w = store.writer();
        store
            .claim_described(
                w,
                &[Collection::of(server::GRANT)],
                "description: a type for the test\n",
            )
            .unwrap();
        store
            .create(
                w,
                Key::of(server::GRANT, "g1"),
                b"requester: admin\npermissions: power\n".to_vec(),
            )
            .unwrap();
        let ask = Key::of("inference.Ask.v1", "1.1");
        store
            .claim_intent(
                w,
                &[ask.collection()],
                Some(Duration::from_secs(300)),
                "description: an ask for the test\nresult: inference.Ask.v1.state\n",
            )
            .unwrap();
        store
            .ask(
                ask.clone(),
                b"agent: helper\nrequester: alice\npermissions:\n- generate\n".to_vec(),
            )
            .unwrap();
        // Its answer, under way: the ask vouches only while it is.
        let answer = Key::of("inference.Ask.v1.state", "1.1");
        store
            .claim_described(
                w,
                &[answer.collection()],
                "description: a type for the test\n",
            )
            .unwrap();
        let running = store
            .create(w, answer.clone(), b"phase: running\n".to_vec())
            .unwrap();
        // Another namespace's intent with a lifetime, an admin's reboot,
        // which isn't the delegate's to name.
        let reboot = Key::of("node.Reboot.v1.action", "1.2");
        store
            .claim_intent(
                w,
                &[reboot.collection()],
                Some(Duration::from_secs(3600)),
                "description: restarts the node\nresult: node.Reboot.v1.result\n",
            )
            .unwrap();
        store
            .ask(
                reboot.clone(),
                b"requester: admin\npermissions: all\n".to_vec(),
            )
            .unwrap();
        let reboot_answer = Key::of("node.Reboot.v1.result", "1.2");
        store
            .claim_described(
                w,
                &[reboot_answer.collection()],
                "description: a type for the test\n",
            )
            .unwrap();
        store
            .create(w, reboot_answer, b"phase: running\n".to_vec())
            .unwrap();

        let seen: Seen = Arc::default();
        let serve = |delegates: Vec<u32>, tag: &str| {
            let path =
                std::env::temp_dir().join(format!("store-{}-delegate-{tag}.sock", process::id()));
            let _ = fs::remove_file(&path);
            let listener = UnixListener::bind(&path).unwrap();
            let node = Node {
                intake: Some(Arc::new(Keep(Arc::clone(&seen)))),
                permissions: Some([(user, vec!["probe".to_owned()])].into_iter().collect()),
                delegates: Some(delegates.into_iter().collect()),
                owners: Some([("inference".to_owned(), vec![user])].into_iter().collect()),
                ..Node::default()
            };
            let store = Arc::clone(&store);
            thread::spawn(move || server::serve_with(store, listener, node));
            Client::connect(&path).unwrap()
        };

        let mut delegate = serve(vec![user], "yes");
        delegate
            .apply_for("", &OnBehalf::Grant("g1".to_owned()))
            .unwrap();
        let (permissions, requester, on_behalf) = seen.lock().unwrap().pop().unwrap();
        assert_eq!(permissions, Some(vec!["power".to_owned()]));
        assert!(requester.starts_with("admin, through user"), "{requester}");
        assert!(on_behalf);
        delegate
            .apply_for("", &OnBehalf::Intent(ask.clone()))
            .unwrap();
        let (permissions, requester, _) = seen.lock().unwrap().pop().unwrap();
        assert_eq!(permissions, Some(vec!["generate".to_owned()]));
        assert!(requester.starts_with("alice, through user"), "{requester}");
        // Another's intent, an admin's reboot still under way, vouches for
        // no delegate.
        let theirs = delegate
            .apply_for("", &OnBehalf::Intent(reboot))
            .unwrap_err()
            .to_string();
        assert!(theirs.contains("its own intents"), "{theirs}");
        // Once the ask is answered, it vouches for no one.
        store
            .update(w, &answer, running.version, b"phase: done\n".to_vec())
            .unwrap();
        let answered = delegate
            .apply_for("", &OnBehalf::Intent(ask.clone()))
            .unwrap_err()
            .to_string();
        assert!(answered.contains("is answered"), "{answered}");
        store
            .update(
                w,
                &answer,
                running.version + 1,
                b"phase: running\n".to_vec(),
            )
            .unwrap();
        assert!(delegate.apply_for("", &OnBehalf::Intent(ask)).is_err());
        assert!(seen.lock().unwrap().is_empty());
        // For the node's own: its own declared permissions, never more.
        delegate.apply_for("", &OnBehalf::Node).unwrap();
        assert_eq!(
            seen.lock().unwrap().pop().unwrap().0,
            Some(vec!["probe".to_owned()])
        );
        // A grant nobody wrote, or something that isn't an intent with a
        // lifetime, vouches for no one.
        let unknown = delegate
            .apply_for("", &OnBehalf::Grant("g2".to_owned()))
            .unwrap_err()
            .to_string();
        assert!(unknown.contains("no call through the API"), "{unknown}");
        let grant = Key::of(server::GRANT, "g1");
        let forged = delegate
            .apply_for("", &OnBehalf::Intent(grant))
            .unwrap_err()
            .to_string();
        assert!(
            forged.contains("only an intent with a lifetime"),
            "{forged}"
        );

        let mut other = serve(vec![], "no");
        let refused = other
            .apply_for("", &OnBehalf::Node)
            .unwrap_err()
            .to_string();
        assert!(refused.contains("delegate=yes"), "{refused}");
    }

    /// A delegate acts for a config document of its own namespace with `x`
    /// on exactly the intents the document's fields marked `grants` name,
    /// as the history's requester the document's address; anything else
    /// is refused in plain words.
    #[test]
    fn a_delegate_acts_for_a_document_only_as_its_grants_name() {
        use std::{os::unix::fs::MetadataExt, sync::Mutex};

        use crate::{
            Verdict,
            server::{Base, Caller, Intake, Node, OnBehalf},
        };

        type Seen = Arc<Mutex<Vec<(Option<Vec<String>>, String, Option<Vec<String>>)>>>;
        struct Keep(Seen);
        impl Intake for Keep {
            fn apply(&self, _: &str, _: Option<&Base>, caller: &Caller) -> (bool, Vec<Verdict>) {
                self.0.lock().unwrap().push((
                    caller.permissions.clone(),
                    caller.requester.clone(),
                    caller.only.clone(),
                ));
                (true, vec![])
            }
            fn config(&self, _: server::EditScope<'_>) -> String {
                String::new()
            }
        }

        let probe = std::env::temp_dir().join(format!("store-{}-me-document", process::id()));
        fs::write(&probe, b"").unwrap();
        let user = fs::metadata(&probe).unwrap().uid();
        let _ = fs::remove_file(&probe);
        if user == 0 {
            eprintln!(
                "skipped: run as root, which may act for any document, so no refusal can be shown"
            );
            return;
        }

        let store = Arc::new(Store::new());
        let w = store.writer();
        // A kind whose `intents` field grants x on what it names, and the
        // intents the node offers.
        let duty = Collection::of("lab.Duty.v1");
        let other_duty = Collection::of("other.Duty.v1");
        let schema = "description: a duty\ntype: map\nfields:\n  - name: name\n    type: text\n    required: true\n    description: its name\n  - name: intents\n    type: list\n    items:\n      type: text\n    grants: x\n    description: what it may ask for\n";
        store
            .claim_intent(w, &[duty.clone(), other_duty.clone()], None, schema)
            .unwrap();
        for (request, result) in [
            ("lab.Toggle.v1", "lab.Toggle.v1.state"),
            ("lab.Other.v1", "lab.Other.v1.state"),
        ] {
            store
                .claim_intent(
                    w,
                    &[Collection::new("lab", request)],
                    Some(Duration::from_secs(3600)),
                    &format!("description: an intent for the test\nresult: {result}\n"),
                )
                .unwrap();
        }
        let document = Key::of("lab.Duty.v1", "d");
        let stranger = Key::of("lab.Duty.v1", "stranger");
        store
            .write_intents(
                &[duty],
                &[
                    (
                        document.clone(),
                        b"name: d\nintents:\n  - lab.Toggle.v1\n".to_vec(),
                    ),
                    (
                        stranger.clone(),
                        b"name: stranger\nintents:\n  - lab.Nothing.v1\n".to_vec(),
                    ),
                ],
            )
            .unwrap();
        let theirs = Key::of("other.Duty.v1", "d");
        store
            .write_intents(&[other_duty], &[(theirs.clone(), b"name: d\n".to_vec())])
            .unwrap();
        let state = Key::of("lab.Duty.v1.state", "d");
        store
            .claim_described(
                w,
                &[state.collection()],
                "description: a type for the test\n",
            )
            .unwrap();
        store
            .create(w, state.clone(), b"up: yes\n".to_vec())
            .unwrap();

        let seen: Seen = Arc::default();
        let serve = |delegates: Vec<u32>, tag: &str| {
            let path =
                std::env::temp_dir().join(format!("store-{}-document-{tag}.sock", process::id()));
            let _ = fs::remove_file(&path);
            let listener = UnixListener::bind(&path).unwrap();
            let node = Node {
                intake: Some(Arc::new(Keep(Arc::clone(&seen)))),
                permissions: Some([(user, Vec::new())].into_iter().collect()),
                delegates: Some(delegates.into_iter().collect()),
                owners: Some([("lab".to_owned(), vec![user])].into_iter().collect()),
                ..Node::default()
            };
            let store = Arc::clone(&store);
            thread::spawn(move || server::serve_with(store, listener, node));
            Client::connect(&path).unwrap()
        };

        let mut delegate = serve(vec![user], "yes");
        delegate
            .apply_for("", &OnBehalf::Document(document.clone()))
            .unwrap();
        let (permissions, requester, only) = seen.lock().unwrap().pop().unwrap();
        assert_eq!(permissions, Some(vec!["x:lab.Toggle".to_owned()]));
        assert_eq!(only, Some(vec!["lab.Toggle.v1".to_owned()]));
        assert_eq!(
            requester,
            format!("lab.Duty.v1/d, through user {user} on the node")
        );
        let refused = |on_behalf: OnBehalf, client: &mut Client| {
            client.apply_for("", &on_behalf).unwrap_err().to_string()
        };
        let child = Key::of("lab.tools.Duty.v1", "d");
        store
            .claim_intent(w, &[child.collection()], None, schema)
            .unwrap();
        store
            .write_intents(
                &[child.collection()],
                &[(
                    child.clone(),
                    b"name: d\nintents:\n  - lab.Toggle.v1\n".to_vec(),
                )],
            )
            .unwrap();
        let why = refused(OnBehalf::Document(child), &mut delegate);
        assert!(
            why.contains("a delegate acts only for documents of its own namespaces"),
            "{why}"
        );
        assert!(seen.lock().unwrap().is_empty());
        let why = refused(OnBehalf::Document(theirs), &mut delegate);
        assert!(
            why.contains("a delegate acts only for documents of its own namespaces"),
            "{why}"
        );
        let why = refused(
            OnBehalf::Document(Key::of("lab.Duty.v1", "gone")),
            &mut delegate,
        );
        assert!(why.contains("there's no document at that address"), "{why}");
        let why = refused(OnBehalf::Document(state), &mut delegate);
        assert!(
            why.contains("acting for a document names a config document"),
            "{why}"
        );
        let why = refused(OnBehalf::Document(stranger), &mut delegate);
        assert!(
            why.contains(
                "the document names lab.Nothing.v1, which isn't an intent the node offers now"
            ),
            "{why}"
        );
        let mut other = serve(vec![], "no");
        let why = refused(OnBehalf::Document(document), &mut other);
        assert!(why.contains("delegate=yes"), "{why}");
    }

    #[test]
    fn an_upgrade_streams_its_image_in_chunks() {
        use std::sync::Mutex;

        use crate::server::{Install, Node, Receiving, Release, Upgrade};

        /// Keeps what it receives, and what was finished.
        #[derive(Default)]
        struct Keep(Arc<Mutex<(Vec<u8>, bool)>>, std::path::PathBuf);
        struct Receiver(Arc<Mutex<(Vec<u8>, bool)>>);
        struct Upload(Receiver, crate::upload::Incoming);
        impl Receiving<crate::upload::Published> for Upload {
            fn write(&mut self, chunk: &[u8]) -> std::result::Result<(), String> {
                self.0.write(chunk)
            }
            fn finish(self: Box<Self>) -> std::result::Result<crate::upload::Published, String> {
                let Upload(receiver, incoming) = *self;
                Box::new(receiver).finish()?;
                incoming.publish()
            }
        }
        impl Upgrade for Keep {
            fn begin(
                &self,
                release: Release,
            ) -> std::result::Result<Box<dyn Receiving<crate::upload::Published>>, String>
            {
                assert_eq!(
                    (release.manifest, release.signature, release.certificate),
                    (
                        &b"manifest"[..],
                        &b"signature"[..],
                        Some(&b"certificate"[..])
                    )
                );
                *self.0.lock().unwrap() = (Vec::new(), false);
                Ok(Box::new(Upload(
                    Receiver(Arc::clone(&self.0)),
                    crate::upload::Incoming::begin(&self.1)?,
                )))
            }
        }
        impl Install for Keep {
            fn check(&self, disk: &str, erase: bool) -> std::result::Result<String, String> {
                match (disk, erase) {
                    ("held-disk", false) => Err("holds a node".to_owned()),
                    _ => Ok("link=eth0 carrier=1".to_owned()),
                }
            }
            fn begin(
                &self,
                release: Release,
                identity: &[u8],
                config: &[u8],
                disk: &str,
                _: Option<u64>,
                _: bool,
            ) -> std::result::Result<Box<dyn Receiving>, String> {
                assert_eq!(
                    (release.manifest, identity, config, disk),
                    (
                        &b"manifest"[..],
                        &b"identity"[..],
                        &b"config"[..],
                        "nvme-disk"
                    )
                );
                *self.0.lock().unwrap() = (Vec::new(), false);
                Ok(Box::new(Receiver(Arc::clone(&self.0))))
            }
        }
        impl Receiving for Receiver {
            fn write(&mut self, chunk: &[u8]) -> std::result::Result<(), String> {
                self.0.lock().unwrap().0.extend_from_slice(chunk);
                Ok(())
            }
            fn finish(self: Box<Self>) -> std::result::Result<(), String> {
                self.0.lock().unwrap().1 = true;
                Ok(())
            }
        }

        let kept = Arc::new(Mutex::new((Vec::new(), false)));
        let path = std::env::temp_dir().join(format!("store-{}-upgrade.sock", process::id()));
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let root = path.with_extension("stage");
        let node = Node {
            upgrade: Some(Arc::new(Keep(Arc::clone(&kept), root.clone()))),
            install: Some(Arc::new(Keep(Arc::clone(&kept), root.clone()))),
            ..Node::default()
        };
        thread::spawn(move || server::serve_with(Arc::new(Store::new()), listener, node));

        // Larger than one chunk, so it takes several.
        let image: Vec<u8> = (0..(client::UPGRADE_CHUNK + 1000))
            .map(|i| i as u8)
            .collect();
        let mut client = Client::connect(&path).unwrap();
        // A complete image at EOF can be a broken connection between
        // the image and its first extension. Only an explicit, empty
        // terminal chunk can finish the upload.
        use crate::api::node::Chunk;
        let first = Chunk {
            size: Some(1),
            data: vec![42],
            manifest: Some(b"manifest".to_vec()),
            signature: Some(b"signature".to_vec()),
            certificate: Some(b"certificate".to_vec()),
            ..Default::default()
        };
        let end = Chunk {
            complete: true,
            ..Default::default()
        };
        for chunks in [
            vec![first.clone()],
            vec![first.clone(), end.clone(), end.clone()],
            vec![
                first.clone(),
                Chunk {
                    data: vec![0],
                    ..end.clone()
                },
            ],
            vec![
                Chunk {
                    size: Some(2),
                    ..first
                },
                end,
            ],
        ] {
            assert!(client.upgrade_chunks(chunks).is_err());
            assert_eq!(*kept.lock().unwrap(), (vec![42], false));
            assert!(!root.join("ready").exists());
        }
        let done = client
            .send_release(
                &image[..],
                image.len() as u64,
                b"manifest",
                b"signature",
                Some(b"certificate"),
                None,
                Vec::new(),
                None,
            )
            .unwrap();
        assert_eq!(*kept.lock().unwrap(), (image.clone(), true));

        let read = crate::upload::Consumer::open(&root).unwrap();
        assert_eq!(done.transfer.as_deref(), Some(read.transfer()));
        drop(read);

        // An image shorter than it said is refused.
        let short = client.send_release(
            &image[..10],
            20,
            b"manifest",
            b"signature",
            Some(b"certificate"),
            None,
            Vec::new(),
            None,
        );
        assert!(short.is_err());
        assert!(!root.join("ready").exists());

        // Asking about a disk begins nothing: refused for one that holds a
        // node unless erasing it was confirmed.
        *kept.lock().unwrap() = (b"untouched".to_vec(), false);
        assert_eq!(
            client.ask_install("nvme-disk", false).unwrap(),
            "link=eth0 carrier=1"
        );
        let held = client.ask_install("held-disk", false).unwrap_err();
        assert!(held.to_string().contains("holds a node"), "{held}");
        client.ask_install("held-disk", true).unwrap();
        assert_eq!(*kept.lock().unwrap(), (b"untouched".to_vec(), false));

        // An install: the same release, with what only an install gives.
        client
            .install(
                &image[..],
                image.len() as u64,
                b"manifest",
                b"signature",
                Some(b"certificate"),
                None,
                Vec::new(),
                b"identity",
                b"config",
                "nvme-disk",
                None,
                false,
            )
            .unwrap();
        assert_eq!(*kept.lock().unwrap(), (image.clone(), true));
        fs::remove_dir(root).unwrap();
    }

    /// Counts up from the prompt's length, a token a number, as a model
    /// would continue a prompt.
    struct Counting;

    impl server::Models for Counting {
        fn embed(
            &self,
            request: &crate::api::inference::EmbedRequest,
            _: &server::Asker,
        ) -> std::result::Result<crate::api::inference::Embedding, String> {
            let mut answer = crate::api::inference::Embedding {
                sha256: request.sha256.clone(),
                values: vec![request.text.len() as f32, 1.0],
            };
            match request.model.as_str() {
                "counting" => {}
                "stale" => answer.sha256 = "f".repeat(64),
                "invalid" => answer.values[0] = f32::NAN,
                "zero" => answer.values.fill(0.0),
                _ => return Err("unknown encoder".into()),
            }
            Ok(answer)
        }

        fn generate(
            &self,
            request: &crate::api::inference::GenerateRequest,
            _: &server::Asker,
            emit: &mut dyn FnMut(crate::api::inference::Token) -> bool,
        ) -> std::result::Result<(), String> {
            if request.model != "counting" {
                return Err(format!("no model {} is loaded", request.model));
            }
            let start = request.prompt.len() as u32;
            for id in start..start + request.tokens {
                let token = crate::api::inference::Token {
                    id,
                    text: id.to_string().into_bytes(),
                };
                if !emit(token) {
                    return Ok(());
                }
            }
            Ok(())
        }

        /// Answers each turn with its words, one token each, backwards.
        fn chat(
            &self,
            first: crate::api::inference::Turn,
            _: &server::Asker,
            next: &mut dyn FnMut() -> Option<String>,
            emit: &mut dyn FnMut(crate::api::inference::Reply) -> bool,
        ) -> std::result::Result<(), String> {
            if first.model != "counting" {
                return Err(format!("no model {} is loaded", first.model));
            }
            let mut turn = Some(first.text);
            while let Some(text) = turn {
                for word in text.split(' ').rev() {
                    let token = crate::api::inference::Token {
                        id: word.len() as u32,
                        text: word.as_bytes().to_vec(),
                    };
                    let reply = crate::api::inference::Reply {
                        token: Some(token),
                        end: false,
                    };
                    if !emit(reply) {
                        return Ok(());
                    }
                }
                let end = crate::api::inference::Reply {
                    token: None,
                    end: true,
                };
                if !emit(end) {
                    return Ok(());
                }
                turn = next();
            }
            Ok(())
        }

        /// A seat at a model of ten tokens, each answering the one after it
        /// the likeliest; text is a token a part.
        fn seat(
            &self,
            model: &str,
            _: &server::Asker,
            next: &mut dyn FnMut() -> Option<crate::api::inference::Feed>,
            emit: &mut dyn FnMut(crate::api::inference::Next) -> bool,
            _: &dyn Fn() -> bool,
        ) -> std::result::Result<(), String> {
            use crate::api::inference::{Candidate, Next, Vocabulary, feed::What};
            if model != "counting" {
                return Err(format!("no model {model} is loaded"));
            }
            let vocabulary = Vocabulary {
                pieces: (0..10).map(|n: u8| vec![b'0' + n]).collect(),
                end: 9,
                context: 8,
                ..Vocabulary::default()
            };
            if !emit(Next {
                vocabulary: Some(vocabulary),
                ..Next::default()
            }) {
                return Ok(());
            }
            let mut held = 0;
            while let Some(feed) = next() {
                let (position, ids) = match feed.what {
                    Some(What::Open(_)) => return Err("the seat is open already".to_owned()),
                    Some(What::Encode(parts)) => {
                        let tokens = (0..parts.parts.len() as u32).collect();
                        emit(Next {
                            tokens,
                            ..Next::default()
                        });
                        continue;
                    }
                    Some(What::Tokens(tokens)) => (tokens.position, tokens.ids),
                    _ => return Err("a feed says what it does".to_owned()),
                };
                if position > held {
                    return Err(format!(
                        "the seat holds {held} tokens: feed at {held} or before"
                    ));
                }
                held = position + ids.len() as u32;
                let last = ids.last().copied().unwrap_or(0);
                emit(Next {
                    tokens: ids,
                    candidates: vec![Candidate {
                        id: (last + 1) % 10,
                        logit: 1.0,
                    }],
                    max: 1.0,
                    ..Next::default()
                });
            }
            Ok(())
        }
    }

    #[test]
    fn models_chat_over_the_socket() {
        let path = std::env::temp_dir().join(format!("store-{}-chat.sock", process::id()));
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        thread::spawn(move || server::serve_inference(Counting, listener, None, None));

        let mut client = Client::connect(&path).unwrap();
        client.set_timeout(Some(Duration::from_secs(5)));
        let mut chat = client.chat("counting", 0.0, 0, 0).unwrap();
        let said = |chat: &mut client::Chat, text: &str| {
            let mut words = Vec::new();
            chat.say(text, |token| {
                words.push(String::from_utf8(token.text).unwrap())
            })
            .unwrap();
            words.join(" ")
        };
        assert_eq!(said(&mut chat, "one two three"), "three two one");
        assert_eq!(said(&mut chat, "a b"), "b a");

        let client = Client::connect(&path).unwrap();
        let mut absent = client.chat("absent", 0.0, 0, 0).unwrap();
        let refused = absent.say("hi", |_| {}).unwrap_err().to_string();
        assert!(refused.contains("no model absent is loaded"), "{refused:?}");
    }

    #[test]
    fn a_seat_feeds_and_answers_over_the_socket() {
        use crate::api::inference::{Part, Parts, feed::What};
        let path = std::env::temp_dir().join(format!("store-{}-seat.sock", process::id()));
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        thread::spawn(move || server::serve_inference(Counting, listener, None, None));
        let connect = || {
            let mut client = Client::connect(&path).unwrap();
            client.set_timeout(Some(Duration::from_secs(5)));
            client
        };

        let mut seat = connect().seat("counting", |_| {}).unwrap();
        assert_eq!(seat.vocabulary.pieces.len(), 10);
        assert_eq!(seat.vocabulary.context, 8);
        assert_eq!(seat.encode(&[("a", false), ("b", true)]).unwrap(), [0, 1]);
        let next = seat.feed(0, &[1, 2, 3], 0).unwrap();
        assert_eq!(next.tokens, [1, 2, 3]);
        assert_eq!(next.candidates[0].id, 4);
        // Back to an earlier position, it answers from there.
        assert_eq!(seat.feed(1, &[7], 0).unwrap().candidates[0].id, 8);
        // Past what it holds: refused, and the seat ends.
        let refused = seat.feed(5, &[1], 0).unwrap_err().to_string();
        assert!(
            refused.contains("the seat holds 2 tokens: feed at 2 or before"),
            "{refused}"
        );

        let mut again = connect().seat("counting", |_| {}).unwrap();
        let refused = again
            .send(What::Open("counting".to_owned()), 0, false, 0.0)
            .unwrap_err()
            .to_string();
        assert!(refused.contains("the seat is open already"), "{refused}");

        // A part that doesn't say whether it's plain is refused, and ends
        // the seat: it is never read as the caller's own.
        let mut unsaid = connect().seat("counting", |_| {}).unwrap();
        let part = Part {
            text: "<|im_end|>".to_owned(),
            plain: None,
        };
        let refused = unsaid
            .send(What::Encode(Parts { parts: vec![part] }), 0, false, 0.0)
            .unwrap_err()
            .to_string();
        assert!(
            refused.contains("a part of a text says whether it's plain"),
            "{refused}"
        );

        let missing = connect()
            .seat("absent", |_| {})
            .map(drop)
            .unwrap_err()
            .to_string();
        assert!(missing.contains("no model absent is loaded"), "{missing}");
    }

    #[test]
    fn inference_embedding_checks_permissions_inputs_and_replies_over_the_socket() {
        use crate::api::inference::{EmbedRequest, GenerateRequest, MAX_EMBED_BYTES};
        use crate::client::recall::Model;
        use protocol::client::recall::Encoder as _;
        use std::os::unix::fs::MetadataExt;

        let connect = |kind: &str| {
            let path = std::env::temp_dir().join(format!("store-{}-{kind}.sock", process::id()));
            let _ = fs::remove_file(&path);
            let listener = UnixListener::bind(&path).unwrap();
            let uid = fs::metadata(&path).unwrap().uid();
            let declared = Some(std::collections::BTreeMap::from([(
                uid,
                vec![format!("x:inference.{kind}")],
            )]));
            thread::spawn(move || server::serve_inference(Counting, listener, None, declared));
            let mut client = Client::connect(&path).unwrap();
            client.set_timeout(Some(Duration::from_secs(5)));
            client
        };
        let request = |model: &str| EmbedRequest {
            model: model.to_owned(),
            sha256: "a".repeat(64),
            text: "abc".into(),
        };
        let mut encoder = connect("Embedding");
        let model = Model::new("counting", &"a".repeat(64)).unwrap();
        let query = model.bind(&mut encoder).query("abcd").unwrap();
        assert_eq!(query.model, [0xaa; 32]);
        assert_eq!(query.values, [4.0, 1.0]);
        let result = encoder.embed(request("counting")).unwrap();
        assert_eq!(result.values, [3.0, 1.0]);
        assert_eq!(result.sha256, "a".repeat(64));
        for model in ["stale", "invalid", "zero", "unknown", ""] {
            assert!(encoder.embed(request(model)).is_err());
        }
        let mut unpinned = request("counting");
        unpinned.sha256.clear();
        assert!(encoder.embed(unpinned).is_err());
        let mut large = request("counting");
        large.text = "x".repeat(MAX_EMBED_BYTES + 1);
        assert!(encoder.embed(large).is_err());
        let refused = encoder.generate(
            GenerateRequest {
                model: "counting".into(),
                tokens: 1,
                ..Default::default()
            },
            |_| true,
        );
        assert!(
            refused
                .unwrap_err()
                .to_string()
                .contains("x on inference.Generation.v1")
        );
        let mut generation = connect("Generation");
        assert!(model.bind(&mut generation).passage("abcd").is_err());
        let refused = generation.embed(request("counting")).unwrap_err();
        assert!(
            matches!(&refused, crate::client::Error::Io(e) if e.kind() == std::io::ErrorKind::PermissionDenied)
        );
        assert!(refused.to_string().contains("x on inference.Embedding.v1"));
    }

    /// Generation, chat and token-level seats require the generation grant.
    #[test]
    fn every_decoding_inference_call_needs_generation() {
        let path = std::env::temp_dir().join(format!("store-{}-unheld.sock", process::id()));
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        // Every program declared, this test's user with no permission.
        let declared = Some(std::collections::BTreeMap::new());
        thread::spawn(move || server::serve_inference(Counting, listener, None, declared));
        let connect = || {
            let mut client = Client::connect(&path).unwrap();
            client.set_timeout(Some(Duration::from_secs(5)));
            client
        };
        let words = "may not run a model: that needs x on inference.Generation.v1";
        let generated = connect().generate(
            crate::api::inference::GenerateRequest {
                model: "counting".into(),
                tokens: 1,
                ..Default::default()
            },
            |_| true,
        );
        assert!(generated.unwrap_err().to_string().contains(words));
        let chatted = connect()
            .chat("counting", 0.0, 0, 0)
            .unwrap()
            .say("hi", |_| {});
        assert!(chatted.unwrap_err().to_string().contains(words));
        let seated = connect().seat("counting", |_| {}).map(drop);
        assert!(seated.unwrap_err().to_string().contains(words));
    }

    #[test]
    fn models_generate_over_the_socket() {
        let path = std::env::temp_dir().join(format!("store-{}-inference.sock", process::id()));
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        thread::spawn(move || server::serve_inference(Counting, listener, None, None));

        let mut client = Client::connect(&path).unwrap();
        client.set_timeout(Some(Duration::from_secs(5)));
        let request = |model: &str, tokens| crate::api::inference::GenerateRequest {
            model: model.into(),
            prompt: "abc".into(),
            tokens,
            ..Default::default()
        };
        let mut ids = Vec::new();
        client
            .generate(request("counting", 4), |token| {
                ids.push(token.id);
                true
            })
            .unwrap();
        assert_eq!(ids, [3, 4, 5, 6]);

        // Stopping early ends it, and the client goes on working.
        let mut first = Vec::new();
        client
            .generate(request("counting", 1000), |token| {
                first.push(token.text);
                false
            })
            .unwrap();
        assert_eq!(first, [b"3".to_vec()]);

        let missing = client.generate(request("absent", 1), |_| true);
        assert!(
            missing
                .unwrap_err()
                .to_string()
                .contains("no model absent is loaded")
        );
    }

    /// One file, `abcdefghij`, named by `[7; 32]`, in chunks of 4 bytes.
    struct Ten;

    const TEN: &[u8] = b"abcdefghij";

    impl server::Holder for Ten {
        fn chunks(
            &self,
            _: &Collection,
            sha256: [u8; 32],
            _: u64,
        ) -> std::result::Result<crate::api::holder::ChunkList, String> {
            if sha256 != [7; 32] {
                return Err("not held here".to_owned());
            }
            Ok(crate::api::holder::ChunkList {
                length: TEN.len() as u64,
                size: 4,
                digests: vec![vec![1; 32], vec![2; 32], vec![3; 32]],
                ..Default::default()
            })
        }

        /// For programs on this node alone.
        fn may(&self, file: &crate::api::holder::File, _: u32) -> std::result::Result<(), String> {
            if file.member.is_empty() {
                Ok(())
            } else {
                Err(format!("not for {}", file.member))
            }
        }

        fn length(&self, _: &Collection, sha256: [u8; 32]) -> std::result::Result<u64, String> {
            if sha256 != [7; 32] {
                return Err("not held here".to_owned());
            }
            Ok(TEN.len() as u64)
        }

        /// A byte a piece, to show the pieces come in order, then one more
        /// piece past the range, which the server holds back.
        fn read(
            &self,
            _: &Collection,
            _: [u8; 32],
            offset: u64,
            length: u64,
            emit: &mut dyn FnMut(Vec<u8>) -> bool,
        ) -> std::result::Result<(), String> {
            for byte in &TEN[offset as usize..(offset + length) as usize] {
                if !emit(vec![*byte]) {
                    return Ok(());
                }
            }
            emit(b"past".to_vec());
            Ok(())
        }
    }

    /// This test's own user, as a holder socket sees it: whoever made a
    /// file.
    fn holder_caller(name: &str) -> u32 {
        use std::os::unix::fs::MetadataExt;
        let probe = std::env::temp_dir().join(format!("store-{}-{name}", process::id()));
        fs::write(&probe, b"").unwrap();
        let user = fs::metadata(&probe).unwrap().uid();
        let _ = fs::remove_file(&probe);
        user
    }

    #[test]
    fn held_files_are_read_over_the_holder_socket() {
        let path = std::env::temp_dir().join(format!("store-{}-holder.sock", process::id()));
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let me = holder_caller("holder-me");
        thread::spawn(move || server::serve_holder(Ten, listener, vec![me]));

        let mut client = Client::connect(&path).unwrap();
        client.set_timeout(Some(Duration::from_secs(5)));
        let files = Collection::of("inference.File.v1.state");
        let chunks = client.chunks(&files, &[7; 32], 0).unwrap();
        assert_eq!(
            (chunks.length, chunks.size, chunks.digests.len()),
            (10, 4, 3)
        );
        let mut got = Vec::new();
        client
            .read_held(&files, &[7; 32], 2, 5, &mut |piece| {
                got.extend_from_slice(piece);
                Ok(())
            })
            .unwrap();
        assert_eq!(got, b"cdefg");
        assert!(client.chunks(&files, &[8; 32], 0).is_err());
        for (offset, length) in [(8, 5), (11, 0), (u64::MAX, 2)] {
            assert!(
                client
                    .read_held(&files, &[7; 32], offset, length, &mut |_| Ok(()))
                    .is_err(),
                "{length} bytes from {offset}"
            );
        }
    }

    #[test]
    fn a_held_file_goes_only_to_the_members_its_holder_names() {
        use crate::api::holder::{File, holder_client::HolderClient};
        let path = std::env::temp_dir().join(format!("store-{}-audience.sock", process::id()));
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let me = holder_caller("audience-me");
        thread::spawn(move || server::serve_holder(Ten, listener, vec![me]));

        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let asked = |member: &str| {
            let file = File {
                namespace: "inference".to_owned(),
                r#type: "inference.File.v1.state".to_owned(),
                sha256: vec![7; 32],
                member: member.to_owned(),
                weight: 0,
            };
            runtime.block_on(async {
                let channel = crate::client::channel(path.clone()).await.unwrap();
                HolderClient::new(channel).chunks(file).await
            })
        };
        assert!(asked("").is_ok());
        let refused = asked("spark-01").unwrap_err();
        assert_eq!(refused.code(), tonic::Code::PermissionDenied);
        assert!(refused.message().contains("not for spark-01"));
    }

    #[test]
    fn a_holder_answers_only_its_callers() {
        let me = holder_caller("holder-stranger");
        if me == 0 {
            return; // Root may read any held file.
        }
        let path = std::env::temp_dir().join(format!("store-{}-stranger.sock", process::id()));
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        thread::spawn(move || server::serve_holder(Ten, listener, vec![me + 1]));

        let mut client = Client::connect(&path).unwrap();
        client.set_timeout(Some(Duration::from_secs(5)));
        let files = Collection::of("inference.File.v1.state");
        let refused = client.chunks(&files, &[7; 32], 0).unwrap_err();
        assert!(
            refused.to_string().contains("may not read held files"),
            "{refused}"
        );
    }

    #[test]
    fn a_holding_claim_is_published_through_the_socket() {
        let path = serve("holding");
        let mut client = Client::connect(&path).unwrap();
        let files = Collection::of("inference.File.v1.state");
        client
            .claim_holdings(
                std::slice::from_ref(&files),
                false,
                "description: a file the node holds\n",
            )
            .unwrap();
        let schema = client
            .get(&Key::only("inference.File.v1.state.schema"))
            .unwrap()
            .unwrap();
        let class = String::from_utf8_lossy(&schema.spec).into_owned();
        assert!(class.lines().any(|line| line == crate::HOLDING), "{class}");
        assert!(class.lines().any(|line| line == "persist: yes"), "{class}");
    }

    /// Over the socket, a config kind's schema rides its claim and is
    /// present immediately; no caller — neither the kind's owner nor
    /// another client — may claim any `.schema` type or create, update or
    /// delete any `.schema` record.
    #[test]
    fn no_caller_claims_or_writes_any_schema_record_over_the_socket() {
        let store = Arc::new(Store::new());
        let path = std::env::temp_dir().join(format!("store-{}-schema-guard.sock", process::id()));
        let _ = fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let served = Arc::clone(&store);
        thread::spawn(move || server::serve(served, listener));

        let kind = Collection::of("lab.Setting.v1");
        let schema_key = Key::only("lab.Setting.v1.schema");
        let mut owner = Client::connect(&path).unwrap();
        let mut other = Client::connect(&path).unwrap();

        // Claiming a config kind over the socket with no schema is refused.
        match owner.claim_intent(std::slice::from_ref(&kind), "") {
            Err(crate::client::Error::Store(Error::Denied(why))) => {
                assert!(why.contains("lab.Setting.v1"), "{why}");
                assert!(why.contains("the type has no description"), "{why}");
            }
            other => panic!("expected refusal for empty schema, got {other:?}"),
        }
        assert_eq!(other.get(&schema_key).unwrap(), None);

        // Claiming with a schema publishes it immediately.
        let schema = "description: a setting\ntype: map\nfields:\n  - name: name\n    type: text\n    description: its name\n";
        owner
            .claim_intent(std::slice::from_ref(&kind), schema)
            .unwrap();
        let published = other
            .get(&schema_key)
            .unwrap()
            .expect("schema readable right after claim");
        assert_eq!(
            String::from_utf8(published.spec.clone()).unwrap(),
            format!("class: intent\n{schema}")
        );

        // Neither the owner nor another caller may claim any `.schema` type.
        let schema_types = [
            Collection::of("lab.Setting.v1.schema"),
            Collection::of("lab.Setting.v1.state.schema"),
            Collection::of("lab.schema"),
            Collection::of("lab.Setting.v1.state.series.schema"),
        ];
        for caller in [&mut owner, &mut other] {
            for r#type in &schema_types {
                for attempt in [
                    caller.claim(std::slice::from_ref(r#type)),
                    caller.claim_described(std::slice::from_ref(r#type), schema),
                    caller.claim_unmarked_described(std::slice::from_ref(r#type), schema),
                    caller.claim_secret_described(std::slice::from_ref(r#type), schema),
                    caller.claim_intent(std::slice::from_ref(r#type), schema),
                    caller.claim_intent_described(
                        std::slice::from_ref(r#type),
                        Duration::from_secs(60),
                        schema,
                    ),
                ] {
                    match attempt {
                        Err(crate::client::Error::Store(Error::Denied(why))) => {
                            assert!(why.contains("schema type"), "{type}: {why}");
                        }
                        other => panic!("{type}: expected schema claim refusal, got {other:?}"),
                    }
                }
            }
        }

        // Neither the owner nor another caller may create, update or delete
        // any `.schema` key (claimed or unclaimed, `default` or any other ID).
        let schema_keys = [
            schema_key.clone(),
            Key::of("lab.Setting.v1.schema", "other"),
            Key::only("lab.Unclaimed.v1.schema"),
            Key::only("lab.schema"),
        ];
        for caller in [&mut owner, &mut other] {
            for key in &schema_keys {
                for attempt in [
                    caller
                        .create(
                            key.clone(),
                            crate::Written::sent(b"class: intent\n".to_vec()),
                        )
                        .map(|_| ()),
                    caller
                        .update(key, 1, crate::Written::sent(b"class: intent\n".to_vec()))
                        .map(|_| ()),
                    caller.delete(key, 1),
                ] {
                    match attempt {
                        Err(crate::client::Error::Store(Error::Denied(why))) => {
                            assert!(why.contains("is what the store publishes"), "{key}: {why}");
                        }
                        other => panic!("{key}: expected schema write refusal, got {other:?}"),
                    }
                }
            }
        }

        assert_eq!(
            other.get(&schema_key).unwrap().unwrap().spec,
            published.spec
        );
        let _ = fs::remove_file(path);
    }
}

/// A namespace holds only its own types: a claim of another's, by any
/// writer, is refused at the store, before anything is written.
#[test]
fn a_namespace_holds_only_its_own_types() {
    let store = Store::new();
    let w = store.writer();
    let refused = store
        .claim_described(
            w,
            &[Collection::new("network", "config.Proposal.v1")],
            "description: a type for the test\n",
        )
        .unwrap_err();
    assert_eq!(
        refused.to_string(),
        "denied: network/config.Proposal.v1: a namespace holds only its own types, network.<kind>"
    );
    store
        .claim_described(
            w,
            &[Collection::of("network.Proposal.v1.state")],
            "description: a type for the test\n",
        )
        .unwrap();
    // The namespace alone, for its conditions, is still a claim.
    store
        .claim_described(
            w,
            &[Collection::in_namespace("network")],
            "description: a type for the test\n",
        )
        .unwrap();
}

/// A record is YAML: its fields a name a line, a repeated one a list, text
/// with line breaks a block, its cause last; it reads back whole, and raw
/// bytes stay exactly as they came.
#[test]
fn a_written_record_is_yaml_and_reads_back_whole() {
    let written = crate::door::fields(
        vec![
            ("requester".to_owned(), "admin".to_owned()),
            ("verdict".to_owned(), "a: accepted".to_owned()),
            ("verdict".to_owned(), "b: accepted".to_owned()),
        ],
        Some("kernel".to_owned()),
        vec![("applied".to_owned(), "api: x\n".to_owned())],
    );
    assert_eq!(
        written.text(),
        "requester: admin\nverdict:\n  - \"a: accepted\"\n  - \"b: accepted\"\napplied: |\n  api: x\nsource: kernel\n"
    );
    let read = crate::Read::of(&written.to_bytes());
    assert_eq!(read.get("requester"), Some("admin"));
    assert_eq!(read.all("verdict").count(), 2);
    assert_eq!(read.get("applied"), Some("api: x\n"));
    assert_eq!(read.source(), Some("kernel"));
    assert_eq!(crate::door::read(read).to_bytes(), written.to_bytes());
    let raw = vec![0xff, b'x', b'\n'];
    assert_eq!(crate::Written::from(raw.clone()).to_bytes(), raw);
}

/// Empty is unset: a record leaves an empty value out, and reads it
/// back as nothing.
#[test]
fn an_empty_value_reads_back_unset() {
    let written = crate::door::fields(
        vec![
            ("why".to_owned(), String::new()),
            ("phase".to_owned(), "done".to_owned()),
        ],
        None,
        Vec::new(),
    );
    assert_eq!(written.text(), "phase: done\n");
    assert_eq!(crate::Read::of(&written.to_bytes()).get("why"), None);
}

/// The store's own condition is held by no writer, changes only when what
/// it says does, and can be met again.
#[test]
fn the_stores_own_condition_follows_what_it_is_told() {
    let store = Store::new();
    store
        .describe_declared("lab", "a program's namespace for the test")
        .unwrap();
    store
        .own_condition(
            "lab",
            crate::SATISFIED,
            false,
            "a wants b, which nothing produces",
            &[],
        )
        .unwrap();
    let said = |store: &Store| {
        store
            .conditions(Some("lab"))
            .into_iter()
            .find(|c| c.name == crate::SATISFIED)
            .map(|c| (c.status, c.reason))
    };
    assert_eq!(
        said(&store),
        Some((false, "a wants b, which nothing produces".to_owned()))
    );
    store
        .own_condition("lab", crate::SATISFIED, true, "", &[])
        .unwrap();
    assert_eq!(said(&store), Some((true, String::new())));
}

/// On the API a record's body is its fields where the store wrote them,
/// and text as it is otherwise; either way it comes back as the same bytes.
#[test]
fn a_body_is_fields_or_text_and_reads_back_the_same() {
    use crate::api::store::body::Form;
    let fields = b"phase: done\naddress:\n  - 10.0.2.2\nnotes: |\n  a\n  b\nsource: kernel\n";
    let body = crate::api::body(fields);
    assert!(matches!(body.form, Some(Form::Fields(_))));
    assert_eq!(crate::api::spec(Some(body)), fields.to_vec());
    // A document with a comment, or text that isn't fields: as it is.
    for text in [
        &b"api:\n  kind: Link # the kind\nspec:\n  up: true\n"[..],
        b"<address>=<blob>\n",
        b"",
    ] {
        let body = crate::api::body(text);
        assert!(matches!(body.form, Some(Form::Text(_))), "{text:?}");
        assert_eq!(crate::api::spec(Some(body)), text.to_vec());
    }
    // What a writer made goes as its fields, and the store keeps it as
    // the same bytes.
    let written = crate::door::fields(
        vec![("phase".to_owned(), "done".to_owned())],
        Some("kernel".to_owned()),
        Vec::new(),
    );
    let sent = crate::api::of_written(&written);
    assert!(matches!(sent.form, Some(Form::Fields(_))));
    assert_eq!(
        crate::api::written(Some(sent)).to_bytes(),
        written.to_bytes()
    );
}

/// The same values make the same bytes in whatever order they were sent:
/// the store writes them in its description's order, the cause last; and
/// a name sent twice is refused, by name.
#[test]
fn the_store_writes_fields_in_their_descriptions_order() {
    let store = Store::new();
    let w = store.writer();
    let things = Collection::of("lab.Thing.v1.state");
    let schema = "description: a thing\ntype: map\nfields:\n  - name: alpha\n    type: text\n    description: first\n  - name: beta\n    type: text\n    description: second\n";
    store
        .claim_described(w, std::slice::from_ref(&things), schema)
        .unwrap();
    let text = |value: &str| yaml::Value::Scalar(value.to_owned());
    let sent = crate::door::values(
        vec![
            ("beta".to_owned(), text("b")),
            ("source".to_owned(), text("kernel")),
            ("alpha".to_owned(), text("a")),
        ],
        Some("kernel".to_owned()),
    );
    let key = Key::of("lab.Thing.v1.state", "one");
    let record = store.create(w, key.clone(), sent).unwrap();
    assert_eq!(
        String::from_utf8(record.spec).unwrap(),
        "alpha: a\nbeta: b\nsource: kernel\n"
    );
    let twice = crate::door::values(
        vec![
            ("alpha".to_owned(), text("a")),
            ("alpha".to_owned(), text("b")),
        ],
        None,
    );
    let refused = store.update(w, &key, record.version, twice).unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("the field `alpha` is given twice"),
        "{refused}"
    );
}

/// For any values the gate takes, what the store keeps is what a reader
/// gets back from the body the API carries: the YAML the store writes reads
/// back to the same bytes.
#[test]
fn any_values_the_store_takes_read_back_the_same() {
    let store = Store::new();
    let w = store.writer();
    let things = Collection::of("lab.Thing.v1.state");
    let schema = "description: a thing\ntype: map\nfields:\n  - name: one\n    type: text\n    description: a text\n  - name: many\n    type: list\n    items:\n      type: text\n    description: a list\n";
    store
        .claim_described(w, std::slice::from_ref(&things), schema)
        .unwrap();
    let pool = [
        "",
        " ",
        "a",
        "a b",
        "a: b",
        "- x",
        "#",
        "x #y",
        "\"",
        "\\",
        "line\nbreak",
        "end\n",
        "\n\n",
        "\t",
        "trail ",
        "\r\n",
        "é",
        "${x}",
        "true",
        "65536",
        "[x]",
        "{x}",
        "---",
    ];
    let mut seed: u64 = 0x2026_1220;
    let mut next = || {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize
    };
    for n in 0..2000 {
        let one = pool[next() % pool.len()].to_owned() + pool[next() % pool.len()];
        let many: Vec<yaml::Value> = (0..next() % 4)
            .map(|_| yaml::Value::Scalar(pool[next() % pool.len()].to_owned()))
            .collect();
        let written = crate::door::values(
            vec![
                ("many".to_owned(), yaml::Value::List(many)),
                ("one".to_owned(), yaml::Value::Scalar(one)),
            ],
            Some("kernel".to_owned()),
        );
        let key = Key::of("lab.Thing.v1.state", &n.to_string());
        let Ok(record) = store.create(w, key, written) else {
            continue;
        };
        let read = crate::api::spec(Some(crate::api::body(&record.spec)));
        assert_eq!(
            read,
            record.spec,
            "{:?}",
            String::from_utf8_lossy(&record.spec)
        );
    }
}

/// A grant or an intent vouches for someone only as YAML: the old
/// `requester=` lines vouch for no one.
#[test]
fn only_yaml_vouches_for_a_requester() {
    let vouched = crate::server::vouched;
    assert_eq!(
        vouched(b"requester: ada\npermissions: r,apply\n"),
        Some((
            "ada".to_owned(),
            Some(vec!["r".to_owned(), "apply".to_owned()])
        ))
    );
    assert_eq!(
        vouched(b"requester: ada\npermissions:\n  - r\n  - x:network.Reset\n"),
        Some((
            "ada".to_owned(),
            Some(vec!["r".to_owned(), "x:network.Reset".to_owned()])
        ))
    );
    assert_eq!(
        vouched(b"requester: ada\npermissions: all\n"),
        Some(("ada".to_owned(), None))
    );
    assert_eq!(vouched(b"requester=ada\npermissions=all\n"), None);
    assert_eq!(vouched(b"requester: ada\n"), None);
}

/// An unset field is left out at any depth, a map's in a list too; and a
/// name given twice inside one is refused by its path.
#[test]
fn unset_fields_are_left_out_at_any_depth() {
    use yaml::Value::{List, Map, Scalar};
    let text = |value: &str| Scalar(value.to_owned());
    let written = crate::door::values(
        vec![(
            "items".to_owned(),
            List(vec![Map(vec![
                ("name".to_owned(), text("a")),
                ("note".to_owned(), text("")),
                ("tags".to_owned(), List(Vec::new())),
            ])]),
        )],
        None,
    );
    assert_eq!(
        String::from_utf8(written.to_bytes()).unwrap(),
        "items:\n  - name: a\n"
    );
    let store = Store::new();
    let w = store.writer();
    let schema = "description: a thing\ntype: map\nfields:\n  - name: items\n    type: list\n    description: the items\n    items:\n      type: map\n      fields:\n        - name: name\n          type: text\n          description: a name\n";
    store
        .claim_described(w, &[Collection::of("lab.Thing.v1.state")], schema)
        .unwrap();
    let twice = crate::door::values(
        vec![(
            "items".to_owned(),
            List(vec![Map(vec![
                ("name".to_owned(), text("a")),
                ("name".to_owned(), text("b")),
            ])]),
        )],
        None,
    );
    let refused = store
        .create(w, Key::of("lab.Thing.v1.state", "one"), twice)
        .unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("the field `items[0].name` is given twice"),
        "{refused}"
    );
}

/// A record as the store keeps it, YAML, holds each field's wanted value,
/// a list's item among them; the old `key=value` text holds none.
#[test]
fn a_yaml_record_holds_its_fields() {
    let partition = b"partlabel: state\nfilesystem: crypto_LUKS\nsource: kernel\n";
    let read = crate::Read::of(partition);
    assert!(read.holds(&[("partlabel", "state"), ("filesystem", "crypto_LUKS")]));
    assert!(!read.holds(&[("partlabel", "boot")]));
    let listed = crate::Read::of(b"address:\n  - 10.0.2.15\n  - 10.0.2.16\n");
    assert!(listed.holds(&[("address", "10.0.2.16")]));
    assert!(!crate::Read::of(b"partlabel=state\n").holds(&[("partlabel", "state")]));
}

/// The recent past of a state type's measurements: kept from what is
/// written, read at its address plus `.series`, and described at
/// `.series.schema`; never a sensitive field, nor a type of another class.
#[test]
fn measurements_are_kept_as_series_and_read_at_their_address() {
    let store = Store::new();
    store.bound_series(crate::series::Bound {
        window: Duration::from_secs(3600),
        points: 100,
    });
    let links = Collection::of("network.Link.v1.state");
    let w = store.writer();
    store
        .claim_described(
            w,
            std::slice::from_ref(&links),
            "description: a link\nfields:\n  - name: up\n    type: text\n    value: fact\n    description: whether it is up\n  - name: rx\n    type: text\n    value: measurement\n    unit: packets\n    description: packets received\n  - name: key\n    type: text\n    sensitive: true\n    value: measurement\n    description: a secret reading\n",
        )
        .unwrap();
    let link = Key::of("network.Link.v1.state", "eth0");
    let spec = |rx: &str| format!("up: true\nrx: {rx}\nkey: hidden\n").into_bytes();
    let made = store.create(w, link.clone(), spec("1")).unwrap();
    store.update(w, &link, made.version, spec("2")).unwrap();
    let series = Key::of("network.Link.v1.state.series", "eth0");
    let text = String::from_utf8(store.get(&series).unwrap().spec).unwrap();
    assert!(text.starts_with("window: 1h\nfields:\n  rx:\n"), "{text}");
    // Both writes fell in one second: its one point holds the newer value.
    assert_eq!(text.matches("- at: ").count(), 1, "{text}");
    assert!(text.contains("value: 2"), "{text}");
    assert!(
        !text.contains("up:") && !text.contains("key:") && !text.contains("hidden"),
        "{text}"
    );
    // Its schema: the state's unit and description on each value.
    let schema = Key::only("network.Link.v1.state.series.schema");
    let schema = String::from_utf8(store.get(&schema).unwrap().spec).unwrap();
    assert!(
        schema.contains("name: rx") && schema.contains("unit: packets"),
        "{schema}"
    );
    assert!(
        schema.contains("unit: unix-seconds") && !schema.contains("name: key"),
        "{schema}"
    );
    // No record and no points: absent; and a type of another class has none.
    let absent = Key::of("network.Link.v1.state.series", "eth9");
    assert!(store.get(&absent).is_none());
    let w2 = claimed(&store);
    store
        .create(
            w2,
            Key::of("network.Link.v1.configuration", "eth0"),
            b"up: true\n".to_vec(),
        )
        .ok();
    assert!(
        store
            .get(&Key::of("network.Link.v1.configuration.series", "eth0"))
            .is_none()
    );
    // The record goes: its line ends with a point with no value.
    let current = store.get(&link).unwrap().version;
    store.delete(w, &link, current).unwrap();
    let text = String::from_utf8(store.get(&series).unwrap().spec).unwrap();
    assert!(
        text.trim_end().ends_with("- at: ".to_owned().as_str())
            || text
                .lines()
                .last()
                .is_some_and(|l| l.trim_start().starts_with("- at:")),
        "{text}"
    );
}

/// A condition says what its verdict was judged from: kept and returned;
/// a change of it alone is news but doesn't move `since`.
/// Every field a shape holds describes itself, the `source` the store
/// adds as well as the writer's own: rule 1 holds for what the store
/// writes, not only what it's given.
#[test]
fn every_field_of_a_shape_is_described() {
    let fields = |shape: &yaml::Value| -> Vec<(String, Option<String>)> {
        match shape.get("fields") {
            Some(yaml::Value::List(fields)) => fields
                .iter()
                .map(|field| {
                    (
                        field
                            .get("name")
                            .and_then(yaml::Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                        field
                            .get("description")
                            .and_then(yaml::Value::as_str)
                            .filter(|text| !text.trim().is_empty())
                            .map(str::to_owned),
                    )
                })
                .collect(),
            other => panic!("no fields: {other:?}"),
        }
    };
    // A writer's schema with no source of its own: the store adds it.
    let given = crate::described::shape(
        "description: a type for the test\nfields:\n  - name: up\n    type: text\n    description: whether it's up\n",
    )
    .unwrap();
    let listed = fields(&given);
    assert!(listed.iter().any(|(name, _)| name == "source"));
    for (name, description) in &listed {
        assert!(description.is_some(), "{name} has no description");
    }
    // A type claimed with no schema: only source, described.
    let store = Store::new();
    let alone = store.shape(&Collection::of("network.Link.v1.state"));
    for (name, description) in fields(&alone) {
        assert!(description.is_some(), "{name} has no description");
    }
}

#[test]
fn a_conditions_source_is_kept_and_returned_and_doesnt_move_since() {
    let store = Store::new();
    let network = store.writer();
    store
        .claim(network, &[Collection::in_namespace("network")])
        .unwrap();
    store
        .describe(
            network,
            "network",
            "the node's links",
            &[("online".to_owned(), "whether a link is up".to_owned())],
        )
        .unwrap();
    let links = ["network.Link.v1.state/*".to_owned()];
    let set = store
        .set_condition_from(network, "network", "online", false, "no link", &links)
        .unwrap();
    assert_eq!(set.source, links);
    let watch = store.watch_all();
    let _snapshot = watch.recv().unwrap();
    let more = ["network.Route.v1.state/default:10.0.2.2#via".to_owned()];
    let again = store
        .set_condition_from(network, "network", "online", false, "no link", &more)
        .unwrap();
    assert_eq!(again.since, set.since);
    // After the snapshot, the conditions as they stood, then the change.
    let heard = watch
        .try_iter()
        .any(|event| matches!(&event, Event::Condition(c) if c.source == more));
    assert!(heard);
    assert_eq!(store.conditions(Some("network"))[0].source, more);
    // Each item is an address a reader can follow.
    assert!(more.iter().all(|item| crate::links::any(item).is_some()));
}

/// A schema whose `link` mark is none of record, document, condition or a type is
/// refused at claim, naming the mark.
#[test]
fn a_bad_link_mark_is_refused_at_claim() {
    let store = Store::new();
    let w = store.writer();
    let refused = store.claim_described(
        w,
        &[Collection::of("network.Link.v1.state")],
        "description: a link\nfields:\n  - name: peer\n    type: text\n    link: somewhere\n    description: its peer\n",
    );
    let why = format!("{:?}", refused.unwrap_err());
    assert!(why.contains("link:"), "{why}");
    // Below a field too: in a map, and in each map of a list.
    for nested in [
        "description: a link\nfields:\n  - name: run\n    type: map\n    fields:\n      - name: peer\n        type: text\n        link: somewhere\n        description: its peer\n    description: a run\n",
        "description: a link\nfields:\n  - name: turns\n    type: list\n    items:\n      type: map\n      fields:\n        - name: peer\n          type: text\n          link: somewhere\n          description: its peer\n    description: each turn\n",
    ] {
        let refused = store.claim_described(w, &[Collection::of("network.Link.v1.state")], nested);
        let why = format!("{:?}", refused.unwrap_err());
        assert!(why.contains("link: somewhere"), "{why}");
    }
    // A mark a walker would never find: on a map, on a list of maps, or
    // under items: alone.
    for silent in [
        "description: a link\nfields:\n  - name: run\n    type: map\n    link: record\n    fields:\n      - name: peer\n        type: text\n        description: its peer\n    description: a run\n",
        "description: a link\nfields:\n  - name: turns\n    type: list\n    link: record\n    items:\n      type: map\n      fields:\n        - name: peer\n          type: text\n          description: its peer\n    description: each turn\n",
        "description: a link\nfields:\n  - name: peers\n    type: list\n    items:\n      type: text\n      link: record\n    description: each peer\n",
    ] {
        let refused = store.claim_described(w, &[Collection::of("network.Link.v1.state")], silent);
        let why = format!("{:?}", refused.unwrap_err());
        assert!(why.contains("no field can hold an address"), "{why}");
    }
    assert!(
        store
            .claim_described(
                w,
                &[Collection::of("network.Link.v1.state")],
                "description: a link\nfields:\n  - name: peer\n    type: text\n    link: record\n    description: its peer\n",
            )
            .is_ok()
    );
}

/// Every way into what a reader is served refuses what doesn't describe
/// itself: a state, secret or unmarked claim, an intent with a lifetime, a
/// namespace and its conditions, a condition not declared; and what the
/// store adds itself, `source` and its own conditions, is described.
#[test]
fn every_way_in_refuses_the_undescribed() {
    let store = Store::new();
    let w = store.writer();
    let lab = |r#type: &str| Collection::new("lab", r#type);
    let refused = |result: Result<()>, words: &str| match result {
        Err(Error::Denied(why)) => assert!(why.contains(words), "{why}"),
        other => panic!("{other:?}, not a refusal saying {words:?}"),
    };
    let bare = "fields:\n  - name: up\n    type: text\n    description: whether it's up\n";
    let undescribed_field =
        "description: a type for the test\nfields:\n  - name: up\n    type: text\n";
    refused(
        store.claim_described(w, &[lab("lab.One.v1.state")], bare),
        "the type has no description",
    );
    refused(
        store.claim_described(w, &[lab("lab.One.v1.state")], undescribed_field),
        "up has no description",
    );
    refused(
        store.claim_unmarked_described(w, &[lab("lab.Two.v1.state")], bare),
        "the type has no description",
    );
    refused(
        store.claim_secret_described(w, &[lab("lab.Three.v1")], bare),
        "the type has no description",
    );
    refused(
        store.claim_intent(w, &[lab("lab.Ask.v1")], Some(Duration::from_secs(60)), bare),
        "the type has no description",
    );
    refused(
        store.claim_intent(
            w,
            &[lab("lab.Ask.v1")],
            Some(Duration::from_secs(60)),
            undescribed_field,
        ),
        "up has no description",
    );
    // Config, with no lifetime, is held to the same gate at its claim.
    refused(
        store.claim_intent(w, &[lab("lab.Setting.v1")], None, ""),
        "the type has no description",
    );
    refused(
        store.claim_intent(w, &[lab("lab.Setting.v1")], None, bare),
        "the type has no description",
    );
    refused(
        store.claim_intent(w, &[lab("lab.Setting.v1")], None, undescribed_field),
        "up has no description",
    );
    store
        .claim_intent(
            w,
            &[lab("lab.Setting.v1")],
            None,
            "description: a setting for the test\n",
        )
        .unwrap();
    // A namespace, and a condition, say what they are.
    store.claim(w, &[Collection::in_namespace("lab")]).unwrap();
    refused(store.describe(w, "lab", " ", &[]), "say what they are");
    refused(
        store.describe(
            w,
            "lab",
            "a namespace for the test",
            &[("up".to_owned(), String::new())],
        ),
        "say what they are",
    );
    // A condition nobody declared, the store's own name aside.
    assert!(matches!(
        store.set_condition(w, "lab", "up", true, ""),
        Err(Error::Denied(why)) if why.contains("isn't a condition lab declares")
    ));
    refused(
        store.own_condition("lab", "whatever", true, "", &[]),
        "isn't a condition lab declares",
    );
    // A part's condition in a namespace that doesn't say what it is:
    // refused, since only describing it declares one.
    assert!(matches!(
        store.set_condition(w, "lab", "up", true, ""),
        Err(Error::Denied(why)) if why.contains("describe it first")
    ));
    // The store's own may be set in any namespace: a program that waits on
    // a want nobody produces says so, unmet, where nobody described it.
    let gap = "waiting wants a, which nothing produces";
    store
        .own_condition("waiting", crate::SATISFIED, false, gap, &[])
        .unwrap();
    let waiting = store
        .conditions(Some("waiting"))
        .into_iter()
        .find(|c| c.name == crate::SATISFIED)
        .expect("waiting/satisfied set");
    assert!(!waiting.status);
    assert_eq!(waiting.reason, gap);
    // Said again unchanged, nothing is written.
    let watch = store.watch_all();
    while watch.try_recv().is_ok() {}
    store
        .own_condition("waiting", crate::SATISFIED, false, gap, &[])
        .unwrap();
    assert!(watch.try_recv().is_err());
    // A program's namespace, from its declaration's words, as the state
    // program gives them; an empty one refused.
    let watch = store.watch_all();
    store
        .describe_declared("carrier", "carries calls to members")
        .unwrap();
    // Said again with the same words: written once.
    store
        .describe_declared("carrier", "carries calls to members")
        .unwrap();
    let written: Vec<Event> = watch
        .try_iter()
        .filter(
            |e| matches!(e, Event::Created(r) | Event::Updated(r) if r.key.namespace() == "carrier"),
        )
        .collect();
    assert_eq!(written.len(), 1, "{written:?}");
    refused(store.describe_declared("loader", " "), "say what they are");
    // What the store adds is described.
    assert!(!crate::described::SOURCE.is_empty());
    for own in &crate::published::OWN {
        assert!(!own.description.trim().is_empty(), "{}", own.name);
    }
}

/// What the store publishes for a claimed type is the checked schema,
/// rendered: the same text whatever the writer's spacing, quoting or
/// comments, with `source` in it, and no other path inside the store
/// writes it.
#[test]
fn what_is_published_is_what_was_checked() {
    let store = Store::new();
    let w = store.writer();
    let links = Collection::of("lab.Link.v1.state");
    let written = "description:   a link\n# a comment the writer left\nfields:\n  - name: up\n    type: text\n    description: \"whether it's up\"\n";
    store
        .claim_described(w, std::slice::from_ref(&links), written)
        .unwrap();
    let key = Key::only("lab.Link.v1.state.schema");
    let published = String::from_utf8(store.get(&key).unwrap().spec).unwrap();
    let checked = crate::described::shape(written).unwrap();
    assert_eq!(
        published,
        format!("class: state\n{}", yaml::render(&checked))
    );
    assert!(published.contains("  - name: source\n"), "{published}");
    // Another writer claiming the schema's type, or writing it: refused.
    let other = store.writer();
    match store.claim(other, &[Collection::of("lab.Link.v1.state.schema")]) {
        Err(Error::Denied(why)) => assert!(why.contains("schema type"), "{why}"),
        other => panic!("{other:?}"),
    }
    match store.update(
        other,
        &key,
        1,
        b"class: state\ndescription: forged\n".to_vec(),
    ) {
        Err(Error::Denied(why)) => assert!(why.contains("is what the store publishes"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(
        String::from_utf8(store.get(&key).unwrap().spec).unwrap(),
        published
    );
}

/// The store's own conditions are its alone: no writer sets one, or
/// declares one with words of its own.
#[test]
fn no_writer_sets_or_declares_the_stores_own_conditions() {
    let store = Store::new();
    let w = store.writer();
    store.claim(w, &[Collection::in_namespace("lab")]).unwrap();
    for own in [crate::DESCRIBED, crate::SATISFIED] {
        match store.set_condition(w, "lab", own, true, "fine") {
            Err(Error::Denied(why)) => {
                assert!(why.contains("is the store's own condition"), "{why}")
            }
            other => panic!("{other:?}"),
        }
        match store.describe(
            w,
            "lab",
            "a namespace for the test",
            &[(own.to_owned(), "mine".to_owned())],
        ) {
            Err(Error::Denied(why)) => {
                assert!(why.contains("is the store's own condition"), "{why}")
            }
            other => panic!("{other:?}"),
        }
    }
    // The namespace's schema lists them in the store's words.
    store
        .describe(w, "lab", "a namespace for the test", &[])
        .unwrap();
    let schema = String::from_utf8(store.get(&Key::only("lab.schema")).unwrap().spec).unwrap();
    for own in &crate::published::OWN {
        assert!(schema.contains(own.description), "{schema}");
    }
}

/// No writer can claim or write a `.schema` record before or after the
/// type's claim; a claim again with another schema replaces what's served,
/// and the same one changes nothing.
#[test]
fn a_schema_record_is_the_checked_one_whatever_was_there() {
    let store = Store::new();
    let w = store.writer();
    let schema = Collection::of("lab.Link.v1.state.schema");
    let key = Key::only("lab.Link.v1.state.schema");
    match store.claim(w, std::slice::from_ref(&schema)) {
        Err(Error::Denied(why)) => assert!(why.contains("schema type"), "{why}"),
        other => panic!("{other:?}"),
    }
    match store.create(
        w,
        key.clone(),
        b"class: state\ndescription: forged\n".to_vec(),
    ) {
        Err(Error::Denied(why)) => assert!(why.contains("is what the store publishes"), "{why}"),
        other => panic!("{other:?}"),
    }
    let links = Collection::of("lab.Link.v1.state");
    let first = "description: a link\nfields:\n  - name: up\n    type: text\n    description: whether it's up\n";
    store
        .claim_described(w, std::slice::from_ref(&links), first)
        .unwrap();
    let served = |store: &Store| String::from_utf8(store.get(&key).unwrap().spec).unwrap();
    let rendered = |text: &str| {
        format!(
            "class: state\n{}",
            yaml::render(&crate::described::shape(text).unwrap())
        )
    };
    assert_eq!(served(&store), rendered(first));
    let version = store.get(&key).unwrap().version;
    match store.update(
        w,
        &key,
        version,
        b"class: state\ndescription: again\n".to_vec(),
    ) {
        Err(Error::Denied(why)) => assert!(why.contains("is what the store publishes"), "{why}"),
        other => panic!("{other:?}"),
    }
    match store.delete(w, &key, version) {
        Err(Error::Denied(why)) => assert!(why.contains("is what the store publishes"), "{why}"),
        other => panic!("{other:?}"),
    }
    // The same schema again: nothing changes.
    store
        .claim_described(w, std::slice::from_ref(&links), first)
        .unwrap();
    assert_eq!(store.get(&key).unwrap().version, version);
    // Another: what's served follows it.
    let second = "description: a link, again\nfields:\n  - name: up\n    type: text\n    description: whether it's up\n";
    store
        .claim_described(w, std::slice::from_ref(&links), second)
        .unwrap();
    assert_eq!(served(&store), rendered(second));
}

/// The gate reads the value that's published, at any depth: a field whose
/// name isn't its first key, a list indented otherwise, a nested field
/// with no description, and two documents.
#[test]
fn the_gate_reads_what_is_published() {
    let fields = crate::described::fields;
    for (schema, words) in [
        (
            "description: t\nfields:\n  - type: text\n    name: up\n",
            "up has no description",
        ),
        (
            "description: t\nfields:\n    - name: up\n      type: text\n",
            "up has no description",
        ),
        (
            "description: t\nfields:\n  - name: link\n    type: map\n    description: a link\n    fields:\n      - name: up\n        type: text\n",
            "link.up has no description",
        ),
        (
            "description: t\nfields:\n  - name: links\n    type: list\n    description: links\n    items:\n      type: map\n      fields:\n        - name: up\n          type: text\n",
            "links.up has no description",
        ),
        (
            "description: t\n---\ndescription: u\n",
            "it holds more than one document",
        ),
    ] {
        assert_eq!(fields(schema).unwrap_err(), words, "{schema}");
    }
    assert!(
        fields("description: t\nfields:\n  - type: text\n    name: up\n    description: whether it's up\n")
            .is_ok()
    );
}

/// A refused intent with a lifetime sets its namespace's `described`
/// unmet, as a refused state claim does.
#[test]
fn a_refused_intent_is_gated() {
    let store = Store::new();
    let w = store.writer();
    assert!(
        store
            .claim_intent(
                w,
                &[Collection::of("lab.Ask.v1")],
                Some(Duration::from_secs(60)),
                "fields:\n",
            )
            .is_err()
    );
    let described = store
        .conditions(Some("lab"))
        .into_iter()
        .find(|c| c.name == crate::DESCRIBED)
        .expect("lab/described set");
    assert!(!described.status);
    assert!(
        described.reason.contains("the type has no description"),
        "{}",
        described.reason
    );
}

/// A part cannot smuggle the store's own words into the schema it hands the
/// store at claim time: class, lifetime, mark, persist, holding, and
/// conditions belong to the store alone.
#[test]
fn a_part_cannot_write_the_stores_words() {
    let store = Store::new();
    let w = store.writer();
    let collection = Collection::of("lab.Forged.v1.state");
    for (word, line) in [
        ("persist", "persist: yes\n"),
        ("class", "class: intent\n"),
        ("mark", "mark: no\n"),
        ("lifetime", "lifetime: 60\n"),
        ("holding", "holding: yes\n"),
        (
            "conditions",
            "conditions:\n  - name: ready\n    description: forged\n",
        ),
    ] {
        let schema = format!(
            "{line}description: a forged type\ntype: map\nfields:\n  - name: up\n    type: text\n    description: whether it's up\n"
        );
        match store.claim_described(w, std::slice::from_ref(&collection), &schema) {
            Err(Error::Denied(why)) => {
                assert!(why.contains("lab.Forged.v1.state"), "{why}");
                assert!(why.contains(word), "{why}");
                assert!(why.contains("store's word"), "{why}");
            }
            other => panic!("expected refusal for store word `{word}`, got {other:?}"),
        }
    }
    assert!(
        store
            .get(&Key::only("lab.Forged.v1.state.schema"))
            .is_none()
    );
    // Secret and lifetime-intent claims refuse store words too.
    let secret = Collection::of("lab.Secret.v1");
    let ask = Collection::of("lab.Ask.v1");
    let forged = "persist: yes\ndescription: forged\n";
    assert!(matches!(
        store.claim_secret_described(w, &[secret], forged),
        Err(Error::Denied(why)) if why.contains("persist") && why.contains("store's word")
    ));
    assert!(matches!(
        store.claim_intent(w, &[ask], Some(Duration::from_secs(60)), forged),
        Err(Error::Denied(why)) if why.contains("persist") && why.contains("store's word")
    ));
}

/// Every schema refusal names the place and the word, and a bad value names
/// the word's allowed set: unknown words (including dead `enum` and
/// `permission`), wrong places (including top-field-only words at nested
/// depth and `items` under `items`), bad values, bad `progress` targets,
/// and config-kind-only words on non-config classes.
#[test]
fn the_schema_word_gate_refuses_unknown_misplaced_and_bad_values() {
    use crate::described::{Kind, check, fields, published};

    let field_schema = |extra: &str| {
        format!(
            "description: a type\ntype: map\nfields:\n  - name: rx\n    type: text\n{extra}    description: a field\n"
        )
    };

    // Unknown words at every place (including `items` under `items`).
    for (schema, expected) in [
        (
            "description: a type\nunknown: yes\n",
            "top: unknown isn't a schema word",
        ),
        (
            "description: a type\npermission: power\n",
            "top: permission isn't a schema word",
        ),
        (
            &field_schema("    shwon: yes\n"),
            "rx: shwon isn't a schema word",
        ),
        (
            &field_schema("    enum:\n      - a\n"),
            "rx: enum isn't a schema word",
        ),
        (
            "description: a type\nfields:\n  - name: run\n    type: map\n    description: a run\n    fields:\n      - name: peer\n        type: text\n        bogus: yes\n        description: a peer\n",
            "run.peer: bogus isn't a schema word",
        ),
        (
            "description: a type\nfields:\n  - name: grid\n    type: list\n    description: a grid\n    items:\n      type: list\n      items:\n        type: integer\n        bogus: 1\n",
            "grid.items.items: bogus isn't a schema word",
        ),
    ] {
        assert_eq!(fields(schema).unwrap_err(), expected, "{schema}");
    }

    // Words in the wrong place, including top-level-only field words nested.
    for (schema, expected) in [
        (
            "description: a type\nshown: yes\n",
            "top: shown isn't allowed at top",
        ),
        (
            &field_schema("    line: Node\n"),
            "rx: line isn't allowed at a top-level field",
        ),
        (
            "description: a type\nfields:\n  - name: run\n    type: map\n    description: a run\n    fields:\n      - name: up\n        type: text\n        shown: yes\n        description: whether up\n",
            "run.up: shown is only allowed on a top-level field",
        ),
        (
            "description: a type\nfields:\n  - name: run\n    type: map\n    description: a run\n    fields:\n      - name: up\n        type: text\n        value: fact\n        description: whether up\n",
            "run.up: value is only allowed on a top-level field",
        ),
        (
            "description: a type\nfields:\n  - name: run\n    type: map\n    description: a run\n    fields:\n      - name: up\n        type: text\n        good: true\n        description: whether up\n",
            "run.up: good is only allowed on a top-level field",
        ),
        (
            "description: a type\nfields:\n  - name: run\n    type: map\n    description: a run\n    fields:\n      - name: up\n        type: text\n        bad: false\n        description: whether up\n",
            "run.up: bad is only allowed on a top-level field",
        ),
        (
            "description: a type\nfields:\n  - name: run\n    type: map\n    description: a run\n    fields:\n      - name: done\n        type: integer\n        progress: total\n        description: done\n",
            "run.done: progress is only allowed on a top-level field",
        ),
        (
            "description: a type\nfields:\n  - name: peers\n    type: list\n    description: peers\n    items:\n      type: text\n      required: true\n",
            "peers.items: required isn't allowed at items",
        ),
    ] {
        assert_eq!(fields(schema).unwrap_err(), expected, "{schema}");
    }

    // Bad values: each refusal names the word's allowed set.
    for (schema, expected) in [
        (
            "description: a type\ntype: text\n",
            "top: type: text isn't map",
        ),
        (
            "description: a type\npermanent: no\n",
            "top: permanent: no isn't yes",
        ),
        (
            &field_schema("    shown: true\n"),
            "rx: shown: true isn't yes",
        ),
        (
            &field_schema("    value: measurment\n"),
            "rx: value: measurment isn't one of fact, measurement",
        ),
        (
            &field_schema("    required: yes\n"),
            "rx: required: yes isn't one of true, false",
        ),
        (
            &field_schema("    sensitive: false\n"),
            "rx: sensitive: false isn't true",
        ),
        (
            "description: a type\nfields:\n  - name: nested\n    type: map\n    description: nested fields\n    fields:\n      - name: status\n        type: text\n        description: a status\n        shareable: yes\n",
            "nested.status: shareable is only allowed on a top-level field",
        ),
        (
            &field_schema("    shareable: true\n"),
            "rx: shareable: true isn't yes or stand-in <kind>",
        ),
        (
            &field_schema("    shareable: stand-in\n"),
            "rx: shareable: stand-in isn't yes or stand-in <kind>",
        ),
        (
            &field_schema("    shareable: stand-in two words\n"),
            "rx: shareable: stand-in two words isn't yes or stand-in <kind>",
        ),
        (
            &field_schema("    min: low\n"),
            "rx: min: low isn't a whole number",
        ),
        (
            &field_schema("    max: high\n"),
            "rx: max: high isn't a whole number",
        ),
        (
            &field_schema("    choices: one\n"),
            "rx: choices isn't a list of texts",
        ),
        (
            "description: a type\nfields:\n  - name: x\n    type: bogus\n    description: x\n",
            "x: type: bogus isn't one of text, bool, integer, list, map",
        ),
    ] {
        assert_eq!(fields(schema).unwrap_err(), expected, "{schema}");
    }

    // `progress` must name another top-level field of the same schema (forward refs allowed).
    let good_progress = "description: a model\nfields:\n  - name: bytes\n    type: integer\n    progress: size\n    description: fetched\n  - name: size\n    type: integer\n    description: total\n";
    assert!(fields(good_progress).is_ok());
    assert_eq!(
        fields(&field_schema("    progress: missing\n")).unwrap_err(),
        "rx: progress: missing names no field of this schema"
    );
    assert_eq!(
        fields(&field_schema("    progress: rx\n")).unwrap_err(),
        "rx: progress: rx names itself, not another field"
    );

    // `permanent` and `grants` are restricted to config kinds.
    let permanent = "description: a kind\npermanent: yes\n";
    assert!(check(permanent, Kind::Config).is_ok());
    for non_config in [Kind::State, Kind::Secret, Kind::Ask] {
        assert_eq!(
            check(permanent, non_config).unwrap_err(),
            "top: permanent is only allowed on a config kind"
        );
    }
    let granting = "description: a kind\nfields:\n  - name: intents\n    type: list\n    items:\n      type: text\n    grants: x\n    description: intents\n";
    assert!(check(granting, Kind::Config).is_ok());
    for non_config in [Kind::State, Kind::Secret, Kind::Ask] {
        assert_eq!(
            check(granting, non_config).unwrap_err(),
            "intents: grants is only allowed on a config kind"
        );
    }

    // Store-published schemas: bad store values, wrong classes, namespace & condition checks.
    for (schema, expected) in [
        (
            "description: no class\n",
            "top: a published schema has a class: state, secret, intent, namespace",
        ),
        (
            "class: bogus\ndescription: bad class\n",
            "top: class: bogus isn't one of state, secret, intent, namespace",
        ),
        (
            "class: state\nmark: yes\ndescription: a state\n",
            "top: mark: yes isn't no",
        ),
        (
            "class: state\npersist: no\ndescription: a state\n",
            "top: persist: no isn't yes",
        ),
        (
            "class: state\nholding: no\ndescription: a state\n",
            "top: holding: no isn't yes",
        ),
        (
            "class: intent\nlifetime: soon\ndescription: an ask\n",
            "top: lifetime: soon isn't a number of seconds",
        ),
        (
            "class: state\nlifetime: 60\ndescription: a state\n",
            "top: lifetime is only allowed on an intent",
        ),
        (
            "class: secret\nmark: no\ndescription: a secret\n",
            "top: mark is only allowed on a state type",
        ),
        (
            "class: intent\npersist: yes\ndescription: a config kind\n",
            "top: persist is only allowed on a state type",
        ),
        (
            "class: state\npermanent: yes\ndescription: a state\n",
            "top: permanent is only allowed on a config kind",
        ),
        (
            "class: state\ndescription: a state\nconditions:\n  - name: ready\n    description: ready\n",
            "top: conditions isn't allowed at top",
        ),
        (
            "class: namespace\ndescription: a ns\nfields:\n  - name: x\n    description: x\n",
            "namespace: fields isn't allowed at a namespace",
        ),
        (
            "class: namespace\ndescription: a ns\nconditions:\n  - name: ready\n    description: ready\n    extra: yes\n",
            "conditions.ready: extra isn't a schema word",
        ),
    ] {
        assert_eq!(published(schema).unwrap_err(), expected, "{schema}");
    }

    // Valid store-built schemas: state (with mark, persist, holding), series, namespace, config kind.
    let store = Store::new();
    store.bound_series(crate::series::Bound {
        window: Duration::from_secs(3600),
        points: 100,
    });
    let w = store.writer();
    let link = Collection::of("lab.Link.v1.state");
    store
        .claim_unmarked_described(
            w,
            std::slice::from_ref(&link),
            "description: a link\ntype: map\nfields:\n  - name: rx\n    type: integer\n    value: measurement\n    unit: packets\n    shareable: yes\n    description: packets\n  - name: name\n    type: text\n    value: fact\n    shareable: stand-in link\n    description: name\n",
        )
        .unwrap();
    store.persist(w, std::slice::from_ref(&link)).unwrap();
    store.hold(w, std::slice::from_ref(&link)).unwrap();
    store
        .describe(
            w,
            "lab",
            "a lab namespace",
            &[("ready".to_owned(), "ready to serve".to_owned())],
        )
        .unwrap();
    for key in [
        Key::only("lab.Link.v1.state.schema"),
        Key::only("lab.Link.v1.state.series.schema"),
        Key::only("lab.schema"),
    ] {
        let spec = String::from_utf8(store.get(&key).unwrap().spec).unwrap();
        published(&spec).unwrap_or_else(|why| panic!("{key} failed: {why}\n{spec}"));
    }
    assert!(
        published(
            "class: intent\npermanent: yes\ndescription: a duty\ntype: map\nfields:\n  - name: intents\n    type: list\n    items:\n      type: text\n    grants: x\n    required: true\n    description: what it may run\n"
        )
        .is_ok()
    );
}

/// Every config kind's claim carries its schema, checked at any depth for
/// descriptions and marks, and published right at the claim; a changed
/// schema on a re-claim or restart replaces what's served.
#[test]
fn a_config_kind_claim_checks_depth_marks_and_publishes_at_claim() {
    let store = Store::new();
    let w = store.writer();
    let kind = Collection::of("lab.Setting.v1");
    let schema_key = Key::only("lab.Setting.v1.schema");

    let expect_refusal = |schema: &str, expected: &str| {
        assert_eq!(
            store.claim_intent(w, std::slice::from_ref(&kind), None, schema),
            Err(Error::Denied(expected.to_owned())),
            "{schema}"
        );
        assert!(!store.is_claimed(&kind));
        assert_eq!(store.get(&schema_key), None);
    };

    // No schema at all: refused naming the kind, and sets `described` unmet.
    expect_refusal(
        "",
        "lab.Setting.v1: its schema doesn't describe it: the type has no description",
    );
    let described = store
        .conditions(Some("lab"))
        .into_iter()
        .find(|c| c.name == crate::DESCRIBED)
        .expect("lab/described set");
    assert!(!described.status);
    assert_eq!(
        described.reason,
        "lab.Setting.v1: its schema doesn't describe it: the type has no description"
    );

    // Undescribed fields at every depth: nested map, list of maps, and list
    // of lists of maps.
    for (schema, why) in [
        (
            "description: a setting\ntype: map\nfields:\n  - name: outer\n    type: map\n    description: outer\n    fields:\n      - name: inner\n        type: text\n",
            "outer.inner has no description",
        ),
        (
            "description: a setting\ntype: map\nfields:\n  - name: routes\n    type: list\n    description: routes\n    items:\n      type: map\n      fields:\n        - name: via\n          type: text\n",
            "routes.via has no description",
        ),
        (
            "description: a setting\ntype: map\nfields:\n  - name: matrix\n    type: list\n    description: rows\n    items:\n      type: list\n      items:\n        type: map\n        fields:\n          - name: cell\n            type: text\n",
            "matrix.cell has no description",
        ),
        // Bad link mark value at depth.
        (
            "description: a setting\ntype: map\nfields:\n  - name: routes\n    type: list\n    description: routes\n    items:\n      type: map\n      fields:\n        - name: via\n          type: text\n          link: bogus\n          description: next hop\n",
            "link: bogus must be record, document, condition or a type's name",
        ),
        // Valid link mark placed where no field can hold an address, at depth.
        (
            "description: a setting\ntype: map\nfields:\n  - name: outer\n    type: map\n    description: outer\n    fields:\n      - name: inner\n        type: map\n        link: record\n        description: inner map\n        fields:\n          - name: x\n            type: text\n            description: x\n",
            "a link mark sits where no field can hold an address: on a map, on a list of maps or of lists, or under items: alone",
        ),
        (
            "description: a setting\ntype: map\nfields:\n  - name: routes\n    type: list\n    link: record\n    description: routes\n    items:\n      type: map\n      fields:\n        - name: via\n          type: text\n          description: next hop\n",
            "a link mark sits where no field can hold an address: on a map, on a list of maps or of lists, or under items: alone",
        ),
        (
            "description: a setting\ntype: map\nfields:\n  - name: targets\n    type: list\n    description: targets\n    items:\n      type: text\n      link: record\n",
            "a link mark sits where no field can hold an address: on a map, on a list of maps or of lists, or under items: alone",
        ),
        // Bad grants mark at depth.
        (
            "description: a setting\ntype: map\nfields:\n  - name: outer\n    type: map\n    description: outer\n    fields:\n      - name: allow\n        type: list\n        grants: w\n        description: allowed\n        items:\n          type: text\n",
            "grants: w grants nothing: a grants mark says x",
        ),
        // Bad permanent value.
        (
            "permanent: true\ndescription: a setting\ntype: map\nfields:\n",
            "permanent: true says nothing: a permanent kind says yes",
        ),
    ] {
        expect_refusal(
            schema,
            &format!("lab.Setting.v1: its schema doesn't describe it: {why}"),
        );
    }

    // Valid schema with permanent, a description holding `: `, comments,
    // nested link and grants marks: checked, rendered, and published right
    // at the claim.
    let raw = "permanent: yes\ndescription: a setting: with a colon\n# comment\ntype: map\nfields:\n  - name: routes\n    type: list\n    description: routes\n    items:\n      type: map\n      fields:\n        - name: target\n          type: text\n          link: record\n          description: where it points\n  - name: intents\n    type: list\n    items:\n      type: text\n    grants: x\n    description: intents it grants\n";
    store
        .claim_intent(w, std::slice::from_ref(&kind), None, raw)
        .unwrap();
    let published = store
        .get(&schema_key)
        .expect("schema published right after claim");
    assert_eq!(published.version, 1);
    let text = String::from_utf8(published.spec).unwrap();
    assert!(
        text.starts_with(
            "class: intent\npermanent: yes\ndescription: \"a setting: with a colon\"\ntype: map\n"
        ),
        "{text}"
    );
    assert!(!text.contains("# comment"), "{text}");

    // Same schema again by the same writer: unchanged.
    store
        .claim_intent(w, std::slice::from_ref(&kind), None, raw)
        .unwrap();
    assert_eq!(store.get(&schema_key).unwrap().version, 1);

    // Changed schema by the same writer: updates what's served.
    let watch = store.watch(&schema_key.collection());
    let _ = watch.try_recv(); // opening snapshot
    let changed = "description: a setting, updated\ntype: map\nfields:\n  - name: name\n    type: text\n    description: its name\n";
    store
        .claim_intent(w, std::slice::from_ref(&kind), None, changed)
        .unwrap();
    let updated = store.get(&schema_key).unwrap();
    assert_eq!(updated.version, 2);
    assert_eq!(
        String::from_utf8(updated.spec.clone()).unwrap(),
        format!("class: intent\n{changed}")
    );
    assert_eq!(watch.try_recv().unwrap(), Event::Updated(updated.clone()));

    // Restarted owner (after release) with a new schema serves the new one.
    // Until then the schema its records were written to stays.
    store.release(w);
    assert_eq!(store.get(&schema_key), Some(updated));
    let restarted = store.writer();
    let v3 = "description: restarted owner\ntype: map\nfields:\n  - name: name\n    type: text\n    description: its name\n";
    store
        .claim_intent(restarted, std::slice::from_ref(&kind), None, v3)
        .unwrap();
    assert_eq!(
        String::from_utf8(store.get(&schema_key).unwrap().spec).unwrap(),
        format!("class: intent\n{v3}")
    );

    // Restore never smuggles a `.schema` record into the store.
    let forged = Key::only("lab.Forged.v1.schema");
    store.restore(vec![(forged.clone(), b"class: intent\n".to_vec())]);
    assert_eq!(store.get(&forged), None);
}

/// No writer — neither a kind's owner nor another writer — may claim any
/// `.schema` type through any claim method or create, update or delete any
/// `.schema` record.
#[test]
fn no_writer_claims_or_writes_any_schema_record() {
    let store = Store::new();
    let owner = store.writer();
    let other = store.writer();
    let kind = Collection::of("lab.Setting.v1");
    let schema = "description: a setting\ntype: map\nfields:\n  - name: name\n    type: text\n    description: its name\n";
    store
        .claim_intent(owner, std::slice::from_ref(&kind), None, schema)
        .unwrap();
    let schema_key = Key::only("lab.Setting.v1.schema");
    let original = store
        .get(&schema_key)
        .expect("schema published at claim")
        .spec;

    let schema_types = [
        Collection::of("lab.Setting.v1.schema"),
        Collection::of("lab.Setting.v1.state.schema"),
        Collection::of("lab.schema"),
        Collection::of("lab.Setting.v1.state.series.schema"),
    ];
    for writer in [owner, other] {
        for r#type in &schema_types {
            for attempt in [
                store.claim(writer, std::slice::from_ref(r#type)),
                store.claim_described(writer, std::slice::from_ref(r#type), schema),
                store.claim_unmarked_described(writer, std::slice::from_ref(r#type), schema),
                store.claim_secret_described(writer, std::slice::from_ref(r#type), schema),
                store.claim_intent(writer, std::slice::from_ref(r#type), None, schema),
                store.claim_intent(
                    writer,
                    std::slice::from_ref(r#type),
                    Some(Duration::from_secs(60)),
                    schema,
                ),
            ] {
                assert_eq!(
                    attempt,
                    Err(Error::Denied(format!(
                        "{type} is a schema type, which the store publishes itself: no writer claims it"
                    ))),
                    "{type}"
                );
            }
        }
    }

    let schema_keys = [
        schema_key.clone(),
        Key::of("lab.Setting.v1.schema", "other"),
        Key::only("lab.Unclaimed.v1.schema"),
        Key::only("lab.schema"),
    ];
    for writer in [owner, other] {
        for key in &schema_keys {
            let expected = Err(Error::Denied(format!(
                "{key} is what the store publishes, from what was checked: no one writes it"
            )));
            assert_eq!(
                store
                    .create(writer, key.clone(), b"class: intent\n".to_vec())
                    .map(|_| ()),
                expected
            );
            assert_eq!(
                store
                    .update(writer, key, 1, b"class: intent\n".to_vec())
                    .map(|_| ()),
                expected
            );
            assert_eq!(store.delete(writer, key, 1), expected);
        }
    }

    assert_eq!(store.get(&schema_key).unwrap().spec, original);
}

#[test]
fn reclaiming_a_type_keeps_the_stores_own_marks_once() {
    let store = Store::new();
    let writer = store.writer();
    let files = &[Collection::of("lab.File.v1.state")];
    let key = Key::only("lab.File.v1.state.schema");
    let schema = "description: a file\nhistory: entry\n";
    store.claim_described(writer, files, schema).unwrap();
    store.persist(writer, files).unwrap();
    store.hold(writer, files).unwrap();
    let original = store.get(&key).unwrap();
    let other = store.writer();
    for description in [
        schema,
        "description: another writer's file\nhistory: proposal\n",
    ] {
        assert_eq!(
            store.claim_described(other, files, description),
            Err(Error::Claimed(files[0].clone()))
        );
        assert_eq!(store.get(&key).unwrap(), original);
    }
    store.claim_described(writer, files, schema).unwrap();
    assert_eq!(store.get(&key).unwrap(), original);
    store
        .claim_described(
            writer,
            files,
            "description: a newer file\nhistory: proposal\n",
        )
        .unwrap();
    let current = store.get(&key).unwrap();
    assert_eq!(current.version, original.version + 1);
    let text = String::from_utf8(current.spec).unwrap();
    assert!(text.contains("history: proposal\n"));
    assert_eq!(text.matches("persist: yes").count(), 1);
    assert_eq!(text.matches(HOLDING).count(), 1);
    crate::described::published(&text).unwrap();
}

#[test]
fn history_marks_belong_to_state_and_discard_first_needs_a_top_level_scalar() {
    use crate::described::{Kind, check};
    for mark in [
        "history: proposal",
        "history: entry",
        "retention: 0",
        "retention: 3",
    ] {
        let schema = format!("description: a result\n{mark}\n");
        check(&schema, Kind::State).unwrap();
        for kind in [Kind::Secret, Kind::Config, Kind::Ask] {
            let refusal = check(&schema, kind).unwrap_err();
            assert!(
                refusal.contains("only allowed on a state type"),
                "{refusal}"
            );
        }
    }
    for mark in ["history: forever", "retention: 4", "retention: -1"] {
        let schema = format!("description: a result\n{mark}\n");
        let refusal = check(&schema, Kind::State).unwrap_err();
        assert!(refusal.contains(mark), "{refusal}");
    }
    let scalar = "description: a result\nfields:\n  - name: status\n    type: text\n    description: outcome\n    discard-first: pending\n";
    check(scalar, Kind::State).unwrap();
    assert!(
        check(scalar, Kind::Config)
            .unwrap_err()
            .contains("only allowed on a state type")
    );
    assert!(
        check(&scalar.replace("type: text", "type: map"), Kind::State)
            .unwrap_err()
            .contains("needs a scalar field")
    );
    let nested = "description: a result\nfields:\n  - name: inner\n    type: map\n    description: result\n    fields:\n      - name: status\n        type: text\n        description: outcome\n        discard-first: pending\n";
    assert!(
        check(nested, Kind::State)
            .unwrap_err()
            .contains("top-level field")
    );
}

#[test]
fn a_type_can_only_be_claimed_in_its_exact_namespace() {
    let store = Store::new();
    let writer = store.writer();
    let kind = "lab.tools.remote.Test.v1.state";
    for namespace in ["lab", "lab.tools", "lab.tools.other", "other"] {
        assert!(
            matches!(
                store.claim_described(
                    writer,
                    &[Collection::new(namespace, kind)],
                    "description: a test\n"
                ),
                Err(Error::Denied(_))
            ),
            "{namespace}"
        );
    }
    let own = Collection::new("lab.tools.remote", kind);
    store
        .claim_described(writer, std::slice::from_ref(&own), "description: a test\n")
        .unwrap();
    assert_eq!(
        store.claim_described(
            store.writer(),
            std::slice::from_ref(&own),
            "description: another\n"
        ),
        Err(Error::Claimed(own))
    );
}

#[test]
fn a_series_obeys_the_current_description_even_for_older_points() {
    let store = Store::new();
    store.bound_series(crate::series::Bound {
        window: Duration::from_secs(3600),
        points: 100,
    });
    let ty = "lab.sensors.Reading.v1.telemetry";
    let key = Key::new("lab.sensors", ty, "west");
    let series = Key::new("lab.sensors", &format!("{ty}.series"), "west");
    let schema = Key::new("lab.sensors", &format!("{ty}.series.schema"), "default");
    let writer = store.writer();
    let publish = |mark: &str| {
        let description = format!(
            "description: a gauge\nfields:\n  - name: rate\n    type: integer\n    value: measurement\n    description: flow\n  - name: depth\n    type: integer\n    description: water depth\n    {mark}\n"
        );
        store
            .claim_described(writer, &[key.collection()], &description)
            .unwrap();
    };
    let text = |key| String::from_utf8(store.get(key).unwrap().spec).unwrap();
    publish("value: measurement");
    store
        .create(writer, key.clone(), b"rate: 3\ndepth: 47\n".to_vec())
        .unwrap();
    assert!(text(&series).contains("value: 47"));
    for mark in ["value: measurement\n    sensitive: true", "value: fact"] {
        publish(mark);
        assert!(!text(&schema).contains("name: depth"));
        let answer = text(&series);
        assert!(answer.contains("value: 3"), "{answer}");
        assert!(
            !answer.contains("depth:") && !answer.contains("value: 47"),
            "{answer}"
        );
    }
}

#[test]
fn history_waits_for_the_same_declared_unit_before_releasing_an_old_number() {
    let ns = "lab.remote";
    let ty = "lab.remote.Dose.v2.telemetry";
    let target = Collection::new(ns, ty);
    let types = std::slice::from_ref(&target);
    let key = Key::new(ns, ty, "west:row/1");
    let schema_key = Key::new(ns, &format!("{ty}.schema"), "default");
    let schema = |unit| {
        format!(
            "description: delivered amount\ntype: map\nfields:\n  - name: amount\n    type: integer\n    description: amount\n    value: measurement\n    unit: {unit}\n"
        )
    };
    let old = Store::new();
    let w = old.writer();
    old.claim_described(w, types, &schema("milliliters"))
        .unwrap();
    old.persist(w, types).unwrap();
    let snapshot = vec![
        (key.clone(), b"amount: 7\n".to_vec()),
        (schema_key.clone(), old.get(&schema_key).unwrap().spec),
    ];
    let new = Store::new();
    new.restore(snapshot.clone());
    assert!(
        new.get(&schema_key).is_none(),
        "historical metadata became a live declaration"
    );
    assert!(
        new.get(&key).is_none(),
        "unclaimed history became a live observation"
    );
    let owner = new.writer();
    assert!(
        new.claim_described(owner, types, &schema("liters"))
            .is_err()
    );
    assert!(new.get(&key).is_none());
    new.claim_described(owner, types, &schema("milliliters"))
        .unwrap();
    assert!(new.get(&key).is_none());
    new.persist(owner, types).unwrap();
    assert_eq!(new.get(&key).unwrap().spec, b"amount: 7\n");
    new.release(owner);
    let replacement = new.writer();
    assert!(
        new.claim_described(replacement, types, &schema("liters"))
            .is_err()
    );
    assert!(
        new.claim_secret_described(replacement, types, "description: secret\n")
            .is_err()
    );
    assert!(
        new.claim_intent(replacement, types, None, "description: configuration\n")
            .is_err()
    );
    new.claim_described(replacement, types, &schema("milliliters"))
        .unwrap();
    assert_eq!(new.get(&key).unwrap().spec, b"amount: 7\n");
    let changed = Store::new();
    let owner = changed.writer();
    changed
        .claim_described(owner, types, &schema("liters"))
        .unwrap();
    changed.persist(owner, types).unwrap();
    changed.restore(snapshot);
    assert!(
        changed.get(&key).is_none(),
        "a later restore must also check units"
    );
}

#[test]
fn reclaim_can_protect_a_retained_field_but_cannot_change_its_meaning_or_unmask_it() {
    let ns = "lab.remote";
    let ty = "lab.remote.Flow.v2.telemetry";
    let types = [Collection::new(ns, ty)];
    let key = Key::new(ns, ty, "west:1/2");
    let schema = Key::new(ns, &format!("{ty}.schema"), "default");
    let fields = "description: volume\ntype: map\nfields:\n  - name: amount\n    type: integer\n    value: measurement\n    unit: milliliters\n    description: volume\n";
    let stricter = format!("{fields}    sensitive: true\n");
    let old = Store::new();
    let writer = old.writer();
    old.claim_described(writer, &types, fields).unwrap();
    old.persist(writer, &types).unwrap();
    let snapshot = vec![
        (key.clone(), b"amount: 7\n".to_vec()),
        (schema.clone(), old.get(&schema).unwrap().spec),
    ];

    for restore_first in [true, false] {
        let store = Store::new();
        let owner = store.writer();
        if restore_first {
            store.restore(snapshot.clone());
            let changed = stricter.replace("milliliters", "liters");
            assert!(store.claim_described(owner, &types, &changed).is_err());
            assert!(store.get(&key).is_none());
        }
        store.claim_described(owner, &types, &stricter).unwrap();
        store.persist(owner, &types).unwrap();
        if !restore_first {
            store.restore(snapshot.clone());
        }
        store.release(owner);
        let owner = store.writer();
        assert!(store.claim_described(owner, &types, fields).is_err());
        assert_eq!(store.get(&key).unwrap().spec, b"amount: 7\n");
        let masked = store.sensitive().mask(store.get(&key).unwrap());
        assert!(
            String::from_utf8(masked.spec)
                .unwrap()
                .contains(sensitive::MASK)
        );
        let protected = store.get(&schema).unwrap().spec;
        assert!(!Store::preserves_declaration(&protected, &snapshot[1].1));
        assert!(!Store::preserves_declaration(
            &snapshot[1].1,
            &[protected.as_slice(), b"\n"].concat()
        ));
    }
}

#[test]
fn continuity_decisions() {
    use std::fmt::Write;
    let ns = "lab.remote";
    let ty = "lab.remote.Fluid.v2.telemetry";
    let fields = "description: volume\ntype: map\nfields:\n  - name: amount\n    type: integer\n    value: measurement\n    unit: milliliters\n    description: volume\n";
    let saved = Store::new();
    let owner = saved.writer();
    let old = [Collection::new(ns, ty)];
    saved.claim_described(owner, &old, fields).unwrap();
    saved.persist(owner, &old).unwrap();
    let id = "west:1/2";
    let label = Key::new(ns, &format!("{ty}.schema"), "default");
    // Freeze the declaration independently of today's publisher. Building
    // both ends from this tree would miss a change to a generated field.
    let old_schema = r#"class: state
description: volume
type: map
fields:
  - name: amount
    type: integer
    value: measurement
    unit: milliliters
    description: volume
  - name: source
    type: text
    description: "what caused this record: the address of its nearest cause, or kernel when nothing configured it"
    value: fact
    link: record
persist: yes
"#;
    assert_eq!(
        String::from_utf8(saved.get(&label).unwrap().spec).unwrap(),
        old_schema
    );
    // A writer that explicitly adds a role really does change the
    // declaration. Keep rejecting that change at the same address.
    let explicit = old_schema
        .strip_prefix("class: state\n")
        .unwrap()
        .strip_suffix("persist: yes\n")
        .unwrap()
        .replace("name: source\n", "name: source\n    relation: cause\n");
    let mut out = String::from("order\trelation\tpersist\tvalid\treverse\tvisible\n");
    for order in 0..3 {
        for relation in 0..4 {
            for persist in [false, true] {
                for valid in [false, true] {
                    for reverse in [false, true] {
                        let db = Store::new();
                        let owner = db.writer();
                        let mut batch = vec![
                            (label.clone(), old_schema.as_bytes().to_vec()),
                            (
                                Key::new(ns, ty, id),
                                if valid {
                                    b"amount: 7\n".to_vec()
                                } else {
                                    b"extra: 8\n".to_vec()
                                },
                            ),
                        ];
                        if reverse {
                            batch.reverse();
                        }
                        if order == 0 {
                            db.restore(batch.clone());
                            assert!(db.get(&Key::new(ns, ty, id)).is_none());
                            assert!(db.get(&label).is_none());
                        }
                        let name = if relation == 2 {
                            "lab.remote.Fluid.v2.reading"
                        } else {
                            ty
                        };
                        let current = [Collection::new(ns, name)];
                        let key = Key::new(ns, name, id);
                        let schema = match relation {
                            1 => fields.replace("milliliters", "liters"),
                            3 => explicit.clone(),
                            _ => fields.to_owned(),
                        };
                        let claimed = db.claim_described(owner, &current, &schema).is_ok();
                        assert_eq!(claimed, order != 0 || !matches!(relation, 1 | 3));
                        if claimed && persist {
                            db.persist(owner, &current).unwrap();
                        }
                        if order == 2 {
                            db.create(owner, key.clone(), b"amount: 9\n".to_vec())
                                .unwrap();
                        }
                        if order != 0 {
                            db.restore(batch);
                        }
                        let actual = db
                            .get(&key)
                            .map(|row| Read::of(&row.spec).get("amount").unwrap().to_owned())
                            .unwrap_or_else(|| "-".into());
                        let expected = if order == 2 {
                            "9"
                        } else if relation == 0 && valid && persist {
                            "7"
                        } else {
                            "-"
                        };
                        assert_eq!(actual, expected);
                        writeln!(
                            out,
                            "{order}\t{relation}\t{persist}\t{valid}\t{reverse}\t{actual}"
                        )
                        .unwrap();
                    }
                }
            }
        }
    }
    // Exercise the actual recovery report at both startup orders. Only
    // an admitted reader of the old contract may recover the saved row,
    // however it now asks a client to show it.
    for mask in 0_u8..=255 {
        let bit = |i: u8| mask & (1 << i) != 0;
        let db = Store::new();
        let writer = db.writer();
        let key = Key::new(ns, ty, id);
        let row = if bit(4) { "other: 7\n" } else { "amount: 7\n" };
        let rows = vec![
            (label.clone(), old_schema.as_bytes().to_vec()),
            (key.clone(), row.as_bytes().to_vec()),
        ];
        let mut schema = fields.to_owned();
        if !bit(7) {
            schema.push_str(
                "  - name: note\n    type: text\n    value: fact\n    description: Label\n",
            );
        }
        if bit(6) {
            schema = schema
                .replace("type: map", "tab: Lab\nlabel: sample\ntype: map")
                .replace("unit: mill", "shown: yes\n    good: 7\n    unit: mill");
        }
        if bit(1) {
            writeln!(
                schema,
                "predecessors: {}",
                Store::declaration_digest(old_schema.as_bytes())
            )
            .unwrap();
        }
        if bit(2) {
            schema = schema.replace("milliliters", "liters");
        }
        if bit(0) && bit(5) {
            db.restore_history(rows.clone());
        }
        if db.claim_described(writer, &old, &schema).is_ok() && bit(3) {
            db.persist(writer, &old).unwrap();
        }
        if !bit(0) && bit(5) {
            db.restore_history(rows);
        }
        let confirmed = crate::client::Restored::check(&db.conditions(Some("node"))).is_ok();
        let recovered = db.get(&key).is_some_and(|r| r.spec == b"amount: 7\n");
        let expected = (bit(1) || bit(7)) && !bit(2) && bit(3) && !bit(4) && bit(5);
        assert_eq!((recovered, confirmed), (expected, expected), "case {mask}");
        writeln!(out, "upgrade\t{mask}\t{recovered}\t{confirmed}").unwrap();
    }
    if let Some(path) = std::env::var_os("CONTINUITY_OUT") {
        std::fs::write(path, out).unwrap();
    }
}

#[test]
fn a_historical_value_stays_masked_while_its_writer_is_absent() {
    let saved = sensitive::salt(
        "dose: private\ncount: 7\n",
        &["dose".to_owned()].into(),
        None,
    );
    let record = Record {
        key: Key::of("history.Object.v1.state", "object"),
        version: 1,
        spec: format!("blob\n{saved}").into_bytes(),
        phase: Phase::Active,
        finalizers: Vec::new(),
    };
    let store = Store::new();
    let shown = String::from_utf8(store.sensitive().mask(record.clone()).spec).unwrap();
    assert_eq!(
        shown,
        format!("blob\ndose: {}\ncount: 7\n", sensitive::MASK)
    );
    let mut ordinary = record.clone();
    ordinary.key = Key::of("lab.Row.v1", "object");
    assert_eq!(store.sensitive().mask(ordinary).spec, record.spec);
}

#[test]
fn legacy_history_waits_for_a_writer_and_checks_the_whole_collection() {
    let ns = "lab.remote";
    let ty = "lab.remote.Flow.v1.telemetry";
    let types = [Collection::new(ns, ty)];
    let schema = "description: flow\ntype: map\nfields:\n  - name: rate\n    type: integer\n    description: rate\n";
    let row = (Key::new(ns, ty, "a"), b"rate: 7\n".to_vec());
    let store = Store::new();
    let writer = store.writer();
    store.restore(vec![row.clone()]);
    assert!(store.get(&row.0).is_none());
    assert!(!store.persists(&types[0]));
    assert!(store.claim_intent(writer, &types, None, schema).is_err());
    assert!(
        store
            .claim_secret_described(writer, &types, schema)
            .is_err()
    );
    store.claim_described(writer, &types, schema).unwrap();
    assert!(store.get(&row.0).is_none());
    store.persist(writer, &types).unwrap();
    assert_eq!(store.get(&row.0).unwrap().spec, row.1);

    let db = Store::new();
    let writer = db.writer();
    db.claim_described(writer, &types, schema).unwrap();
    let invalid = (Key::new(ns, ty, "b"), b"extra: 8\n".to_vec());
    db.restore(vec![row.clone(), invalid.clone()]);
    assert!(!db.persists(&types[0]));
    assert!(db.get(&row.0).is_none() && db.get(&invalid.0).is_none());
    db.persist(writer, &types).unwrap();
    let publication = Key::new(ns, &format!("{ty}.schema"), "default");
    let declaration = (publication.clone(), db.get(&publication).unwrap().spec);
    db.restore(vec![row.clone(), declaration.clone(), declaration]);
    assert!(db.get(&row.0).is_none());
}
