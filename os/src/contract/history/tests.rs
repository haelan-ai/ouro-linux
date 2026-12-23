// SPDX-License-Identifier: MPL-2.0

use std::collections::BTreeMap;

use super::*;

fn config(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(address, spec)| (address.to_string(), spec.to_string()))
        .collect()
}

#[test]
fn a_missing_saved_object_is_never_an_empty_recovery() {
    let mut history = History::new();
    let records = config(&[("a", "first"), ("b", "second")]);
    let (head, _) = history
        .record(
            &BTreeMap::new(),
            Header {
                records: Some(records.clone()),
                ..Header::default()
            },
        )
        .unwrap();
    assert_eq!(history.recovery_snapshot(&head).unwrap(), records);
    let tree = history.change(&head).unwrap().records.unwrap();
    let blob = Object::Blob("second".into()).hash();
    let value = history.objects.remove(&blob).unwrap();
    assert!(history.recovery_snapshot(&head).is_err());
    history.objects.insert(blob, value);
    history.objects.remove(&tree);
    assert!(history.recovery_snapshot(&head).is_err());
    history.objects.remove(&head);
    assert!(history.recovery_snapshot(&head).is_err());

    let mut empty = History::new();
    let (head, _) = empty
        .record(&config(&[("key", "value")]), Header::default())
        .unwrap();
    assert!(empty.recovery_snapshot(&head).unwrap().is_empty());
}

#[test]
fn changes_chain_by_hash_and_say_what_changed() {
    let mut history = History::new();
    let (first, _) = history
        .record(
            &config(&[("network.Link.v1.configuration/eth0", "dhcp: true\n")]),
            Header {
                requester: "admin".into(),
                time: 1,
                intent: None,
                observed: None,
                ..Header::default()
            },
        )
        .unwrap();
    // The same config again changes nothing: no change.
    assert!(
        history
            .record(
                &config(&[("network.Link.v1.configuration/eth0", "dhcp: true\n")]),
                Header {
                    requester: "admin".into(),
                    time: 2,
                    intent: None,
                    observed: None,
                    ..Header::default()
                }
            )
            .is_none()
    );
    let (second, _) = history
        .record(
            &config(&[("network.Link.v1.configuration/eth0", "dhcp: false\n")]),
            Header {
                requester: "ops".into(),
                time: 3,
                intent: None,
                observed: None,
                ..Header::default()
            },
        )
        .unwrap();
    let (reboot, _) = history
        .record(
            &config(&[("network.Link.v1.configuration/eth0", "dhcp: false\n")]),
            Header {
                requester: "ops".into(),
                time: 4,
                intent: Some("node.Reboot.v1.action/4.9".into()),
                ..Header::default()
            },
        )
        .unwrap();

    let change = history.change(&second).unwrap();
    assert_eq!((change.number, change.parent), (2, Some(first)));
    assert_eq!(
        history.differences(&second),
        [Difference {
            address: "network.Link.v1.configuration/eth0".into(),
            before: Some("dhcp: true\n".into()),
            after: Some("dhcp: false\n".into()),
        }]
    );
    assert!(history.differences(&reboot).is_empty());
    assert_eq!(history.numbered(3).map(|(hash, _)| hash), Some(reboot));
    assert_eq!(
        history.config(&history.change(&first).unwrap().tree)["network.Link.v1.configuration/eth0"],
        "dhcp: true\n"
    );
}

#[test]
fn objects_encode_and_decode_the_same() {
    let change = Object::Change(Box::new(Change {
        number: 7,
        parent: Some(Hash::of(b"x")),
        tree: Hash::of(b"y"),
        time: 1_797_120_000,
        requester: "admin".into(),
        intent: Some("node.Reboot.v1.action/1.2".into()),
        verdicts: vec!["network.Link.v1.configuration/eth0: accepted".into()],
        observed: Some(Hash::of(b"o")),
        signer: Some("admin".into()),
        memory: Some(Hash::of(b"r")),
        based_on: Some("a1b2".into()),
        records: Some(Hash::of(b"p")),
    }));
    assert_eq!(Object::decode(&change.encode()), Some(change.clone()));
    let tree = Object::Tree(BTreeMap::from([("a.B.v1/c".to_owned(), Hash::of(b"z"))]));
    assert_eq!(Object::decode(&tree.encode()), Some(tree));
    assert_eq!(
        Hash::parse(&Hash::of(b"q").to_string()),
        Some(Hash::of(b"q"))
    );
}

