// SPDX-License-Identifier: MPL-2.0

use std::net::IpAddr;

use crate::{DESCRIPTION, SHAPE, answer, field, host, schema};

/// The example document is one the intent's own fields accept.
#[test]
fn the_example_is_a_lookup() {
    let documents = config::parse(include_str!("../name.yaml")).unwrap();
    let [document] = documents.as_slice() else {
        panic!("one document");
    };
    assert_eq!(document.r#type(), crate::NAME);
    config::schema::check(&document.spec, &SHAPE, "spec").unwrap();
}

/// A lookup without a name is refused by the schema, naming the field.
#[test]
fn a_lookup_names_what_to_look_up() {
    let documents =
        config::parse("api:\n  namespace: lookup\n  kind: Name\n  version: v1\nspec:\n  nam: x\n")
            .unwrap();
    let why = config::schema::check(&documents[0].spec, &SHAPE, "spec").unwrap_err();
    assert!(why.contains("nam") || why.contains("name"), "{why}");
}

/// What the store publishes says what asking does, and names the field.
#[test]
fn the_schema_describes_it() {
    let schema = schema();
    assert!(
        schema.starts_with(&format!("description: {DESCRIPTION}\n")),
        "{schema}"
    );
    assert!(schema.contains("name"), "{schema}");
}

/// The spec is read as the store holds it, with what the intake added.
#[test]
fn reads_a_field_of_the_spec() {
    let spec = "name: example.com\nrequester: admin\npermissions:\n  - r\n  - x:lookup.Name\n";
    assert_eq!(field(spec, "name").as_deref(), Some("example.com"));
    assert_eq!(field(spec, "requester").as_deref(), Some("admin"));
    assert_eq!(field(spec, "link"), None);
}

#[test]
fn takes_only_host_names() {
    assert_eq!(host("example.com"), Ok("example.com"));
    assert_eq!(host("node-1"), Ok("node-1"));
    for name in [
        "",
        "a b",
        "../etc/hosts",
        "-x.com",
        "x-.com",
        "a..b",
        "exa$mple.com",
    ] {
        assert!(host(name).is_err(), "{name:?}");
    }
}

#[test]
fn answers_with_each_address_once_in_order() {
    let v4: IpAddr = "10.0.2.3".parse().unwrap();
    let other: IpAddr = "10.0.2.2".parse().unwrap();
    assert_eq!(
        answer(Ok(vec![v4, other, v4]), "admin", "lookup/lookup.Name.v1/1").text(),
        "phase: done\naddress:\n  - 10.0.2.2\n  - 10.0.2.3\nrequester: admin\nsource: lookup/lookup.Name.v1/1\n"
    );
    assert_eq!(
        answer(
            Err("no name server answered in 4 s".to_owned()),
            "admin",
            "lookup/lookup.Name.v1/1"
        )
        .text(),
        "phase: failed\nreason: no name server answered in 4 s\nrequester: admin\nsource: lookup/lookup.Name.v1/1\n"
    );
}
