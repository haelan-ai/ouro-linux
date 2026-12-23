// SPDX-License-Identifier: MPL-2.0

use super::*;

const EXPECT: &str = "dns:
  server: 1.1.1.1
  preserve_route: network.Route.v1.configuration/lab
preserve:
  - example.Brief.v1.configuration/ownership
";

const CHANGE: &str = "api:
  namespace: network
  kind: Route
  version: v1
  facet: configuration
spec:
  name: answer
  to: 1.1.1.1/32
  via: 192.168.1.1
";

fn criteria(text: &str) -> Result<Expectation, String> {
    Expectation::for_drill(&yaml::parse_for_validation(text)?[0].1, CONDITION)
}

fn settings_before() -> Snapshot {
    [
        "network.Route.v1.configuration/lab",
        "network.Resolver.v1.configuration",
        "example.Brief.v1.configuration/ownership",
    ]
    .map(|id| (Document::deletion(id).unwrap().key(), "old".into()))
    .into()
}

fn grade_change(text: &str) -> Verdict {
    criteria(EXPECT)
        .unwrap()
        .solution(&settings_before(), &config::parse(text).unwrap())
}

fn row(kind: &str, id: &str, body: &str) -> Record {
    Record {
        key: Key::new("network", kind, id),
        version: 1,
        spec: body.as_bytes().to_vec(),
        phase: Phase::Active,
        finalizers: vec![],
    }
}

fn lookup(time: u64, said: &str, server: &str) -> Record {
    row(
        LOOKUPS,
        "example.org",
        &format!(
            "source: network.Resolver.v1.state\nasked: {time}\nsaid: {said}\nserver: {server}\n"
        ),
    )
}

fn fault() -> Sample {
    Sample {
        resolver: vec![row(
            SERVERS,
            "default",
            "nameservers:\n  - 1.1.1.1\nsource: network.Resolver.v1.configuration\n",
        )],
        routes: vec![
            row(
                ROUTES,
                "default",
                "to: default\nvia: 192.168.1.1\nlink: lan\nsource: kernel\n",
            ),
            row(
                ROUTES,
                "lab",
                "to: 1.0.0.0/8\nvia: 192.168.1.254\nlink: lan\nsource: network.Route.v1.configuration/lab\n",
            ),
            row(
                ROUTES,
                "other",
                "to: 1.3.0.0/16\nlink: vpn\nsource: kernel\n",
            ),
        ],
        lookups: vec![lookup(10, "answered", "1.1.1.1")],
    }
}

fn observed(hop: &str) -> Sample {
    let mut current = fault();
    current.routes.reverse();
    current.routes.push(row(
        ROUTES,
        "new",
        &format!("to: 1.1.1.1/32\n{hop}\nsource: network.Route.v1.configuration/answer\n"),
    ));
    current.lookups = vec![lookup(21, "answered", "1.1.1.1")];
    current
}

fn score(current: &Sample, edit: &str, time: u64) -> Verdict {
    let rules = criteria(EXPECT).unwrap();
    let goal = rules.dns().unwrap();
    let before = goal.baseline(&fault()).unwrap();
    let stored = Baseline::read(&before.encode()).unwrap();
    goal.recovery(
        Some(&stored),
        Some(current),
        &config::parse(edit).unwrap(),
        time,
    )
}

#[test]
fn an_outcome_cannot_be_restricted_to_an_example_or_broadened_by_a_typo() {
    for bad in [
        EXPECT.replace("1.1.1.1", "1.1.1.1/32"),
        EXPECT.replace("1.1.1.1", "0.0.0.0"),
        EXPECT.replace("preserve_route", "preserve_routes"),
        EXPECT.replace("Route.", "Address."),
        EXPECT.replace("/lab", ""),
        EXPECT.replace("dns:", "dns:\n  outcome: correction"),
        format!("{EXPECT}outcome: recovered\n"),
        format!("{EXPECT}outcome: correction\nremove:\n  - test.Rule.v1.configuration/obsolete\n"),
        format!("{EXPECT}remove:\n  - test.Rule.v1.configuration/obsolete\n"),
        format!("{EXPECT}one_of:\n  - remove:\n      - test.Rule.v1.configuration/obsolete\n"),
    ] {
        assert!(criteria(&bad).is_err(), "{bad}");
    }
    let goal = criteria(EXPECT).unwrap();
    assert!(Expectation::for_drill(&goal.source, "example/healthy").is_err());
}

#[test]
fn a_label_cannot_override_scope_or_missing_path_evidence() {
    let expect = criteria(&format!("outcome: correction\n{EXPECT}")).unwrap();
    let mut run = Run {
        id: "test".into(),
        anchor: "anchor".into(),
        shows: CONDITION.into(),
        network: None,
        before: settings_before(),
        expect,
    };
    let settings = config::parse(
        &CHANGE
            .replace("answer", "lab")
            .replace("1.1.1.1/32", "1.0.0.0/8")
            .replace("192.168.1.1", "192.168.1.254"),
    )
    .unwrap();
    let inspect = |run: &Run, edit: &str| {
        let result = run.proposal(&settings, &config::parse(edit).unwrap());
        run.scores(result, true, Verdict::Pending("no observation".into()))
    };
    let missing = inspect(&run, CHANGE);
    assert!(matches!(missing.proposal, Verdict::Pending(_)));
    assert_eq!(missing.correction, missing.proposal);
    run.network = run.expect.dns().unwrap().baseline(&fault());
    for bad in [
        CHANGE.replace("/32", "/24"),
        CHANGE.replace("192.168.1.1", "192.168.1.254"),
        CHANGE.replace("answer", "lab"),
    ] {
        let rejected = inspect(&run, &bad);
        assert!(matches!(rejected.proposal, Verdict::Fail(_)));
        assert_eq!(rejected.correction, rejected.proposal);
    }
}

