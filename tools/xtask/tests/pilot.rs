// SPDX-License-Identifier: MPL-2.0

//! Host tests, with no node, network calls or credentials.
#[path = "pilot/catalog.rs"]
mod catalog;
#[path = "pilot/evidence.rs"]
mod evidence;
#[path = "pilot/views.rs"]
mod views;
use catalog::{Catalog, Contribution, Facet};
use controllers::{
    checks,
    network::{live, reset_schema as reset},
    time,
};
use std::{fmt::Write, time::Duration};
use store::names;

fn check<'a>(program: &'a plugin::Declaration, about: &'a checks::About) -> Contribution<'a> {
    Contribution {
        program,
        facet: Facet::Check,
        kind: about.kind,
        schema: about.schema(),
        lifetime: checks::LIFETIME,
        answer: &about.answers,
    }
}

fn declarations() -> [plugin::Declaration; 2] {
    [
        plugin::Declaration::parse(
            "network",
            include_str!("../../../src/systems/network/declaration.yaml"),
        )
        .unwrap(),
        plugin::Declaration::parse(
            "time",
            include_str!("../../../src/systems/time/declaration.yaml"),
        )
        .unwrap(),
    ]
}

fn operations(programs: &[plugin::Declaration; 2]) -> [Contribution<'_>; 3] {
    [
        check(&programs[0], &live::RESOLVE),
        Contribution {
            program: &programs[0],
            facet: Facet::Action,
            kind: reset::RESET,
            schema: config::schema::published(&reset::SHAPE, reset::DESCRIPTION),
            lifetime: reset::LIFETIME,
            answer: &reset::RESET_STATE,
        },
        check(&programs[1], &time::QUERY),
    ]
}

fn grant(line: &str) -> Vec<String> {
    line.split_whitespace()
        .map(|item| {
            pki::valid(item).unwrap();
            item.to_owned()
        })
        .collect()
}

fn save(name: &str, content: &str) {
    if let Some(folder) = std::env::var_os("PILOT_OUT") {
        std::fs::write(std::path::Path::new(&folder).join(name), content).unwrap();
    }
}

