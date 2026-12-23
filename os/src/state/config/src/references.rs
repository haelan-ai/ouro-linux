// SPDX-License-Identifier: MPL-2.0

//! Compare the public mirror, admission and actual substitution with Lean.
use super::{expression, parse, prerequisite};
use std::fmt::Write as _;
use store::{Collection, Key, Store};

const NS: &str = "lab.remote";
const DESCRIPTION: &str = "description: an observation for the test\n";
const TYPES: [&str; 4] = [
    "lab.remote.Prerequisite.v1.state",
    "lab.remote.Prerequisite.v1.result",
    "lab.remote.Prerequisite.v1.telemetry",
    "lab.remote.Prerequisite.v1",
];

fn fixture(ty: &str, role: &str) -> (Store, store::Writer) {
    let col = Collection::new(NS, ty);
    let types = std::slice::from_ref(&col);
    let store = Store::with_prerequisites((role == "gate").then(|| col.clone()));
    let writer = store.writer();
    match role {
        "absent" => (),
        "state" => store.claim_described(writer, types, DESCRIPTION).unwrap(),
        "excluded" => store
            .claim_described(writer, types, &format!("reference: no\n{DESCRIPTION}"))
            .unwrap(),
        "secret" => store
            .claim_secret_described(writer, types, DESCRIPTION)
            .unwrap(),
        "intent" => store
            .claim_intent(writer, types, None, DESCRIPTION)
            .unwrap(),
        "gate" => store
            .claim_described(writer, types, &prerequisite::DESCRIBED.published(&[], &[]))
            .unwrap(),
        _ => unreachable!(),
    }
    (store, writer)
}

#[test]
fn reference_decisions() {
    let mut rows = String::from("catalog\trole\tgrant\tinput\tread\twait\tcopy\tblock\n");
    for (i, ty) in TYPES.iter().copied().enumerate() {
        assert!(store::links::Mark::parse(ty).is_some());
        let address = format!("{ty}/valve/8#holds");
        let doc = parse(&format!("api:\n  namespace: network\n  kind: Hostname\n  version: v1\n  facet: configuration\nspec:\n  hostname: ${{{address}}}\n")).unwrap().remove(0);
        let col = Collection::new(NS, ty);
        for role in ["absent", "state", "excluded", "secret", "intent", "gate"] {
            let (store, writer) = fixture(ty, role);
            let key = Key::new(NS, ty, "valve/8");
            let schema = store.get(&Key::new(NS, &format!("{ty}.schema"), "default"));
            let observable = schema
                .as_ref()
                .is_some_and(|s| store::observation::input(&s.spec));
            assert_eq!(observable, store.observes(&col), "{ty} {role}");
            let gates = prerequisite::collections(schema.as_slice());
            assert_eq!(
                gates.contains(&col),
                store.prerequisites().any(|c| *c == col)
            );
            if observable {
                store
                    .create(
                        writer,
                        key.clone(),
                        prerequisite::spec(false, true, "a valve", None, "test"),
                    )
                    .unwrap();
            }
            let blocks = gates.contains(&col)
                && store
                    .list(&col)
                    .iter()
                    .any(|r| prerequisite::refuses(&String::from_utf8_lossy(&r.spec)));
            for (grant, permission) in [
                ("all", "r"),
                ("space", "r:lab.remote"),
                ("kind", "rw:lab.remote.Prerequisite"),
                ("sibling", "rw:lab.remote.Other"),
                ("parent", "r:lab"),
                ("write", "w:lab.remote"),
            ] {
                let grants = [permission.to_string()];
                let read = expression::readable(&store, ty, Some(&grants));
                let wait = expression::record_with(&address, |name| {
                    name == ty && observable && pki::may(&grants, 'r', name, pki::Class::State)
                })
                .is_ok();
                for input in ["value", "mask", "id", "field", "type"] {
                    let mut calls = 0;
                    let output = expression::expand_with(
                        &doc,
                        |name| expression::readable(&store, name, Some(&grants)),
                        &mut |r| {
                            calls += 1;
                            let mut lookup = Key::new(r.namespace(), &r.r#type, &r.id);
                            match input {
                                "id" => lookup.id.push('0'),
                                "type" => lookup = Key::of(&format!("{}x", r.r#type), &r.id),
                                _ => (),
                            }
                            let record = store.observation(&lookup)?;
                            Some(match input {
                                "field" => expression::field(&record.spec, "missing"),
                                "mask" => Some(super::schema::MASK.to_owned()),
                                _ => expression::field(&record.spec, &r.field),
                            })
                        },
                    );
                    let copied = output.is_ok_and(|d| {
                        d.spec.get("hostname").and_then(super::yaml::Value::as_str) == Some("false")
                    });
                    assert_eq!(calls, usize::from(read));
                    assert_eq!(read, wait);
                    assert_eq!(copied, read && input == "value");
                    assert_eq!(blocks, role == "gate");
                    writeln!(
                        rows,
                        "{}\t{role}\t{grant}\t{input}\t{read}\t{wait}\t{copied}\t{blocks}",
                        i + 1
                    )
                    .unwrap();
                }
            }
            store.release(writer);
            assert!(!store.observes(&col));
            assert!(store.observation(&key).is_none());
        }
    }
    assert_eq!(rows.lines().count(), 721);
    if let Some(path) = std::env::var_os("REFERENCE_OUT") {
        std::fs::write(path, rows).unwrap();
    }
}

#[test]
fn the_installation_role_requires_a_signed_binding_and_a_state_schema() {
    let col = Collection::new(NS, "lab.remote.Check.v1.telemetry");
    let types = std::slice::from_ref(&col);
    let store = Store::with_prerequisites([col.clone()]);
    let writer = store.writer();
    assert!(
        store
            .claim_secret_described(writer, types, DESCRIPTION)
            .is_err()
    );
    assert!(
        store
            .claim_intent(writer, types, None, DESCRIPTION)
            .is_err()
    );
    assert!(store.claim_described(writer, types, DESCRIPTION).is_err());
    assert!(!store.is_claimed(&col));
    let other = Store::new();
    assert!(
        other
            .claim_described(
                other.writer(),
                types,
                &format!("prerequisite: yes\n{DESCRIPTION}")
            )
            .is_err()
    );
}

#[test]
fn a_sensitive_field_is_masked_before_it_reaches_an_owner() {
    use crate::schema::{Described, Nature, Observed, Shape};
    const GAUGE: Described = Described::new(
        "lab.remote.Reading.v1.telemetry",
        "a gauge",
        &[Observed {
            name: "token",
            shape: Shape::Sensitive,
            nature: Nature::Fact,
            description: "private value",
        }],
    );
    let key = Key::new(NS, "lab.remote.Reading.v1.telemetry", "x");
    let store = Store::new();
    let writer = store.writer();
    store
        .claim_described(writer, &[key.collection()], &GAUGE.published(&[], &[]))
        .unwrap();
    let reading = GAUGE.write(
        &[(crate::field!(GAUGE, "token"), "confidential".to_string())],
        "test",
    );
    store.create(writer, key.clone(), reading).unwrap();
    let visible = store.observation(&key).unwrap();
    assert_eq!(
        expression::field(&visible.spec, "token").as_deref(),
        Some(super::schema::MASK)
    );
}
