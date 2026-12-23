// SPDX-License-Identifier: MPL-2.0

//! Fuzzing config's parsers, and the writer they read back. configd saves
//! the config as the writer renders it and applies it again at boot, so
//! anything that doesn't read back the same changes or loses a node's
//! config across a reboot.

use config::{
    Document, expression, parse,
    schema::{self, Field, Shape},
    yaml::{self, Value},
};

use crate::{
    mutate::mutate,
    property,
    rng::Rng,
    sample::{self, Documents, Pool},
};

/// Texts the mutations start from, between them using what the parser
/// reads: nesting, lists of maps, quoting, block scalars, comments,
/// several documents, expressions and their escape.
const CORPUS: &[&str] = &[
    "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\nspec:\n  name: eth0\n  up: true\n  mtu: 1500\n",
    "api:\n  namespace: network\n  kind: Hostname\n  version: v1\n  facet: configuration\nspec:\n  hostname: node-${storage.Disk.v1.state/vda#serial}-$${x}\n",
    "# lead\napi:\n  namespace: time\n  kind: Sync\n  version: v1\n  facet: configuration\nspec:\n  servers:\n    - 10.0.2.2\n    - \"time.cloudflare.com\"   # quoted\n---\n\napi:\n  namespace: network\n  kind: Resolver\n  version: v1\n  facet: configuration\nspec:\n  nameservers:\n  search:\n    - lan.test\n",
    "a:\n  - b: 1\n    c:\n      - d\n      - 'e f'\n  - g\nh: |\n  line one\n  line two\ni: >\n  folded\n  text\nj: \"q\\\"uote\\n\"\n",
    "- 1\n-\n  - 2\n  - 3\n- k: v\n...\n",
];

fn corpus_case(rng: &mut Rng) -> String {
    let start = *rng.pick(CORPUS);
    mutate(rng, start)
}

#[test]
fn yaml_reads_back_what_it_writes() {
    property("yaml round trip", corpus_case, |text| {
        let Ok(documents) = yaml::parse(text) else {
            return Ok(());
        };
        for (_, value) in documents {
            // A document with nothing set writes as nothing at all.
            if value == Value::Map(Vec::new()) {
                continue;
            }
            let written = yaml::render(&value);
            let read: Vec<Value> = yaml::parse(&written)
                .map_err(|why| format!("what it wrote doesn't parse: {why}\n{written}"))?
                .into_iter()
                .map(|(_, value)| value)
                .collect();
            if read != [value.clone()] {
                return Err(format!(
                    "read {value:?}\nwrote {written:?}\nread back {read:?}"
                ));
            }
        }
        Ok(())
    });
}

#[test]
fn documents_read_back_what_they_write() {
    property("document round trip", corpus_case, |text| {
        let Ok(documents) = parse(text) else {
            return Ok(());
        };
        let written = Documents(documents.clone()).text();
        let read = parse(&written).map_err(|why| format!("{why}\nin\n{written}"))?;
        if read != documents {
            return Err(format!("wrote\n{written}\nread back {read:?}"));
        }
        Ok(())
    });
}

#[test]
fn expressions_and_schemas_never_panic() {
    property("expressions and schemas", corpus_case, |text| {
        let Ok(documents) = parse(text) else {
            return Ok(());
        };
        for document in &documents {
            let _ = expression::has_expressions(&document.spec);
            let _ = expression::document_references(document);
            let _ = expression::expand_with(document, store::links::is_type, &mut |_| {
                Some(Some("v".to_owned()))
            });
            let _ = expression::expand_with(document, store::links::is_type, &mut |_| Some(None));
            let _ = expression::expand_with(document, store::links::is_type, &mut |_| None);
            let _ = schema::check(&document.spec, &ANY, "spec");
        }
        Ok(())
    });
}