#[test]
fn segments_read_back_and_carry_on_when_the_oldest_is_dropped() {
    let mut history = History::new();
    let mut segments = vec![vec![0u8; 4096], vec![0u8; 4096]];
    // Written as the config program writes: the first segment, then the
    // second once the first is full, starting from the head whole.
    let (first, objects) = history
        .record(
            &config(&[("time.Sync.v1.configuration", "servers:\n- a\n")]),
            Header {
                requester: "admin".into(),
                time: 1,
                intent: None,
                observed: None,
                ..Header::default()
            },
        )
        .unwrap();
    let mut first_segment = segment::header(0, [0; 32]);
    for object in &objects {
        first_segment.extend(segment::frame(object));
    }
    segments[0][..first_segment.len()].copy_from_slice(&first_segment);
    let (second, objects) = history
        .record(
            &config(&[("time.Sync.v1.configuration", "servers:\n- b\n")]),
            Header {
                requester: "admin".into(),
                time: 2,
                intent: None,
                observed: None,
                ..Header::default()
            },
        )
        .unwrap();
    let mut second_segment = segment::header(1, [0; 32]);
    for object in history.snapshot(&first).iter().chain(&objects) {
        second_segment.extend(segment::frame(object));
    }
    segments[1][..second_segment.len()].copy_from_slice(&second_segment);

    let mut read = History::new();
    for segment in segment::order(&segments) {
        for object in segment.objects {
            read.insert(&object).unwrap();
        }
    }
    assert_eq!(read.head(), Some(second));
    assert_eq!(read.differences(&second).len(), 1);

    // The oldest dropped: the second segment alone still reads, from the
    // change it carries on from.
    segments[0] = vec![0u8; 4096];
    let mut shallow = History::new();
    for segment in segment::order(&segments) {
        for object in segment.objects {
            shallow.insert(&object).unwrap();
        }
    }
    assert_eq!(shallow.head(), Some(second));
    assert_eq!(
        shallow.differences(&second)[0].before.as_deref(),
        Some("servers:\n- a\n")
    );
}

#[test]
fn a_mark_is_a_change_even_with_the_config_the_same() {
    let mut history = History::new();
    let same = config(&[("time.Sync.v1.configuration", "servers:\n- a\n")]);
    history
        .record(
            &same,
            Header {
                requester: "admin".into(),
                time: 1,
                intent: None,
                observed: None,
                ..Header::default()
            },
        )
        .unwrap();
    let (mark, _) = history
        .record(
            &same,
            Header {
                requester: "history".into(),
                time: 2,
                intent: None,
                observed: Some("network.Link.v1.state/eth0\nup=true\n".into()),
                ..Header::default()
            },
        )
        .unwrap();
    let observed = history.change(&mark).unwrap().observed.unwrap();
    assert_eq!(
        history.blob(&observed),
        Some("network.Link.v1.state/eth0\nup=true\n")
    );
    assert!(history.differences(&mark).is_empty());
}

#[test]
fn a_sign_off_is_a_change_and_a_repeat_is_not() {
    let mut history = History::default();
    let same = config(&[("network.Link.v1.configuration/eth0", "up: true\n")]);
    let by = |signer: &str| Header {
        requester: "ops".into(),
        time: 1,
        signer: Some(signer.into()),
        ..Header::default()
    };
    assert!(
        history
            .record(&same, by("break-glass recovery at the console"))
            .is_some()
    );
    // The same config, now signed by a person: a sign-off, recorded.
    assert!(history.record(&same, by("ops")).is_some());
    // Applied again by the same signer: nothing changed.
    assert!(history.record(&same, by("ops")).is_none());
}