#[test]
fn check_every_decision_against_the_original_type() {
    let programs = declarations();
    let items = operations(&programs);
    let catalog = Catalog::checked(&items).unwrap();
    assert_eq!(catalog.all().count(), items.len() * 2);
    let mut rows = String::from(
        "caller\tgrant\toperation\taddress\ttype\twriter\tlifetime\tclass\tdecision\treason\n",
    );
    for item in &items {
        for (facet, wire, class) in [
            (item.facet, item.kind, pki::Class::Intent),
            (Facet::Result, item.answer.r#type(), pki::Class::State),
        ] {
            let address = format!("{}.{}", names::family(item.kind), facet.name());
            let e = catalog.resolve(&address).unwrap();
            assert_eq!(e.wire.r#type, wire);
            assert_eq!(e.class, class);
            assert_eq!(e.owner, item.program.user);
            assert_eq!(catalog.store.claimant(&e.wire), Some(e.writer));
            let lifetime = catalog
                .store
                .intent(&e.wire)
                .flatten()
                .map(|d| d.as_secs().to_string())
                .unwrap_or_else(|| "with request".into());
            let (class_name, required) = if class == pki::Class::Intent {
                ("intent", 'x')
            } else {
                ("state", 'r')
            };
            for line in [
                "",
                "x:network.Resolve",
                "x:network.Reset",
                "x:network.Resolve x:network.Reset",
                "r:network.Resolve",
                "r:network.Reset",
                "x:network",
                "r:network",
                "w:network",
                "rx:time",
                "x:time.Query",
                "r:time.Query",
                "rx:network.child",
                "rwx",
            ] {
                let grant = grant(line);
                for op in ['r', 'w', 'x'] {
                    let allowed = e.may(&grant, op);
                    assert_eq!(
                        allowed,
                        pki::may(&grant, op, wire, class),
                        "{address} {line} {op}"
                    );
                    let reason = if allowed {
                        "granted"
                    } else if op != required {
                        "class"
                    } else {
                        "scope"
                    };
                    writeln!(rows,"reader\t{line}\t{op}\t{address}\t{wire}\t{}\t{lifetime}\t{class_name}\t{allowed}\t{reason}",e.owner).unwrap();
                }
            }
        }
    }
    assert_eq!(rows.lines().count(), 253);
    save("rust.tsv", &rows);
}

#[test]
fn one_reference_two_indexes_and_a_bounded_agent() {
    let programs = declarations();
    let items = operations(&programs);
    let catalog = Catalog::checked(&items).unwrap();
    let caller = grant("rx");
    let limit = grant("rx:network.Resolve");
    let all = catalog.visible(&caller, None);
    let reference = views::reference(&all);
    for e in &all {
        assert_eq!(
            reference.matches(&format!("## {}\n", e.address())).count(),
            1
        );
        assert_eq!(
            reference.matches(&format!("[`{}`]", e.address())).count(),
            2
        );
    }
    assert!(reference.contains("the name to resolve"));
    assert!(reference.contains("before-rx_packets"));
    assert!(reference.contains("time.Query.v1.result"));
    save("Reference.md", &reference);
    let restricted = catalog.visible(&caller, Some(&limit));
    let agent = views::agent(&restricted);
    assert_eq!(restricted.len(), 2);
    assert!(agent.contains("nameserver"));
    assert!(!agent.contains("Reset") && !agent.contains("Query"));
    config::yaml::parse(&agent).unwrap();
    assert_eq!(agent, views::agent(&catalog.visible(&limit, Some(&caller))));
    assert_eq!(
        agent,
        views::agent(&catalog.visible(&pki::intersect(&caller, &limit), None))
    );
    save("Agent.yaml", &agent);
    // A caller can request a check without reading the answer, or vice versa.
    for (line, hidden) in [
        ("x:network.Resolve", "result"),
        ("r:network.Resolve", "check"),
    ] {
        let partial = catalog.visible(&grant(line), None);
        assert_eq!(partial.len(), 1);
        for view in [views::reference(&partial), views::agent(&partial)] {
            assert!(!view.contains(&format!(".{hidden}")));
            assert!(!view.contains("related") && !view.contains("Pair with"));
        }
    }
    assert!(
        catalog
            .visible(&limit, Some(&grant("x:network.Reset")))
            .is_empty()
    );
}

#[test]
fn an_invisible_contribution_leaves_no_gap_or_link() {
    let programs = declarations();
    let items = operations(&programs);
    let small = Catalog::checked(&items[1..]).unwrap();
    let full = Catalog::checked(&items).unwrap();
    for grant in [
        grant(""),
        grant("r:network.Reset"),
        grant("rx:network.Reset rx:time"),
    ] {
        let a = small.visible(&grant, None);
        let b = full.visible(&grant, None);
        assert_eq!(views::agent(&a), views::agent(&b));
        assert_eq!(views::reference(&a), views::reference(&b));
        for index in 0..=b.len() {
            let page = |v: &[&catalog::Entry]| v.get(index).map(|e| e.address());
            assert_eq!(page(&a), page(&b));
        }
    }
}

#[test]
fn conflicting_claims_and_unrecognized_addresses_have_no_interpretation() {
    let programs = declarations();
    let mut items = operations(&programs);
    items[0].answer = items[1].answer;
    assert!(Catalog::checked(&items).is_err());
    let mut items = operations(&programs);
    items[0].program = &programs[1];
    assert!(Catalog::checked(&items).is_err());
    let mut items = operations(&programs);
    items[0].schema.push_str("class: state\n");
    assert!(Catalog::checked(&items).is_err());
    let mut items = operations(&programs);
    items[1].lifetime = Duration::ZERO;
    assert!(Catalog::checked(&items).is_err());
    let mut items = operations(&programs);
    items[0].facet = Facet::Result;
    assert!(Catalog::checked(&items).is_err());
    assert!(
        Catalog::checked(&[
            check(&programs[0], &live::RESOLVE),
            check(&programs[0], &live::RESOLVE)
        ])
        .is_err()
    );
    let c = Catalog::checked(&operations(&programs)).unwrap();
    for invalid in [
        "network.Resolve.v1",
        "network.Resolve.v1.state",
        "network.Resolve.v2.check",
        "network.Resolve.v1.action",
        "network.Reset.v1.check",
        "network.Resolve.v1.check/id",
        "time.Resolve.v1.check",
    ] {
        assert!(c.resolve(invalid).is_none());
    }
}

#[test]
fn changing_words_and_order_preserves_the_exact_target() {
    let programs = declarations();
    let mut items = operations(&programs);
    let old = Catalog::checked(&items).unwrap();
    items[0].schema = items[0]
        .schema
        .replace("the name to resolve", "the domain to resolve");
    items.reverse();
    let new = Catalog::checked(&items).unwrap();
    let grant = grant("rx:network");
    assert_ne!(
        views::reference(&old.visible(&grant, None)),
        views::reference(&new.visible(&grant, None))
    );
    for e in old.all() {
        let selected = new.resolve(&e.address()).unwrap();
        assert_eq!(selected.key("42"), e.key("42"));
        assert_eq!(selected.owner, e.owner);
        for op in ['r', 'w', 'x'] {
            assert_eq!(selected.may(&grant, op), e.may(&grant, op));
        }
    }
    let results: Vec<_> = old
        .visible(&grant, None)
        .into_iter()
        .filter(|e| e.facet == Facet::Result)
        .collect();
    assert_eq!(results.len(), 2);
    assert_ne!(results[0].key("42"), results[1].key("42"));
    assert_ne!(
        names::family(&results[0].wire.r#type),
        names::family(&results[1].wire.r#type)
    );
}
