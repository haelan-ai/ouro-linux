// SPDX-License-Identifier: MPL-2.0

use std::sync::LazyLock;

use config::{
    schema::{self, Field, IPV4, Shape},
    yaml::Value,
};

use super::*;

/// A route, as the network's schema has one, give or take.
static ROUTE_SHAPE: Shape = Shape::Map(&[
    Field {
        name: "name",
        shape: Shape::Text,
        required: true,
        description: "",
    },
    Field {
        name: "via",
        shape: Shape::Check(&IPV4),
        required: false,
        description: "",
    },
    Field {
        name: "metric",
        shape: Shape::Integer { min: 0, max: 1000 },
        required: false,
        description: "",
    },
    Field {
        name: "up",
        shape: Shape::Bool,
        required: false,
        description: "",
    },
    Field {
        name: "servers",
        shape: Shape::List(&Shape::Check(&IPV4)),
        required: false,
        description: "",
    },
]);

static ROUTE: LazyLock<Schema> = LazyLock::new(|| Schema::from_shape(&ROUTE_SHAPE));

fn whole(text: &str) -> bool {
    let mut matcher = Matcher::new(&ROUTE);
    matcher.accept(text.as_bytes()) && matcher.is_complete()
}

#[test]
fn takes_values_of_its_shape() {
    for text in [
        r#"{"name":"default"}"#,
        r#"{ "name": "default", "via": "10.0.2.2", "metric": 100 }"#,
        "{\n  \"up\": true,\n  \"name\": \"a \\\"quoted\\\" \\u00e9 name\"\n}",
        r#"{"name":"x","servers":[],"metric":0}"#,
        r#"{"name":"x","servers":["1.1.1.1", "8.8.8.8"]}"#,
    ] {
        assert!(whole(text), "{text}");
        // What it takes reads back as a value its schema accepts.
        let value = parse(text).unwrap();
        schema::check(&value, &ROUTE_SHAPE, "spec").unwrap();
    }
}