#[test]
fn an_agent_memory_is_a_change_once() {
    let mut history = History::default();
    let same = config(&[("network.Link.v1.configuration/eth0", "up: true\n")]);
    history
        .record(
            &same,
            Header {
                requester: "ops".into(),
                ..Header::default()
            },
        )
        .unwrap();
    let run = Header {
        requester: "inference".into(),
        memory: Some("agent: triage\nverdict: fine\n".into()),
        ..Header::default()
    };
    let (hash, _) = history
        .record(&same, run)
        .expect("a run is a change, though config didn't change");
    assert!(history.change(&hash).unwrap().memory.is_some());
    assert!(history.has_memory("agent: triage\nverdict: fine\n"));
    assert!(!history.has_memory("another"));
    assert!(history.has_entry("inference", "agent: triage\nverdict: fine\n"));
    assert!(!history.has_entry("other", "agent: triage\nverdict: fine\n"));
}

#[test]
fn a_large_memory_keeps_only_its_hash() {
    let mut history = History::default();
    let same = config(&[("network.Link.v1.configuration/eth0", "up: true\n")]);
    let large = "x".repeat(History::MEMORY_KEPT_BYTES + 1);
    let (hash, _) = history
        .record(
            &same,
            Header {
                requester: "inference".into(),
                memory: Some(large.clone()),
                ..Header::default()
            },
        )
        .unwrap();
    let run = history.change(&hash).unwrap().memory.unwrap();
    assert_eq!(history.blob(&run), None);
    assert!(history.has_memory(&large));
}

#[test]
fn persisted_records_are_carried_by_every_change_and_kept_in_a_segments_start() {
    let mut history = History::new();
    let config = BTreeMap::from([(
        "network.Link.v1.configuration/eth0".to_owned(),
        "up: true".to_owned(),
    )]);
    let header = |records: Option<BTreeMap<String, String>>| Header {
        requester: "admin".into(),
        time: 1,
        records,
        ..Header::default()
    };
    history.record(&config, header(None)).unwrap();
    // A change of the records alone is a change, the node's own.
    let memories = BTreeMap::from([(
        "inference.Memory.v1.state/a".to_owned(),
        "kind=episodic".to_owned(),
    )]);
    let (records_change, _) = history
        .record(&config, header(Some(memories.clone())))
        .unwrap();
    assert_eq!(history.records(), memories);
    // The same records again changes nothing.
    assert!(
        history
            .record(&config, header(Some(memories.clone())))
            .is_none()
    );
    // A config change after carries them.
    let changed = BTreeMap::from([(
        "network.Link.v1.configuration/eth0".to_owned(),
        "up: false".to_owned(),
    )]);
    let (head, _) = history.record(&changed, header(None)).unwrap();
    assert_eq!(history.records(), memories);
    // A segment started from the newest change holds them whole.
    let mut fresh = History::new();
    for object in history.snapshot(&head) {
        fresh.insert(&object).unwrap();
    }
    assert_eq!(fresh.records(), memories);
    assert_ne!(records_change, head);
}

#[test]
fn a_line_break_in_an_address_adds_no_entry_to_a_tree() {
    let mut history = History::new();
    let evil = Object::Blob("route: evil\n".into()).hash();
    let address =
        format!("network.Link.v1.configuration/a\n{evil} network.Route.v1.configuration/evil");
    let (hash, objects) = history
        .record(&config(&[(&address, "up: true\n")]), Header::default())
        .unwrap();
    let mut read = History::new();
    for object in &objects {
        assert!(read.insert(object).is_some());
    }
    let tree = read.change(&hash).unwrap().tree;
    assert_eq!(read.config(&tree).len(), 1);
    assert_eq!(read.config(&tree), history.config(&tree));
}

#[test]
fn a_change_reads_back_and_carries_on_as_recorded() {
    let mut history = History::new();
    let (hash, objects) = history
        .record(
            &config(&[("network.Link.v1.configuration/eth0\r", "dhcp: true\n")]),
            Header {
                requester: "a\nb\r".into(),
                intent: Some("node.Reboot.v1.action/x\r".into()),
                verdicts: vec!["network.Link.v1.configuration/eth0\r: accepted\r".into()],
                ..Header::default()
            },
        )
        .unwrap();
    let mut read = History::new();
    for object in &objects {
        read.insert(object);
    }
    assert_eq!(read.change(&hash), history.change(&hash));
    // A segment started after a reboot names each object by its hash.
    for object in read.snapshot(&hash) {
        assert!(objects.contains(&object));
    }
}

