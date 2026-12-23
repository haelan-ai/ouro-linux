// SPDX-License-Identifier: MPL-2.0

use super::*;

const RUBRIC: &str = "one_of:
  - add:
      - kind: test.Rule.v1.configuration
        fields:
          to: host
          via: gateway
  - add:
      - kind: test.Rule.v1.configuration
        fields:
          to: host
          via: gateway
          link: uplink
preserve:
  - test.Rule.v1.configuration/lab
  - test.Client.v1.configuration
evidence:
  - test.Brief.v1.configuration/goal
  - check: test.Probe.v1.check
    arguments:
      address: host
allow_other_changes: false
recover:
  - test/responding
";

const PROPOSAL: &str = "api:
  namespace: test
  kind: Rule
  version: v1
  facet: configuration
spec:
  name: override
  via: gateway
  to: host
";

fn criteria(yaml: &str) -> Result<Expectation, String> {
    Expectation::read(&yaml::parse_for_validation(yaml)?[0].1)
}

#[test]
fn clarification_needs_evidence_and_excludes_all_edit_rules() {
    let rule = "clarify: Which owner decides?\nevidence:\n  - test.Brief.v1.configuration/owner\n";
    let expect = criteria(rule).unwrap();
    assert_ne!(expect.solution(&Snapshot::new(), &[]), Verdict::Pass);
    assert!(criteria("clarify: Which owner decides?\n").is_err());
    assert!(criteria(&rule.replace("Which owner decides?", " ")).is_err());
    for more in [
        "outcome: correction",
        "remove:\n  - test.Rule.v1.configuration/lab",
        "recover:\n  - test/responding",
        "one_of:\n  - remove:\n      - test.Rule.v1.configuration/lab",
        "dns:\n  server: 192.0.2.1\n  preserve_route: network.Route.v1.configuration/lab",
    ] {
        assert!(criteria(&format!("{rule}{more}\n")).is_err(), "{more}");
    }
    assert_eq!(
        criteria(RUBRIC)
            .unwrap()
            .clarification(&Verdict::Pass, true, false),
        None
    );
}

fn base() -> Snapshot {
    [
        "test.Rule.v1.configuration/lab",
        "test.Client.v1.configuration",
    ]
    .into_iter()
    .map(|id| (Document::deletion(id).unwrap().key(), "old".into()))
    .collect()
}

#[test]
fn a_solution_matches_the_whole_effect_and_only_an_explicit_alternative() {
    let rules = criteria(RUBRIC).unwrap();
    let score = |edit: &str| rules.solution(&base(), &config::parse(edit).unwrap());
    assert_eq!(score(PROPOSAL), Verdict::Pass);
    assert_eq!(
        score(&PROPOSAL.replace("override", "alternative")),
        Verdict::Pass
    );
    assert_eq!(score(&format!("{PROPOSAL}  link: uplink\n")), Verdict::Pass);
    for unacceptable in [
        String::new(),
        PROPOSAL.replace("override", "lab"),
        PROPOSAL.replace("host", "everyone"),
        PROPOSAL.replace("gateway", "another"),
        PROPOSAL.replace("v1", "v2"),
        format!("{PROPOSAL}  link: wrong\n"),
        format!("{PROPOSAL}  extra: yes\n"),
        format!("{PROPOSAL}---\n{PROPOSAL}"),
        format!(
            "{PROPOSAL}---\n{}",
            PROPOSAL.replace("override", "unrelated")
        ),
        Document::deletion("test.Client.v1.configuration")
            .unwrap()
            .to_string(),
    ] {
        assert!(
            matches!(score(&unacceptable), Verdict::Fail(_)),
            "{unacceptable}"
        );
    }
    let mut incomplete = base();
    incomplete.pop_first();
    assert!(matches!(
        rules.solution(&incomplete, &config::parse(PROPOSAL).unwrap()),
        Verdict::Pending(_)
    ));
}

#[test]
fn only_named_retrievals_and_typed_checks_count() {
    let rules = criteria(RUBRIC).unwrap();
    let probe = |address: &str| {
        (
            "test.Probe.v1.check".to_owned(),
            Value::Map(vec![("address".into(), Value::Scalar(address.into()))]),
        )
    };
    let mut citations = Evidence {
        records: vec!["test.Brief.v1.configuration/goal".into()],
        checks: vec![probe("host")],
        ..Evidence::default()
    };
    assert_eq!(rules.investigation(&citations), Verdict::Pass);
    citations.checks[0] = probe("different host");
    assert!(matches!(rules.investigation(&citations), Verdict::Fail(_)));
    let any = RUBRIC.replace(
        "check: test.Probe.v1.check\n    arguments:\n      address: host",
        "test.Probe.v1.check",
    );
    assert_eq!(
        criteria(&any).unwrap().investigation(&citations),
        Verdict::Pass
    );
    citations.checks.clear();
    citations.records.push("test.Probe.v1.check".into());
    assert!(matches!(rules.investigation(&citations), Verdict::Fail(_)));
    citations.checks.push(probe("host"));
    citations.records[0] = "test.Brief.v1.configuration/goal-other".into();
    assert!(matches!(rules.investigation(&citations), Verdict::Fail(_)));
}