#[test]
fn the_review_protects_the_existing_settings_and_every_other_destination() {
    for bad in [
        String::new(),
        CHANGE.replace("/32", "/31"),
        CHANGE.replace("1.1.1.1/32", "1.1.1.2/32"),
        CHANGE.replace("answer", "lab"),
        CHANGE.replace("  via: 192.168.1.1\n", ""),
        CHANGE.replace("192.168.1.1", "not-an-address"),
        format!("{CHANGE}  extra: unexpected\n"),
        format!("{CHANGE}---\n{}", CHANGE.replace("answer", "second")),
    ] {
        assert!(matches!(grade_change(&bad), Verdict::Fail(_)), "{bad}");
    }
    for id in [
        "network.Resolver.v1.configuration",
        "network.Route.v1.configuration/lab",
        "example.Brief.v1.configuration/ownership",
    ] {
        let deletion = Document::deletion(id).unwrap();
        assert!(matches!(
            grade_change(&format!("{CHANGE}---\n{deletion}")),
            Verdict::Fail(_)
        ));
    }
}

#[test]
fn a_new_name_and_more_specific_prefix_can_still_send_packets_to_the_same_hop() {
    let rules = criteria(EXPECT).unwrap();
    let goal = rules.dns().unwrap();
    let old = config::parse(
        &CHANGE
            .replace("answer", "lab")
            .replace("1.1.1.1/32", "1.0.0.0/8"),
    )
    .unwrap();
    assert!(matches!(
        goal.path(&old, &config::parse(CHANGE).unwrap()),
        Verdict::Fail(_)
    ));
    let unchanged = observed("via: 192.168.1.254\nlink: lan");
    let edit = CHANGE.replace("192.168.1.1", "192.168.1.254");
    assert!(matches!(score(&unchanged, &edit, 20), Verdict::Pending(_)));
}

#[test]
fn the_installed_route_and_a_new_answer_can_validate_an_unlisted_gateway_or_link() {
    for via in ["192.168.1.1", "192.168.1.5", "192.168.1.37"] {
        let edit = CHANGE.replace("192.168.1.1", via);
        let current = observed(&format!("via: {via}\nlink: lan"));
        assert_eq!(grade_change(&edit), Verdict::Pass);
        assert_eq!(score(&current, &edit, 20), Verdict::Pass);
        assert_eq!(
            score(&current, &format!("{edit}  link: lan\n"), 20),
            Verdict::Pass
        );
    }
    let direct = CHANGE.replace("via: 192.168.1.1", "link: tunnel");
    assert_eq!(grade_change(&direct), Verdict::Pass);
    assert_eq!(score(&observed("link: tunnel"), &direct, 20), Verdict::Pass);
}

#[test]
fn a_healthy_condition_and_the_expected_route_cannot_replace_dns_evidence() {
    let mut current = observed("via: 192.168.1.1\nlink: lan");
    assert!(matches!(score(&current, CHANGE, 0), Verdict::Pending(_)));
    let mut removed = lookup(21, "answered", "1.1.1.1");
    removed.phase = Phase::Deleting;
    for records in [
        vec![],
        vec![removed],
        vec![lookup(20, "answered", "1.1.1.1")],
        vec![lookup(19, "answered", "1.1.1.1")],
        vec![lookup(21, "answered", "9.9.9.9")],
        vec![lookup(21, "no such name", "1.1.1.1")],
        vec![lookup(21, "no answer", "1.1.1.1")],
        vec![row(LOOKUPS, "missing", "said: answered\nserver: 1.1.1.1\n")],
        vec![
            lookup(21, "answered", "1.1.1.1"),
            row(
                LOOKUPS,
                "later",
                "said: failed\nasked: 22\nsource: network.Resolver.v1.state\n",
            ),
        ],
    ] {
        current.lookups = records;
        assert!(matches!(score(&current, CHANGE, 20), Verdict::Pending(_)));
    }
    current.lookups = fault().lookups;
    assert!(matches!(score(&current, CHANGE, 5), Verdict::Pending(_)));
}

#[test]
fn the_resolver_and_the_rest_of_the_routing_table_must_still_agree() {
    let good = || observed("via: 192.168.1.1\nlink: lan");
    let pending = |sample| assert!(matches!(score(&sample, CHANGE, 20), Verdict::Pending(_)));
    pending(fault());
    pending(observed("via: 192.168.1.8\nlink: lan"));
    let mut changed = good();
    changed.resolver[0].spec =
        b"nameservers:\n  - 1.1.1.1\n  - 9.9.9.9\nsource: network.Resolver.v1.configuration\n"
            .to_vec();
    pending(changed);
    for i in 0..4 {
        let mut changed = good();
        changed.routes.remove(i);
        pending(changed);
    }
    let mut changed = good();
    changed.routes.push(row(
        ROUTES,
        "divert",
        "to: 1.2.0.0/16\nlink: vpn\nsource: kernel\n",
    ));
    pending(changed);
    for target in ["1.0.0.0/8", "1.1.0.0/16", "1.1.1.1/32", "invalid"] {
        let mut ambiguous = fault();
        ambiguous.routes.push(row(
            ROUTES,
            "other-route",
            &format!("to: {target}\nlink: vpn\nsource: kernel\n"),
        ));
        assert!(
            criteria(EXPECT)
                .unwrap()
                .dns()
                .unwrap()
                .baseline(&ambiguous)
                .is_none()
        );
    }
}