/// A schema with a field of every shape, for generated documents.
const ANY: Shape = Shape::Map(&[
    Field {
        name: "name",
        shape: Shape::Text,
        required: true,
        description: "a field for the test",
    },
    Field {
        name: "text",
        shape: Shape::Text,
        required: false,
        description: "a field for the test",
    },
    Field {
        name: "flag",
        shape: Shape::Bool,
        required: false,
        description: "a field for the test",
    },
    Field {
        name: "count",
        shape: Shape::Integer {
            min: 68,
            max: 65535,
        },
        required: false,
        description: "a field for the test",
    },
    Field {
        name: "list",
        shape: Shape::List(&Shape::Text),
        required: false,
        description: "a field for the test",
    },
    Field {
        name: "items",
        shape: Shape::List(&Shape::Map(&[
            Field {
                name: "to",
                shape: Shape::Text,
                required: true,
                description: "a field for the test",
            },
            Field {
                name: "via",
                shape: Shape::Text,
                required: false,
                description: "a field for the test",
            },
        ])),
        required: false,
        description: "a field for the test",
    },
]);

/// Text of the characters YAML gives meaning to.
fn any_text(rng: &mut Rng) -> String {
    const CHARS: &[char] = &[
        'a', 'b', '0', '1', ' ', ':', '#', '-', '"', '\'', '\\', '\n', '\t', '\r', '|', '>', '$',
        '{', '}', '[', ']', ',', '&', '*', '!', '?', '%', '@', '`', '.', 'é', '\u{feff}',
    ];
    (0..rng.below(8)).map(|_| *rng.pick(CHARS)).collect()
}

/// `value` with each empty text a map holds left out, as YAML reads it
/// back; false if that leaves a list's item with nothing set.
fn unset_empty(value: &mut Value) -> bool {
    match value {
        Value::Map(entries) => {
            entries.retain(|(_, v)| !matches!(v, Value::Scalar(t) if t.is_empty()));
            entries.iter_mut().all(|(_, v)| unset_empty(v))
        }
        Value::List(items) => items
            .iter_mut()
            .all(|item| unset_empty(item) && *item != Value::Map(Vec::new())),
        Value::Scalar(_) => true,
    }
}

#[test]
fn any_text_a_spec_holds_reads_back() {
    property(
        "spec values round trip",
        |rng| {
            let mut pool = Pool::default();
            for _ in 0..8 {
                pool.scalars.push(any_text(rng));
            }
            sample::documents(rng, &[("test.Thing.v1", &ANY)], &pool, 3, false)
        },
        |documents| {
            // A name that isn't a name is refused at parse, which is right.
            let names_fit = documents.0.iter().all(|d| {
                d.name
                    .as_deref()
                    .is_some_and(|n| !n.is_empty() && !n.contains('/') && !n.contains("${"))
            });
            if !names_fit {
                return Ok(());
            }
            let written = documents.text();
            // Empty is unset: an empty text is written as a bare key and
            // read back as nothing, and a list's item with nothing set is
            // no item a person can write.
            let mut expected = documents.0.clone();
            for document in &mut expected {
                if !unset_empty(&mut document.spec) {
                    return Ok(());
                }
            }
            let read = parse(&written).map_err(|why| format!("{why}\nin\n{written}"))?;
            if read != expected {
                let wrote: Vec<&Document> = documents.0.iter().collect();
                return Err(format!("wrote {wrote:?}\nread back {read:?}"));
            }
            Ok(())
        },
    );
}

/// One kind, `<namespace>.Value.v1`, for the fault tests' two owners.
const VALUE: Shape = Shape::Map(&[
    Field {
        name: "name",
        shape: Shape::Text,
        required: true,
        description: "a field for the test",
    },
    Field {
        name: "value",
        shape: Shape::Text,
        required: true,
        description: "a field for the test",
    },
]);

