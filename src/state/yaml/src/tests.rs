// SPDX-License-Identifier: MPL-2.0

use super::*;

#[test]
fn controls_round_trip_without_reaching_the_terminal() {
    for c in (0..=31).chain(127..=159).map(char::from) {
        for text in [format!("left{c}right"), format!("first\n{c}last\n")] {
            let value = Value::Map(vec![
                ("value".into(), scalar(&text)),
                ("items".into(), Value::List(vec![scalar(&text)])),
            ]);
            let written = render(&value);
            assert!(
                !written
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\t')),
                "{written:?}"
            );
            assert_eq!(one(&written), value);
        }
    }
    for bad in [r#""\u00""#, r#""\u12xx""#, r#""\ud800""#] {
        assert_eq!(double_quoted(bad), None);
    }
}

fn scalar(text: &str) -> Value {
    Value::Scalar(text.to_owned())
}

fn one(text: &str) -> Value {
    let mut documents = parse(text).unwrap();
    assert_eq!(documents.len(), 1, "{documents:?}");
    documents.remove(0).1
}

#[test]
fn nested_mappings_and_lists() {
    let value = one("\
api:
  namespace: network
  kind: Link
  version: v1
  facet: configuration
spec:
  name: eth0     # the first card
  up: true
  addresses:
    - 10.0.2.99/24
    - 10.0.2.100/24
  routes:
  - to: default
    via: 10.0.2.2
  -
    to: 192.0.2.0/24
    via: 10.0.2.3
");

    let api = value.get("api").unwrap();
    assert_eq!(api.get("kind"), Some(&scalar("Link")));
    let spec = value.get("spec").unwrap();
    assert_eq!(spec.get("name"), Some(&scalar("eth0")));
    assert_eq!(
        spec.get("addresses"),
        Some(&Value::List(vec![
            scalar("10.0.2.99/24"),
            scalar("10.0.2.100/24")
        ]))
    );
    let Some(Value::List(routes)) = spec.get("routes") else {
        panic!("routes is a list");
    };
    assert_eq!(routes.len(), 2);
    assert_eq!(routes[0].get("via"), Some(&scalar("10.0.2.2")));
    assert_eq!(routes[1].get("to"), Some(&scalar("192.0.2.0/24")));
}

#[test]
fn quoted_and_multi_line_strings() {
    let value = one("\
plain: a b # not this
double: \"say \\\"hi\\\" # still text\"
single: 'it''s'
colon: \"a: b\"
literal: |
  first
    indented

  third
folded: >
  one
  two
after: yes
");
    assert_eq!(value.get("plain"), Some(&scalar("a b")));
    assert_eq!(
        value.get("double"),
        Some(&scalar("say \"hi\" # still text"))
    );
    assert_eq!(value.get("single"), Some(&scalar("it's")));
    assert_eq!(value.get("colon"), Some(&scalar("a: b")));
    assert_eq!(
        value.get("literal"),
        Some(&scalar("first\n  indented\n\nthird\n"))
    );
    assert_eq!(value.get("folded"), Some(&scalar("one two\n")));
    assert_eq!(value.get("after"), Some(&scalar("yes")));
}

#[test]
fn several_documents() {
    let documents = parse("# a file\n---\na: 1\n---\n\nb: 2\n...\n").unwrap();
    let values: Vec<&Value> = documents.iter().map(|(_, v)| v).collect();
    assert_eq!(
        values,
        [
            &Value::Map(vec![("a".into(), scalar("1"))]),
            &Value::Map(vec![("b".into(), scalar("2"))]),
        ]
    );
    assert_eq!(documents[1].0, 6);
}

#[test]
fn unsupported_forms_say_so() {
    let cases = [
        ("a: [1, 2]\n", "line 1: the [ ] and { } forms"),
        ("a: &x 1\n", "anchors"),
        ("a: !!str 1\n", "tags"),
        ("a: 1\na: 2\n", "line 2: `a` appears twice"),
        ("a:\n\tb: 1\n", "tabs"),
        ("a: 1\n  b: 2\n", "line 2: unexpected indentation"),
        ("a: \"open\n", "unclosed"),
        ("just text\n", "expected `key: value`"),
    ];
    for (text, expected) in cases {
        let err = parse(text).unwrap_err();
        assert!(err.contains(expected), "{text:?} gave {err:?}");
    }
}

#[test]
fn rendering_reads_back_the_same() {
    let value = Value::Map(vec![
        ("plain".into(), scalar("10.0.2.99/24")),
        ("colon".into(), scalar("a: b")),
        ("dash".into(), scalar("-1")),
        ("empty".into(), scalar("")),
        ("hash".into(), scalar("x #y")),
        ("quotes".into(), scalar("say \"hi\" \\ there")),
        ("lines".into(), scalar("one\ntwo\n")),
        (
            "list".into(),
            Value::List(vec![
                scalar("a"),
                Value::Map(vec![
                    ("to".into(), scalar("default")),
                    ("via".into(), scalar("10.0.2.2")),
                ]),
                Value::List(vec![scalar("nested")]),
            ]),
        ),
    ]);
    let text = render(&value);
    // Empty text is unset: written as a bare key, read back as nothing.
    let Value::Map(mut entries) = value else {
        unreachable!()
    };
    entries.retain(|(key, _)| key != "empty");
    assert_eq!(parse(&text).unwrap(), [(1, Value::Map(entries))], "{text}");
}

#[test]
fn a_key_with_nothing_is_unset() {
    let parsed = parse("name: eth0\nmtu:   # the largest packet\naddresses:\nup: true\n").unwrap();
    let (_, value) = &parsed[0];
    assert_eq!(value.get("mtu"), None);
    assert_eq!(value.get("addresses"), None);
    assert_eq!(value.get("up").and_then(Value::as_str), Some("true"));
    // And it renders back without them.
    assert_eq!(render(value), "name: eth0\nup: true\n");
}

/// Any text survives being written and read again, byte for byte; text
/// with a line break is written as a block a person can read, unless the
/// block couldn't hold it exactly.
#[test]
fn any_text_reads_back_and_lines_read_as_a_block() {
    let texts = [
        "",
        " ",
        "  lead",
        "trail  ",
        "\n",
        "\n\n",
        "\t",
        "a\tb",
        "\r\n",
        "a\r\nb\n",
        "=== step 1",
        "# not a comment",
        "key: v",
        "- item",
        "---",
        "...",
        "\u{1b}[0m",
        "\0",
        "a\nb",
        "a\nb\n",
        "a\nb\n\n",
        "a\nb\n\n\n",
        "\na",
        "\n\na\n",
        " a\nb\n",
        "  a\n b\n",
        "a\n\tb\n",
        "thought=x\ncall=y\n",
        "a\n\nb",
        "a\n   \nb\n",
        "a\n  ",
        "x: |\n  y\n",
        "- a\n- b\n",
        "a #b\nc\n",
        "\"q\"\n'q'\n",
    ];
    // Empty text is unset as a field (a bare key), so it is held here as
    // a list's item, where it's quoted.
    for text in texts.into_iter().filter(|text| !text.is_empty()) {
        let value = Value::Map(vec![
            ("first".to_owned(), Value::Scalar(text.to_owned())),
            (
                "list".to_owned(),
                Value::List(vec![
                    Value::Scalar(text.to_owned()),
                    Value::Map(vec![
                        ("inner".to_owned(), Value::Scalar(text.to_owned())),
                        ("after".to_owned(), Value::Scalar("x".to_owned())),
                    ]),
                ]),
            ),
            ("last".to_owned(), Value::Scalar("end".to_owned())),
        ]);
        let written = render(&value);
        let read = parse(&written).unwrap_or_else(|err| panic!("{text:?}: {err}\n{written}"));
        assert_eq!(read, [(1, value)], "{text:?}\n{written}");
    }
    // Lines read as lines, and every last-break form says so.
    for (text, header) in [
        ("a\nb", "|-"),
        ("a\nb\n", "|"),
        ("a\nb\n\n", "|+"),
        (" a\nb\n", "|2"),
    ] {
        let written = render(&Value::Map(vec![(
            "k".to_owned(),
            Value::Scalar(text.to_owned()),
        )]));
        assert!(
            written.starts_with(&format!("k: {header}\n")),
            "{text:?}\n{written}"
        );
    }
}

/// A tab inside a block is text; as indentation of a key, it's refused.
#[test]
fn a_tab_is_text_in_a_block_and_refused_as_indentation() {
    assert_eq!(
        parse("k: |\n  \tx\n").unwrap(),
        [(
            1,
            Value::Map(vec![("k".to_owned(), Value::Scalar("\tx\n".to_owned()))])
        )]
    );
    assert!(parse("a:\n\tb: c\n").is_err());
}

#[test]
fn empty_fields_are_unset_before_and_after_rendering() {
    for empty in ["", "\"\"", "''", "|-", ">-", "|", ">"] {
        let text =
            format!("outer:\n  field: {empty}\n  other: present\nitems:\n  - \"\"\n  - second\n");
        let value = one(&text);
        let nested = value.get("outer").unwrap();
        assert_eq!(nested.get("field"), None);
        assert_eq!(nested.get("other"), Some(&scalar("present")));
        assert_eq!(
            value.get("items"),
            Some(&Value::List(vec![scalar(""), scalar("second")]))
        );
        assert_eq!(one(&render(&value)), value);
        assert!(
            parse(&format!("field: {empty}\nfield: again\n"))
                .unwrap_err()
                .contains("appears twice")
        );
    }
    assert_eq!(one("field: \"\"\n"), Value::Map(Vec::new()));
}

#[test]
fn validators_can_distinguish_an_empty_answer_from_a_missing_field() {
    for value in ["\"\"", "''", "|-", ">-", "|", ">"] {
        let text = format!("blank: {value}\nbare:\n");
        let input = parse_for_validation(&text).unwrap();
        assert_eq!(input[0].1.get("blank"), Some(&scalar("")));
        assert_eq!(input[0].1.get("bare"), None);
        assert_eq!(one(&text), Value::Map(Vec::new()));
        assert!(parse_for_validation(&format!("{text}blank: duplicate\n")).is_err());
    }
}
#[test]
fn an_empty_block_keeps_only_the_requested_line_breaks() {
    for mark in ['|', '>'] {
        let value = one(&format!("blank: {mark}+\n\nnext: present\n"));
        assert_eq!(value.get("blank"), Some(&scalar("\n")));
        assert_eq!(one(&render(&value)), value);
    }
}