#[test]
fn an_object_reads_only_from_its_one_encoding() {
    let tree = "ab".repeat(32);
    let one = format!("change\nnumber 1\ntree {tree}\ntime 1\nrequester a\n");
    assert!(Object::decode(one.as_bytes()).is_some());
    for other in [
        format!("change\nnumber +1\ntree {tree}\ntime 1\nrequester a\n"),
        format!("change\nnumber 01\ntree {tree}\ntime 1\nrequester a\n"),
        format!(
            "change\nnumber 1\ntree {}\ntime 1\nrequester a\n",
            tree.to_uppercase()
        ),
        format!(
            "change\nnumber 1\ntree +b{}\ntime 1\nrequester a\n",
            &tree[2..]
        ),
        format!("change\nnumber 1\ntree {tree}\ntime 1\nrequester a"),
        format!("change\ntime 1\nrequester a\nnumber 1\ntree {tree}\n"),
        format!("change\nnumber 9\nnumber 1\ntree {tree}\ntime 1\nrequester a\n"),
        format!("tree\n{tree} b\n{tree} a\n"),
        format!("tree\n{tree} a"),
    ] {
        assert_eq!(Object::decode(other.as_bytes()), None, "{other:?}");
    }
}

// Exhaustive checks of how objects read back, for the text the history
// writes: what Kani can't hold in memory at this size, every case within
// its bounds, in plain Rust.

/// Every character the encoding could treat apart: all of ASCII, with the
/// line breaks and spaces Unicode has beside it, and some wider ones.
fn characters() -> Vec<char> {
    (0u8..128)
        .map(char::from)
        .chain([
            '\u{85}', '\u{a0}', '\u{2028}', '\u{2029}', '\u{feff}', 'é', '€', '😀',
        ])
        .collect()
}

/// A history with every field of a change set, and the bytes of its
/// newest change and that change's tree.
fn every_field() -> (Object, Vec<u8>, Object, Vec<u8>) {
    let mut history = History::new();
    history.record(
        &config(&[("network.Link.v1.configuration/eth0", "dhcp: true\n")]),
        Header::default(),
    );
    let (hash, _) = history
        .record(
            &config(&[("network.Link.v1.configuration/eth0", "dhcp: false\n")]),
            Header {
                requester: "admin".into(),
                time: 1797120000,
                verdicts: vec!["network.Link.v1.configuration/eth0: accepted".into()],
                intent: Some("node.Reboot.v1.action/4.9".into()),
                signer: Some("org".into()),
                observed: Some("seen\n".into()),
                memory: Some("kept\n".into()),
                based_on: Some("inference.Memory.v1/1".into()),
                records: Some([("a.B.v1/c".to_owned(), "d\n".to_owned())].into()),
            },
        )
        .unwrap();
    let change = Object::Change(Box::new(history.change(&hash).unwrap().clone()));
    let tree = history.change(&hash).unwrap().tree;
    let tree = history
        .snapshot(&hash)
        .into_iter()
        .find(|bytes| Hash::of(bytes) == tree)
        .and_then(|bytes| Object::decode(&bytes))
        .unwrap();
    let (change_bytes, tree_bytes) = (change.encode(), tree.encode());
    (change, change_bytes, tree, tree_bytes)
}

/// Every edit of one byte: each changed to every other value, every value
/// put in at every place, and each taken away.
fn one_byte_edits(bytes: &[u8]) -> impl Iterator<Item = Vec<u8>> + '_ {
    let changed = (0..bytes.len()).flat_map(move |at| {
        (0..=255u8).filter(move |b| *b != bytes[at]).map(move |b| {
            let mut edited = bytes.to_vec();
            edited[at] = b;
            edited
        })
    });
    let added = (0..=bytes.len()).flat_map(move |at| {
        (0..=255u8).map(move |b| {
            let mut edited = bytes.to_vec();
            edited.insert(at, b);
            edited
        })
    });
    let removed = (0..bytes.len()).map(move |at| {
        let mut edited = bytes.to_vec();
        edited.remove(at);
        edited
    });
    changed.chain(added).chain(removed)
}