/// An apply across two namespaces whose owners stall or crash between
/// judging it and writing it, every way at once, with another apply
/// straight after: each must end fully in, as it reports, or fully out,
/// never half, and the later one wins.
#[test]
fn an_apply_lands_whole_or_not_at_all_whatever_its_owners_do() {
    use std::{thread, time::Duration};

    use crate::node::{Fault, Plugin, start_plugins};

    let timeout = Duration::from_millis(200);
    let (short, long) = (Duration::from_millis(60), Duration::from_millis(500));
    let faults = [
        Fault::None,
        Fault::Stall(short),
        Fault::Stall(long),
        Fault::Crash(short),
        Fault::Crash(long),
    ];
    let both = |value: &str| {
        ["a", "b"]
            .map(|ns| {
                format!(
                    "api:\n  namespace: {ns}\n  kind: Value\n  version: v1\nspec:\n  name: x\n  value: {value}\n"
                )
            })
            .join("---\n")
    };

    let mut runs = Vec::new();
    for (n, first) in faults.iter().enumerate() {
        for (m, second) in faults.iter().enumerate() {
            let (first, second, both) = (*first, *second, both);
            runs.push(thread::spawn(move || {
                let plugins = ["a", "b"]
                    .map(|ns| Plugin {
                        owner: config::owner::Owner::new(
                            &config::schema::Namespace::new(ns, "a namespace for the test"),
                            &[config::schema::Kind::new(
                                &*format!("{ns}.Value.v1").leak(),
                                "a kind for the test",
                                &VALUE,
                            )],
                        ),
                        validate: |_| Ok(()),
                    })
                    .into();
                let (mut node, armed) = start_plugins(
                    &format!("faults-{n}-{m}"),
                    plugins,
                    &Default::default(),
                    timeout,
                );
                let (before, _) = node.client.apply(&both("old")).unwrap();
                assert!(before, "the starting config was refused");
                *armed[0].lock().unwrap() = first;
                *armed[1].lock().unwrap() = second;
                let (committed, verdicts) = node.client.apply(&both("new")).unwrap();
                // Straight after, while an owner may still be stalled or
                // down: a later apply must win over the one it hasn't
                // written yet, or be refused and change nothing.
                let (later, _) = node.client.apply(&both("newer")).unwrap();
                // Long enough for every stall to end and every crash to
                // come back, and for what it left to settle.
                thread::sleep(long * 3);
                let mut value = |ns: &str| {
                    let config = node.client.config(Some(ns)).unwrap();
                    ["newer", "new", "old"]
                        .into_iter()
                        .find(|v| config.contains(&format!("value: {v}\n")))
                        .unwrap_or("none")
                };
                let (a, b) = (value("a"), value("b"));
                let expected = match (committed, later) {
                    (_, true) => "newer",
                    (true, false) => "new",
                    (false, false) => "old",
                };
                let whole = a == expected && b == expected;
                (!whole).then(|| {
                    format!(
                        "a {first:?}, b {second:?}: committed {committed} ({verdicts:?}), \
                         then {later}, left a {a} and b {b}, not {expected}"
                    )
                })
            }));
        }
    }
    let broken: Vec<String> = runs
        .into_iter()
        .filter_map(|run| run.join().unwrap())
        .collect();
    assert!(
        broken.is_empty(),
        "{} of 25 ways ended half:\n{}",
        broken.len(),
        broken.join("\n")
    );
}

/// A kind with an optional map and an optional list beside its value.
const SPARE: Shape = Shape::Map(&[
    Field {
        name: "name",
        shape: Shape::Text,
        required: true,
        description: "a field for the test",
    },
    Field {
        name: "value",
        shape: Shape::Text,
        required: true,
        description: "a field for the test",
    },
    Field {
        name: "extra",
        shape: Shape::Map(&[Field {
            name: "note",
            shape: Shape::Text,
            required: false,
            description: "a field for the test",
        }]),
        required: false,
        description: "a field for the test",
    },
    Field {
        name: "tags",
        shape: Shape::List(&Shape::Text),
        required: false,
        description: "a field for the test",
    },
]);

/// A document applied with optional keys and nothing after them, a map's
/// and a list's, commits and reads back without them: `key:` with nothing
/// after it is the field unset, so no text says an empty value was set.
#[test]
fn an_empty_optional_key_is_applied_as_unset() {
    let owner = config::owner::Owner::new(
        &config::schema::Namespace::new("c", "a namespace for the test"),
        &[config::schema::Kind::new(
            "c.Spare.v1",
            "a kind for the test",
            &SPARE,
        )],
    );
    let mut node = crate::node::start("empty-key", owner, |_| Ok(()), &Default::default());
    let text = "api:\n  namespace: c\n  kind: Spare\n  version: v1\nspec:\n  name: x\n  value: kept\n  extra:\n  tags:\n";
    let (committed, verdicts) = node.client.apply(text).unwrap();
    assert!(committed, "{verdicts:?}");
    let records = node.store.list(&store::Collection::new("c", "c.Spare.v1"));
    let specs: Vec<String> = records
        .iter()
        .map(|record| String::from_utf8_lossy(&record.spec).into_owned())
        .collect();
    assert_eq!(specs, ["name: x\nvalue: kept\n"]);
}
