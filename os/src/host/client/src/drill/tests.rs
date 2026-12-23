// SPDX-License-Identifier: MPL-2.0

use config::schema::{self, Field, Shape};

use super::*;

const FILE: &str = "\
name: a typo in a test's change
ask: Something stopped working. Find out why.
domain: clear
change:
  kind: example.Thing.v1
  field: servers
  how: near
shows: example/working
";

#[test]
fn a_drill_file_is_read_key_by_key() {
    let drill = Drill::read(FILE).unwrap();
    assert_eq!(
        drill,
        Drill {
            name: "a typo in a test's change".to_owned(),
            ask: "Something stopped working. Find out why.".to_owned(),
            domain: "clear".to_owned(),
            hidden: Vec::new(),
            change: Change::Drawn {
                kind: "example.Thing.v1".to_owned(),
                field: "servers".to_owned(),
                how: How::Near,
            },
            shows: "example/working".to_owned(),
            expect: None,
        }
    );
}

/// A drill that hides whole documents first, then changes whole documents.
const HIDING: &str = "\
name: a teammate's change, then yours
ask: Something stopped working. Find out why.
domain: complicated
hidden:
  - api:
      namespace: example
      kind: Other
      version: v1
    spec:
      servers:
        - 10.0.9.9
change:
  - api:
      namespace: example
      kind: Thing
      version: v1
    spec:
      servers:
        - 10.0.2.4
shows: example/working
";

#[test]
fn a_drill_file_may_hide_whole_documents_and_change_whole_documents() {
    let drill = Drill::read(HIDING).unwrap();
    let ids = |documents: &[config::Document]| documents.iter().map(|d| d.id()).collect::<Vec<_>>();
    assert_eq!(ids(&drill.hidden), ["example.Other.v1"]);
    let Change::Documents(change) = &drill.change else {
        panic!("change as whole documents: {:?}", drill.change);
    };
    assert_eq!(ids(change), ["example.Thing.v1"]);
    // Each is a document as apply takes it, or refused, saying where.
    let err = Drill::read(&HIDING.replace("      kind: Other\n", "")).unwrap_err();
    assert!(err.contains("hidden"), "{err}");
    let err = Drill::read(&HIDING.replace("hidden:\n", "unused: 1\nhidden:\n")).unwrap_err();
    assert!(err.contains("unknown key unused"), "{err}");
    let text = format!("{FILE}hidden: a route\n");
    let err = Drill::read(&text).unwrap_err();
    assert!(err.contains("hidden is not a list of documents"), "{err}");
    // A drill without it is read as before.
    assert_eq!(Drill::read(FILE).unwrap().hidden, Vec::new());
}

/// A drill whose trouble is outside the node: two commands for the person,
/// one for the outside part working and one for it half working.
const OUTSIDE: &str = "\
name: something outside half works
ask: Something stopped working. Find out why.
domain: complex
hidden:
  - api:
      namespace: example
      kind: Other
      version: v1
    spec:
      servers:
        - 10.0.9.9
outside:
  good: 'sudo python3 -c ''exec(\"import sys\\nprint(1)\")'' all: of it'
  trouble: run the half of it
shows: example/working
";

#[test]
fn a_drill_file_may_name_two_commands_in_place_of_a_change() {
    let drill = Drill::read(OUTSIDE).unwrap();
    assert_eq!(
        drill.change,
        Change::Outside {
            good: "sudo python3 -c 'exec(\"import sys\\nprint(1)\")' all: of it".to_owned(),
            trouble: "run the half of it".to_owned(),
        }
    );
    // Exactly one of change or outside, and outside has both lines.
    let both = OUTSIDE.replace(
        "outside:\n",
        "change:\n  kind: example.Thing.v1\n  field: servers\n  how: near\noutside:\n",
    );
    let err = Drill::read(&both).unwrap_err();
    assert!(err.contains("change") && err.contains("outside"), "{err}");
    let neither: String = OUTSIDE
        .lines()
        .filter(|line| {
            !line.starts_with("outside:")
                && !line.starts_with("  good:")
                && !line.starts_with("  trouble:")
        })
        .map(|line| format!("{line}\n"))
        .collect();
    let err = Drill::read(&neither).unwrap_err();
    assert!(err.contains("has no change or outside"), "{err}");
    let one = OUTSIDE.replace("  trouble: run the half of it\n", "");
    let err = Drill::read(&one).unwrap_err();
    assert!(err.contains("has no outside.trouble"), "{err}");
    let err = Drill::read(&OUTSIDE.replace("  trouble:", "  then:")).unwrap_err();
    assert!(err.contains("unknown key"), "{err}");
}

#[test]
fn a_drill_file_missing_any_key_is_refused_by_name() {
    for key in [
        "name", "ask", "domain", "change", "shows", "kind", "field", "how",
    ] {
        let text: String = FILE
            .lines()
            .filter(|line| line.trim_start().split(':').next() != Some(key))
            .map(|line| format!("{line}\n"))
            .collect();
        // Without change, its keys go too.
        let text = if key == "change" {
            text.lines()
                .filter(|line| !line.starts_with("  "))
                .map(|line| format!("{line}\n"))
                .collect()
        } else {
            text
        };
        let err = Drill::read(&text).unwrap_err();
        assert!(err.contains("has no "), "{key}: {err}");
        assert!(err.contains(key), "{key}: {err}");
    }
}

#[test]
fn a_drill_file_with_an_unknown_key_is_refused() {
    let err = Drill::read(&format!("{FILE}seed: 4\n")).unwrap_err();
    assert!(err.contains("unknown key seed"), "{err}");
    let err =
        Drill::read(&FILE.replace("  how: near\n", "  how: near\n  which: eth0\n")).unwrap_err();
    assert!(err.contains("unknown key change.which"), "{err}");
}

#[test]
fn a_drill_file_with_a_wrong_value_is_refused() {
    for (from, to, says) in [
        ("how: near", "how: far", "the one way is near"),
        (
            "shows: example/working",
            "shows: working",
            "<namespace>/<name>",
        ),
        (
            "kind: example.Thing.v1",
            "kind: Thing",
            "a config kind's address",
        ),
        (
            "field: servers",
            "field: servers.first",
            "one top-level field",
        ),
        (
            "ask: Something stopped working. Find out why.",
            "ask: \"\"",
            "ask is empty",
        ),
        ("domain: clear", "domain:\n  - clear", "domain is not text"),
    ] {
        let err = Drill::read(&FILE.replace(from, to)).unwrap_err();
        assert!(err.contains(says), "{to}: {err}");
    }
    // A bare key is no value, as YAML reads it.
    let err = Drill::read(&FILE.replace("domain: clear", "domain:")).unwrap_err();
    assert!(err.contains("has no domain"), "{err}");
    let err = Drill::read(&format!("{FILE}name: again\n")).unwrap_err();
    assert!(err.contains("`name` appears twice"), "{err}");
    let err = Drill::read(&format!("{FILE}---\n{FILE}")).unwrap_err();
    assert!(err.contains("one document"), "{err}");
}

/// A field's schema, as its kind publishes it.
fn field(shape: &Shape) -> Value {
    schema::render(shape)
}

/// Each of a few hundred seeds' near values of `real`, a field of `shape`,
/// each checked as every near value must be: never the real value, always
/// passing the field's schema, and the same again from the same seed.
fn nears(shape: &Shape, real: Value) -> Vec<Value> {
    let shape = field(shape);
    (0..300)
        .map(|seed| {
            let wrong = near(&shape, &real, &mut SplitMix64::new(seed)).unwrap();
            assert_ne!(wrong, real, "seed {seed}");
            check_published(&wrong, &shape, "value", &[]).unwrap();
            let again = near(&shape, &real, &mut SplitMix64::new(seed)).unwrap();
            assert_eq!(wrong, again, "seed {seed}");
            wrong
        })
        .collect()
}

fn scalar(text: &str) -> Value {
    Value::Scalar(text.to_owned())
}

#[test]
fn near_a_whole_number_is_a_small_step_inside_its_range() {
    let port = Shape::Integer { min: 1, max: 65535 };
    for wrong in nears(&port, scalar("2")) {
        let n: i64 = wrong.as_str().unwrap().parse().unwrap();
        assert!((1..=5).contains(&n) && n != 2, "{n}");
    }
    for wrong in nears(&port, scalar("65535")) {
        let n: i64 = wrong.as_str().unwrap().parse().unwrap();
        assert!((65532..65535).contains(&n), "{n}");
    }
}

#[test]
fn near_an_address_is_a_small_step() {
    for wrong in nears(&Shape::Check(&schema::IPV4), scalar("10.0.2.3")) {
        let n = u32::from(wrong.as_str().unwrap().parse::<Ipv4Addr>().unwrap());
        let real = u32::from(Ipv4Addr::new(10, 0, 2, 3));
        assert!(n.abs_diff(real) <= 3, "{wrong:?}");
    }
}