#[test]
fn no_one_byte_edit_of_a_change_or_tree_reads_as_the_same_object() {
    let (change, change_bytes, tree, tree_bytes) = every_field();
    for (object, bytes) in [(change, change_bytes), (tree, tree_bytes)] {
        for edited in one_byte_edits(&bytes) {
            assert_ne!(
                Object::decode(&edited).as_ref(),
                Some(&object),
                "{:?}",
                String::from_utf8_lossy(&edited)
            );
        }
    }
}

#[test]
fn every_value_reads_back_and_carries_on_as_recorded() {
    let characters = characters();
    let ascii = &characters[..128];
    let texts = characters.iter().map(|c| c.to_string()).chain(
        ascii
            .iter()
            .flat_map(|a| ascii.iter().map(move |b| format!("{a}{b}"))),
    );
    for text in texts {
        let mut history = History::new();
        let (hash, objects) = history
            .record(
                &config(&[(
                    &format!("network.Link.v1.configuration/{text}"),
                    "up: true\n",
                )]),
                Header {
                    requester: text.clone(),
                    time: 1,
                    verdicts: vec![text.clone()],
                    intent: Some(text.clone()),
                    signer: Some(text.clone()),
                    based_on: Some(text.clone()),
                    records: Some([(text.clone(), text.clone())].into()),
                    ..Header::default()
                },
            )
            .unwrap();
        let mut read = History::new();
        for object in &objects {
            assert!(read.insert(object).is_some(), "{text:?}");
        }
        let change = history.change(&hash).unwrap();
        assert_eq!(read.change(&hash), Some(change), "{text:?}");
        assert_eq!(
            read.config(&change.tree),
            history.config(&change.tree),
            "{text:?}"
        );
        assert_eq!(read.records(), history.records(), "{text:?}");
        for object in read.snapshot(&hash) {
            assert!(objects.contains(&object), "{text:?}");
        }
    }
}

#[test]
fn unchanged_bodies_are_shared_and_overlapping_replay_preserves_every_number() {
    let mut history = History::new();
    let mut replay = History::new();
    let mut saved = config(&[("stable", "unchanged"), ("changing", "first")]);
    let docs = config(&[("a", "configuration")]);
    let mut ids = Vec::new();
    for n in 1..=256 {
        saved.insert("changing".into(), format!("revision {n}"));
        let (id, objects) = history
            .record(
                &docs,
                Header {
                    records: Some(saved.clone()),
                    ..Header::default()
                },
            )
            .unwrap();
        if n > 1 {
            assert_eq!(objects.len(), 3); // changed blob, records tree, change
        }
        for _ in 0..2 {
            for bytes in &objects {
                replay.insert(bytes).unwrap();
            }
        }
        assert_eq!(replay.recovery_snapshot(&id).unwrap(), saved);
        ids.push(id);
    }
    assert_eq!(replay.changes().count(), ids.len());
    for (index, id) in ids.into_iter().enumerate() {
        assert_eq!(replay.numbered(index as u64 + 1).unwrap().0, id);
    }
    assert!(replay.numbered(257).is_none());
}

#[test]
fn memory_index_is_scoped_to_the_writer_and_rebuilt_on_replay() {
    let mut history = History::new();
    let mut replay = History::new();
    for address in ["first", "second"] {
        let (_, objects) = history
            .record(
                &BTreeMap::new(),
                Header {
                    requester: address.into(),
                    memory: Some("remembered".into()),
                    ..Header::default()
                },
            )
            .unwrap();
        for bytes in objects {
            replay.insert(&bytes).unwrap();
        }
        assert!(replay.has_memory("remembered"));
        assert!(replay.has_entry(address, "remembered"));
        assert!(replay.has_entry("first", "remembered"));
        assert!(!replay.has_entry("third", "remembered"));
        assert!(!replay.has_entry(address, "changed"));
    }
}