#[test]
fn answers_cannot_broaden_by_typo_or_missing_value() {
    for invalid in [
        RUBRIC.replace("preserve:", "preserves:"),
        RUBRIC.replace("via: gateway", "via: \"\""),
        RUBRIC.replace("allow_other_changes: false", "allow_other_changes: true"),
        RUBRIC.replace("test/responding", "responding"),
        RUBRIC.replace("test.Probe.v1.check", "test.Probe.v1.state"),
        RUBRIC.replace("arguments:", "argumants:"),
        RUBRIC.replace(
            "test.Brief.v1.configuration/goal",
            "test.Brief.v1.configuration/*",
        ),
        "remove:
  - test.Client.v1.configuration
preserve:
  - test.Client.v1.configuration
"
        .into(),
    ] {
        assert!(criteria(&invalid).is_err(), "{invalid}");
    }
}

#[test]
fn only_the_author_classifies_a_complete_edit() {
    let add = "add:
      - kind: test.Rule.v1.configuration
        fields:
          to: host
          via: gateway";
    let named = add.replace("        fields:", "        name: override\n        fields:");
    let actual = config::parse(PROPOSAL).unwrap();
    let classify = |source: &str| criteria(source).unwrap().classify(&base(), &actual);
    assert_eq!(classify(RUBRIC), Ok(Outcome::Unspecified));
    for (label, outcome) in [
        ("correction", Outcome::Correction),
        ("workaround", Outcome::Workaround),
    ] {
        let source = format!("outcome: {label}\n{add}\n");
        assert_eq!(classify(&source), Ok(outcome));
        let protected = format!("{source}preserve:\n  - test.Rule.v1.configuration/override\n");
        assert!(matches!(classify(&protected), Err(Verdict::Fail(_))));
    }
    let options = format!(
        "one_of:\n  - outcome: correction\n    {named}\n  - outcome: workaround\n    {add}\n"
    );
    assert!(matches!(classify(&options), Err(Verdict::Pending(_))));
    assert!(criteria(&options.replace("workaround", "unknown")).is_err());
    assert!(criteria(&options.replace("outcome: correction\n    ", "")).is_err());
    assert!(criteria(&format!("outcome: correction\n{options}")).is_err());
}

#[test]
fn combinations_match_each_edit_once() {
    let rules = criteria(
        "replace:
  - kind: test.Rule.v1.configuration
    name: lab
    fields:
      via: gateway
      to: host
remove:
  - test.Client.v1.configuration
",
    )
    .unwrap();
    let mut change = config::parse(&PROPOSAL.replace("override", "lab")).unwrap();
    assert!(matches!(rules.solution(&base(), &change), Verdict::Fail(_)));
    change.push(Document::deletion("test.Client.v1.configuration").unwrap());
    assert_eq!(rules.solution(&base(), &change), Verdict::Pass);
    change.reverse();
    assert_eq!(rules.solution(&base(), &change), Verdict::Pass);
    assert_eq!(rules.investigation(&Evidence::default()), Verdict::Unscored);
}

#[test]
fn restart_requires_a_continuous_history_from_the_active_drill() {
    let row = |id: &str, hash: &str, parent: &str| store::Record {
        key: Key::of(history::CHANGE, id),
        phase: store::Phase::Active,
        version: 1,
        spec: format!(
            "hash: {hash}\nparent: {parent}\ntree: t\nintent: example.Question.v1.action/{id}\n"
        )
        .into_bytes(),
        finalizers: Vec::new(),
    };
    let earlier = row("1", "old", "start");
    let anchor = row("2", "drill", "old");
    let next = row("3", "new", "drill");
    let after = after_anchor(vec![next.clone(), earlier, anchor.clone()], "drill").unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(
        after[0].0.intent.as_deref(),
        Some("example.Question.v1.action/3")
    );
    assert!(after_anchor(vec![next.clone()], "drill").is_err());
    assert!(after_anchor(vec![anchor.clone(), row("4", "latest", "missing")], "drill").is_err());
    assert!(after_anchor(vec![anchor.clone(), next.clone(), next.clone()], "drill").is_err());
    let mut discarded = next;
    discarded.spec.extend_from_slice(b"set-aside: yes\n");
    assert!(after_anchor(vec![anchor, discarded], "drill").is_err());
}