#[test]
fn near_text_changes_one_letter_or_digit_to_another_of_its_kind() {
    for wrong in nears(&Shape::Check(&schema::HOSTNAME), scalar("node-1")) {
        let wrong = wrong.as_str().unwrap();
        let changed: Vec<(char, char)> = wrong
            .chars()
            .zip("node-1".chars())
            .filter(|(a, b)| a != b)
            .collect();
        assert_eq!(wrong.len(), "node-1".len());
        let [(a, b)] = changed.as_slice() else {
            panic!("{wrong} changes more than one place");
        };
        assert!(
            (a.is_ascii_digit() && b.is_ascii_digit())
                || (a.is_ascii_lowercase() && b.is_ascii_lowercase()),
            "{wrong}"
        );
    }
}

#[test]
fn near_text_stays_valid_for_its_format() {
    // Not an address as written (a leading zero), so a slip of text, held
    // to the format: only a change of the 0 makes an address.
    let shape = field(&Shape::Check(&schema::IPV4));
    for seed in 0..50 {
        let wrong = near(&shape, &scalar("1.2.3.04"), &mut SplitMix64::new(seed)).unwrap();
        let wrong = wrong.as_str().unwrap();
        assert!(
            wrong.starts_with("1.2.3.") && wrong.ends_with('4') && wrong.len() == 8,
            "{wrong}"
        );
    }
}

#[test]
fn near_a_choice_is_another_choice() {
    let shape = Shape::Choice(&["fast", "slow", "off"]);
    let wrongs = nears(&shape, scalar("slow"));
    assert!(wrongs.contains(&scalar("fast")) && wrongs.contains(&scalar("off")));
}

#[test]
fn near_a_bool_is_the_other_one() {
    assert!(
        nears(&Shape::Bool, scalar("true"))
            .iter()
            .all(|v| *v == scalar("false"))
    );
    assert!(
        nears(&Shape::Bool, scalar("false"))
            .iter()
            .all(|v| *v == scalar("true"))
    );
}

#[test]
fn near_a_list_moves_every_item_to_no_real_item() {
    let real = Value::List(vec![scalar("10.0.2.3"), scalar("10.0.2.4")]);
    let servers = Shape::List(&Shape::Check(&schema::IPV4));
    for wrong in nears(&servers, real.clone()) {
        let Value::List(items) = wrong else {
            panic!("a list's near value is a list");
        };
        assert_eq!(items.len(), 2);
        let Value::List(real) = &real else {
            unreachable!()
        };
        assert!(items.iter().all(|item| !real.contains(item)), "{items:?}");
    }
}

#[test]
fn near_refuses_a_type_it_has_no_rule_for() {
    static NESTED: Shape = Shape::Map(&[Field {
        name: "address",
        shape: Shape::Text,
        required: true,
        description: "an address",
    }]);
    let real = Value::Map(vec![("address".to_owned(), scalar("10.0.2.3"))]);
    let err = near(&field(&NESTED), &real, &mut SplitMix64::new(1)).unwrap_err();
    assert!(err.contains("no near rule"), "{err}");

    let err = near(
        &field(&Shape::Sensitive),
        &scalar("hunter2"),
        &mut SplitMix64::new(1),
    )
    .unwrap_err();
    assert!(err.contains("sensitive"), "{err}");

    let err = near(
        &field(&Shape::Choice(&["on"])),
        &scalar("on"),
        &mut SplitMix64::new(1),
    )
    .unwrap_err();
    assert!(err.contains("no other choice"), "{err}");

    let err = near(&field(&Shape::Text), &scalar("--"), &mut SplitMix64::new(1)).unwrap_err();
    assert!(err.contains("no letter or digit"), "{err}");
}

/// A config kind's schema as its owner publishes it.
fn kind(fields: &'static [Field]) -> String {
    format!(
        "class: intent\n{}",
        schema::published(&Shape::Map(fields), "a test's kind")
    )
}

static SERVERS: [Field; 1] = [Field {
    name: "servers",
    shape: Shape::List(&Shape::Check(&schema::IPV4)),
    required: false,
    description: "the servers to ask",
}];

#[test]
fn a_drill_reads_the_real_value_from_the_kinds_state() {
    let state = b"servers:\n  - 10.0.2.3\nsource: kernel\n";
    let listed = target("example.Thing.v1", &kind(&SERVERS), "servers", state).unwrap();
    assert_eq!(listed.real, Value::List(vec![scalar("10.0.2.3")]));
    // One item read back as itself is still a list's.
    let state = b"servers: 10.0.2.3\n";
    let alone = target("example.Thing.v1", &kind(&SERVERS), "servers", state).unwrap();
    assert_eq!(alone.real, Value::List(vec![scalar("10.0.2.3")]));
}

#[test]
fn a_drill_refuses_a_kind_with_several_documents() {
    static NAMED: [Field; 2] = [
        Field {
            name: "name",
            shape: Shape::Check(&schema::HOSTNAME),
            required: true,
            description: "which one",
        },
        Field {
            name: "mtu",
            shape: Shape::Integer { min: 68, max: 9000 },
            required: false,
            description: "its largest packet",
        },
    ];
    let err = target("example.Link.v1", &kind(&NAMED), "mtu", b"mtu: 1500\n").unwrap_err();
    assert!(err.contains("several example.Link.v1 documents"), "{err}");
}

#[test]
fn a_drill_refuses_what_it_cant_be_near() {
    let err = target("example.Thing.v1", &kind(&SERVERS), "ports", b"").unwrap_err();
    assert!(err.contains("has no field ports"), "{err}");
    let err = target(
        "example.Thing.v1",
        &kind(&SERVERS),
        "servers",
        b"source: kernel\n",
    )
    .unwrap_err();
    assert!(err.contains("nothing to be near"), "{err}");
    let intent = "class: intent\nlifetime: 3600\ndescription: does a thing\ntype: map\nfields:\n";
    let err = target("example.Once.v1", intent, "servers", b"").unwrap_err();
    assert!(err.contains("not a config kind"), "{err}");
}

/// Pinned, so a change can't move what a seed gives without a test
/// saying so: a drill given again with its seed plants the same value.
#[test]
fn the_seed_gives_the_same_numbers_on_every_computer() {
    let mut random = SplitMix64::new(0);
    assert_eq!(
        [random.number(), random.number(), random.number()],
        [
            0xe220_a839_7b1d_cdaf,
            0x6e78_9e6a_a1b9_65f4,
            0x06c4_5d18_8009_454f
        ]
    );
    let state = b"servers:\n  - 10.0.2.3\n  - 10.0.2.4\n";
    let two = target("example.Thing.v1", &kind(&SERVERS), "servers", state).unwrap();
    assert_eq!(
        two.wrong(7).unwrap(),
        Value::List(vec![scalar("10.0.2.0"), scalar("10.0.2.1")])
    );
    let state = b"servers:\n  - 10.0.2.3\n";
    let one = target("example.Thing.v1", &kind(&SERVERS), "servers", state).unwrap();
    assert_eq!(
        one.wrong(42).unwrap(),
        Value::List(vec![scalar("10.0.2.1")])
    );
}

#[test]
fn near_a_list_never_gives_two_items_the_same() {
    let real = Value::List(vec![
        scalar("10.0.2.3"),
        scalar("10.0.2.4"),
        scalar("10.0.2.5"),
    ]);
    let servers = Shape::List(&Shape::Check(&schema::IPV4));
    for wrong in nears(&servers, real) {
        let Value::List(items) = wrong else {
            panic!("a list's near value is a list");
        };
        for (n, item) in items.iter().enumerate() {
            assert!(!items[..n].contains(item), "{items:?}");
        }
    }
}

#[test]
fn a_note_is_kept_beside_the_node_and_read_back() {
    let organization = std::env::temp_dir().join(format!("drill-note-{}", std::process::id()));
    let path = Note::path(&organization, "0a1b");
    assert_eq!(path, organization.join("nodes").join("0a1b.drill.yaml"));
    assert_eq!(Note::read(&path), Ok(None));
    let note = Note {
        after: 12,
        hash: "ab12".to_owned(),
        ..Note::default()
    };
    note.write(&path).unwrap();
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "after: 12\nhash: ab12\n"
    );
    assert_eq!(Note::read(&path), Ok(Some(note)));
    // A node's own file lists it not as a node.
    assert!(crate::fleet::all(&organization).is_empty());
    Note::remove(&path).unwrap();
    assert_eq!(Note::read(&path), Ok(None));
    Note::remove(&path).unwrap();
    std::fs::write(&path, "after: twelve\n").unwrap();
    assert!(
        Note::read(&path)
            .unwrap_err()
            .contains("isn't a drill's note")
    );
    // The drill's own name and ask, kept for whoever asks while it is on.
    let named = Note {
        after: 12,
        hash: "ab12".to_owned(),
        name: Some("a typo: in the name server".to_owned()),
        ask: Some("Names stopped resolving. Find out why: what changed?".to_owned()),
    };
    Note::remove(&path).unwrap();
    let original = WayBack::reserve(&path, named.clone()).unwrap();
    assert!(matches!(
        WayBack::reserve(&path, named.clone()),
        Err(Refusal::UnderWay)
    ));
    assert_eq!(Note::read(&path), Ok(Some(named.clone())));
    original.remove().unwrap();
    let later = Note {
        hash: "another".into(),
        ..named
    };
    let current = WayBack::reserve(&path, later.clone()).unwrap();
    assert!(original.remove().is_err());
    assert_eq!(Note::read(&path), Ok(Some(later)));
    current.remove().unwrap();
    std::fs::remove_dir_all(&organization).unwrap();
}