#[test]
fn refuses_what_its_shape_cant_be() {
    for (text, why) in [
        (r#"{"via":"10.0.2.2"}"#, "a required field left out"),
        (r#"{"name":"a","name":"b"}"#, "a field twice"),
        (
            r#"{"name":"a","gateway":"10.0.2.2"}"#,
            "a field the schema doesn't name",
        ),
        (r#"{"name":"a","via":"10.0.2"}"#, "text its format refuses"),
        (r#"{"name":"a","metric":1001}"#, "a number out of range"),
        (r#"{"name":"a","metric":-1}"#, "a number below range"),
        (r#"{"name":"a","metric":01}"#, "a leading zero"),
        (r#"{"name":"a","metric":"1"}"#, "a number as text"),
        (
            r#"{"name":"a","up":yes}"#,
            "a bool that isn't true or false",
        ),
        (r#"{"name":"a","servers":["1.1.1.1",]}"#, "a trailing comma"),
        (r#"{"name":"a",}"#, "a trailing comma in an object"),
        (r#"{"name":"a"} {}"#, "anything after the value"),
        ("{\"name\":\"a\nb\"}", "a raw line break in text"),
        (r#"{"name":null}"#, "null"),
    ] {
        assert!(!whole(text), "{why}: {text}");
    }
    // A number stops where it would leave its range, which ends at 1000.
    let mut matcher = Matcher::new(&ROUTE);
    assert!(matcher.accept(br#"{"name":"a","metric":100"#));
    assert!(matcher.allows(b"0") && !matcher.allows(b"1") && !matcher.allows(b"00"));
    assert!(matcher.allows(b"}"));
    let mut matcher = Matcher::new(&ROUTE);
    assert!(matcher.accept(br#"{"name":"a","metric":5"#));
    assert!(matcher.allows(b"00") && !matcher.allows(b"000"));
    // Not whole until it's closed.
    let mut matcher = Matcher::new(&ROUTE);
    assert!(matcher.accept(br#"{"name":"a""#));
    assert!(!matcher.is_complete());
    // A refused byte leaves the matcher as it was.
    assert!(!matcher.accept(b"]"));
    assert!(matcher.accept(b"}"));
    assert!(matcher.is_complete());
}

#[test]
fn masks_every_token_that_cant_come_next() {
    let pieces: Vec<Option<Vec<u8>>> = [
        "{", "\"", "name", "\":", " \"", "default", "\"}", "}", "via", "gate", "10.0.2.2", "\",",
        "null", " ", "\n", "1", "0",
    ]
    .iter()
    .map(|p| Some(p.as_bytes().to_vec()))
    .chain([None, Some(Vec::new())])
    .collect();
    let end = (pieces.len() - 1) as u32;
    let vocabulary = Vocabulary::new(pieces, end);
    let allowed = |matcher: &Matcher| {
        let mut logits = vec![0.0; vocabulary.pieces.len()];
        matcher.mask(&mut logits, &vocabulary);
        // Token by token, it judges as the mask does.
        for (token, logit) in logits.iter().enumerate() {
            assert_eq!(
                matcher.allows_token(token as u32, &vocabulary),
                logit.is_finite(),
                "{:?}",
                vocabulary.piece(token as u32)
            );
        }
        logits
            .iter()
            .enumerate()
            .filter(|(_, l)| l.is_finite())
            .map(|(t, _)| String::from_utf8_lossy(vocabulary.piece(t as u32)).into_owned())
            .collect::<Vec<_>>()
    };
    let mut matcher = Matcher::new(&ROUTE);
    assert_eq!(allowed(&matcher), ["{", " ", "\n"]);
    matcher.accept(b"{\"");
    // Keys the schema names, and only those.
    assert_eq!(allowed(&matcher), ["name", "via"]);
    matcher.accept(b"name\": \"default");
    // In text, anything but `":`, which would end it where a value can't.
    assert_eq!(
        allowed(&matcher),
        [
            "{", "\"", "name", " \"", "default", "\"}", "}", "via", "gate", "10.0.2.2", "\",",
            "null", " ", "1", "0"
        ]
    );
    matcher.accept(b"\"}");
    // Whole: only the end.
    assert_eq!(allowed(&matcher), [""]);
}

#[test]
fn reads_json_back_as_config_values() {
    let value = parse(r#"{"b": [1, "x\ny", true], "a": {"c": "😀"}}"#).unwrap();
    assert_eq!(
        value,
        Value::Map(vec![
            (
                "b".into(),
                Value::List(vec![
                    Value::Scalar("1".into()),
                    Value::Scalar("x\ny".into()),
                    Value::Scalar("true".into())
                ])
            ),
            (
                "a".into(),
                Value::Map(vec![("c".into(), Value::Scalar("😀".into()))])
            ),
        ])
    );
    assert!(parse("{} x").is_err());
    assert!(parse(r#"{"a": null}"#).is_err());
}

#[test]
fn checked_text_stays_on_its_way_to_passing() {
    let mut matcher = Matcher::new(&ROUTE);
    assert!(matcher.accept(br#"{"name":"a","via":"10.0."#));
    // Not a word where an address goes, nor a fifth number, nor 256.
    for refused in ["d", "2.2.2", "256", "02", "2..", "/"] {
        assert!(!matcher.allows(refused.as_bytes()), "{refused}");
    }
    assert!(matcher.accept(b"2.2\""));

    for (format, text, could) in [
        ("ipv4", "", true),
        ("ipv4", "192.168.1.", true),
        ("ipv4", "192.168..", false),
        ("ipv4-prefix", "10.20.0.0/", true),
        ("ipv4-prefix", "10.20.0.0/16", true),
        ("ipv4-prefix", "10.20.0/16", false),
        ("ipv4-prefix", "10.20.0.0/33", false),
        ("default-or-ipv4-prefix", "def", true),
        ("default-or-ipv4-prefix", "defaults", false),
        ("ipv4-or-domain", "time.cloudflare.", true),
        ("ipv4-or-domain", "time..com", false),
        ("hostname", "node-1", true),
        ("hostname", "-node", false),
        ("sha256", "cd59", true),
        ("sha256", "CD59", false),
        ("placement", "gp", true),
        ("placement", "tpu", false),
        ("url", "https://huggingface.co/", true),
        ("url", "htt", true),
        ("url", "ftp://", false),
    ] {
        assert_eq!(
            formats::could_begin(format, text),
            Some(could),
            "{format}: {text}"
        );
    }
    assert_eq!(formats::could_begin("unknown", "x"), None);
}

#[test]
fn holds_to_a_schema_as_published() {
    let published = Schema::from_published(&schema::render(&ROUTE_SHAPE)).unwrap();
    for text in [
        r#"{"name":"a","via":"10.0.2.2","metric":7}"#,
        r#"{"name":"b","servers":["1.1.1.1"]}"#,
    ] {
        assert!(Matcher::new(&published).allows(text.as_bytes()), "{text}");
    }
    // Its formats are known by name: an address still can't be a word.
    for text in [
        r#"{"name":"a","via":"gateway"#,
        r#"{"name":"a","via":"10.0.2""#,
        r#"{"name":"a","metric":5000"#,
    ] {
        let mut matcher = Matcher::new(&published);
        assert!(
            !(matcher.accept(text.as_bytes()) && matcher.allows(b",")),
            "{text}"
        );
    }
}

#[test]
fn holds_to_choices_order_and_calls() {
    let tools = Schema::call(vec![
        (
            "get".into(),
            Schema::Map {
                fields: vec![Property {
                    name: "address".into(),
                    schema: Schema::Text(None),
                    required: true,
                }],
                ordered: true,
            },
        ),
        (
            "finish".into(),
            Schema::Map {
                fields: vec![
                    Property {
                        name: "verdict".into(),
                        schema: Schema::Choice(vec!["healthy".into(), "broken".into()]),
                        required: true,
                    },
                    Property {
                        name: "reason".into(),
                        schema: Schema::Text(None),
                        required: false,
                    },
                ],
                ordered: true,
            },
        ),
    ]);
    let takes = |text: &str| {
        let mut matcher = Matcher::new(&tools);
        matcher.accept(text.as_bytes()) && matcher.is_complete()
    };
    assert!(takes(
        r#"{"name": "get", "parameters": {"address": "network/network.Link.v1.state/eth0"}}"#
    ));
    assert!(takes(
        r#"{"name":"finish","parameters":{"verdict":"healthy","reason":"all good"}}"#
    ));
    assert!(takes(
        r#"{"name":"finish","parameters":{"verdict":"broken"}}"#
    ));
    // A tool that isn't one, a choice that isn't one, the other tool's
    // parameters, fields out of order, the parameters before the name.
    for text in [
        r#"{"name":"delete","parameters":{}}"#,
        r#"{"name":"finish","parameters":{"verdict":"fine"}}"#,
        r#"{"name":"get","parameters":{"verdict":"broken"}}"#,
        r#"{"name":"finish","parameters":{"reason":"x","verdict":"broken"}}"#,
        r#"{"parameters":{},"name":"get"}"#,
    ] {
        assert!(!takes(text), "{text}");
    }
}

#[test]
fn takes_a_line_of_reasoning_first() {
    let mut matcher = Matcher::reasoning_first(&ROUTE);
    // Words come first: not the value, not a blank, not a bare break.
    for refused in ["{", " ", "\n"] {
        assert!(!matcher.allows(refused.as_bytes()), "{refused:?}");
    }
    assert!(matcher.accept(b"The default route is missing, so add one.\n"));
    assert!(matcher.accept(br#"{"name":"default"}"#));
    assert!(matcher.is_complete());
    // No value in the reasoning itself.
    assert!(!Matcher::reasoning_first(&ROUTE).allows(b"Add {"));
}

/// Qwen's calls name their parameters `arguments`.
#[test]
fn holds_a_call_to_its_formats_key() {
    let get = || {
        vec![(
            "get".to_owned(),
            Schema::Map {
                fields: vec![Property {
                    name: "address".into(),
                    schema: Schema::Text(None),
                    required: true,
                }],
                ordered: true,
            },
        )]
    };
    let takes = |schema: &Schema, text: &str| {
        let mut matcher = Matcher::new(schema);
        matcher.accept(text.as_bytes()) && matcher.is_complete()
    };
    let qwen = Schema::call_as(get(), "arguments");
    assert!(takes(
        &qwen,
        r#"{"name": "get", "arguments": {"address": "network"}}"#
    ));
    assert!(!takes(
        &qwen,
        r#"{"name": "get", "parameters": {"address": "network"}}"#
    ));
    let llama = Schema::call(get());
    assert!(takes(
        &llama,
        r#"{"name": "get", "parameters": {"address": "network"}}"#
    ));
    assert!(!takes(
        &llama,
        r#"{"name": "get", "arguments": {"address": "network"}}"#
    ));
}

/// A sensitive field takes only the mask: the model can't leave it out of
/// a whole document, nor write a value of its own.
#[test]
fn a_sensitive_field_takes_only_the_mask() {
    let published = config::yaml::parse(
        "type: map\nfields:\n  - name: user\n    type: text\n    required: true\n  - name: key\n    type: text\n    sensitive: true\n    required: true\n",
    )
    .unwrap()
    .remove(0)
    .1;
    let schema = Schema::from_published(&published).unwrap();
    let takes = |text: &str| {
        let mut matcher = Matcher::new(&schema);
        matcher.accept(text.as_bytes()) && matcher.is_complete()
    };
    assert!(takes(r#"{"user": "admin", "key": "••••••"}"#));
    assert!(!takes(r#"{"user": "admin", "key": "hunter2"}"#));
    assert!(!takes(r#"{"user": "admin"}"#));
    assert!(matches!(
        Schema::from_shape(&config::schema::Shape::Sensitive),
        Schema::Choice(choices) if choices == [crate::MASK]
    ));
}

/// A duration a node publishes by its format's name only is held to one,
/// such as a reflex's `10m`: never `0`, which no reflex takes.
#[test]
fn a_published_duration_is_held_to_one() {
    let published = config::yaml::parse(
        "type: map\nfields:\n  - name: refractory\n    type: text\n    format: duration\n    required: true\n",
    )
    .unwrap()
    .remove(0)
    .1;
    let schema = Schema::from_published(&published).unwrap();
    let takes = |text: &str| {
        let mut matcher = Matcher::new(&schema);
        matcher.accept(text.as_bytes()) && matcher.is_complete()
    };
    assert!(takes(r#"{"refractory": "10m"}"#));
    assert!(!takes(r#"{"refractory": "0"}"#));
    assert!(!takes(r#"{"refractory": "ten minutes"}"#));
}

/// A number's first digit is held to its range too: a leading zero can't
/// grow, so it's refused where zero isn't allowed, as a reflex's
/// `attempts` (1 and up) isn't.
#[test]
fn a_leading_zero_is_refused_below_the_least() {
    let schema = Schema::from_shape(&config::schema::Shape::Map(&[config::schema::Field {
        name: "attempts",
        shape: config::schema::Shape::Integer { min: 1, max: 100 },
        required: true,
        description: "",
    }]));
    let begins = |text: &str| Matcher::new(&schema).accept(text.as_bytes());
    assert!(!begins(r#"{"attempts": 0"#));
    assert!(begins(r#"{"attempts": 3"#));
    assert!(begins(r#"{"attempts": 10"#));
    let zero = Schema::from_shape(&config::schema::Shape::Integer { min: 0, max: 9 });
    assert!(Matcher::new(&zero).accept(b"0"));
    let negative = Schema::from_shape(&config::schema::Shape::Integer { min: -5, max: -1 });
    assert!(!Matcher::new(&negative).accept(b"-0"));
    assert!(Matcher::new(&negative).accept(b"-3"));
}

/// A closed set a node publishes as its values, such as a reflex's
/// response intents, holds the model to them: never one of its own, such
/// as `reset`.
#[test]
fn published_choices_hold_a_field_to_them() {
    let shape = config::schema::Shape::Map(&[config::schema::Field {
        name: "intent",
        shape: config::schema::Shape::Choice(&[
            "network.Reset.v1.action",
            "network.Offer.v1.check",
        ]),
        required: true,
        description: "what the node does",
    }]);
    let schema = Schema::from_published(&config::schema::render(&shape)).unwrap();
    let takes = |text: &str| {
        let mut matcher = Matcher::new(&schema);
        matcher.accept(text.as_bytes()) && matcher.is_complete()
    };
    assert!(takes(r#"{"intent": "network.Reset.v1.action"}"#));
    assert!(!takes(r#"{"intent": "reset"}"#));
}

/// The store's rendered config kind schema (with `class: intent`,
/// `permanent: yes`, and a quoted `description` holding `: `) reads
/// identically through `from_published`.
#[test]
fn store_rendered_config_kind_reads_through_from_published() {
    let text = "class: intent\npermanent: yes\ndescription: \"a revocation: refuses what it signs\"\ntype: map\nfields:\n  - name: name\n    type: text\n    required: true\n    description: any name\n";
    let (_, value) = config::yaml::parse(text).unwrap().pop().unwrap();
    let schema = Schema::from_published(&value).unwrap();
    let mut matcher = Matcher::new(&schema);
    assert!(matcher.accept(br#"{"name": "old-key"}"#) && matcher.is_complete());
}

/// A call written in Qwen 4's tags, held to the same schema as JSON, and
/// read as that JSON.
#[test]
fn reads_a_call_written_in_tags() {
    let tools = Schema::call_as(
        vec![
            (
                "conditions".to_owned(),
                Schema::Map {
                    fields: vec![],
                    ordered: true,
                },
            ),
            (
                "get".to_owned(),
                Schema::Map {
                    fields: vec![
                        Property {
                            name: "address".to_owned(),
                            schema: Schema::Text(None),
                            required: true,
                        },
                        Property {
                            name: "tries".to_owned(),
                            schema: Schema::Integer { min: 1, max: 3 },
                            required: false,
                        },
                    ],
                    ordered: true,
                },
            ),
        ],
        "arguments",
    );
    let read = |text: &str| {
        let mut m = Matcher::tagged(&tools);
        (m.accept(text.as_bytes()) && m.is_complete()).then(|| m.json().unwrap())
    };
    assert_eq!(
        read("<function=get>\n<parameter=address>\nnetwork/a \"b\"\nc\n</parameter>\n<parameter=tries>\n2\n</parameter>\n</function>")
            .as_deref(),
        Some(r#"{"name":"get","arguments":{"address":"network/a \"b\"\nc","tries":2}}"#)
    );
    assert_eq!(
        read("<function=conditions>\n</function>").as_deref(),
        Some(r#"{"name":"conditions","arguments":{}}"#)
    );
    // A tool or parameter that isn't, a value out of range, a required
    // one left out, anything after the end.
    assert!(read("<function=reboot>\n</function>").is_none());
    assert!(read("<function=get>\n<parameter=where>\nx\n</parameter>\n</function>").is_none());
    assert!(read("<function=get>\n<parameter=address>\nx\n</parameter>\n<parameter=tries>\n7\n</parameter>\n</function>").is_none());
    assert!(read("<function=get>\n</function>").is_none());
    let mut m = Matcher::tagged(&tools);
    assert!(m.accept(b"<function=conditions>\n</function>") && !m.allows(b"\n"));
    // Part of an end that isn't one stays the value's.
    assert_eq!(
        read("<function=get>\n<parameter=address>\na\n</par\n</parameter>\n</function>").as_deref(),
        Some(r#"{"name":"get","arguments":{"address":"a\n</par"}}"#)
    );
    assert!(
        json::parse(
            &read("<function=get>\n<parameter=address>\nx\n</parameter>\n</function>").unwrap()
        )
        .is_ok()
    );
}

/// A call can't begin a tag it can't finish: no close while a required
/// parameter is missing, no parameter for a tool that takes none, so the
/// model is never left where nothing may follow.
#[test]
fn a_tagged_call_never_begins_a_tag_it_cannot_finish() {
    let tools = Schema::call_as(
        vec![
            (
                "list".to_owned(),
                Schema::Map {
                    fields: vec![Property {
                        name: "namespace".to_owned(),
                        schema: Schema::Text(None),
                        required: true,
                    }],
                    ordered: true,
                },
            ),
            (
                "conditions".to_owned(),
                Schema::Map {
                    fields: vec![],
                    ordered: true,
                },
            ),
        ],
        "arguments",
    );
    let mut m = Matcher::tagged(&tools);
    assert!(m.accept(b"<function=list>\n"));
    // Its parameter is missing: the close can't even begin.
    assert!(!m.allows(b"</f"));
    assert!(m.allows(b"<parameter=namespace>\nnetwork\n</parameter>\n</function>"));
    // A tool with no parameters can't begin one.
    let mut m = Matcher::tagged(&tools);
    assert!(m.accept(b"<function=conditions>\n"));
    assert!(!m.allows(b"<p"));
    assert!(m.allows(b"</function>"));
}

/// No walk through a call ends where nothing may follow: for a tool with
/// no parameters, one with only optional ones, one with a required one,
/// and one with a required one after an optional one.
#[test]
fn a_tagged_call_has_no_dead_end() {
    let text = |name: &str, required| Property {
        name: name.to_owned(),
        schema: Schema::Text(None),
        required,
    };
    let tools = Schema::call_as(
        vec![
            (
                "bare".to_owned(),
                Schema::Map {
                    fields: vec![],
                    ordered: true,
                },
            ),
            (
                "optional".to_owned(),
                Schema::Map {
                    fields: vec![text("a", false), text("b", false)],
                    ordered: true,
                },
            ),
            (
                "required".to_owned(),
                Schema::Map {
                    fields: vec![text("a", true)],
                    ordered: true,
                },
            ),
            (
                "mixed".to_owned(),
                Schema::Map {
                    fields: vec![text("a", false), text("b", true)],
                    ordered: true,
                },
            ),
        ],
        "arguments",
    );
    assert_eq!(crate::dead_end(&tools, 300, 7), None);
}