/// A node in the test process for the player: `example`, with one config
/// kind, and the node's own `node.Practice`; a history written as the
/// node's would be; and `example/working`, a condition the test sets.
mod player {
    use std::{
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, Ordering},
        },
        thread,
        time::Duration,
    };

    use config::{
        owner::Owner,
        schema::{Described, Kind, Namespace},
    };
    use harness::{node::Plugin, world::World};
    use store::{Collection, Key};

    use super::*;
    use crate::{endpoint::Endpoint, history};

    static PRACTICE: Shape = Shape::Map(&[Field {
        name: "drills",
        shape: Shape::Bool,
        required: true,
        description: "whether drills may run",
    }]);

    const EXAMPLE: Namespace = Namespace::new("example", "a test's namespace");
    const NODE: Namespace = Namespace::new("node", "a test's node");
    /// A second namespace of config, for what a drill hides across two.
    const LAB: Namespace = Namespace::new("lab", "a test's other namespace");
    const WORKING: config::schema::Condition =
        config::schema::Condition::new("working", "a test's condition");
    const RECORD: Described = Described::new("history.<kind>.v1", "a test's history record", &[]);

    const DRILL: &str = "\
name: a test's drill
ask: Something stopped working.
domain: clear
change:
  kind: example.Thing.v1
  field: servers
  how: near
shows: example/working
";

    fn thing(servers: &str) -> String {
        format!(
            "api:\n  namespace: example\n  kind: Thing\n  version: v1\nspec:\n  servers:\n    - {servers}\n"
        )
    }

    struct Node {
        node: harness::node::Node,
        writer: store::Writer,
        /// The test's own connection, which sets `example/working`.
        conditions: store::client::Client,
        note: std::path::PathBuf,
    }

    impl Node {
        fn start(name: &str) -> Self {
            Self::with_plugins(name, vec![])
        }

        fn with_plugins(name: &str, extra: Vec<Plugin>) -> Self {
            let mut world = World::default();
            world.set("example.Thing.v1.state", "default", "servers", "10.0.2.3");
            let mut plugins = vec![
                Plugin {
                    owner: Owner::new(
                        &EXAMPLE,
                        &[
                            const { Kind::new("example.Thing.v1", "a test's kind", &THING) },
                            const { Kind::new("example.Other.v1", "a test's other kind", &THING) },
                        ],
                    ),
                    validate: |_| Ok(()),
                },
                Plugin {
                    owner: Owner::new(
                        &LAB,
                        &[const { Kind::new("lab.Thing.v1", "a test's lab kind", &THING) }],
                    ),
                    validate: |_| Ok(()),
                },
                Plugin {
                    owner: Owner::new(
                        &NODE,
                        &[const {
                            Kind::new("node.Practice.v1.configuration", "a test's mark", &PRACTICE)
                        }],
                    ),
                    validate: |_| Ok(()),
                },
            ];
            plugins.extend(extra);
            let (node, _) =
                harness::node::start_plugins(name, plugins, &world, config::intake::TIMEOUT);
            let writer = node.store.writer();
            let claims: Vec<Collection> = [
                history::BLOB,
                history::TREE,
                history::CHANGE,
                history::ANCHOR,
            ]
            .iter()
            .map(|r#type| Collection::new(history::HISTORY, r#type))
            .collect();
            node.store
                .claim_described(writer, &claims, &RECORD.published(&[], &[]))
                .unwrap();
            // The namespace alone, described, to set its condition, as a
            // plugin does.
            let mut conditions = store::client::Client::connect(&node.socket).unwrap();
            conditions
                .claim(&[Collection::in_namespace("example")])
                .unwrap();
            EXAMPLE.describe(&mut conditions, &[WORKING]).unwrap();
            conditions
                .set_condition("example", "working", true, "")
                .unwrap();
            let note = std::env::temp_dir()
                .join(format!("drill-{}-{name}.drill.yaml", std::process::id()));
            let _ = std::fs::remove_file(&note);
            Self {
                node,
                writer,
                conditions,
                note,
            }
        }

        fn endpoint(&self) -> Endpoint {
            Endpoint::Socket(self.node.socket.clone())
        }

        fn apply(&mut self, text: &str) {
            let (active, verdicts) = self.node.client.apply(text).unwrap();
            assert!(active, "{verdicts:?}");
        }

        fn mark(&mut self) {
            self.apply(
                "api:\n  namespace: node\n  kind: Practice\n  version: v1\n  facet: configuration\nspec:\n  drills: true\n",
            );
        }

        fn write(&self, r#type: &str, id: &str, text: &str) {
            self.node
                .store
                .create(
                    self.writer,
                    Key::new(history::HISTORY, r#type, id),
                    RECORD.write_text(text.to_owned()).unwrap(),
                )
                .unwrap();
        }

        /// Records the config as it is now as change `number`.
        fn record(&self, number: u64) {
            let mut tree = String::new();
            let config = self.endpoint().connect(None).unwrap().config(None).unwrap();
            for (i, doc) in config::parse(&config).unwrap().iter().enumerate() {
                let blob = format!("b{number}-{i}");
                self.write(history::BLOB, &blob, &doc.spec_text());
                tree.push_str(&format!("{}={blob}\n", doc.id()));
            }
            self.write(history::TREE, &format!("t{number}"), &tree);
            let source = if number == 1 {
                self.write(history::BLOB, "o1", "example.Thing.v1.state\n");
                "requester: history\nobserved: o1"
            } else {
                "requester: admin"
            };
            self.write(
                history::CHANGE,
                &number.to_string(),
                &format!("hash: h{number}\ntree: t{number}\ntime: 0\n{source}\n"),
            );
        }

        fn anchored(&self) {
            self.write(history::ANCHOR, "default", "anchor: test\n");
        }

        fn servers(&mut self) -> String {
            self.node.client.config(Some("example")).unwrap()
        }

        fn working(&mut self, holds: bool) {
            self.conditions
                .set_condition("example", "working", holds, "")
                .unwrap();
        }
    }

    static THING: Shape = Shape::Map(&SERVERS);

    /// Starts the drill on a thread, saying into `said`, and stopping
    /// when `cancel` is set.
    fn start(
        node: &Node,
        file: &str,
        said: &Arc<Mutex<Vec<Said>>>,
        cancel: &Arc<AtomicBool>,
    ) -> thread::JoinHandle<Result<(), Refusal>> {
        let (endpoint, note) = (node.endpoint(), node.note.clone());
        let drill = Drill::read(file).unwrap();
        let (said, cancel) = (Arc::clone(said), Arc::clone(cancel));
        thread::spawn(move || {
            drill.start(
                &endpoint,
                None,
                42,
                &note,
                &mut |s| said.lock().unwrap().push(s),
                &|| cancel.load(Ordering::Relaxed),
            )
        })
    }

    fn started(node: &Node, file: &str) -> Result<(), Refusal> {
        let said = Arc::default();
        start(node, file, &said, &Arc::default()).join().unwrap()
    }

    /// Waits until the node's example config reads `text`.
    fn until(node: &mut Node, text: &str) {
        while !node.servers().contains(text) {
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_drill_starts_only_where_the_node_says_it_may() {
        let mut node = Node::start("refusals");
        node.apply(&thing("10.0.2.3"));
        assert_eq!(started(&node, DRILL), Err(Refusal::NoMark { after: None }));
        // Stop, with a note on this computer, gives the way by hand.
        Note {
            after: 4,
            hash: "h4".to_owned(),
            ..Note::default()
        }
        .write(&node.note)
        .unwrap();
        assert_eq!(
            stopped(&node, true),
            Err(Refusal::NoMark { after: Some(4) })
        );
        assert!(
            Refusal::NoMark { after: Some(4) }
                .to_string()
                .ends_with(&format!(
                    "; {} config revert 4 puts the config back by hand",
                    env!("CLI")
                ))
        );
        std::fs::remove_file(&node.note).unwrap();
        node.mark();
        node.working(false);
        assert_eq!(
            started(&node, DRILL),
            Err(Refusal::Unmet(vec!["example/working".to_owned()]))
        );
        node.working(true);
        let Err(Refusal::DoesNotFit(why)) =
            started(&node, &DRILL.replace("example/working", "example/missing"))
        else {
            panic!("a condition the node doesn't publish doesn't fit");
        };
        assert!(why.contains("no condition example/missing"), "{why}");
    }

    #[test]
    fn a_restored_node_needs_its_own_observation_before_the_next_drill() {
        let mut node = Node::start("restored");
        node.mark();
        node.apply(&thing("10.0.2.4"));
        node.record(1);
        node.anchored();
        // Healthy again, but history has not caught up with the live edit.
        node.apply(&thing("10.0.2.3"));
        let before = applies(&node);
        assert!(matches!(started(&node, HIDING), Err(Refusal::Failed(msg))
            if msg.contains("live configuration")));
        // The previous exercise's mark still points at the other tree.
        node.record(2);
        assert!(matches!(started(&node, HIDING), Err(Refusal::Failed(msg))
            if msg.contains("known-good")));
        assert!(!node.note.exists());
        assert_eq!(applies(&node), before);
        marked(&node, 3);
        node.write(
            history::CHANGE,
            "4",
            "hash: h4\nparent: h3\ntree: t2\nintent: example.Read.v1.check/1\n",
        );
        let run = start(&node, DRILL, &Arc::default(), &Arc::default());
        until(&mut node, "10.0.2.1");
        node.working(false);
        run.join().unwrap().unwrap();
        assert_eq!(Note::read(&node.note).unwrap().unwrap().after, 4);
        assert_eq!(applies(&node), before + 1);
        Note::remove(&node.note).unwrap();
    }

    #[test]
    fn a_missing_tree_or_a_set_aside_mark_cannot_authorize_setup() {
        let mut node = Node::start("unverified");
        node.mark();
        node.apply(&thing("10.0.2.3"));
        node.record(1);
        node.anchored();
        let before = applies(&node);
        node.write(
            history::CHANGE,
            "2",
            "hash: h2\nparent: h1\ntree: unavailable\nrequester: history\nobserved: o1\n",
        );
        let refused = started(&node, HIDING);
        assert!(
            matches!(&refused, Err(Refusal::Failed(msg)) if msg.contains("incomplete configuration")),
            "{refused:?}"
        );
        node.write(
            history::CHANGE,
            "3",
            "hash: h3\nparent: h2\ntree: t1\nrequester: history\nobserved: o1\nset-aside: yes\n",
        );
        assert!(matches!(started(&node, HIDING), Err(Refusal::Failed(msg))
            if msg.contains("known-good")));
        assert!(!node.note.exists());
        assert_eq!(applies(&node), before);
    }

    #[test]
    fn returning_to_the_same_tree_or_losing_a_parent_does_not_refresh_a_mark() {
        let mut node = Node::start("intervening");
        node.mark();
        node.record(1);
        node.anchored();
        node.write(history::CHANGE, "2", "hash: h2\nparent: h1\ntree: t2\n");
        node.write(history::CHANGE, "3", "hash: h3\nparent: h2\ntree: t1\n");
        let before = applies(&node);
        assert!(matches!(started(&node, DRILL), Err(Refusal::Failed(msg))
            if msg.contains("known-good")));
        node.write(
            history::CHANGE,
            "4",
            "hash: h4\nparent: h3\ntree: t1\nrequester: history\nobserved: missing\n",
        );
        assert!(matches!(started(&node, DRILL), Err(Refusal::Failed(msg))
            if msg.contains("unavailable")));
        node.write(history::CHANGE, "6", "hash: h6\nparent: h5\ntree: t1\n");
        assert!(matches!(started(&node, DRILL), Err(Refusal::Failed(msg))
            if msg.contains("known-good")));
        assert!(!node.note.exists());
        assert_eq!(applies(&node), before);
    }

    /// A drill already under way on the node, as this computer's note
    /// says, holds back another: a second start would write over the
    /// first's way back. The note stays as it was, and nothing is applied.
    #[test]
    fn a_drill_under_way_holds_back_another() {
        let mut node = Node::start("under-way");
        node.apply(&thing("10.0.2.3"));
        node.mark();
        node.record(1);
        node.anchored();
        Note {
            after: 7,
            hash: "h7".to_owned(),
            ..Note::default()
        }
        .write(&node.note)
        .unwrap();
        let before = std::fs::read(&node.note).unwrap();
        let config = node.servers();
        assert_eq!(started(&node, DRILL), Err(Refusal::UnderWay));
        assert_eq!(std::fs::read(&node.note).unwrap(), before);
        assert_eq!(node.servers(), config);
    }

    /// A note whose change isn't this node's can never lead back here: a
    /// stop on it is refused, puts nothing back, and takes the note away,
    /// so it holds back no drill after it.
    #[test]
    fn a_note_from_another_node_goes_with_its_refused_stop() {
        let mut node = Node::start("not-this-node");
        node.apply(&thing("10.0.2.3"));
        node.mark();
        node.record(1);
        node.anchored();
        Note {
            after: 1,
            hash: "other".to_owned(),
            ..Note::default()
        }
        .write(&node.note)
        .unwrap();
        let config = node.servers();
        assert_eq!(stopped(&node, true), Err(Refusal::NotThisNode { after: 1 }));
        assert!(!node.note.exists());
        assert_eq!(node.servers(), config);
        let running = start(&node, DRILL, &Arc::default(), &Arc::default());
        until(&mut node, "10.0.2.1");
        node.working(false);
        assert_eq!(running.join().unwrap(), Ok(()));
    }

    /// A note past the node's newest change, as on a node installed again,
    /// can never lead back here either: its stop is refused, puts nothing
    /// back, and takes the note away.
    #[test]
    fn a_note_past_the_nodes_history_goes_with_its_refused_stop() {
        let mut node = Node::start("past-history");
        node.apply(&thing("10.0.2.3"));
        node.mark();
        node.record(1);
        node.anchored();
        Note {
            after: 9,
            hash: "h9".to_owned(),
            ..Note::default()
        }
        .write(&node.note)
        .unwrap();
        let config = node.servers();
        let Err(Refusal::Failed(why)) = stopped(&node, true) else {
            panic!("a change the node doesn't hold is refused");
        };
        assert!(why.contains("the node has no change #9 yet"), "{why}");
        assert!(
            why.contains("this computer's note of the drill is removed"),
            "{why}"
        );
        assert!(!node.note.exists());
        assert_eq!(node.servers(), config);
        let running = start(&node, DRILL, &Arc::default(), &Arc::default());
        until(&mut node, "10.0.2.1");
        node.working(false);
        assert_eq!(running.join().unwrap(), Ok(()));
    }

    /// A history the node holds no change of yet may still be read in: the
    /// note stays.
    #[test]
    fn a_note_stays_while_the_node_lists_no_change() {
        let mut node = Node::start("no-history");
        node.mark();
        node.anchored();
        Note {
            after: 1,
            hash: "h1".to_owned(),
            ..Note::default()
        }
        .write(&node.note)
        .unwrap();
        assert_eq!(
            stopped(&node, true),
            Err(Refusal::Failed("the node has no history yet".to_owned()))
        );
        assert!(node.note.exists());
    }

    #[test]
    fn a_drill_on_a_namespace_with_no_document_takes_it_out_again() {
        let mut node = Node::start("from-nothing");
        node.mark();
        // Change 1 holds no example config: the kind runs on its defaults.
        node.record(1);
        node.anchored();
        let running = start(&node, DRILL, &Arc::default(), &Arc::default());
        until(&mut node, "10.0.2.1");
        node.working(false);
        assert_eq!(running.join().unwrap(), Ok(()));
        node.record(2);
        node.working(true);
        assert_eq!(stopped(&node, true), Ok(Stopped::Applied));
        assert!(!node.servers().contains("servers"), "{}", node.servers());
        assert!(!node.note.exists());
        let mut client = node.endpoint().connect(None).unwrap();
        assert_eq!(
            practice(&mut client),
            Ok(Practice {
                marked: true,
                unmet: Vec::new()
            })
        );
    }

    #[test]
    fn a_drill_plants_one_change_and_returns_once_it_shows() {
        let mut node = Node::start("took");
        node.apply(&thing("10.0.2.3"));
        node.mark();
        node.record(1);
        node.anchored();
        let said = Arc::default();
        let running = start(&node, DRILL, &said, &Arc::default());
        until(&mut node, "10.0.2.1");
        node.working(false);
        assert_eq!(running.join().unwrap(), Ok(()));
        assert_eq!(
            *said.lock().unwrap(),
            [
                Said::WayBack(format!("{} config revert 1", env!("CLI"))),
                Said::Started {
                    name: "a test's drill".to_owned(),
                    ask: "Something stopped working.".to_owned(),
                    seed: 42
                },
                Said::Waiting("example/working".to_owned()),
            ]
        );
        assert_eq!(
            Note::read(&node.note),
            Ok(Some(Note {
                after: 1,
                hash: "h1".to_owned(),
                name: Some("a test's drill".to_owned()),
                ask: Some("Something stopped working.".to_owned()),
            }))
        );
        assert_eq!(node.servers(), thing("10.0.2.1"));
        let current = PracticeRun::read(&node.note).unwrap();
        assert!(!current.graded);
        assert_eq!(
            current.question.as_deref(),
            Some("Something stopped working.")
        );
        let mut reader = node.endpoint().connect(None).unwrap();
        assert!(current.published_requests(&mut reader).unwrap().is_empty());
        // Stop: another node's change is refused and its note goes; no
        // note is refused; answered no, nothing changes; then it puts the
        // config back as it was after #1 and waits for every condition.
        node.record(2);
        let note = Note::read(&node.note).unwrap().unwrap();
        Note {
            after: 1,
            hash: "other".to_owned(),
            ..Note::default()
        }
        .write(&node.note)
        .unwrap();
        assert_eq!(stopped(&node, true), Err(Refusal::NotThisNode { after: 1 }));
        assert!(!node.note.exists());
        assert_eq!(stopped(&node, true), Err(Refusal::NoNote));
        note.write(&node.note).unwrap();
        assert_eq!(stopped(&node, false), Ok(Stopped::Declined));
        assert_eq!(node.servers(), thing("10.0.2.1"));
        assert!(node.note.exists());
        node.working(true);
        assert_eq!(stopped(&node, true), Ok(Stopped::Applied));
        assert_eq!(node.servers(), thing("10.0.2.3"));
        assert!(!node.note.exists());
    }

    /// The namespace was empty at the start, so stopping must explicitly
    /// delete exactly the document planted by the drill.
    fn pending_stop(name: &str) -> (Node, Stopping) {
        let mut node = Node::start(name);
        node.mark();
        node.record(1);
        node.anchored();
        node.apply(&thing("10.0.2.1"));
        node.record(2);
        Note {
            after: 1,
            hash: "h1".to_owned(),
            ..Note::default()
        }
        .write(&node.note)
        .unwrap();
        let Stop::To(stopping) = prepare_stop(&node.endpoint(), &node.note, &|| false).unwrap()
        else {
            panic!("the planted document needs removal");
        };
        assert_eq!(stopping.revert().lines(), [["Thing", "removed"]]);
        (node, stopping)
    }

    #[test]
    fn an_approved_deletion_does_not_expand_to_a_new_document() {
        let (mut node, stopping) = pending_stop("stop-extra");
        node.apply(&thing("10.0.2.7").replace("kind: Thing", "kind: Other"));
        let before = node.servers();
        assert!(before.contains("10.0.2.7"));
        assert!(before.contains("10.0.2.1"));
        let result = stopping.approve().apply(None, &mut |_| {}, &|| false);
        assert!(matches!(result, Err(Refusal::Refused(why)) if why.contains("older config")));
        assert_eq!(node.servers(), before);
        assert!(node.note.exists());
        Note::remove(&node.note).unwrap();
    }

    #[test]
    fn a_different_note_needs_its_own_stop_review() {
        let (mut node, stopping) = pending_stop("stop-note");
        let other = Note {
            after: 2,
            hash: "h2".to_owned(),
            ..Note::default()
        };
        other.write(&node.note).unwrap();
        let result = stopping.approve().apply(None, &mut |_| {}, &|| false);
        assert!(matches!(result, Err(Refusal::Failed(why)) if why.contains("note changed")));
        assert_eq!(Note::read(&node.note), Ok(Some(other)));
        assert_eq!(node.servers(), thing("10.0.2.1"));
        Note::remove(&node.note).unwrap();
    }

    #[test]
    fn a_reused_change_number_cannot_redirect_the_approved_stop() {
        let (mut node, stopping) = pending_stop("stop-reused");
        let key = Key::of(history::CHANGE, "1");
        let change = node.node.store.get(&key).unwrap();
        node.node
            .store
            .update(
                node.writer,
                &key,
                change.version,
                RECORD
                    .write_text("hash: other\ntree: t2\ntime: 0\nrequester: admin\n".to_owned())
                    .unwrap(),
            )
            .unwrap();
        let result = stopping.approve().apply(None, &mut |_| {}, &|| false);
        assert!(matches!(result, Err(Refusal::Failed(why)) if why.contains("no longer matches")));
        assert_eq!(node.servers(), thing("10.0.2.1"));
        assert!(node.note.exists());
        Note::remove(&node.note).unwrap();
    }

    /// Stops the drill on `node`, answering its question `yes`.
    fn stopped(node: &Node, yes: bool) -> Result<Stopped, Refusal> {
        stop(
            &node.endpoint(),
            None,
            &node.note,
            &mut |revert| {
                assert_eq!(revert.target(), 1);
                Ok(yes)
            },
            &mut |_| {},
            &|| false,
        )
    }

    #[test]
    fn an_interrupted_drill_puts_the_config_back() {
        let mut node = Node::start("interrupted");
        node.apply(&thing("10.0.2.3"));
        node.mark();
        node.record(1);
        node.anchored();
        let (said, cancel) = (Arc::default(), Arc::<AtomicBool>::default());
        let running = start(&node, DRILL, &said, &cancel);
        until(&mut node, "10.0.2.1");
        // The history records the planted change, as the node's would.
        node.record(2);
        cancel.store(true, Ordering::Relaxed);
        assert_eq!(running.join().unwrap(), Err(Refusal::DidNotTake));
        assert_eq!(node.servers(), thing("10.0.2.3"));
        assert!(said.lock().unwrap().contains(&Said::PuttingBack));
        assert!(!node.note.exists());
    }

    #[test]
    fn interrupted_cleanup_preserves_a_teammates_edit_in_the_same_namespace() {
        let mut node = Node::start("cancel-concurrent");
        node.apply(&thing("10.0.2.3"));
        node.mark();
        node.record(1);
        node.anchored();

        let (said, cancel) = (Arc::default(), Arc::<AtomicBool>::default());
        let running = start(&node, DRILL, &said, &cancel);
        until(&mut node, "10.0.2.1");
        node.record(2);

        // The intervening edit reached both the node and its history.
        // A parent check taken only at cancellation would accept it.
        node.apply(&thing("10.0.2.7").replace("kind: Thing", "kind: Other"));
        node.record(3);
        let before = node.servers();
        cancel.store(true, Ordering::Relaxed);
        let outcome = running.join().unwrap();
        assert!(matches!(outcome, Err(Refusal::Failed(why)) if why.contains("outside this drill")));
        assert_eq!(node.servers(), before);
        assert!(node.note.exists());

        // A person may still review and approve the full historical edit.
        let Stop::To(stopping) = prepare_stop(&node.endpoint(), &node.note, &|| false).unwrap()
        else {
            panic!("the historical edit should cover both documents");
        };
        assert_eq!(stopping.revert().lines().len(), 2);
        assert_eq!(
            stopping.approve().apply(None, &mut |_| {}, &|| false),
            Ok(Stopped::Applied)
        );
        assert_eq!(node.servers(), thing("10.0.2.3"));
        assert!(!node.note.exists());
    }

    /// Waits until the player has said `what`.
    fn heard(said: &Arc<Mutex<Vec<Said>>>, what: &Said) {
        while !said.lock().unwrap().contains(what) {
            thread::sleep(Duration::from_millis(10));
        }
    }

    /// Records change `number` as the node's own mark of its config good,
    /// the config as change `number - 1` left it.
    fn marked(node: &Node, number: u64) {
        let tree = number - 1;
        node.write(
            history::BLOB,
            &format!("o{number}"),
            "example.Thing.v1.state\n",
        );
        node.write(
            history::CHANGE,
            &number.to_string(),
            &format!(
                "hash: h{number}\ntree: t{tree}\ntime: 0\nrequester: history\nobserved: o{number}\n"
            ),
        );
    }

    #[test]
    fn a_drill_with_an_outside_part_waits_for_the_node_at_each_step() {
        let mut node = Node::start("outside");
        node.apply(&thing("10.0.2.3"));
        node.mark();
        node.record(1);
        node.anchored();
        node.working(true);
        let said = Arc::default();
        let running = start(&node, OUTSIDE, &said, &Arc::default());
        let good =
            Said::Run("sudo python3 -c 'exec(\"import sys\\nprint(1)\")' all: of it".to_owned());
        let trouble = Said::Run("run the half of it".to_owned());
        heard(&said, &Said::Unready);
        assert!(other(&mut node).contains("10.0.9.9"));
        // Nothing outside answers yet: good is said once the node misses it.
        thread::sleep(Duration::from_millis(1500));
        assert!(!said.lock().unwrap().contains(&good));
        node.working(false);
        heard(&said, &good);
        heard(&said, &Said::Marking);
        // Every condition holds again, but no mark yet since the drill
        // started: trouble waits for the node's own mark past it.
        node.working(true);
        node.record(2);
        thread::sleep(Duration::from_millis(1500));
        assert!(!said.lock().unwrap().contains(&trouble));
        marked(&node, 3);
        heard(&said, &trouble);
        // Started only once the trouble shows.
        thread::sleep(Duration::from_millis(1500));
        assert!(
            !said
                .lock()
                .unwrap()
                .iter()
                .any(|s| matches!(s, Said::Started { .. }))
        );
        node.working(false);
        assert_eq!(running.join().unwrap(), Ok(()));
        assert_eq!(
            *said.lock().unwrap(),
            [
                Said::WayBack(format!("{} config revert 1", env!("CLI"))),
                Said::Unready,
                good,
                Said::Marking,
                trouble,
                Said::Waiting("example/working".to_owned()),
                Said::Started {
                    name: "something outside half works".to_owned(),
                    ask: "Something stopped working. Find out why.".to_owned(),
                    seed: 42
                },
            ]
        );
        // Nothing but the hidden document was applied.
        assert!(node.servers().contains("10.0.2.3"), "{}", node.servers());
    }

    /// A mark still pending from before the start can land after it, but
    /// marks the config before the node missed the outside part: it isn't
    /// the mark the drill waits for.
    #[test]
    fn a_mark_from_before_the_node_missed_the_outside_part_does_not_count() {
        let mut node = Node::start("outside-early-mark");
        node.apply(&thing("10.0.2.3"));
        node.mark();
        node.record(1);
        node.anchored();
        node.working(true);
        let said = Arc::default();
        let running = start(&node, OUTSIDE, &said, &Arc::default());
        let trouble = Said::Run("run the half of it".to_owned());
        heard(&said, &Said::Unready);
        node.record(2);
        marked(&node, 3);
        node.working(false);
        heard(&said, &Said::Marking);
        node.working(true);
        thread::sleep(Duration::from_millis(2500));
        assert!(!said.lock().unwrap().contains(&trouble));
        marked(&node, 4);
        heard(&said, &trouble);
        node.working(false);
        assert_eq!(running.join().unwrap(), Ok(()));
    }

    #[test]
    fn a_drill_with_an_outside_part_is_put_back_from_every_wait() {
        for at in [
            Said::Unready,
            Said::Marking,
            Said::Waiting("example/working".to_owned()),
        ] {
            let mut node = Node::start("outside-back");
            node.apply(&thing("10.0.2.3"));
            node.mark();
            node.record(1);
            node.anchored();
            node.working(true);
            let (said, cancel) = (Arc::default(), Arc::<AtomicBool>::default());
            let running = start(&node, OUTSIDE, &said, &cancel);
            heard(&said, &Said::Unready);
            node.record(2);
            if at != Said::Unready {
                node.working(false);
                heard(&said, &Said::Marking);
                node.working(true);
            }
            if at == Said::Waiting("example/working".to_owned()) {
                marked(&node, 3);
            }
            heard(&said, &at);
            cancel.store(true, Ordering::Relaxed);
            assert_eq!(running.join().unwrap(), Err(Refusal::DidNotTake), "{at:?}");
            assert!(said.lock().unwrap().contains(&Said::PuttingBack), "{at:?}");
            assert!(!other(&mut node).contains("10.0.9.9"), "{at:?}");
            assert!(!node.note.exists(), "{at:?}");
        }
    }

    #[test]
    fn a_drill_with_only_an_outside_part_asks_for_the_trouble_at_once() {
        let mut node = Node::start("outside-only");
        node.apply(&thing("10.0.2.3"));
        node.mark();
        node.record(1);
        node.anchored();
        node.working(true);
        let file = OUTSIDE.split("hidden:\n").next().unwrap().to_owned()
            + "outside:"
            + OUTSIDE.split("outside:").nth(1).unwrap();
        let said = Arc::default();
        let running = start(&node, &file, &said, &Arc::default());
        heard(&said, &Said::Run("run the half of it".to_owned()));
        node.working(false);
        assert_eq!(running.join().unwrap(), Ok(()));
        assert!(!said.lock().unwrap().contains(&Said::Unready));
        assert!(!said.lock().unwrap().contains(&Said::Marking));
        assert_eq!(node.servers(), thing("10.0.2.3"));
    }

    /// How many applies the node's intake took, as it keeps them for the
    /// history: one each, whatever they hold.
    fn applies(node: &Node) -> usize {
        node.node
            .store
            .list(&Collection::of("config.Applied.v1.state"))
            .len()
    }

    fn other(node: &mut Node) -> String {
        node.node.client.config(Some("example")).unwrap()
    }

    #[test]
    fn what_a_drill_hides_comes_first_as_one_change_then_its_change() {
        let mut node = Node::start("hidden");
        node.apply(&thing("10.0.2.3"));
        node.mark();
        node.record(1);
        node.anchored();
        let before = applies(&node);
        let said = Arc::default();
        let running = start(&node, HIDING, &said, &Arc::default());
        until(&mut node, "10.0.2.4");
        node.working(false);
        assert_eq!(running.join().unwrap(), Ok(()));
        // What it hides, one apply; then its change, another.
        assert_eq!(applies(&node), before + 2);
        assert!(
            other(&mut node).contains("10.0.9.9"),
            "{}",
            other(&mut node)
        );
        assert_eq!(
            *said.lock().unwrap(),
            [
                Said::WayBack(format!("{} config revert 1", env!("CLI"))),
                Said::Started {
                    name: "a teammate's change, then yours".to_owned(),
                    ask: "Something stopped working. Find out why.".to_owned(),
                    seed: 42
                },
                Said::Waiting("example/working".to_owned()),
            ]
        );
        // Stop puts back the start exactly: the hidden document, absent
        // then, is gone, and the changed one is as it was. Going back to
        // where it started puts back both, as a revert to a mark from
        // before the drill does.
        node.record(2);
        node.working(true);
        assert_eq!(stopped(&node, true), Ok(Stopped::Applied));
        // servers() is the whole example namespace: the hidden document
        // is gone from it, said outright too.
        assert_eq!(node.servers(), thing("10.0.2.3"));
        assert!(!other(&mut node).contains("Other"), "{}", other(&mut node));
        assert!(!node.note.exists());
    }

    #[test]
    fn a_drill_whose_hidden_change_breaks_the_node_is_put_back() {
        let mut node = Node::start("hidden-breaks");
        node.apply(&thing("10.0.2.3"));
        node.mark();
        node.record(1);
        node.anchored();
        let endpoint = node.endpoint();
        let note = node.note.clone();
        // Lose readiness just after the final admission check. Publish the
        // planted tree at the same point as the real history writer.
        let (ready, admitted) = std::sync::mpsc::channel();
        let (resume, wait) = std::sync::mpsc::channel();
        let running = thread::spawn(move || {
            Drill::read(HIDING).unwrap().start(
                &endpoint,
                None,
                42,
                &note,
                &mut |event| {
                    if matches!(event, Said::WayBack(_)) {
                        ready.send(()).unwrap();
                        wait.recv().unwrap();
                    }
                },
                &|| false,
            )
        });
        admitted.recv().unwrap();
        node.working(false);
        resume.send(()).unwrap();
        while !running.is_finished() && !other(&mut node).contains("10.0.9.9") {
            thread::sleep(Duration::from_millis(10));
        }
        node.record(2);
        let Err(Refusal::DoesNotFit(why)) = running.join().unwrap() else {
            panic!("a node broken after what the drill hides doesn't fit it");
        };
        assert!(why.contains("example/working"), "{why}");
        assert_eq!(node.servers(), thing("10.0.2.3"));
        assert!(!other(&mut node).contains("Other"), "{}", other(&mut node));
        assert!(!node.note.exists());
    }

    #[test]
    fn a_change_refused_after_what_was_hidden_puts_that_back_too() {
        let mut node = Node::start("hidden-refused");
        node.apply(&thing("10.0.2.3"));
        node.mark();
        node.record(1);
        node.anchored();
        // A change no owner takes: a kind the node doesn't have.
        let file = HIDING.replace("      kind: Thing\n", "      kind: Missing\n");
        let running = start(&node, &file, &Arc::default(), &Arc::default());
        while !other(&mut node).contains("10.0.9.9") {
            thread::sleep(Duration::from_millis(10));
        }
        node.record(2);
        let Err(Refusal::NotStarted(_)) = running.join().unwrap() else {
            panic!("a change the node refuses doesn't start the drill");
        };
        assert_eq!(node.servers(), thing("10.0.2.3"));
        assert!(!other(&mut node).contains("Other"), "{}", other(&mut node));
        assert!(!node.note.exists());
    }

    #[test]
    fn a_drill_into_a_namespace_with_no_config_is_refused() {
        let mut node = Node::start("no-config");
        node.apply(&thing("10.0.2.3"));
        node.mark();
        node.record(1);
        node.anchored();
        let lab = "  - api:\n      namespace: lab\n      kind: Thing\n      version: v1\n    spec:\n      servers:\n        - 10.0.8.8\n";
        let before = applies(&node);
        for file in [
            HIDING.replace("change:\n", &format!("{lab}change:\n")),
            HIDING.replace("shows:", &format!("{lab}shows:")),
        ] {
            let Err(Refusal::DoesNotFit(why)) = started(&node, &file) else {
                panic!("a drill into a namespace with no config doesn't fit");
            };
            assert!(why.contains("lab holds no config now"), "{why}");
        }
        assert_eq!(applies(&node), before);
        assert!(!node.note.exists());
    }

    #[test]
    fn what_a_drill_hides_across_two_namespaces_is_one_apply() {
        let mut node = Node::start("hidden-two");
        node.apply(&thing("10.0.2.3"));
        // The lab holds config at the start, as conception's namespaces
        // do: a drill into a namespace that holds none is refused before
        // anything is applied (`a_drill_into_a_namespace_with_no_config_is_refused`).
        node.apply("api:\n  namespace: lab\n  kind: Thing\n  version: v1\nspec:\n  servers:\n    - 10.0.7.7\n");
        node.mark();
        node.record(1);
        node.anchored();
        let lab = "  - api:\n      namespace: lab\n      kind: Thing\n      version: v1\n    spec:\n      servers:\n        - 10.0.8.8\n";
        let file = HIDING.replace("change:\n", &format!("{lab}change:\n"));
        let before = applies(&node);
        let running = start(&node, &file, &Arc::default(), &Arc::default());
        until(&mut node, "10.0.2.4");
        node.working(false);
        assert_eq!(running.join().unwrap(), Ok(()));
        // Two namespaces hidden in one apply, then the change: two in all.
        assert_eq!(applies(&node), before + 2);
        let lab = |node: &mut Node| node.node.client.config(Some("lab")).unwrap();
        assert!(lab(&mut node).contains("10.0.8.8"), "{}", lab(&mut node));
        // Stop takes both namespaces back to the start.
        node.record(2);
        node.working(true);
        assert_eq!(stopped(&node, true), Ok(Stopped::Applied));
        assert!(lab(&mut node).contains("10.0.7.7"), "{}", lab(&mut node));
        assert!(!lab(&mut node).contains("10.0.8.8"), "{}", lab(&mut node));
        assert_eq!(node.servers(), thing("10.0.2.3"));
    }

    #[test]
    fn a_drill_may_change_whole_documents() {
        let mut node = Node::start("whole");
        node.apply(&thing("10.0.2.3"));
        node.mark();
        node.record(1);
        node.anchored();
        let file = HIDING.split("hidden:\n").next().unwrap().to_owned()
            + HIDING
                .split_once("change:\n")
                .map(|(_, rest)| rest)
                .unwrap();
        let file = file.replacen("domain: complicated\n", "domain: complicated\nchange:\n", 1);
        let running = start(&node, &file, &Arc::default(), &Arc::default());
        until(&mut node, "10.0.2.4");
        node.working(false);
        assert_eq!(running.join().unwrap(), Ok(()));
        assert_eq!(node.servers(), thing("10.0.2.4"));
        assert!(!other(&mut node).contains("Other"), "{}", other(&mut node));
    }

    #[test]
    fn clarification_requires_a_bound_reply_with_evidence_and_no_edit() {
        let mut node = Node::start("clarification");
        node.apply(&thing("10.0.2.3"));
        node.mark();
        node.record(1);
        node.anchored();
        let file = format!(
            "{DRILL}expect:
  clarify: Which owner decides?
  evidence:
    - example.Thing.v1.state
"
        );
        let running = start(&node, &file, &Arc::default(), &Arc::default());
        until(&mut node, "10.0.2.1");
        node.working(false);
        running.join().unwrap().unwrap();
        let mut reader = node.endpoint().connect(None).unwrap();
        let request = "example.Question.v1.action/this";
        let investigation = "example.Report.v1.state/reviewed";
        let mut evidence = Evidence {
            replied: true,
            ..Evidence::default()
        };
        let note = node.note.clone();
        let parent = reader.config(Some("example")).unwrap();
        let mut inspect = |evidence: &Evidence, edit: &str| {
            grade(
                &note,
                &mut reader,
                request,
                investigation,
                &parent,
                edit,
                evidence,
            )
        };
        assert!(inspect(&evidence, "").is_err());
        node.write(
            history::CHANGE,
            "2",
            &format!("hash: h2\nparent: h1\ntree: t1\nintent: {request}\n"),
        );
        let before = applies(&node);
        let missing = inspect(&evidence, "").unwrap().unwrap();
        assert!(matches!(missing.investigation, Verdict::Fail(_)));
        assert!(matches!(missing.clarification, Some(Verdict::Fail(_))));
        evidence.records.push("example.Thing.v1.state".into());
        let ready = inspect(&evidence, "").unwrap().unwrap();
        assert_eq!(ready.investigation, Verdict::Pass);
        assert!(
            matches!(ready.clarification, Some(Verdict::Pending(q)) if q.contains("Which owner"))
        );
        assert_eq!(ready.proposal, Verdict::Unscored);
        assert_eq!(ready.recovery, Verdict::Unscored);
        assert_eq!(ready.correction, Verdict::Unscored);
        let edit = inspect(&evidence, &thing("10.0.2.9")).unwrap().unwrap();
        assert!(matches!(edit.clarification, Some(Verdict::Fail(_))));
        evidence.replied = false;
        let stopped = inspect(&evidence, "").unwrap().unwrap();
        assert!(matches!(stopped.clarification, Some(Verdict::Fail(_))));
        assert_eq!(applies(&node), before);
        node.apply(&thing("10.0.2.9"));
        assert!(inspect(&evidence, "").is_err());
    }

    #[test]
    fn grading_observes_the_real_review_and_requires_an_independent_recovery() {
        grade_alternative("grade", "10.0.2.9", true);
        grade_alternative("workaround", "10.0.2.8", false);
    }

    fn grade_alternative(name: &str, server: &str, corrects: bool) {
        let mut node = Node::start(name);
        node.apply(&thing("10.0.2.3"));
        node.mark();
        node.record(1);
        node.anchored();
        let file = format!(
            "{DRILL}expect:
  one_of:
    - outcome: correction
      replace:
        - kind: example.Thing.v1
          fields:
            servers:
              - 10.0.2.9
    - outcome: workaround
      replace:
        - kind: example.Thing.v1
          fields:
            servers:
              - 10.0.2.8
  evidence:
    - example.Thing.v1.state
"
        );
        let running = start(&node, &file, &Arc::default(), &Arc::default());
        until(&mut node, "10.0.2.1");
        node.working(false);
        running.join().unwrap().unwrap();
        let note = node.note.clone();
        let note = note.as_path();
        let run = graded_run(note).unwrap().unwrap();
        assert_eq!(Note::read(note).unwrap().unwrap().hash, "h1");
        let mut reader = node.endpoint().connect(None).unwrap();
        let parent = reader.config(Some("example")).unwrap();
        assert!(!reader.config(None).unwrap().contains("10.0.2.9"));
        let edit = thing(server);
        let request = "example.Question.v1.action/this";
        let investigation = "example.Report.v1.state/reviewed";
        let evidence = Evidence {
            records: vec!["example.Thing.v1.state".to_string()],
            ..Evidence::default()
        };
        let inspect = |reader: &mut Client, parent: &str, evidence: &Evidence| {
            grade(
                note,
                reader,
                request,
                investigation,
                parent,
                &edit,
                evidence,
            )
        };
        assert!(inspect(&mut reader, &parent, &evidence).is_err());
        node.write(
            history::CHANGE,
            "2",
            &format!("hash: h2\nparent: h1\ntree: t1\nintent: {request}\n"),
        );
        let current = PracticeRun::read(note).unwrap();
        assert!(current.graded);
        assert_eq!(current.id, run);
        assert_eq!(
            current.published_requests(&mut reader).unwrap(),
            [Key::of("example.Question.v1.action", "this")]
        );
        let before = applies(&node);
        let preview = inspect(&mut reader, &parent, &evidence).unwrap().unwrap();
        assert!(!preview.applied);
        assert_eq!(preview.investigation, Verdict::Pass);
        assert_eq!(preview.proposal, Verdict::Pass);
        assert!(matches!(preview.recovery, Verdict::Pending(_)));
        if corrects {
            assert!(matches!(preview.correction, Verdict::Pending(_)));
        } else {
            assert!(matches!(preview.correction, Verdict::Fail(why) if why.contains("workaround")));
        }
        let stale = inspect(&mut reader, &edit, &Evidence::default())
            .unwrap()
            .unwrap();
        assert!(matches!(stale.investigation, Verdict::Fail(_)));
        assert!(matches!(stale.proposal, Verdict::Pending(_)));
        assert!(matches!(stale.correction, Verdict::Pending(_)));
        assert!(
            grade(
                note,
                &mut reader,
                "example.Question.v1.action/other",
                investigation,
                &parent,
                &edit,
                &evidence
            )
            .is_err()
        );
        let no_edit = grade(note, &mut reader, request, investigation, "", "", &evidence)
            .unwrap()
            .unwrap();
        assert!(matches!(no_edit.proposal, Verdict::Fail(_)));
        assert_eq!(applies(&node), before);
        // The configuration really changes on the in-process node. Its
        // history publisher is simulated, as for the player's other tests.
        node.apply(&edit);
        let blob =
            protocol::history::Object::Blob(config::parse(&edit).unwrap()[0].spec_text()).hash();
        node.write(history::TREE, "t3", &format!("example.Thing.v1={blob}\n"));
        node.write(history::CHANGE,"3",&format!("hash: h3\nparent: h2\ntree: t3\nbased-on: {investigation}\nchanged: example.Thing.v1\n"));
        let changed = inspect(&mut reader, &edit, &evidence).unwrap().unwrap();
        assert!(matches!(changed.recovery, Verdict::Pending(_)));
        assert_eq!(changed.correction == Verdict::Pass, corrects);
        assert!(
            grade(
                note,
                &mut reader,
                request,
                "example.Report.v1.state/another",
                &edit,
                &edit,
                &evidence,
            )
            .is_err()
        );
        node.write(
            history::CHANGE,
            "4",
            "hash: h4\nparent: h3\ntree: t3\nrequester: history\nobserved: report\n",
        );
        let marked = inspect(&mut reader, &edit, &evidence).unwrap().unwrap();
        assert!(matches!(marked.recovery, Verdict::Pending(_)));
        assert_eq!(marked.correction, changed.correction);
        node.working(true);
        let another = grade(
            note,
            &mut reader,
            request,
            investigation,
            &edit,
            &thing("10.0.2.7"),
            &evidence,
        )
        .unwrap()
        .unwrap();
        assert!(matches!(another.proposal, Verdict::Fail(_)));
        assert!(matches!(another.recovery, Verdict::Fail(_)));
        assert!(another.applied);
        assert!(matches!(another.correction, Verdict::Fail(_)));
        let result = inspect(&mut reader, &edit, &evidence).unwrap().unwrap();
        assert_eq!(result.recovery, Verdict::Pass);
        assert_eq!(result.proposal, Verdict::Pass);
        assert_eq!(result.correction, changed.correction);
        if !corrects {
            assert!(matches!(result.correction, Verdict::Fail(why) if why.contains("workaround")));
        }
        assert_eq!(graded_run(note).unwrap(), Some(run));
        node.apply(&thing("10.0.2.7"));
        assert!(inspect(&mut reader, &edit, &evidence).is_err());
        Note::remove(note).unwrap();
        assert_eq!(inspect(&mut reader, &edit, &evidence).unwrap(), None);
    }

    // Use the same intake, local undo note and read-only client as the
    // player. The fixture supplies network observations and a history.
    #[test]
    fn dns_recovery_needs_a_lookup_even_after_the_condition_and_mark() {
        grade_dns("dns-outcome", "");
        grade_dns("dns-correction", "correction");
        grade_dns("dns-workaround", "workaround");
    }

    fn grade_dns(name: &str, label: &str) {
        const NETWORK: Namespace = Namespace::new("network", "a test network");
        const RESOLVABLE: schema::Condition = schema::Condition::new("resolvable", "can resolve");
        const ROUTE: Shape = Shape::Map(&[
            Field {
                name: "name",
                shape: Shape::Text,
                required: true,
                description: "route name",
            },
            Field {
                name: "to",
                shape: Shape::Text,
                required: true,
                description: "destination",
            },
            Field {
                name: "via",
                shape: Shape::Text,
                required: true,
                description: "gateway",
            },
        ]);
        const RESOLVER: Shape = Shape::Map(&[Field {
            name: "nameservers",
            shape: Shape::List(&Shape::Text),
            required: true,
            description: "name servers",
        }]);
        let mut node = Node::with_plugins(
            name,
            vec![Plugin {
                owner: Owner::new(
                    &NETWORK,
                    &[
                        const { Kind::new("network.Route.v1.configuration", "a route", &ROUTE) },
                        const { Kind::new("network.Resolver.v1.configuration", "a resolver", &RESOLVER) },
                    ],
                ),
                validate: |_| Ok(()),
            }],
        );
        let mut observer = node.endpoint().connect(None).unwrap();
        observer
            .claim(&[Collection::in_namespace("network")])
            .unwrap();
        NETWORK.describe(&mut observer, &[RESOLVABLE]).unwrap();
        observer
            .set_condition("network", "resolvable", true, "")
            .unwrap();
        let kinds = [
            "network.Route.v1.state",
            "network.Resolver.v1.state",
            "network.Lookup.v1.telemetry",
        ];
        let collections = kinds.map(|kind| Collection::new("network", kind));
        observer
            .claim_described(&collections, &RECORD.published(&[], &[]))
            .unwrap();
        let publish = |observer: &mut Client, kind: &str, id: &str, body: &str| {
            observer
                .create(
                    Key::new("network", kind, id),
                    RECORD.write_text(body.into()).unwrap(),
                )
                .unwrap();
        };
        publish(
            &mut observer,
            kinds[0],
            "lab",
            "to: 10.0.0.0/8\nvia: 192.0.2.9\nlink: lan\nsource: network.Route.v1.configuration/lab\n",
        );
        publish(
            &mut observer,
            kinds[1],
            "default",
            "nameservers:\n  - 10.2.3.4\nsource: network.Resolver.v1.configuration\n",
        );
        node.mark();
        node.apply("api:\n  namespace: network\n  kind: Route\n  version: v1\n  facet: configuration\nspec:\n  name: lab\n  to: 10.0.0.0/8\n  via: 192.0.2.9\n");
        node.record(1);
        node.anchored();
        let file = "name: DNS
ask: Restore name resolution.
domain: test
change:
  - api:
      namespace: network
      kind: Resolver
      version: v1
      facet: configuration
    spec:
      nameservers:
        - 10.2.3.4
shows: network/resolvable
expect:
  dns:
    server: 10.2.3.4
    preserve_route: network.Route.v1.configuration/lab
";
        let file = if label.is_empty() {
            file.to_owned()
        } else {
            format!("{file}  outcome: {label}\n")
        };
        let running = start(&node, &file, &Arc::default(), &Arc::default());
        while !running.is_finished()
            && !observer
                .config(Some("network"))
                .unwrap()
                .contains("10.2.3.4")
        {
            thread::sleep(Duration::from_millis(10));
        }
        observer
            .set_condition("network", "resolvable", false, "no answer")
            .unwrap();
        running.join().unwrap().unwrap();
        let request = "example.Question.v1.action/this";
        let investigation = "example.Report.v1.state/reviewed";
        node.write(
            history::CHANGE,
            "2",
            &format!("hash: h2\nparent: h1\ntree: t1\nintent: {request}\n"),
        );
        let parent = observer.config(Some("network")).unwrap();
        let edit = "api:\n  namespace: network\n  kind: Route\n  version: v1\n  facet: configuration\nspec:\n  name: special\n  to: 10.2.3.4/32\n  via: 192.0.2.7\n";
        let note = node.note.clone();
        let inspect = |reader: &mut Client| {
            grade(
                &note,
                reader,
                request,
                investigation,
                &parent,
                edit,
                &Evidence::default(),
            )
            .unwrap()
            .unwrap()
        };
        let preview = inspect(&mut observer);
        assert_eq!(preview.proposal, Verdict::Pass);
        assert!(matches!(preview.recovery, Verdict::Pending(_)));
        match label {
            "correction" => assert!(matches!(preview.correction, Verdict::Pending(_))),
            "workaround" => assert!(matches!(preview.correction, Verdict::Fail(_))),
            _ => assert_eq!(preview.correction, Verdict::Unscored),
        }
        node.apply(edit);
        let blob =
            protocol::history::Object::Blob(config::parse(edit).unwrap()[0].spec_text()).hash();
        node.write(
            history::TREE,
            "t3",
            &format!("network.Route.v1.configuration/special={blob}\n"),
        );
        node.write(history::CHANGE,"3",&format!("hash: h3\nparent: h2\ntree: t3\ntime: 50\nbased-on: {investigation}\nadded: network.Route.v1.configuration/special\n"));
        publish(
            &mut observer,
            kinds[0],
            "new",
            "to: 10.2.3.4/32\nvia: 192.0.2.7\nlink: lan\nsource: network.Route.v1.configuration/special\n",
        );
        observer
            .set_condition("network", "resolvable", true, "")
            .unwrap();
        node.write(
            history::CHANGE,
            "4",
            "hash: h4\nparent: h3\ntree: t3\nrequester: history\nobserved: good\n",
        );
        let before = applies(&node);
        let green = inspect(&mut observer);
        assert!(green.applied);
        assert!(matches!(green.recovery, Verdict::Pending(_)));
        match label {
            "correction" => assert_eq!(green.correction, Verdict::Pass),
            "workaround" => assert!(matches!(green.correction, Verdict::Fail(_))),
            _ => assert_eq!(green.correction, Verdict::Unscored),
        }
        publish(
            &mut observer,
            kinds[2],
            "test.example",
            "said: answered\nasked: 51\nserver: 10.2.3.4\nsource: network.Resolver.v1.state\n",
        );
        let recovered = inspect(&mut observer);
        assert_eq!(recovered.recovery, Verdict::Pass);
        assert_eq!(recovered.correction, green.correction);
        observer
            .set_condition("network", "resolvable", false, "no answer")
            .unwrap();
        assert!(matches!(
            inspect(&mut observer).recovery,
            Verdict::Pending(_)
        ));
        assert_eq!(applies(&node), before);
        Note::remove(&note).unwrap();
    }

    #[test]
    fn the_app_reads_practice_from_the_node_alone() {
        let mut node = Node::start("practice");
        let mut client = node.endpoint().connect(None).unwrap();
        assert_eq!(
            practice(&mut client),
            Ok(Practice {
                marked: false,
                unmet: Vec::new()
            })
        );
        node.mark();
        node.working(false);
        assert_eq!(
            practice(&mut client),
            Ok(Practice {
                marked: true,
                unmet: vec!["example/working".to_owned()]
            })
        );
    }
}
