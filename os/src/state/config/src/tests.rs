// SPDX-License-Identifier: MPL-2.0

use std::{fs, os::unix::net::UnixListener, process, sync::Arc, thread};

use store::{Collection, Key, Store, client::Client, server};

use crate::{
    Document,
    intake::intake,
    owner::{Owner, Rule},
    parse,
    schema::{self, Field, Shape},
    verdict_type,
    yaml::{self, Value},
};

const LINKS: &str = "\
api:
  namespace: network
  kind: Link
  version: v1
  facet: configuration
spec:
  name: eth0
  up: true
  addresses:
    - 10.0.2.99/24
  routes:
    - to: default
      via: \"10.0.2.2\"   # quoted is fine
---
# A comment, and a blank line.

api:
  namespace: network
  kind: Link
  version: v1
  facet: configuration
spec:
  name: lo
  up: true
";

/// The links schema the tests' owner checks against.
const LINK: Shape = Shape::Map(&[
    Field {
        name: "name",
        shape: Shape::Text,
        required: true,
        description: "which link",
    },
    Field {
        name: "up",
        shape: Shape::Bool,
        required: true,
        description: "whether the link is up",
    },
    Field {
        name: "addresses",
        shape: Shape::List(&Shape::Text),
        required: false,
        description: "its addresses",
    },
    Field {
        name: "routes",
        shape: Shape::List(&Shape::Map(&[
            Field {
                name: "to",
                shape: Shape::Text,
                required: true,
                description: "where the route goes",
            },
            Field {
                name: "via",
                shape: Shape::Text,
                required: false,
                description: "the router",
            },
        ])),
        required: false,
        description: "its routes",
    },
]);

#[test]
fn documents_parse_and_render_back() {
    let documents = parse(LINKS).unwrap();
    assert_eq!(documents.len(), 2);
    assert_eq!(documents[0].id(), "network.Link.v1.configuration/eth0");
    assert_eq!(
        documents[0].spec.get("up").and_then(Value::as_str),
        Some("true")
    );
    let Some(Value::List(routes)) = documents[0].spec.get("routes") else {
        panic!("routes is a list");
    };
    assert_eq!(
        routes[0].get("via").and_then(Value::as_str),
        Some("10.0.2.2")
    );
    assert_eq!(documents[1].name.as_deref(), Some("lo"));

    let rendered: String = documents.iter().map(|d| format!("{d}---\n")).collect();
    assert_eq!(parse(&rendered).unwrap(), documents);
}

#[test]
fn nested_config_has_one_address_through_apply_read_and_delete() {
    let raw = "api:\n  namespace: lab.tools.remote\n  kind: Setting\n  version: v1\nspec:\n  name: preferred\n";
    let doc = parse(raw).unwrap().remove(0);
    let kind = "lab.tools.remote.Setting.v1";
    assert_eq!(doc.r#type(), kind);
    assert_eq!(doc.id(), "lab.tools.remote.Setting.v1/preferred");
    let read =
        crate::Document::from_record("lab.tools.remote", kind, doc.spec_text().as_bytes()).unwrap();
    assert_eq!(doc, read);
    assert!(crate::Document::from_record("lab.tools", kind, doc.spec_text().as_bytes()).is_none());
    let deleted = crate::Document::deletion(&doc.id()).unwrap();
    assert!(deleted.delete);
    assert_eq!(deleted.id(), doc.id());
    assert_eq!(deleted.namespace, doc.namespace);
    assert_eq!(deleted.kind, doc.kind);
    for invalid in ["lab..tools", ".lab", "lab.Tools", "lab."] {
        assert!(
            parse(&raw.replace("lab.tools.remote", invalid)).is_err(),
            "{invalid}"
        );
    }
}

#[test]
fn malformed_documents_say_where() {
    let cases = [
        (
            "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\nspec:\n  name: a/b\n",
            "`spec.name` must be a name",
        ),
        (
            "api:\n  namespace: network\n  kind: Link\n  version: 1\nspec:\n  name: eth0\n",
            "is not v<N>",
        ),
        (
            "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\n  color: red\nspec:\n  name: eth0\n",
            "unknown field `api.color`",
        ),
        (
            "apiVersion: network/v1\nkind: Link\n",
            "unknown field `apiVersion`",
        ),
        ("a: 1\n---\napi:\n  kind: Link\n", "the document at line 1"),
    ];
    for (text, expected) in cases {
        let err = parse(text).unwrap_err();
        assert!(err.contains(expected), "{text:?} gave {err:?}");
    }
}

#[test]
fn schemas_name_the_field_at_fault() {
    let check = |text: &str| {
        let document = parse(text).unwrap().remove(0);
        schema::check(&document.spec, &LINK, "spec")
    };
    let header = "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\nspec:\n  name: eth0\n";

    assert_eq!(check(&format!("{header}  up: true\n")), Ok(()));
    assert_eq!(
        check(&format!("{header}  up: maybe\n")),
        Err("spec.up: `maybe` is not true or false".to_owned())
    );
    assert_eq!(
        check(&format!(
            "{header}  up: true\n  routes:\n    - via: 10.0.2.2\n"
        )),
        Err("spec.routes[0].to is required".to_owned())
    );
    assert_eq!(
        check(&format!(
            "{header}  up: true\n  adresses:\n    - 10.0.2.99/24\n"
        )),
        Err(
            "spec: unknown field `adresses`; the fields are name, up, addresses, routes".to_owned()
        )
    );
    assert_eq!(
        check(&format!("{header}  up: true\n  addresses: 10.0.2.99/24\n")),
        Err("spec.addresses: expected a list, one `- item` per line".to_owned())
    );
}

/// A store served with the intake, an owner of `network` running on its
/// own thread, and a client: the whole path an apply takes.
pub(crate) fn node(name: &str) -> Client {
    node_with(name, &RULES)
}

/// `node`, its owner held to `rules`.
fn node_with(name: &str, rules: &'static [Rule]) -> Client {
    node_of(name, move || network_owner(rules))
}

fn network_owner(rules: &'static [Rule]) -> Owner {
    Owner::new(
        &crate::schema::Namespace::new("network", "a namespace for the test"),
        &[crate::schema::Kind::new(
            "network.Link.v1.configuration",
            "a kind for the test",
            &LINK,
        )],
    )
    .with_rules(rules)
}

/// A node whose network owner is `owner`'s.
fn node_of(name: &str, owner: impl Fn() -> Owner + Send + 'static) -> Client {
    node_using(name, store::configuration::CURRENT, owner).0
}

fn node_using(
    name: &str,
    bindings: store::configuration::Bindings,
    owner: impl Fn() -> Owner + Send + 'static,
) -> (Client, Arc<Store>) {
    let path = std::env::temp_dir().join(format!("config-{}-{name}.sock", process::id()));
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    let store = Arc::new(Store::with_configuration(bindings));
    let intake = intake(Arc::clone(&store)).unwrap();
    let served = Arc::clone(&store);
    thread::spawn(move || server::serve_with_intake(served, listener, Some(intake)));

    let socket = path.clone();
    thread::spawn(move || {
        let owner = owner().with_configuration(bindings);
        let mut store = Client::connect(&socket).unwrap();
        owner.claim(&mut store).unwrap();
        loop {
            owner.run(&mut store, |_| Ok(())).unwrap();
            thread::sleep(std::time::Duration::from_millis(5));
        }
    });

    let verdict = bindings.address("network", store::configuration::Role::Verdict);
    let deadline = std::time::Instant::now() + crate::intake::TIMEOUT;
    while !store.is_claimed(&Collection::new("network", &verdict)) {
        assert!(
            std::time::Instant::now() < deadline,
            "waiting for {verdict}"
        );
        thread::sleep(std::time::Duration::from_millis(1));
    }
    (Client::connect(&path).unwrap(), store)
}

/// The tests' owner's one rule: the loopback link is always configured.
const RULES: [Rule; 1] = [Rule {
    name: "looped",
    description: "a Link names lo",
    kinds: &["network.Link.v1.configuration"],
    holds: |documents, _| documents.iter().any(|d| d.name.as_deref() == Some("lo")),
}];

#[test]
fn socket_reviews_leave_private_receipts_for_refusal_change_and_confirmation() {
    // The owner and intake both use the socket. Only the trusted test host
    // can inspect decisions after the intake withdraws the proposals.
    let (mut client, store) = node_using("receipts", store::configuration::CURRENT, || {
        network_owner(&RULES)
    });
    let decisions = || {
        store
            .decisions()
            .into_iter()
            .filter(|d| d.cause == "configuration")
            .collect::<Vec<_>>()
    };
    let eth0 = LINKS.split("---").next().unwrap();
    assert!(!client.apply(eth0).unwrap().0);
    let refused = decisions();
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].outcome, "refused");
    assert_eq!(refused[0].action, "review");
    assert!(refused[0].before.is_some());
    assert_eq!(refused[0].before, refused[0].after);

    assert!(client.apply(LINKS).unwrap().0);
    let accepted = decisions();
    assert_eq!(accepted.len(), 3);
    let settings = &accepted[1..];
    let transaction = settings[0].transaction;
    assert!(transaction > refused[0].transaction);
    for d in settings {
        assert_eq!(d.transaction, transaction);
        assert_eq!(d.outcome, "accepted");
        assert_eq!(d.basis.len(), 4);
        assert_eq!(d.basis, settings[0].basis);
        assert!(d.basis.iter().all(|(_, revision)| *revision > 0));
    }

    // Approving the same values again has its own history. It does not
    // make either setting appear to have changed.
    assert!(client.apply(LINKS).unwrap().0);
    let confirmed = decisions();
    let review = &confirmed[accepted.len()..];
    assert_eq!(review.len(), 4);
    assert!(review[0].transaction > transaction);
    assert!(review.iter().all(|d| d.transaction == review[0].transaction
        && d.outcome == "unchanged"
        && d.before == d.after
        && d.basis.len() == 4));
    for d in settings {
        assert_eq!(store.get(&d.key).map(|r| r.version), d.after);
    }
}

#[test]
fn a_rule_judges_the_whole_namespace_after_the_apply() {
    let mut client = node("rules");
    // eth0 alone leaves no lo: refused, every document, naming the rule.
    let eth0 = LINKS.split("---").next().unwrap();
    let (committed, verdicts) = client.apply(eth0).unwrap();
    assert!(!committed);
    assert_eq!(
        verdicts[0].rejection.as_deref(),
        Some("network requires looped: a Link names lo")
    );
    // With lo in the same apply, it holds.
    let (committed, verdicts) = client.apply(LINKS).unwrap();
    assert!(committed, "{verdicts:?}");
    // The rule is published for clients to show.
    let rule = client
        .get(&Key::of("network.Rule.v1.definition", "looped"))
        .unwrap()
        .unwrap();
    assert_eq!(
        rule.spec,
        b"description: a Link names lo\nkinds: network.Link.v1.configuration\n"
    );
}

#[test]
fn the_intake_and_owner_follow_the_same_roles_under_unrelated_names() {
    use store::configuration::{CURRENT, Role::*};
    let bindings = CURRENT
        .with(&[
            (Proposal, "Candidate.v3.inbox"),
            (Verdict, "Decision.v2.result"),
            (Rule, "Constraint.v7"),
            (RuleState, "Finding.v3"),
            (Expanded, "Resolved.v5"),
            (Accepted, "Stable.v9"),
            (Applied, "config.Journal.v2.entries"),
        ])
        .unwrap();
    let owner = || {
        Owner::new(
            &schema::Namespace::new("network", "a namespace for the test"),
            &[schema::Kind::new(
                "network.Link.v1.configuration",
                "a kind for the test",
                &LINK,
            )],
        )
        .with_rules(&RULES)
    };
    let bound = owner().with_configuration(bindings);
    assert_eq!(
        bound.inputs(),
        ["network.Candidate.v3.inbox", "network.Resolved.v5"]
            .map(|ty| Collection::new("network", ty))
    );
    for ty in [
        "network.Decision.v2.result",
        "network.Constraint.v7",
        "network.Finding.v3",
        "network.Stable.v9",
    ] {
        let collection = Collection::new("network", ty);
        assert!(bound.outputs().contains(&collection));
        assert!(bound.described().iter().any(|(c, _)| *c == collection));
    }
    let mut client = node_using("bindings", bindings, owner).0;
    let (accepted, verdicts) = client.apply(LINKS.split("---").next().unwrap()).unwrap();
    assert!(!accepted);
    assert_eq!(
        verdicts[0].rejection.as_deref(),
        Some("network requires looped: a Link names lo")
    );
    assert_eq!(client.config(Some("network")).unwrap(), "");
    let (accepted, verdicts) = client.apply(LINKS).unwrap();
    assert!(accepted, "{verdicts:?}");
    assert_eq!(
        parse(&client.config(None).unwrap()).unwrap(),
        parse(LINKS).unwrap()
    );
    assert!(
        client
            .get(&Key::of("network.Constraint.v7", "looped"))
            .unwrap()
            .is_some()
    );
    assert!(
        client
            .get(&Key::of("network.Rule.v1.definition", "looped"))
            .unwrap()
            .is_none()
    );
    assert_eq!(
        client
            .list(&Collection::of("config.Journal.v2.entries"))
            .unwrap()
            .len(),
        1
    );
    assert!(
        client
            .list(&Collection::of(crate::APPLIED))
            .unwrap()
            .is_empty()
    );
}

#[test]
fn accepted_documents_become_active_together() {
    let mut client = node("accepted");
    let (committed, verdicts) = client.apply(LINKS).unwrap();
    assert!(committed, "{verdicts:?}");

    // Each document is now the owner's record, the spec as written.
    let links = client
        .list(&Collection::of("network.Link.v1.configuration"))
        .unwrap();
    let ids: Vec<&str> = links.iter().map(|r| r.key.id.as_str()).collect();
    assert_eq!(ids, ["eth0", "lo"]);
    assert!(String::from_utf8_lossy(&links[0].spec).contains("10.0.2.99/24"));

    // And the config reads back as the documents applied.
    let config = client.config(Some("network")).unwrap();
    let mut applied = parse(LINKS).unwrap();
    applied.sort_by_key(|d| d.id());
    assert_eq!(parse(&config).unwrap(), applied);
    assert_eq!(client.config(None).unwrap(), config);
    assert_eq!(client.config(Some("storage")).unwrap(), "");
}

#[test]
fn one_rejection_keeps_everything_as_it_was() {
    let mut client = node("rejected");
    client.apply(LINKS).unwrap();

    let header = |name: &str| {
        format!(
            "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\nspec:\n  name: {name}\n"
        )
    };
    let bad = format!(
        "{}  up: maybe\n---\n{}  up: true\n",
        header("eth0"),
        header("eth1")
    );
    let (committed, verdicts) = client.apply(&bad).unwrap();
    assert!(!committed);
    assert_eq!(
        verdicts[0].rejection.as_deref(),
        Some("spec.up: `maybe` is not true or false")
    );
    assert_eq!(verdicts[1].rejection, None);

    let eth0 = client
        .get(&Key::of("network.Link.v1.configuration", "eth0"))
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&eth0.spec).contains("10.0.2.99/24"));
    assert!(
        client
            .get(&Key::of("network.Link.v1.configuration", "eth1"))
            .unwrap()
            .is_none()
    );
}

#[test]
fn an_apply_changes_only_its_documents_and_deletes_what_it_says() {
    let mut client = node("merged");
    client.apply(LINKS).unwrap();
    let ids = |client: &mut Client| -> Vec<String> {
        client
            .list(&Collection::of("network.Link.v1.configuration"))
            .unwrap()
            .into_iter()
            .map(|r| r.key.id)
            .collect()
    };

    // A document alone sets itself; the rest stay.
    let lo_down = "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\nspec:\n  name: lo\n  up: false\n";
    let (committed, _) = client.apply(lo_down).unwrap();
    assert!(committed);
    assert_eq!(ids(&mut client), ["eth0", "lo"]);

    // Deleting takes it out.
    let delete = crate::Document::deletion("network.Link.v1.configuration/eth0")
        .unwrap()
        .to_string();
    let (committed, verdicts) = client.apply(&delete).unwrap();
    assert!(committed, "{verdicts:?}");
    assert_eq!(ids(&mut client), ["lo"]);

    // Deleting what isn't there changes nothing, so a saved apply whose
    // deletion outlived what it deleted replays the same.
    let (committed, verdicts) = client.apply(&delete).unwrap();
    assert!(committed, "{verdicts:?}");
    assert_eq!(ids(&mut client), ["lo"]);
}

#[test]
fn a_namespace_without_an_owner_is_refused() {
    let mut client = node("unowned");
    let (committed, verdicts) = client
        .apply("api:\n  namespace: storage\n  kind: Disk\n  version: v1\nspec:\n  name: vda\n")
        .unwrap();
    assert!(!committed);
    assert_eq!(
        verdicts[0].rejection.as_deref(),
        Some("no plugin owns the namespace `storage`")
    );
}

#[test]
fn malformed_text_is_refused_with_the_reason() {
    let mut client = node("malformed");
    let (committed, verdicts) = client.apply("kind: Link\n").unwrap();
    assert!(!committed);
    assert!(
        verdicts[0]
            .rejection
            .as_deref()
            .unwrap()
            .contains("unknown field `kind`")
    );
}

#[test]
fn a_kind_the_owner_doesnt_write_is_refused() {
    let mut client = node("kind");
    let (committed, verdicts) = client
        .apply("api:\n  namespace: network\n  kind: Bridge\n  version: v1\nspec:\n  name: br0\n")
        .unwrap();
    assert!(!committed);
    assert_eq!(
        verdicts[0].rejection.as_deref(),
        Some("network has no kind Bridge version v1")
    );
}

#[test]
fn a_document_without_a_name_is_the_only_one_of_its_kind() {
    let text = "api:\n  namespace: network\n  kind: Hostname\n  version: v1\n  facet: configuration\nspec:\n  hostname: node1\n";
    let documents = parse(text).unwrap();
    assert_eq!(documents[0].name, None);
    assert_eq!(documents[0].id(), "network.Hostname.v1.configuration");
    assert_eq!(documents[0].record_id(), "default");
    assert_eq!(parse(&documents[0].to_string()).unwrap(), documents);
}

#[test]
fn schemas_render_for_publishing() {
    let rendered = yaml::render(&schema::render(&LINK));
    assert!(rendered.starts_with("type: map\nfields:\n  - name: name\n    type: text\n    required: true\n    description: which link\n"));
    assert!(rendered.contains("  - name: routes\n    type: list\n    items:\n      type: map\n"));
}

#[test]
fn a_judge_describes_its_namespace_without_reading_the_applied_documents() {
    // This owner only runs the proposal loop. An accepted proposal
    // establishes that it has run, even with no call to documents().
    let mut client = node_of("judge", || network_owner(&[]));
    assert!(client.apply(LINKS).unwrap().0);
    let key = Key::only("network.schema");
    let description = client.get(&key).unwrap().expect("namespace description");
    assert_eq!(
        store::Read::of(&description.spec).get("description"),
        Some("a namespace for the test")
    );
}

#[test]
fn owners_publish_their_schemas_and_check_proposals_against_them() {
    let mut client = node("schema");
    let key = Key::only("network.Link.v1.configuration.schema");
    let mut published = None;
    for _ in 0..500 {
        published = client.get(&key).unwrap();
        if published.is_some() {
            break;
        }
        thread::sleep(std::time::Duration::from_millis(10));
    }
    let published = published.expect("the owner publishes its schema");
    assert_eq!(
        published.spec,
        format!(
            "class: intent\n{}",
            schema::published(&LINK, "a kind for the test")
        )
        .into_bytes()
    );

    let (committed, verdicts) = client
        .apply("api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\nspec:\n  name: eth0\n  up: maybe\n")
        .unwrap();
    assert!(!committed);
    assert_eq!(
        verdicts[0].rejection.as_deref(),
        Some("spec.up: `maybe` is not true or false")
    );

    // A schema isn't config, so the config doesn't read it back.
    assert_eq!(client.config(None).unwrap(), "");
}

#[test]
fn expressions_read_observed_state() {
    use crate::expression::{Reference, expand_with, has_expressions};

    let text = "api:\n  namespace: network\n  kind: Hostname\n  version: v1\n  facet: configuration\nspec:\n  hostname: node-${storage.Disk.v1.state/vda#serial}-$${literal}\n";
    let document = parse(text).unwrap().remove(0);
    assert!(has_expressions(&document.spec));

    let mut lookup = |reference: &Reference| {
        assert_eq!(reference.namespace(), "storage");
        (reference.id == "vda").then(|| (reference.field == "serial").then(|| "abc".to_owned()))
    };
    let expanded = expand_with(&document, |ty| ty == "storage.Disk.v1.state", &mut lookup).unwrap();
    assert_eq!(
        expanded.spec.get("hostname").and_then(Value::as_str),
        Some("node-abc-${literal}")
    );
    assert_eq!(expanded.name, document.name);

    let missing = parse(&text.replace("vda#", "vdz#")).unwrap().remove(0);
    assert_eq!(
        expand_with(&missing, |ty| ty == "storage.Disk.v1.state", &mut lookup).unwrap_err(),
        "spec.hostname: storage.Disk.v1.state/vdz is not there"
    );
    let no_field = parse(&text.replace("#serial", "#color")).unwrap().remove(0);
    assert_eq!(
        expand_with(&no_field, |ty| ty == "storage.Disk.v1.state", &mut lookup).unwrap_err(),
        "spec.hostname: storage.Disk.v1.state/vda has no color"
    );
}

#[test]
fn expressions_that_cant_be_used_say_why() {
    use crate::expression::{Reference, expand_with};

    let mut lookup = |_: &Reference| Some(Some(String::new()));
    let cases = [
        (
            "hostname: ${storage.Disk.v1/vda#serial}",
            "only observed state",
        ),
        (
            "hostname: ${storage.Disk.v1.state/vda}",
            "is not `${<type>[/<id>]#<field>}`",
        ),
        (
            "hostname: ${storage.Disk.v1.state/vda#serial",
            "never closed",
        ),
        (
            "name: ${storage.Disk.v1.state/vda#serial}\n  up: true",
            "can't hold an expression",
        ),
    ];
    for (spec, want) in cases {
        let text = format!(
            "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\nspec:\n  {spec}\n"
        );
        let err = match parse(&text) {
            Ok(mut documents) => expand_with(
                &documents.remove(0),
                |ty| ty == "storage.Disk.v1.state",
                &mut lookup,
            )
            .unwrap_err(),
            Err(err) => err,
        };
        assert!(err.contains(want), "{spec}: {err}");
    }
}

#[test]
fn what_the_writer_writes_reads_back() {
    // A spec with every field left empty, as an editor shows them, is a
    // spec with nothing set, and writes and reads back as one.
    let blank = "api:\n  namespace: network\n  kind: Resolver\n  version: v1\n  facet: configuration\nspec:\n  nameservers:\n  search:\n";
    let documents = parse(blank).unwrap();
    assert_eq!(documents[0].spec, Value::Map(Vec::new()));
    assert_eq!(parse(&documents[0].to_string()).unwrap(), documents);
    assert_eq!(
        crate::Document::from_record("network", "network.Resolver.v1.configuration", b""),
        Some(documents[0].clone())
    );

    // A list item with nothing set is a mistake, said where.
    let err = yaml::parse("items:\n  - to:\n").unwrap_err();
    assert!(err.contains("nothing set"), "{err}");

    // Carriage returns and quoted keys come back as they went.
    let value = Value::Map(vec![(
        "a\tb\"c".to_owned(),
        Value::Scalar("x\r".to_owned()),
    )]);
    let read: Vec<Value> = yaml::parse(&yaml::render(&value))
        .unwrap()
        .into_iter()
        .map(|(_, value)| value)
        .collect();
    assert_eq!(read, [value]);
}

#[test]
fn an_expression_follows_the_claim_across_facets_and_checks_every_reference() {
    let mut client = node("reference-catalog");
    let input = "storage.media.Disk.v1.result";
    let excluded = "storage.media.Log.v1.state";
    client
        .claim_described(
            &[Collection::new("storage.media", input)],
            "description: observed capacity\n",
        )
        .unwrap();
    client
        .claim_described(
            &[Collection::new("storage.media", excluded)],
            "reference: no\ndescription: retained evidence\n",
        )
        .unwrap();
    client
        .create(
            Key::new("storage.media", input, "slot/a"),
            store::Written::sent(b"ready: true\n".to_vec()),
        )
        .unwrap();
    let text = LINKS.replacen(
        "  up: true\n",
        "  up: ${storage.media.Disk.v1.result/slot/a#ready}\n",
        1,
    );
    client.set_permissions(&["rw:network", "r:storage"]);
    let (admitted, verdicts) = client.apply(&text).unwrap();
    assert!(!admitted);
    assert!(
        verdicts[0]
            .rejection
            .as_deref()
            .unwrap()
            .contains("which this node doesn't have")
    );
    client.set_permissions(&["rw:network", "r:storage.media"]);
    assert!(!client.apply(&text.replace(input, excluded)).unwrap().0);
    assert!(
        !client
            .apply(&text.replace("#ready}", "#ready}${broken}"))
            .unwrap()
            .0
    );
    let (admitted, verdicts) = client.apply(&text).unwrap();
    assert!(admitted, "{verdicts:?}");
}

#[test]
fn a_document_reading_what_isnt_there_yet_waits() {
    let mut client = node("held");
    // The node has disks; a type it hasn't got at all is refused, as one a
    // caller can't read is.
    client
        .claim_described(
            &[Collection::of("storage.Disk.v1.state")],
            "description: a type for the test\n",
        )
        .unwrap();
    // eth0 reads a disk the node hasn't got yet: accepted, and held. lo,
    // which the rule asks for, can act now.
    let text = LINKS.replacen(
        "  up: true\n",
        "  up: ${storage.Disk.v1.state/vdz#ready}\n",
        1,
    );
    let (committed, verdicts) = client.apply(&text).unwrap();
    assert!(committed, "{verdicts:?}");
    assert!(client.config(None).unwrap().contains("vdz#ready"));
    // A reference that can't be read at all is still refused.
    let wrong = LINKS.replacen("  up: true\n", "  up: ${storage.Disk.v1/vda#ready}\n", 1);
    let (committed, _) = client.apply(&wrong).unwrap();
    assert!(!committed);
}

#[test]
fn an_edit_of_config_that_changed_since_it_was_read_is_refused() {
    let mut client = node("based");
    let (committed, _) = client.apply(LINKS).unwrap();
    assert!(committed);

    // Someone reads the network's config to edit it...
    let read = client.config(Some("network")).unwrap();
    let edit = read.replacen("up: true", "up: false", 1);
    // ...and before they save, someone else changes it.
    let other = LINKS.replace("10.0.2.99/24", "10.0.2.98/24");
    let (committed, _) = client.apply(&other).unwrap();
    assert!(committed);

    // Their edit would wipe that change out, so it's refused, and nothing
    // changes.
    let (committed, verdicts) = client
        .apply_with_parent(&edit, Some("network"), &read)
        .unwrap();
    assert!(!committed);
    assert_eq!(
        verdicts[0].rejection.as_deref(),
        Some(
            "this apply was made against an older config: read it again and redo the edit, or re-sign it"
        )
    );
    assert!(
        client
            .config(Some("network"))
            .unwrap()
            .contains("10.0.2.98/24")
    );

    // Read again, the same edit goes in.
    let read = client.config(Some("network")).unwrap();
    let edit = read.replacen("up: true", "up: false", 1);
    let (committed, verdicts) = client
        .apply_with_parent(&edit, Some("network"), &read)
        .unwrap();
    assert!(committed, "{verdicts:?}");
    // Based on the whole config, it's the same.
    let all = client.config(None).unwrap();
    let (committed, _) = client.apply_with_parent(&all, None, &all).unwrap();
    assert!(committed);
}

#[test]
fn an_edit_that_leaves_a_namespace_nothing_empties_it() {
    // Without rules: the namespace's documents all go.
    let mut client = node_with("emptied", &[]);
    let (committed, _) = client.apply(LINKS).unwrap();
    assert!(committed);
    let read = client.config(Some("network")).unwrap();
    let (committed, verdicts) = client
        .apply_with_parent("", Some("network"), &read)
        .unwrap();
    assert!(committed, "{verdicts:?}");
    assert_eq!(client.config(Some("network")).unwrap(), "");
    // And it can be filled again.
    let (committed, _) = client.apply(LINKS).unwrap();
    assert!(committed);
    assert!(client.config(Some("network")).unwrap().contains("eth0"));

    // Nothing at all, not based on a namespace's read, is still refused.
    let (committed, verdicts) = client.apply("").unwrap();
    assert!(!committed);
    assert_eq!(
        verdicts[0].rejection.as_deref(),
        Some("there are no documents")
    );
    // Nor is a namespace no plugin owns emptied.
    let (committed, _) = client.apply_with_parent("", Some("nobody"), "").unwrap();
    assert!(!committed);
}

#[test]
fn emptying_a_namespace_answers_to_its_rules() {
    // The owner's rule needs lo, so its config can't be left empty.
    let mut client = node("kept");
    let (committed, _) = client.apply(LINKS).unwrap();
    assert!(committed);
    let read = client.config(Some("network")).unwrap();
    let (committed, verdicts) = client
        .apply_with_parent("", Some("network"), &read)
        .unwrap();
    assert!(!committed);
    assert!(
        verdicts[0]
            .rejection
            .as_deref()
            .is_some_and(|why| why.contains("a Link names lo")),
        "{verdicts:?}"
    );
    assert_eq!(client.config(Some("network")).unwrap(), read);
}

#[test]
fn the_intake_and_two_callers_follow_only_their_declared_replies() {
    let mut client = node("paired");
    let path = std::env::temp_dir().join(format!("config-{}-paired.sock", process::id()));
    let input = Collection::of("lab.Lookup.v1");
    let output = Collection::of("lab.Receipt.v7.result");
    let mut owner = Client::connect(&path).unwrap();
    owner
        .claim_described(std::slice::from_ref(&output), "description: the answer\n")
        .unwrap();
    owner
        .claim_request(
            &input,
            std::time::Duration::from_secs(3600),
            "description: look it up\n",
            &output.r#type,
        )
        .unwrap();
    let binding = client.request_binding(&input).unwrap();
    assert_eq!(binding.result, output);
    let mut requests = Client::connect(&path).unwrap().watch(&input).unwrap();
    let mut replies = Client::connect(&path)
        .unwrap()
        .watch(&binding.result)
        .unwrap();
    assert!(matches!(
        requests.next_event().unwrap(),
        store::Event::Snapshot(_)
    ));
    assert!(matches!(
        replies.next_event().unwrap(),
        store::Event::Snapshot(_)
    ));
    let responder = thread::spawn(move || {
        let mut replies = Vec::new();
        for _ in 0..2 {
            let store::Event::Created(request) = requests.next_event().unwrap() else {
                panic!("expected request")
            };
            let key = Key::of("lab.Receipt.v7.result", &request.key.id);
            replies.push(
                owner
                    .create(key, store::Written::sent(b"phase: running\n".to_vec()))
                    .unwrap(),
            );
        }
        for reply in replies.into_iter().rev() {
            owner
                .update(
                    &reply.key,
                    reply.version,
                    store::Written::sent(b"phase: done\n".to_vec()),
                )
                .unwrap();
        }
        // Keep the writer connected while the intake reads the second reply.
        owner
    });
    let mut keys = Vec::new();
    let mut receipts = Vec::new();
    for _ in 0..2 {
        let accepted = client
            .submit_request(
                "api:\n  namespace: lab\n  kind: Lookup\n  version: v1\n",
                &binding,
                None,
            )
            .unwrap()
            .into_result()
            .unwrap();
        let key = binding.accepted(&accepted.verdicts).unwrap();
        let receipt = accepted.receipt;
        assert!(receipt.matches(&binding));
        assert_eq!(receipt.result(), &key);
        keys.push(key);
        receipts.push(receipt);
    }
    let _owner = responder.join().unwrap();
    assert_ne!(keys[0], keys[1]);
    for receipt in &receipts {
        let (report, record) = client.read_report(receipt).unwrap().unwrap();
        assert!(report.settled());
        assert_eq!(report, store::client::Reply::Done);
        assert_eq!(record.key, *receipt.result());
        let seen = client.outcome(receipt).unwrap().unwrap();
        assert_eq!(seen.stage.label(), "done");
        assert_eq!(seen.record.unwrap().key, *receipt.result());
        let mut wrong = binding.clone();
        wrong.result = Collection::of("lab.Other.v1.result");
        assert!(!receipt.matches(&wrong));
        // A new authenticated client still needs the original admission.
        let mut next = Client::connect(&path).unwrap();
        assert_eq!(
            next.outcome(receipt).unwrap().unwrap().record.unwrap().key,
            *receipt.result()
        );
        assert_eq!(
            next.read_report(receipt).unwrap().unwrap().1.key,
            *receipt.result()
        );
    }
    for expected in &keys {
        let store::Event::Created(r) = replies.next_event().unwrap() else {
            panic!("expected running reply")
        };
        assert_eq!(&r.key, expected);
    }
    for expected in keys.iter().rev() {
        let store::Event::Updated(r) = replies.next_event().unwrap() else {
            panic!("expected finished reply")
        };
        assert_eq!(&r.key, expected);
        assert_eq!(store::Read::of(&r.spec).get("phase"), Some("done"));
    }
}

#[test]
fn an_intent_publishes_its_description_then_its_fields() {
    use crate::schema::{Field, Shape, published};
    static PROBE: Shape = Shape::Map(&[Field {
        name: "link",
        shape: Shape::Text,
        required: true,
        description: "the link to ask on",
    }]);
    assert_eq!(
        published(&PROBE, "asks the network"),
        "description: asks the network\ntype: map\nfields:\n  - name: link\n    type: text\n    required: true\n    description: the link to ask on\n"
    );
    // One with no fields, as a reboot: what node's power publishes.
    static NONE: Shape = Shape::Map(&[]);
    assert_eq!(
        published(&NONE, "restarts"),
        "description: restarts\ntype: map\nfields:\n"
    );
}

#[test]
fn a_check_says_what_could_still_become_a_value() {
    use crate::schema::{DOMAIN, HOSTNAME, IPV4};
    for text in ["", "10", "10.0.", "10.0.2.2"] {
        assert!((IPV4.prefix)(text), "{text}");
    }
    for text in ["256", "10.0.2.2.", "01", "a"] {
        assert!(!(IPV4.prefix)(text), "{text}");
    }
    assert!((HOSTNAME.prefix)("node-") && !(HOSTNAME.prefix)("-node"));
    assert!((DOMAIN.prefix)("lan.") && !(DOMAIN.prefix)("lan..test") && !(DOMAIN.prefix)(".lan"));
    // Every whole value its check takes, it takes as it's written.
    for whole in ["10.0.2.2", "node1", "lan.test"] {
        for end in 0..=whole.len() {
            let start = &whole[..end];
            assert!(
                (IPV4.check)(whole).is_err() || (IPV4.prefix)(start),
                "{start}"
            );
            assert!(
                (DOMAIN.check)(whole).is_err() || (DOMAIN.prefix)(start),
                "{start}"
            );
        }
    }
}

#[test]
fn an_observed_field_says_whether_it_is_a_fact_or_a_measurement() {
    use crate::schema::{Described, Nature, Observed, Shape};
    const FIELDS: [Observed; 2] = [
        Observed {
            name: "mac",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "its hardware address",
        },
        Observed {
            name: "offset",
            shape: Shape::Text,
            nature: Nature::Measurement,
            description: "how far ahead",
        },
    ];
    assert_eq!(
        Described::new("network.Link.v1.state", "a link", &FIELDS).published(&[], &[]),
        "description: a link\ntype: map\nfields:\n  - name: mac\n    type: text\n    value: fact\n    description: its hardware address\n  - name: offset\n    type: text\n    value: measurement\n    description: how far ahead\n"
    );
}

#[test]
fn replacing_deletes_what_the_new_config_leaves_out_of_its_namespaces() {
    let current = format!(
        "{LINKS}---\napi:\n  namespace: time\n  kind: Sync\n  version: v1\n  facet: configuration\nspec:\n  servers:\n  - a\n"
    );
    let lo = "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\nspec:\n  name: lo\n  up: true\n";
    let replaced = crate::replacing(&current, lo).unwrap();
    let ids: Vec<(String, bool)> = crate::parse(&replaced)
        .unwrap()
        .into_iter()
        .map(|d| (d.id(), d.delete))
        .collect();
    // eth0 goes; time, which the new config doesn't name, is left alone.
    assert_eq!(
        ids,
        [
            ("network.Link.v1.configuration/lo".to_owned(), false),
            ("network.Link.v1.configuration/eth0".to_owned(), true)
        ]
    );
}

/// A Wi-Fi network, whose key is sensitive.
const NETWORK: Shape = Shape::Map(&[
    Field {
        name: "name",
        shape: Shape::Text,
        required: true,
        description: "the network",
    },
    Field {
        name: "psk",
        shape: Shape::Sensitive,
        required: false,
        description: "its key",
    },
]);

#[test]
fn readback_uses_the_registered_lifetime_and_the_complete_schema_key() {
    let store = Store::new();
    let writer = store.writer();
    let ns = "lab.remote";
    let col = |ty: &str| Collection::new(ns, ty);
    let key = |ty: &str| Key::new(ns, ty, "home");
    let setting = "lab.remote.Network.v1.configuration";
    let bare = "lab.remote.Network.v1";
    let observed = "lab.remote.Network.v1.result";
    let asked = "lab.remote.Check.v1";
    let schema = "description: a record\n";
    let owner = col(&verdict_type(ns));
    for c in [&owner, &col(observed), &col(bare)] {
        store
            .claim_described(writer, std::slice::from_ref(c), schema)
            .unwrap();
    }
    for ty in [bare, observed] {
        store
            .create(
                writer,
                key(ty),
                store::Written::sent(b"name: home\n".to_vec()),
            )
            .unwrap();
    }
    store
        .claim_intent(
            writer,
            &[col(asked)],
            Some(std::time::Duration::from_secs(60)),
            &format!("{schema}result: lab.remote.Check.v1.state\n"),
        )
        .unwrap();
    store.ask(key(asked), b"name: home\n".to_vec()).unwrap();
    let described = "description: a setting\ntype: map\nfields:\n  - name: name\n    type: text\n    description: the name\n  - name: token\n    type: text\n    description: access token\n    sensitive: true\n";
    store
        .claim_intent(writer, &[col(setting)], None, described)
        .unwrap();
    let types = store.config_types(&owner).unwrap();
    assert_eq!(types, [col(setting)]);
    store
        .write_intents(
            &types,
            &[(key(setting), b"name: home\ntoken: sample\n".to_vec())],
        )
        .unwrap();
    let docs = crate::intake::documents(&store, None);
    assert_eq!(docs.len(), 1);
    assert_eq!(docs[0].r#type(), setting);
    let document = docs[0].to_string();
    assert_eq!(parse(&document).unwrap()[0].r#type(), setting);
    let sensitive = store.sensitive();
    let shown = sensitive.mask_all(&document);
    assert!(shown.contains(schema::MASK) && !shown.contains("sample"));
    assert!(document.contains("sample"));
    // No header facet here. A similarly named field belongs to the spec.
    let ordinary = document
        .replace("  facet: configuration\n", "")
        .replace("spec:\n", "spec:\n  facet: configuration\n");
    assert_eq!(sensitive.mask_all(&ordinary), ordinary);
    store.release(writer);
    assert!(crate::intake::documents(&store, Some(ns)).is_empty());
}

#[test]
fn a_sensitive_value_is_masked_and_the_mask_keeps_it() {
    let path = std::env::temp_dir().join(format!("config-{}-sensitive.sock", process::id()));
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    let store = Arc::new(Store::new());
    let intake = intake(Arc::clone(&store)).unwrap();
    let served = Arc::clone(&store);
    thread::spawn(move || server::serve_with_intake(served, listener, Some(intake)));
    let socket = path.clone();
    let applied = Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = Arc::clone(&applied);
    thread::spawn(move || {
        let owner = Owner::new(
            &crate::schema::Namespace::new("wifi", "a namespace for the test"),
            &[crate::schema::Kind::new(
                "wifi.Network.v1",
                "a kind for the test",
                &NETWORK,
            )],
        );
        let mut store = Client::connect(&socket).unwrap();
        owner.claim(&mut store).unwrap();
        loop {
            owner.run(&mut store, |_| Ok(())).unwrap();
            // What the plugin would apply: the real key.
            *seen.lock().unwrap() = owner.documents(&mut store, |_| Ok(())).unwrap();
            thread::sleep(std::time::Duration::from_millis(5));
        }
    });
    while !store.is_claimed(&Collection::new("wifi", &verdict_type("wifi"))) {
        thread::sleep(std::time::Duration::from_millis(1));
    }
    let mut client = Client::connect(&path).unwrap();
    let document = |psk: &str| {
        format!(
            "api:\n  namespace: wifi\n  kind: Network\n  version: v1\nspec:\n  name: home\n  psk: {psk}\n"
        )
    };
    let (committed, verdicts) = client.apply(&document("hunter2")).unwrap();
    assert!(committed, "{verdicts:?}");

    // Every read masks it: the record, and the config read back.
    let key = Key::of("wifi.Network.v1", "home");
    let record = client.get(&key).unwrap().unwrap();
    let shown = String::from_utf8(record.spec).unwrap();
    assert!(
        shown.contains(crate::schema::MASK) && !shown.contains("hunter2"),
        "{shown}"
    );
    let config = client.config(Some("wifi")).unwrap();
    assert!(
        config.contains(crate::schema::MASK) && !config.contains("hunter2"),
        "{config}"
    );

    // An edit of what was shown, masked, keeps the key in force.
    let (committed, verdicts) = client.apply(&config).unwrap();
    assert!(committed, "{verdicts:?}");
    assert!(String::from_utf8_lossy(&store.get(&key).unwrap().spec).contains("hunter2"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        let real =
            applied.lock().unwrap().iter().any(|d| {
                d.spec.get("psk") == Some(&crate::yaml::Value::Scalar("hunter2".to_owned()))
            });
        if real {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the owner never read the real key"
        );
        thread::sleep(std::time::Duration::from_millis(5));
    }

    // The mask where there's nothing to keep is refused.
    let new = "api:\n  namespace: wifi\n  kind: Network\n  version: v1\nspec:\n  name: cafe\n  psk: ••••••\n";
    let (committed, verdicts) = client.apply(new).unwrap();
    assert!(!committed);
    assert!(
        verdicts[0]
            .rejection
            .as_deref()
            .unwrap()
            .contains("there's none"),
        "{verdicts:?}"
    );
    fs::remove_file(path).unwrap();
}

#[test]
fn a_program_that_says_it_only_reads_is_refused_an_apply() {
    let mut client = node("narrowed");
    client.set_permissions(&["r"]);
    let (committed, verdicts) = client.apply(LINKS).unwrap();
    assert!(!committed);
    assert_eq!(
        verdicts[0].rejection.as_deref(),
        Some("changing config needs w: this caller holds r")
    );
}

/// A refusal names the letter someone lacks only where they can read about
/// what they asked for. To anyone else, it isn't there.
#[test]
fn a_refusal_names_the_letter_only_to_one_who_can_read_about_it() {
    let store = Arc::new(Store::new());
    let intake = intake(Arc::clone(&store)).unwrap();
    store
        .claim_intent(
            store.writer(),
            &[Collection::of("lab.Toggle.v1.action")],
            Some(std::time::Duration::from_secs(60)),
            "description: turns it\nresult: lab.Toggle.v1.result\n",
        )
        .unwrap();
    let told = |text: &str, permissions: &[&str]| {
        let envelope = server::Signed {
            signature: b"signature".to_vec(),
            signer: "certificate".to_owned(),
            envelope: Some(header(1, None, text).encode()),
        };
        // Alone, and in an envelope.
        let [alone, enveloped] = [None, Some(envelope)].map(|signed| {
            let caller = server::Caller {
                permissions: Some(permissions.iter().map(|p| (*p).to_owned()).collect()),
                requester: "someone".to_owned(),
                user: None,
                signed,
                memory: None,
                console: false,
                on_behalf: false,
                replays: false,
                only: None,
                member: None,
            };
            let (taken, verdicts) = intake.apply(text, None, &caller);
            assert!(!taken, "{permissions:?}");
            refusal(&verdicts)
        });
        assert_eq!(alone, enveloped);
        alone
    };
    let toggle = "api:\n  namespace: lab\n  kind: Toggle\n  version: v1\n  facet: action\nspec:\n";
    for (permissions, why) in [
        (
            &["r"][..],
            "running lab.Toggle.v1.action needs x on it, such as x:lab.Toggle: this caller holds r",
        ),
        (
            &["r:lab", "w:lab"],
            "running lab.Toggle.v1.action needs x on it, such as x:lab.Toggle: this caller holds r:lab, w:lab",
        ),
        (&["w:lab"], "lab has no kind Toggle version v1"),
        (&["x:lab.Other"], "lab has no kind Toggle version v1"),
        (&["r:network"], "no plugin owns the namespace `lab`"),
    ] {
        assert_eq!(told(toggle, permissions), why);
    }
    // Changing config reads it, so whoever may change one of its kinds
    // hears what the others need.
    for (permissions, why) in [
        (
            &["r:network", "w:lab"][..],
            "changing network.Link.v1.configuration needs w on it, such as w:network: this caller holds r:network, w:lab",
        ),
        (
            &["w:network.Route"],
            "changing network.Link.v1.configuration needs w on it, such as w:network: this caller holds w:network.Route",
        ),
        (&["w:lab"], "no plugin owns the namespace `network`"),
    ] {
        assert_eq!(told(LINKS, permissions), why);
    }
}

/// A reference is a read by whoever applies it: one who may change
/// network's config but not read storage can't have a hostname read a
/// disk, and one who may read it can.
#[test]
fn an_expression_reads_only_what_its_applier_may() {
    let hostname = "api:\n  namespace: network\n  kind: Hostname\n  version: v1\n  facet: configuration\nspec:\n  hostname: node-${storage.Disk.v1.state/vda#size}\n";
    let mut client = node("expression-read");
    client
        .claim_described(
            &[Collection::of("storage.Disk.v1.state")],
            "description: a type for the test\n",
        )
        .unwrap();
    client.set_permissions(&["rw:network"]);
    let (committed, verdicts) = client.apply(hostname).unwrap();
    assert!(!committed);
    // To one who can't read it, it's a type the node doesn't have.
    let missing = "network.Hostname.v1.configuration reads storage.Disk.v1.state, which this node doesn't have";
    assert_eq!(verdicts[0].rejection.as_deref(), Some(missing));
    let mut other = node("expression-unclaimed");
    other.set_permissions(&["rw:network", "r:storage"]);
    let (_, verdicts) = other.apply(hostname).unwrap();
    assert_eq!(verdicts[0].rejection.as_deref(), Some(missing));
    let mut client = node("expression-read-allowed");
    client.set_permissions(&["rw:network", "r:storage"]);
    let (_, verdicts) = client.apply(hostname).unwrap();
    assert!(
        verdicts.iter().all(|verdict| !verdict
            .rejection
            .as_deref()
            .unwrap_or("")
            .contains("in an expression")),
        "{verdicts:?}"
    );
}

#[test]
fn a_sensitive_value_is_never_read_into_another_field() {
    let document = parse(
        "api:\n  namespace: network\n  kind: Hostname\n  version: v1\n  facet: configuration\nspec:\n  hostname: ${fixture.Secret.v1.state#token}\n",
    )
    .unwrap()
    .remove(0);
    // Every read gives the mask in its place, and the mask isn't carried.
    let refused = crate::expression::expand_with(
        &document,
        |ty| ty == "fixture.Secret.v1.state",
        &mut |_| Some(Some(crate::schema::MASK.to_owned())),
    )
    .unwrap_err();
    assert!(
        refused.contains("a sensitive value can't be read into another"),
        "{refused}"
    );
}

#[test]
fn a_facet_is_one_side_of_a_kind() {
    let text = "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: reflex\nspec:\n  name: rx-stall\n";
    let document = parse(text).unwrap().remove(0);
    assert_eq!(document.r#type(), "network.Link.v1.reflex");
    assert_eq!(document.id(), "network.Link.v1.reflex/rx-stall");
    // Written and read back the same, by record and by deletion.
    assert_eq!(parse(&document.to_string()).unwrap().remove(0), document);
    let record = crate::Document::from_record(
        "network",
        "network.Link.v1.reflex",
        document.spec_text().as_bytes(),
    )
    .unwrap();
    assert_eq!(record.r#type(), "network.Link.v1.reflex");
    let deletion = crate::Document::deletion("network.Link.v1.reflex/rx-stall").unwrap();
    assert_eq!(deletion.id(), "network.Link.v1.reflex/rx-stall");
    // The store's own suffixes aren't facets.
    for facet in ["state", "schema", "Reflex", "re flex"] {
        let text = format!(
            "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: {facet}\nspec:\n  name: x\n"
        );
        assert!(parse(&text).is_err(), "{facet}");
    }
}

/// A duty: the intents a document of it lets its program ask for.
const DUTY: Shape = Shape::Map(&[
    Field {
        name: "name",
        shape: Shape::Text,
        required: true,
        description: "the duty",
    },
    Field {
        name: "intents",
        shape: Shape::List(&Shape::Text),
        required: false,
        description: "what it may ask for",
    },
]);

/// A document whose kind marks a field `grants` is admitted only when whoever
/// it is held to holds x on each intent it names, a replay isn't checked
/// again, and a delegate acting for it asks for exactly those intents.
#[test]
fn a_document_grants_only_what_its_applier_could_and_its_program_asks_for_that() {
    let path = std::env::temp_dir().join(format!("config-{}-duty.sock", process::id()));
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    let store = Arc::new(Store::new());
    let intake = intake(Arc::clone(&store)).unwrap();
    let served = Arc::clone(&store);
    // The node's declarations say who owns lab: this test's own user.
    let probe = std::env::temp_dir().join(format!("config-{}-me-duty", process::id()));
    fs::write(&probe, b"").unwrap();
    let user = std::os::unix::fs::MetadataExt::uid(&fs::metadata(&probe).unwrap());
    let _ = fs::remove_file(&probe);
    let node = server::Node {
        intake: Some(Arc::clone(&intake)),
        owners: Some([("lab".to_owned(), vec![user])].into_iter().collect()),
        ..server::Node::default()
    };
    thread::spawn(move || server::serve_with(served, listener, node));
    let socket = path.clone();
    thread::spawn(move || {
        static KINDS: [crate::schema::Kind; 1] =
            [
                crate::schema::Kind::new("lab.Duty.v1", "a kind for the test", &DUTY)
                    .granting(&["intents"]),
            ];
        let owner = Owner::new(
            &crate::schema::Namespace::new("lab", "a namespace for the test"),
            &KINDS,
        );
        let mut store = Client::connect(&socket).unwrap();
        owner.claim(&mut store).unwrap();
        loop {
            owner.run(&mut store, |_| Ok(())).unwrap();
            thread::sleep(std::time::Duration::from_millis(5));
        }
    });
    let socket = path.clone();
    thread::spawn(move || {
        let intents = [
            Collection::of("lab.Toggle.v1"),
            Collection::of("lab.Other.v1"),
        ];
        let mut answers = Client::connect(&socket).unwrap();
        let results = ["lab.Toggle.v1.state", "lab.Other.v1.state"];
        for (intent, result) in intents.iter().zip(results) {
            answers
                .claim_request(
                    intent,
                    std::time::Duration::from_secs(60),
                    "description: an intent for the test\n",
                    result,
                )
                .unwrap();
        }
        answers
            .claim_described(
                &[
                    Collection::of("lab.Toggle.v1.state"),
                    Collection::of("lab.Other.v1.state"),
                ],
                "description: a type for the test\n",
            )
            .unwrap();
        let mut watch = Client::connect(&socket).unwrap().watch_all().unwrap();
        while let Ok(event) = watch.next_event() {
            let store::Event::Created(intent) = event else {
                continue;
            };
            let Some(i) = intents
                .iter()
                .position(|item| item == &intent.key.collection())
            else {
                continue;
            };
            let key = Key::new("lab", results[i], &intent.key.id);
            answers
                .create(key, store::Written::sent(b"phase: running\n".to_vec()))
                .unwrap();
        }
    });
    while !store.is_claimed(&Collection::of("lab.Toggle.v1"))
        || !store.is_claimed(&Collection::new("lab", &verdict_type("lab")))
        || store.get(&Key::only("lab.Duty.v1.schema")).is_none()
    {
        thread::sleep(std::time::Duration::from_millis(1));
    }
    assert!(
        String::from_utf8_lossy(&store.get(&Key::only("lab.Duty.v1.schema")).unwrap().spec)
            .contains("    grants: x\n")
    );
    let duty = |intents: &str| {
        format!(
            "api:\n  namespace: lab\n  kind: Duty\n  version: v1\nspec:\n  name: d\n  intents:\n{intents}"
        )
    };
    let toggle = duty("    - lab.Toggle.v1\n");

    // Who may apply config but not run the intent can't grant it.
    let mut applier = Client::connect(&path).unwrap();
    applier.set_permissions(&["w"]);
    let (taken, verdicts) = applier.apply(&toggle).unwrap();
    assert!(!taken);
    assert_eq!(
        refusal(&verdicts),
        "lab.Duty.v1/d: its intents names lab.Toggle.v1, which its applier may not run: that needs x on it"
    );
    // Nor name what isn't an intent the node offers.
    let (taken, verdicts) = Client::connect(&path)
        .unwrap()
        .apply(&duty("    - lab.Nothing.v1\n"))
        .unwrap();
    assert!(!taken);
    assert_eq!(
        refusal(&verdicts),
        "lab.Duty.v1/d: its intents names lab.Nothing.v1, which isn't an intent the node offers"
    );
    // Who holds x on it may.
    applier.set_permissions(&["w", "x:lab.Toggle"]);
    let (taken, verdicts) = applier.apply(&toggle).unwrap();
    assert!(taken, "{verdicts:?}");

    // A replay isn't checked again.
    let replay = server::Caller {
        permissions: Some(vec!["w".to_owned()]),
        requester: "replay".to_owned(),
        user: None,
        signed: None,
        memory: None,
        console: false,
        on_behalf: false,
        replays: true,
        only: None,
        member: None,
    };
    let (taken, verdicts) = intake.apply(&toggle, None, &replay);
    assert!(taken, "{verdicts:?}");

    // A replay flag cannot turn a different setting into an old one.
    let (taken, verdicts) = intake.apply(&duty("    - lab.Other.v1\n"), None, &replay);
    assert!(!taken);
    assert_eq!(
        refusal(&verdicts),
        "a retry can only confirm active settings"
    );

    // Acting for it: what it names, and nothing else.
    let key = Key::of("lab.Duty.v1", "d");
    let mut program = Client::connect(&path).unwrap();
    let ask = |kind: &str| {
        format!("api:\n  namespace: lab\n  kind: {kind}\n  version: v1\nspec:\n  lamp: desk\n")
    };
    let (taken, verdicts) = program
        .apply_for(&ask("Toggle"), &server::OnBehalf::Document(key.clone()))
        .unwrap();
    assert!(taken, "{verdicts:?}");
    let (taken, verdicts) = program
        .apply_for(&ask("Other"), &server::OnBehalf::Document(key))
        .unwrap();
    assert!(!taken);
    assert_eq!(
        refusal(&verdicts),
        "acting for a document, it asks only for the intents that names, not lab.Other.v1"
    );
    fs::remove_file(path).unwrap();
}

#[test]
fn a_document_is_checked_against_its_owners_published_schema() {
    /// A timer: a name and how long it waits.
    const TIMER: Shape = Shape::Map(&[
        Field {
            name: "name",
            shape: Shape::Text,
            required: true,
            description: "the timer",
        },
        Field {
            name: "wait",
            shape: Shape::Check(&crate::duration::DURATION),
            required: true,
            description: "how long it waits",
        },
    ]);
    let published = format!("class: intent\n{}", yaml::render(&schema::render(&TIMER)));
    let (_, published) = yaml::parse(&published).unwrap().pop().unwrap();
    let spec = |rest: &str| {
        parse(&format!(
            "api:\n  namespace: lab\n  kind: Timer\n  version: v1\nspec:\n  name: dark\n{rest}"
        ))
        .unwrap()
        .remove(0)
        .spec
    };
    let check =
        |rest: &str| schema::check_published(&spec(rest), &published, "spec", &schema::FORMATS);
    check("  wait: 1m\n").unwrap();
    assert!(check("  wait: 1m\n  color: red\n").is_err());
    assert!(check("  wait: soon\n").is_err());
}

#[test]
fn a_needed_prerequisite_that_doesnt_hold_refuses_an_install() {
    use crate::prerequisite::{refuses, spec};
    assert!(refuses(
        &spec(false, true, "a TPM", Some("none"), "kernel").text()
    ));
    assert!(!refuses(&spec(true, true, "a TPM", None, "kernel").text()));
    // A warning never refuses.
    assert!(!refuses(
        &spec(false, false, "Secure Boot on", Some("off"), "kernel").text()
    ));
}

#[test]
fn a_permanent_kind_is_only_ever_added_to() {
    let mut client = node_of("permanent", || {
        Owner::new(
            &crate::schema::Namespace::new("network", "a namespace for the test"),
            &[crate::schema::Kind::new(
                "network.Link.v1.configuration",
                "a kind for the test",
                &LINK,
            )],
        )
        .permanent(&["network.Link.v1.configuration"])
    });
    let (committed, verdicts) = client.apply(LINKS).unwrap();
    assert!(committed, "{verdicts:?}");

    // Deleting one is refused...
    let deletion = "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\ndelete: true\nspec:\n  name: lo\n";
    let (committed, verdicts) = client.apply(deletion).unwrap();
    assert!(!committed);
    assert_eq!(
        verdicts[0].rejection.as_deref(),
        Some("network.Link.v1.configuration is permanent: once applied, it can't be taken back")
    );
    // ...and so is changing one, or emptying the namespace.
    let (committed, _) = client
        .apply(&LINKS.replace("10.0.2.99/24", "10.0.2.98/24"))
        .unwrap();
    assert!(!committed);
    let read = client.config(Some("network")).unwrap();
    let (committed, verdicts) = client
        .apply_with_parent("", Some("network"), &read)
        .unwrap();
    assert!(!committed);
    assert!(
        verdicts[0]
            .rejection
            .as_deref()
            .unwrap()
            .contains("is permanent"),
        "{verdicts:?}"
    );
    // The same one again, or another, goes in; and the schema says so.
    let (committed, _) = client.apply(LINKS).unwrap();
    assert!(committed);
    let (committed, _) = client
        .apply(&LINKS.replace("name: eth0", "name: eth1"))
        .unwrap();
    assert!(committed);
    let schema = client
        .get(&Key::only("network.Link.v1.configuration.schema"))
        .unwrap()
        .unwrap();
    assert!(String::from_utf8_lossy(&schema.spec).contains("\npermanent: yes\n"));
}

#[test]
fn a_signed_apply_signs_its_parent_with_its_documents() {
    // The parent is the config's SHA-256, and what's signed names it first.
    let parent = store::parent("");
    assert_eq!(
        parent,
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        store::signed(Some(&parent), Some("network"), "documents"),
        format!("parent network {parent}\ndocuments")
    );
    assert_eq!(
        store::signed(Some(&parent), None, "documents"),
        format!("parent * {parent}\ndocuments")
    );
    // Without one, as revocations alone go, the documents as they are.
    assert_eq!(store::signed(None, None, "documents"), "documents");
}

/// The stress test's M2: the kept applies, replayed at boot, must give the
/// config they gave when applied. Applied: lo, then eth0, then lo again;
/// the last covers the first, which goes, so the replay starts with eth0
/// alone, which the rule refuses, and the boot loses it.
#[test]
fn the_kept_applies_replay_to_the_config_they_made() {
    let lo = LINKS.split("---").nth(1).unwrap().trim_start().to_owned();
    let lo = lo
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let eth0 = LINKS.split("---").next().unwrap().to_owned();
    let mut kept = Vec::new();
    let mut client = node("replayed-before");
    for (n, text) in [lo.clone(), eth0, lo.replace("up: true", "up: false")]
        .into_iter()
        .enumerate()
    {
        let (committed, verdicts) = client.apply(&text).unwrap();
        assert!(committed, "apply {n}: {verdicts:?}");
        crate::saved::supersede(
            &mut kept,
            crate::saved::Apply {
                documents: text,
                namespace: None,
                parent: None,
                signature: None,
                certificate: None,
                envelope: None,
            },
        );
    }
    let config = client.config(None).unwrap();

    // Booted again: the kept applies, in order, on a node with nothing.
    let mut booted = node("replayed-after");
    let kept: Vec<store::client::Kept> = kept
        .into_iter()
        .map(|apply| store::client::Kept {
            documents: apply.documents,
            ..Default::default()
        })
        .collect();
    let (restored, verdicts) = booted.restore_config(&kept).unwrap();
    assert!(restored, "{verdicts:?}");
    assert_eq!(booted.config(None).unwrap(), config, "{verdicts:?}");
}

/// The stress test's M3: config that wouldn't fit in the kept slot is
/// refused before it commits, not lost after, as config says how full the
/// slot is.
#[test]
fn config_that_wouldnt_survive_a_reboot_is_refused_before_it_commits() {
    let mut client = node("unkept");
    // As config publishes it: nearly full.
    let saved = Collection::of(crate::SAVED);
    client
        .claim_described(&[saved], "description: a type for the test\n")
        .unwrap();
    client
        .create(
            Key::only(crate::SAVED),
            store::Written::sent(
                b"kept-bytes: 1048500\nslot-bytes: 1048576\nsource: kernel\n".to_vec(),
            ),
        )
        .unwrap();
    let (committed, verdicts) = client.apply(LINKS).unwrap();
    assert!(!committed);
    let why = verdicts[0].rejection.as_deref().unwrap();
    assert!(
        why.starts_with("the kept config would no longer fit"),
        "{why}"
    );
    assert_eq!(client.config(None).unwrap(), "");
    // An intent isn't kept: it isn't held to the slot.
}

/// An envelope's header for `content`, serial `serial` after `parent`.
fn header(serial: u64, parent: Option<&envelope::Header>, content: &str) -> envelope::Header {
    envelope::Header {
        name: "links".to_owned(),
        serial,
        parents: parent.map(envelope::Header::digest).into_iter().collect(),
        members: None,
        except: Vec::new(),
        content: envelope::Digest::of(content.as_bytes()),
        waves: None,
        soak: "10m".to_owned(),
        signer: "ops".to_owned(),
    }
}

/// `header` and its content, as a client sends them.
fn send(
    client: &mut Client,
    header: &envelope::Header,
    content: &str,
) -> (bool, Vec<store::Verdict>) {
    client
        .apply_envelope(&header.encode(), content, b"signature", "certificate")
        .unwrap()
}

fn refusal(verdicts: &[store::Verdict]) -> String {
    verdicts
        .iter()
        .filter_map(|v| v.rejection.clone())
        .collect::<Vec<_>>()
        .join("; ")
}

/// An envelope applies through the owners, holds its records (R5, R6),
/// moves only to a serial after its head (R3), and a serial that leaves a
/// document out deletes it (R10).
#[test]
fn an_envelope_holds_its_records_and_moves_by_serial() {
    let mut client = node("envelope");
    let lo = LINKS.split("---").nth(1).unwrap().to_owned();
    let one = header(1, None, LINKS);
    let (taken, verdicts) = send(&mut client, &one, LINKS);
    assert!(taken, "{verdicts:?}");
    assert!(client.config(None).unwrap().contains("name: eth0"));
    let head = client
        .get(&Key::of(crate::intake::ENVELOPE, "links"))
        .unwrap()
        .expect("its head is published");
    let head = String::from_utf8(head.spec).unwrap();
    assert!(
        head.contains("serial: 1\n")
            && head.contains("record:\n  - network.Link.v1.configuration/eth0\n"),
        "{head}"
    );

    // A local apply can't change what it holds; the same spec changes nothing.
    let (taken, verdicts) = client.apply(&lo.replace("up: true", "up: false")).unwrap();
    assert!(!taken);
    assert_eq!(
        refusal(&verdicts),
        "network.Link.v1.configuration/lo is held by envelope links: it changes through a new serial of the envelope"
    );

    // The same serial again, or content that isn't what it names.
    let (taken, verdicts) = send(&mut client, &one, LINKS);
    assert!(!taken);
    assert_eq!(
        refusal(&verdicts),
        "envelope links is at serial 1 here: serial 1 doesn't follow it"
    );
    let (taken, verdicts) = send(&mut client, &header(2, Some(&one), LINKS), &lo);
    assert!(!taken);
    assert!(
        refusal(&verdicts).contains("what came isn't it"),
        "{verdicts:?}"
    );

    // Serial 2 leaves eth0 out: it goes.
    let two = header(2, Some(&one), &lo);
    let (taken, verdicts) = send(&mut client, &two, &lo);
    assert!(taken, "{verdicts:?}");
    let config = client.config(None).unwrap();
    assert!(
        !config.contains("name: eth0") && config.contains("name: lo"),
        "{config}"
    );
}

/// R20: the kept applies, replayed at boot, give the records and the
/// heads the node had, and the envelope still holds them.
#[test]
fn an_envelope_comes_back_after_a_reboot() {
    let mut client = node("envelope-before");
    let lo = LINKS.split("---").nth(1).unwrap().to_owned();
    let one = header(1, None, LINKS);
    assert!(send(&mut client, &one, LINKS).0);
    let two = header(2, Some(&one), &lo);
    assert!(send(&mut client, &two, &lo).0);
    let mut kept = Vec::new();
    let mut applied = client.list(&Collection::of(crate::APPLIED)).unwrap();
    applied.sort_by_key(|r| r.key.id.parse::<u64>().unwrap());
    for record in applied {
        let apply =
            crate::saved::Apply::from_applied(&String::from_utf8(record.spec).unwrap()).unwrap();
        crate::saved::supersede(&mut kept, apply);
    }
    // Serial 2 replaced serial 1 in the slots.
    assert_eq!(kept.len(), 1);
    let config = client.config(None).unwrap();

    let mut booted = node("envelope-after");
    let kept: Vec<store::client::Kept> = kept
        .into_iter()
        .map(|apply| store::client::Kept {
            documents: apply.documents,
            signature: apply.signature,
            certificate: apply.certificate,
            envelope: apply.envelope,
            ..Default::default()
        })
        .collect();
    let (restored, verdicts) = booted.restore_config(&kept).unwrap();
    assert!(restored, "{verdicts:?}");
    assert_eq!(booted.config(None).unwrap(), config, "{verdicts:?}");
    let (taken, _) = booted.apply(&lo.replace("up: true", "up: false")).unwrap();
    assert!(!taken, "the envelope holds lo after the reboot");
    let (taken, verdicts) = send(&mut booted, &header(3, Some(&two), LINKS), LINKS);
    assert!(taken, "{verdicts:?}");
}

/// A head put back at boot, before the cluster says the node's name, as
/// config's load does, still soaks and turns ready once the name is
/// known: a node that rebooted in its wave, such as for an upgrade, gives
/// the members after it their proof.
#[test]
fn an_envelope_put_back_before_the_node_knows_its_name_still_turns_ready() {
    let mut client = node("unnamed-before");
    named(&mut client, "node-a");
    // Signed for the members it names, as an upgrade's is.
    let one = envelope::Header {
        soak: "1s".to_owned(),
        members: Some(vec!["node-a".to_owned()]),
        ..header(1, None, LINKS)
    };
    assert!(send(&mut client, &one, LINKS).0);
    let kept = kept_by(&mut client);

    let mut booted = node("unnamed-after");
    let (restored, verdicts) = booted.restore_config(&kept).unwrap();
    assert!(restored, "{verdicts:?}");
    let get = |client: &mut Client| {
        client
            .get(&Key::of(crate::intake::ENVELOPE, "links"))
            .unwrap()
            .map(|r| String::from_utf8(r.spec).unwrap())
            .unwrap_or_default()
    };
    booted.claim(&[Collection::in_namespace("node")]).unwrap();
    booted
        .describe("node", "the node", &[("ready", "the node is ready")])
        .unwrap();
    booted.set_condition("node", "ready", true, "").unwrap();
    named(&mut booted, "node-a");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !get(&mut booted).contains("phase: ready\n") {
        assert!(std::time::Instant::now() < deadline, "{}", get(&mut booted));
        thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// R7: an envelope adopts a record the node holds at the same spec, and is
/// refused whole, naming it, when the node's differs.
#[test]
fn an_envelope_adopts_what_the_node_holds_alike_and_is_refused_otherwise() {
    let lo = LINKS.split("---").nth(1).unwrap().to_owned();
    let mut alike = node("adopts-alike");
    assert!(alike.apply(LINKS).unwrap().0);
    let (taken, verdicts) = send(&mut alike, &header(1, None, LINKS), LINKS);
    assert!(taken, "{verdicts:?}");
    let (taken, _) = alike.apply(&lo.replace("up: true", "up: false")).unwrap();
    assert!(!taken, "the envelope holds lo now");

    let mut differs = node("adopts-differs");
    assert!(
        differs
            .apply(&LINKS.replace("10.0.2.99/24", "10.0.2.98/24"))
            .unwrap()
            .0
    );
    let (taken, verdicts) = send(&mut differs, &header(1, None, LINKS), LINKS);
    assert!(!taken);
    assert_eq!(
        refusal(&verdicts),
        "envelope links is refused: network.Link.v1.configuration/eth0 is held by the node with another spec"
    );
}

/// A node that knows itself as `name`, as the cluster's members program
/// says (`cluster.Self.v1.state`).
fn named(client: &mut Client, name: &str) {
    let collection = Collection::of("cluster.Self.v1.state");
    client
        .claim_described(&[collection], "description: a type for the test\n")
        .unwrap();
    client
        .create(
            Key::only("cluster.Self.v1.state"),
            store::Written::sent(format!("key: 00\nname: {name}\nsource: kernel\n").into_bytes()),
        )
        .unwrap();
}

/// R4, R9, R10: a node in the signed list applies the content; excepted,
/// it keeps the values as its own, which a local apply may change and the
/// envelope then can't take back; outside the list it keeps the header
/// alone.
#[test]
fn an_envelope_applies_where_its_list_names_the_node() {
    let lo = LINKS.split("---").nth(1).unwrap().to_owned();
    let listed = |serial, parent: Option<&envelope::Header>, content: &str, except: &[&str]| {
        envelope::Header {
            members: Some(vec!["jetson".to_owned(), "spark".to_owned()]),
            except: except.iter().map(|m| (*m).to_owned()).collect(),
            ..header(serial, parent, content)
        }
    };

    // Nobody: a list it can't find itself in is refused, not taken as "not me".
    let mut unnamed = node("list-unnamed");
    let (taken, verdicts) = send(&mut unnamed, &listed(1, None, LINKS, &[]), LINKS);
    assert!(!taken);
    assert!(
        refusal(&verdicts).contains("doesn't know its own name yet"),
        "{verdicts:?}"
    );

    let mut jetson = node("list-jetson");
    named(&mut jetson, "jetson");
    let one = listed(1, None, LINKS, &[]);
    assert!(send(&mut jetson, &one, LINKS).0);
    assert!(jetson.config(None).unwrap().contains("name: eth0"));
    // Excepted: the values stay, now the node's own.
    let two = listed(2, Some(&one), LINKS, &["jetson"]);
    let (taken, verdicts) = send(&mut jetson, &two, LINKS);
    assert!(taken, "{verdicts:?}");
    assert!(jetson.config(None).unwrap().contains("name: eth0"));
    let changed = lo.replace("up: true", "up: false");
    let (taken, verdicts) = jetson.apply(&changed).unwrap();
    assert!(taken, "released, lo is the node's: {verdicts:?}");
    // Changed since, the envelope can't take it back.
    let three = listed(3, Some(&two), LINKS, &[]);
    let (taken, verdicts) = send(&mut jetson, &three, LINKS);
    assert!(!taken, "{verdicts:?}");
    assert!(
        refusal(&verdicts)
            .contains("network.Link.v1.configuration/lo is held by the node with another spec"),
        "{verdicts:?}"
    );

    // Outside the list: the header alone, nothing of the content kept.
    let mut other = node("list-other");
    named(&mut other, "orin");
    let (taken, verdicts) = send(&mut other, &one, LINKS);
    assert!(taken, "{verdicts:?}");
    assert_eq!(other.config(None).unwrap(), "");
    let applied = other.list(&Collection::of(crate::APPLIED)).unwrap();
    let kept = String::from_utf8(applied[0].spec.clone()).unwrap();
    assert!(!kept.contains("eth0"), "{kept}");
}

/// A node that missed a serial walks the headers it keeps: serial 2's
/// header alone, then serial 3 with its content, from serial 1.
#[test]
fn a_node_that_was_away_walks_the_kept_headers() {
    let lo = LINKS.split("---").nth(1).unwrap().to_owned();
    let mut client = node("walks");
    let one = header(1, None, LINKS);
    assert!(send(&mut client, &one, LINKS).0);
    let two = header(2, Some(&one), &lo);
    let three = header(
        3,
        Some(&two),
        LINKS.replace("10.0.2.99", "10.0.2.97").as_str(),
    );
    // Serial 3 alone doesn't follow serial 1.
    let content = LINKS.replace("10.0.2.99", "10.0.2.97");
    let (taken, verdicts) = send(&mut client, &three, &content);
    assert!(!taken);
    assert!(
        refusal(&verdicts).contains("doesn't follow"),
        "{verdicts:?}"
    );
    // Serial 2's header alone is kept, its content not here.
    let (taken, verdicts) = send(&mut client, &two, "");
    assert!(!taken);
    assert!(
        refusal(&verdicts).contains("serial 2 is kept, waiting for its content"),
        "{verdicts:?}"
    );
    // Now serial 3 follows, through 2.
    let (taken, verdicts) = send(&mut client, &three, &content);
    assert!(taken, "{verdicts:?}");
    assert!(client.config(None).unwrap().contains("10.0.2.97"));
}

/// What a member forwards: each header kept, with its signature and
/// signer, and the content of each head, where it applied; and the head
/// says its phase.
#[test]
fn an_envelope_publishes_what_a_member_forwards() {
    let lo = LINKS.split("---").nth(1).unwrap().to_owned();
    let mut client = node("forwards");
    let one = header(1, None, LINKS);
    assert!(send(&mut client, &one, LINKS).0);
    let get = |client: &mut Client, r#type: &str, id: &str| {
        client
            .get(&Key::new("config", r#type, id))
            .unwrap()
            .map(|r| String::from_utf8(r.spec).unwrap())
    };
    let kept = get(
        &mut client,
        crate::intake::HEADER,
        &one.digest().to_string(),
    )
    .unwrap();
    assert!(
        kept.starts_with("header: |\n  envelope links\n  serial 1\n"),
        "{kept}"
    );
    assert!(
        kept.contains("signature: 7369676e6174757265\nsigner: certificate\n"),
        "{kept}"
    );
    let held = get(
        &mut client,
        crate::intake::CONTENT,
        &one.content.to_string(),
    )
    .unwrap();
    assert!(held.contains("    name: eth0\n"), "{held}");
    let head = get(&mut client, crate::intake::ENVELOPE, "links").unwrap();
    assert!(head.contains("phase: soaking\n"), "{head}");
    // Serial 2's content replaces serial 1's; both headers stay, the chain.
    let two = header(2, Some(&one), &lo);
    assert!(send(&mut client, &two, &lo).0);
    assert!(
        get(
            &mut client,
            crate::intake::CONTENT,
            &one.content.to_string()
        )
        .is_none()
    );
    assert!(
        get(
            &mut client,
            crate::intake::CONTENT,
            &two.content.to_string()
        )
        .is_some()
    );
    assert!(
        get(
            &mut client,
            crate::intake::HEADER,
            &one.digest().to_string()
        )
        .is_some()
    );
}

/// An apply of config based on a proposal its proposer marked declined is
/// refused, naming it; the same proposal not declined passes that check,
/// and an intent based on the declined one, such as the decline itself,
/// passes too.
#[test]
fn config_based_on_a_declined_proposal_is_refused() {
    let store = Arc::new(Store::new());
    let intake =
        crate::intake::intake_within(Arc::clone(&store), std::time::Duration::from_millis(200))
            .unwrap();
    let writer = store.writer();
    let reports = Collection::of("lab.Report.v1.state");
    store
        .claim_described(
            writer,
            std::slice::from_ref(&reports),
            "description: a report\nhistory: proposal\n",
        )
        .unwrap();
    store
        .persist(writer, std::slice::from_ref(&reports))
        .unwrap();
    for (id, spec) in [
        ("open", "reason: a typo\n"),
        ("declined", "reason: a typo\ndeclined: yes\n"),
    ] {
        store
            .create(
                writer,
                Key::of("lab.Report.v1.state", id),
                store::door::read(store::Read::of(spec.as_bytes())),
            )
            .unwrap();
    }
    let declines = Collection::of("lab.Decline.v1");
    store
        .claim_intent(
            writer,
            std::slice::from_ref(&declines),
            Some(std::time::Duration::from_secs(60)),
            "description: says no to a proposal\nresult: lab.Decline.v1.result\nfields:\n  - name: proposal\n    type: text\n    description: the proposal, by its address\n",
        )
        .unwrap();
    store
        .claim_unmarked_described(
            writer,
            &[Collection::of("lab.Decline.v1.result")],
            "description: the answer to a decline\n",
        )
        .unwrap();
    let based_on = |address: &str| server::Caller {
        permissions: None,
        requester: "admin".to_owned(),
        user: None,
        signed: None,
        memory: Some(address.to_owned()),
        console: false,
        on_behalf: false,
        replays: false,
        only: None,
        member: None,
    };
    let declined = "lab.Report.v1.state/declined";
    let (taken, verdicts) = intake.apply(LINKS, None, &based_on(declined));
    assert!(!taken);
    assert_eq!(
        refusal(&verdicts),
        "based-on names a declined proposal: lab.Report.v1.state/declined"
    );
    let (_, verdicts) = intake.apply(LINKS, None, &based_on("lab.Report.v1.state/open"));
    assert!(!refusal(&verdicts).contains("declined"), "{verdicts:?}");
    let decline = format!(
        "api:\n  namespace: lab\n  kind: Decline\n  version: v1\nspec:\n  proposal: {declined}\n"
    );
    let (_, verdicts) = intake.apply(&decline, None, &based_on(declined));
    assert!(
        !refusal(&verdicts).contains("declined proposal"),
        "{verdicts:?}"
    );
}

/// A member carries an envelope only as its Member document lets it.
#[test]
fn a_member_carries_an_envelope_only_when_let() {
    let store = Arc::new(Store::new());
    let intake = intake(Arc::clone(&store)).unwrap();
    let one = header(1, None, LINKS);
    let caller = |permissions: &[&str]| server::Caller {
        permissions: Some(permissions.iter().map(|p| (*p).to_owned()).collect()),
        requester: "member spark".to_owned(),
        user: None,
        signed: Some(server::Signed {
            signature: b"signature".to_vec(),
            signer: "certificate".to_owned(),
            envelope: Some(one.encode()),
        }),
        memory: None,
        console: false,
        on_behalf: false,
        replays: false,
        only: None,
        member: Some("spark".to_owned()),
    };
    let (taken, verdicts) = intake.apply(LINKS, None, &caller(&["r:inference.File"]));
    assert!(!taken);
    assert_eq!(
        refusal(&verdicts),
        "carrying envelope links needs x:config.Envelope in this member's Member document"
    );
    // Let, it needs no w of its own: the signer's permissions authorize the
    // documents. With no owner here, the network's documents go unjudged.
    let (_, verdicts) = intake.apply(LINKS, None, &caller(&["x:config.Envelope"]));
    assert!(
        !refusal(&verdicts).contains("x:config.Envelope"),
        "{verdicts:?}"
    );
    assert!(!refusal(&verdicts).contains("needs w"), "{verdicts:?}");
}

/// R12 to R15: a member waits for every member ahead of it in the order
/// to be proven, applies, soaks by its own clock while the node is ready,
/// and is then ready itself.
#[test]
fn an_envelope_waits_for_its_wave_then_soaks() {
    let members: Vec<String> = ["jetson", "spark"].map(str::to_owned).into();
    let content = envelope::Digest::of(LINKS.as_bytes());
    let order = envelope::order(content, &members);
    let (ahead, me) = (order[0].clone(), order[1].clone());
    let one = envelope::Header {
        members: Some(members),
        waves: Some(1),
        soak: "1s".to_owned(),
        ..header(1, None, LINKS)
    };
    let mut client = node("waves");
    named(&mut client, &me);
    let get = |client: &mut Client| {
        client
            .get(&Key::of(crate::intake::ENVELOPE, "links"))
            .unwrap()
            .map(|r| String::from_utf8(r.spec).unwrap())
            .unwrap_or_default()
    };
    let wait_for = |client: &mut Client, phase: &str| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let head = get(client);
            if head.contains(&format!("phase: {phase}\n")) {
                return head;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "never {phase}: {head}"
            );
            thread::sleep(std::time::Duration::from_millis(100));
        }
    };
    let (taken, verdicts) = send(&mut client, &one, LINKS);
    assert!(!taken);
    assert_eq!(
        refusal(&verdicts),
        format!("envelope links serial 1 is kept, waiting for its wave: ahead of it, {ahead}")
    );
    let head = wait_for(&mut client, "waiting");
    assert!(head.contains("target-serial: 1\n"), "{head}");
    // Its content is there for the courier to hand on to the member ahead.
    let held = client
        .get(&Key::of(crate::intake::CONTENT, &content.to_string()))
        .unwrap();
    assert!(held.is_some(), "a waiting serial's content is published");
    assert_eq!(client.config(None).unwrap(), "");

    // The member ahead is proven: this one applies, and soaks.
    client
        .claim_described(
            &[Collection::of("cluster.Result.v1.state")],
            "description: a type for the test\n",
        )
        .unwrap();
    client
        .create(
            Key::of("cluster.Result.v1.state", &format!("{ahead}.links")),
            store::Written::sent(format!("member: {ahead}\nenvelope: links\nserial: 1\ncontent: {content}\nphase: ready\nsource: cluster.Member.v1.configuration/{ahead}\n").into_bytes()),
        )
        .unwrap();
    wait_for(&mut client, "soaking");
    assert!(client.config(None).unwrap().contains("name: eth0"));
    // Soaked while the node is ready, by its own clock.
    client.claim(&[Collection::in_namespace("node")]).unwrap();
    client
        .describe("node", "the node", &[("ready", "the node is ready")])
        .unwrap();
    client.set_condition("node", "ready", true, "").unwrap();
    wait_for(&mut client, "ready");
}

/// R10, T10: a node that skips the serial that dropped a document still
/// deletes it, since it prunes against the records it holds; and a serial
/// listing no member withdraws the envelope from every node.
#[test]
fn removals_follow_the_records_the_node_holds() {
    let lo = LINKS.split("---").nth(1).unwrap().to_owned();
    let mut client = node("removals");
    named(&mut client, "jetson");
    let one = header(1, None, LINKS);
    assert!(send(&mut client, &one, LINKS).0);
    // Serial 2 dropped eth0, and this node never got its content.
    let two = header(2, Some(&one), &lo);
    let (taken, _) = send(&mut client, &two, "");
    assert!(!taken, "serial 2's header alone is kept");
    let changed = lo.replace("up: true", "up: true\n  addresses:\n    - 127.0.0.2/8");
    let three = header(3, Some(&two), &changed);
    let (taken, verdicts) = send(&mut client, &three, &changed);
    assert!(taken, "{verdicts:?}");
    let config = client.config(None).unwrap();
    assert!(
        !config.contains("name: eth0") && config.contains("127.0.0.2/8"),
        "{config}"
    );

    // Withdrawn: listed to no one, its records go, under the owners'
    // rules: here the network needs lo, so it's refused and lo stays, and
    // the node says so.
    let none = envelope::Header {
        members: Some(Vec::new()),
        ..header(4, Some(&three), &changed)
    };
    let (taken, verdicts) = send(&mut client, &none, "");
    assert!(!taken);
    assert_eq!(
        refusal(&verdicts),
        "network requires looped: a Link names lo"
    );
    assert!(client.config(None).unwrap().contains("name: lo"));
    let head = client
        .get(&Key::of(crate::intake::ENVELOPE, "links"))
        .unwrap()
        .map(|r| String::from_utf8(r.spec).unwrap())
        .unwrap();
    assert!(
        head.contains("phase: failed\nwhy: \"network: network requires looped")
            && head.contains("target-serial: 4\n"),
        "{head}"
    );
}

/// Decision 26, T12: a whole-namespace edit leaves an envelope's records
/// alone: deleting what it leaves out passes them over, emptying the
/// namespace deletes only the node's own, and an apply that would only
/// delete an envelope's record is refused.
#[test]
fn whole_namespace_edits_leave_an_envelopes_records_alone() {
    let lo = LINKS.split("---").nth(1).unwrap().to_owned();
    let eth0 = LINKS.split("---").next().unwrap().to_owned();
    let mut client = node("whole-namespace");
    let one = header(1, None, &lo);
    let (taken, verdicts) = send(&mut client, &one, &lo);
    assert!(taken, "{verdicts:?}");
    assert!(client.apply(&eth0).unwrap().0);

    // `--replace` with eth0 alone: lo's deletion is left alone.
    let replaced = format!(
        "{eth0}---\n{}",
        Document::deletion("network.Link.v1.configuration/lo").unwrap()
    );
    let (taken, verdicts) = client.apply(&replaced).unwrap();
    assert!(taken, "{verdicts:?}");
    assert!(client.config(None).unwrap().contains("name: lo"));

    // Deleting only lo is refused, naming the envelope.
    let (taken, verdicts) = client
        .apply(
            &Document::deletion("network.Link.v1.configuration/lo")
                .unwrap()
                .to_string(),
        )
        .unwrap();
    assert!(!taken);
    assert_eq!(
        refusal(&verdicts),
        "network.Link.v1.configuration/lo is held by envelope links: it changes through a new serial of the envelope"
    );

    // Emptying network: eth0 goes, lo stays.
    let config = client.config(Some("network")).unwrap();
    let (taken, verdicts) = client
        .apply_with_parent("", Some("network"), &config)
        .unwrap();
    assert!(taken, "{verdicts:?}");
    let config = client.config(None).unwrap();
    assert!(
        !config.contains("name: eth0") && config.contains("name: lo"),
        "{config}"
    );
}

/// R17, I6, T11: an envelope may carry one intent, which runs once its
/// apply is recorded, at most once for its content: a new serial of the
/// same content doesn't run it again, nor does the replay at boot.
#[test]
fn an_envelopes_intent_runs_once() {
    const REBOOT: &str =
        "api:\n  namespace: node\n  kind: Reboot\n  version: v1\n  facet: action\n";
    let mut client = node("intent");
    // The node plugin's part: it takes reboots, and answers each.
    let socket = std::env::temp_dir().join(format!("config-{}-intent.sock", process::id()));
    thread::spawn(move || {
        let mut owner = Client::connect(&socket).unwrap();
        owner
            .claim_request(
                &Collection::of("node.Reboot.v1.action"),
                std::time::Duration::from_secs(3600),
                "description: an intent for the test\n",
                "node.Reboot.v1.result",
            )
            .unwrap();
        owner
            .claim_described(
                &[Collection::of("node.Reboot.v1.result")],
                "description: a type for the test\n",
            )
            .unwrap();
        loop {
            for asked in owner
                .list(&Collection::of("node.Reboot.v1.action"))
                .unwrap()
            {
                let answer = Key::of("node.Reboot.v1.result", &asked.key.id);
                if owner.get(&answer).unwrap().is_none() {
                    owner
                        .create(answer, store::Written::sent(b"phase: done\n".to_vec()))
                        .unwrap();
                }
            }
            thread::sleep(std::time::Duration::from_millis(5));
        }
    });
    let reboots = |client: &mut Client| {
        client
            .list(&Collection::of("node.Reboot.v1.action"))
            .unwrap()
            .len()
    };
    // The owner has claimed reboots.
    while !client
        .list(&Collection::of("node.Reboot.v1.action.schema"))
        .is_ok_and(|schemas| !schemas.is_empty())
    {
        thread::sleep(std::time::Duration::from_millis(5));
    }

    let one = header(1, None, REBOOT);
    let (taken, verdicts) = send(&mut client, &one, REBOOT);
    assert!(taken, "{verdicts:?}");
    assert_eq!(reboots(&mut client), 1);
    // A new serial of the same content: it ran for that content already.
    let two = header(2, Some(&one), REBOOT);
    assert!(send(&mut client, &two, REBOOT).0);
    assert_eq!(reboots(&mut client), 1);
    // Mixed with config, refused.
    let mixed = format!("{REBOOT}---\n{LINKS}");
    let (taken, verdicts) = send(&mut client, &header(3, Some(&two), &mixed), &mixed);
    assert!(!taken);
    assert!(
        refusal(&verdicts).contains("config documents or exactly one intent"),
        "{verdicts:?}"
    );
}

/// An intent that reboots the node, such as an upgrade, waits for its
/// apply to be saved before it runs; the envelope soaks only once its
/// owner answers done, and fails when it answers failed.
#[test]
fn an_envelopes_intent_waits_to_be_saved_and_follows_its_answer() {
    const UPGRADE: &str =
        "api:\n  namespace: boot\n  kind: Upgrade\n  version: v1\n  facet: action\n";
    let mut client = node("intent-answer");
    let socket = std::env::temp_dir().join(format!("config-{}-intent-answer.sock", process::id()));
    // What the owner answers next, and whether the config program has
    // saved: a test's stand-ins for the boot plugin and config.
    let answer = Arc::new(std::sync::Mutex::new("phase: running\n".to_owned()));
    let said = Arc::clone(&answer);
    thread::spawn(move || {
        let mut owner = Client::connect(&socket).unwrap();
        owner
            .claim_request(
                &Collection::of("boot.Upgrade.v1.action"),
                std::time::Duration::from_secs(3600),
                "description: an intent for the test\n",
                "boot.Upgrade.v1.result",
            )
            .unwrap();
        owner
            .claim_described(
                &[Collection::of("boot.Upgrade.v1.result")],
                "description: a type for the test\n",
            )
            .unwrap();
        loop {
            for asked in owner
                .list(&Collection::of("boot.Upgrade.v1.action"))
                .unwrap()
            {
                let key = Key::of("boot.Upgrade.v1.result", &asked.key.id);
                // Every answer carries the ask's requester, to find it by.
                let spec = String::from_utf8(asked.spec).unwrap();
                let requester = spec
                    .lines()
                    .find_map(|line| line.trim().strip_prefix("requester: "))
                    .unwrap_or_default()
                    .to_owned();
                let requester = crate::yaml::render(&crate::yaml::Value::Map(vec![(
                    "requester".to_owned(),
                    crate::yaml::Value::Scalar(requester),
                )]));
                let now = format!("{}{requester}", said.lock().unwrap()).into_bytes();
                match owner.get(&key).unwrap() {
                    None => drop(owner.create(key, store::Written::sent(now))),
                    Some(old) if old.spec != now => {
                        drop(owner.update(&key, old.version, store::Written::sent(now)))
                    }
                    Some(_) => {}
                }
            }
            thread::sleep(std::time::Duration::from_millis(5));
        }
    });
    while !client
        .list(&Collection::of("boot.Upgrade.v1.action.schema"))
        .is_ok_and(|schemas| !schemas.is_empty())
    {
        thread::sleep(std::time::Duration::from_millis(5));
    }
    // The config program keeps config here: generation 1, saved again a
    // moment after the apply.
    let saved = Key::only("config.Saved.v1.state");
    client
        .claim_described(
            &[Collection::of("config.Saved.v1.state")],
            "description: a type for the test\n",
        )
        .unwrap();
    client
        .create(
            saved.clone(),
            store::Written::sent(b"generation: 1\n".to_vec()),
        )
        .unwrap();
    let socket = std::env::temp_dir().join(format!("config-{}-intent-answer.sock", process::id()));
    let upgrades = |client: &mut Client| {
        client
            .list(&Collection::of("boot.Upgrade.v1.action"))
            .unwrap()
            .len()
    };
    let one = envelope::Header {
        soak: "1s".to_owned(),
        ..header(1, None, UPGRADE)
    };
    let sender = thread::spawn({
        let one = one.clone();
        let socket = socket.clone();
        move || {
            let mut sender = Client::connect(&socket).unwrap();
            send(&mut sender, &one, UPGRADE)
        }
    });
    // Not run while unsaved.
    thread::sleep(std::time::Duration::from_millis(200));
    assert_eq!(
        upgrades(&mut client),
        0,
        "it waits for its apply to be saved"
    );
    let record = client.get(&saved).unwrap().unwrap();
    client
        .update(
            &saved,
            record.version,
            store::Written::sent(b"generation: 2\n".to_vec()),
        )
        .unwrap();
    let (taken, verdicts) = sender.join().unwrap();
    assert!(taken, "{verdicts:?}");
    assert_eq!(upgrades(&mut client), 1);

    let get = |client: &mut Client| {
        client
            .get(&Key::of(crate::intake::ENVELOPE, "links"))
            .unwrap()
            .map(|r| String::from_utf8(r.spec).unwrap())
            .unwrap_or_default()
    };
    // Running: the soak doesn't start, though the node is ready.
    client.claim(&[Collection::in_namespace("node")]).unwrap();
    client
        .describe("node", "the node", &[("ready", "the node is ready")])
        .unwrap();
    client.set_condition("node", "ready", true, "").unwrap();
    thread::sleep(std::time::Duration::from_millis(2500));
    assert!(get(&mut client).contains("phase: soaking\n"));
    // Done: it soaks, then it's ready.
    *answer.lock().unwrap() = "phase: done\n".to_owned();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !get(&mut client).contains("phase: ready\n") {
        assert!(std::time::Instant::now() < deadline, "{}", get(&mut client));
        thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// What `client`'s node keeps in its saved slots, as config's load puts it
/// back at boot.
fn kept_by(client: &mut Client) -> Vec<store::client::Kept> {
    let mut kept = Vec::new();
    let mut applied = client.list(&Collection::of(crate::APPLIED)).unwrap();
    applied.sort_by_key(|r| r.key.id.parse::<u64>().unwrap());
    for record in applied {
        if let Some(apply) =
            crate::saved::Apply::from_applied(&String::from_utf8(record.spec).unwrap())
        {
            crate::saved::supersede(&mut kept, apply);
        }
    }
    kept.into_iter()
        .map(|apply| store::client::Kept {
            documents: apply.documents,
            namespace: apply.namespace,
            parent: apply.parent,
            signature: apply.signature,
            certificate: apply.certificate,
            envelope: apply.envelope,
        })
        .collect()
}

/// At boot the node doesn't know its member name yet: an envelope listing
/// it comes back from what the slot kept, records and all, and one that
/// excepted it comes back held until the node learns its name, then
/// released, its values the node's own.
#[test]
fn a_restore_follows_what_was_kept_not_the_name() {
    let lo = LINKS.split("---").nth(1).unwrap().to_owned();
    let listed = |serial, parent: Option<&envelope::Header>, except: &[&str]| envelope::Header {
        members: Some(vec!["jetson".to_owned()]),
        except: except.iter().map(|m| (*m).to_owned()).collect(),
        ..header(serial, parent, LINKS)
    };
    let mut before = node("restore-named-before");
    named(&mut before, "jetson");
    let one = listed(1, None, &[]);
    assert!(send(&mut before, &one, LINKS).0);
    let config = before.config(None).unwrap();

    // Listed: back with its records, though the node has no name yet.
    let mut booted = node("restore-named-listed");
    let (restored, verdicts) = booted.restore_config(&kept_by(&mut before)).unwrap();
    assert!(restored, "{verdicts:?}");
    assert_eq!(booted.config(None).unwrap(), config);
    let (taken, _) = booted.apply(&lo.replace("up: true", "up: false")).unwrap();
    assert!(!taken, "the envelope holds lo after the reboot");

    // Excepted: the values survive the reboot, and are the node's once it
    // knows its name.
    let two = listed(2, Some(&one), &["jetson"]);
    assert!(send(&mut before, &two, LINKS).0);
    let mut excepted = node("restore-named-excepted");
    let (restored, verdicts) = excepted.restore_config(&kept_by(&mut before)).unwrap();
    assert!(restored, "{verdicts:?}");
    assert_eq!(excepted.config(None).unwrap(), config);
    named(&mut excepted, "jetson");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let (taken, verdicts) = excepted
            .apply(&lo.replace("up: true", "up: false"))
            .unwrap();
        if taken {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "never released: {verdicts:?}"
        );
        thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// An intent's envelope kept in the slots waits, at boot, for its owner to
/// claim the type, rather than joining the config as a document no one
/// owns; once claimed, it comes back as run.
#[test]
fn a_kept_intent_waits_for_its_owner_at_boot() {
    const REBOOT: &str =
        "api:\n  namespace: node\n  kind: Reboot\n  version: v1\n  facet: action\n";
    let claim = |name: &str| {
        let socket = std::env::temp_dir().join(format!("config-{}-{name}.sock", process::id()));
        let mut owner = Client::connect(&socket).unwrap();
        owner
            .claim_request(
                &Collection::of("node.Reboot.v1.action"),
                std::time::Duration::from_secs(3600),
                "description: an intent for the test\n",
                "node.Reboot.v1.result",
            )
            .unwrap();
        owner
            .claim_described(
                &[Collection::of("node.Reboot.v1.result")],
                "description: a type for the test\n",
            )
            .unwrap();
        thread::spawn(move || {
            loop {
                for asked in owner
                    .list(&Collection::of("node.Reboot.v1.action"))
                    .unwrap()
                {
                    let answer = Key::of("node.Reboot.v1.result", &asked.key.id);
                    if owner.get(&answer).unwrap().is_none() {
                        owner
                            .create(answer, store::Written::sent(b"phase: done\n".to_vec()))
                            .unwrap();
                    }
                }
                thread::sleep(std::time::Duration::from_millis(5));
            }
        });
    };
    let mut before = node("kept-intent-before");
    claim("kept-intent-before");
    assert!(send(&mut before, &header(1, None, REBOOT), REBOOT).0);
    let kept = kept_by(&mut before);

    let mut booted = node("kept-intent-after");
    let (restored, verdicts) = booted.restore_config(&kept).unwrap();
    assert!(!restored);
    assert!(
        refusal(&verdicts).contains("isn't claimed yet: waiting for its owner"),
        "{verdicts:?}"
    );
    claim("kept-intent-after");
    let (restored, verdicts) = booted.restore_config(&kept).unwrap();
    assert!(restored, "{verdicts:?}");
    assert_eq!(booted.config(None).unwrap(), "");
    let reboots = booted
        .list(&Collection::of("node.Reboot.v1.action"))
        .unwrap();
    assert!(reboots.is_empty(), "it ran before the reboot, not again");
}

/// Rule 1: a described type says what it is, and so does each field, once.
/// In a `const` each refusal fails the build; here, at run time, it panics.
mod described {
    use crate::schema::{Described, Nature, Observed, Shape};

    const FIELDS: [Observed; 2] = [
        Observed {
            name: "carrier",
            shape: Shape::Bool,
            nature: Nature::Fact,
            description: "whether the link has a signal",
        },
        Observed {
            name: "mtu",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the largest packet it sends",
        },
    ];

    const LINK: Described = Described::new(
        "network.Link.v1.state",
        "a network link the kernel has",
        &FIELDS,
    );

    #[test]
    fn a_described_type_publishes_its_description_first() {
        let published = LINK.published(&[(crate::schema::About::Tab, "Hardware")], &[]);
        assert!(
            published.starts_with(
                "description: a network link the kernel has\ntab: Hardware\ntype: map\nfields:\n"
            ),
            "{published}"
        );
        assert!(
            published.contains("description: the largest packet it sends"),
            "{published}"
        );
    }

    #[test]
    #[should_panic(expected = "a described type says what it is")]
    fn a_type_without_a_description_is_refused() {
        let _ = Described::new("network.Link.v1.state", "", &FIELDS);
    }

    #[test]
    #[should_panic(expected = "each field of a described type says what it is")]
    fn a_field_without_a_description_is_refused() {
        static BARE: [Observed; 1] = [Observed {
            name: "carrier",
            shape: Shape::Bool,
            nature: Nature::Fact,
            description: "",
        }];
        let _ = Described::new("network.Link.v1.state", "a link", &BARE);
    }

    #[test]
    #[should_panic(expected = "a described type names each field once")]
    fn a_field_named_twice_is_refused() {
        static TWICE: [Observed; 2] = [
            Observed {
                name: "mtu",
                shape: Shape::Text,
                nature: Nature::Fact,
                description: "one",
            },
            Observed {
                name: "mtu",
                shape: Shape::Text,
                nature: Nature::Fact,
                description: "two",
            },
        ];
        let _ = Described::new("network.Link.v1.state", "a link", &TWICE);
    }

    #[test]
    #[should_panic(expected = "a config kind says what it is")]
    fn a_kind_without_a_description_is_refused() {
        static SPEC: Shape = Shape::Text;
        let _ = crate::schema::Kind::new("network.Link.v1.configuration", "", &SPEC);
    }

    #[test]
    #[should_panic(expected = "each field of a config kind says what it's for")]
    fn a_kind_with_a_field_that_says_nothing_is_refused() {
        use crate::schema::Field;
        static SPEC: Shape = Shape::Map(&[Field {
            name: "routes",
            shape: Shape::List(&Shape::Map(&[Field {
                name: "via",
                shape: Shape::Text,
                required: false,
                description: "",
            }])),
            required: false,
            description: "its routes",
        }]);
        let _ = crate::schema::Kind::new("network.Link.v1.configuration", "a link", &SPEC);
    }

    const ANSWERING: Described = Described::new_answer(
        "network.Offer.v1.result",
        "what a DHCP server offered",
        &[
            Observed {
                name: "phase",
                shape: Shape::Text,
                nature: Nature::Fact,
                description: "running, done or failed",
            },
            Observed {
                name: "reason",
                shape: Shape::Text,
                nature: Nature::Fact,
                description: "why it failed",
            },
            Observed {
                name: "nameserver",
                shape: Shape::List(&Shape::Text),
                nature: Nature::Fact,
                description: "a name server, one line each",
            },
            Observed {
                name: "requester",
                shape: Shape::Text,
                nature: Nature::Fact,
                description: "who asked",
            },
        ],
    );

    /// What the described writer hands the store is YAML: its fields by
    /// name, a list's items under it, its cause last; and reads back by
    /// name.
    #[test]
    fn written_records_are_yaml_and_read_back_by_name() {
        let mtu = crate::field!(LINK, "mtu");
        let carrier = crate::field!(LINK, "carrier");
        let lines = [(carrier, "true".to_owned()), (mtu, "1500".to_owned())];
        assert_eq!(
            LINK.write(&lines, "kernel").text(),
            "carrier: true\nmtu: 1500\nsource: kernel\n"
        );
        assert_eq!(
            LINK.write_fields(&lines).text(),
            "carrier: true\nmtu: 1500\n"
        );
        let server = crate::field!(ANSWERING, "nameserver");
        let found = [
            (server, "10.0.2.3".to_owned()),
            (server, "10.0.2.4".to_owned()),
        ];
        assert_eq!(
            ANSWERING
                .write_answer("done", &found, "admin", "network.Offer.v1.check/1")
                .text(),
            "phase: done\nnameserver:\n  - 10.0.2.3\n  - 10.0.2.4\nrequester: admin\nsource: network.Offer.v1.check/1\n"
        );
        assert_eq!(
            ANSWERING
                .write_failed("no server", "admin", "network.Offer.v1.check/1")
                .text(),
            "phase: failed\nreason: no server\nrequester: admin\nsource: network.Offer.v1.check/1\n"
        );
        // Read back by name: each item of a list.
        let spec = ANSWERING
            .write_answer("done", &found, "admin", "network.Offer.v1.check/1")
            .to_bytes();
        let read = ANSWERING.read_record(&spec);
        assert_eq!(read.get(crate::field!(ANSWERING, "phase")), Some("done"));
        assert_eq!(
            read.all(server).collect::<Vec<_>>(),
            ["10.0.2.3", "10.0.2.4"]
        );
        assert_eq!(read.source(), Some("network.Offer.v1.check/1"));
    }

    /// Text written elsewhere is kept as it was: read through the type's
    /// fields, refused if it names one the type doesn't describe.
    #[test]
    fn copied_text_keeps_its_bytes_or_is_refused() {
        let text = "carrier: true\nmtu: 1500\nsource: kernel\n".to_owned();
        assert_eq!(
            LINK.write_text(text.clone()).unwrap().to_bytes(),
            text.into_bytes()
        );
        assert!(LINK.write_text("speed: 1000\n".to_owned()).is_err());
        static NOTES: Described = Described::new("fixture.Note.v1", "a note", &[]);
        assert_eq!(
            NOTES.write_text("up".to_owned()).unwrap().to_bytes(),
            b"up".to_vec()
        );
    }
    /// A record read back can be edited, a field set, dropped or added and
    /// a section put in, and written again; and a new record can carry
    /// sections.
    #[test]
    fn a_read_record_is_edited_and_written_again() {
        let mtu = crate::field!(LINK, "mtu");
        let carrier = crate::field!(LINK, "carrier");
        let mut read = LINK.read_record(b"carrier: false\nmtu: 1500\nsource: kernel\n");
        read.set(carrier, "true".to_owned());
        read.remove(mtu);
        read.push(mtu, "9000".to_owned());
        read.insert_section("node", "node a".to_owned(), "up\n".to_owned());
        assert_eq!(
            String::from_utf8(read.into_written().to_bytes()).unwrap(),
            "carrier: true\nmtu: 9000\nnode a: |\n  up\nsource: kernel\n"
        );
        assert_eq!(
            String::from_utf8(
                LINK.write_sections(
                    &[(carrier, "true".to_owned())],
                    None,
                    vec![("opening".to_owned(), "hi\n".to_owned())]
                )
                .to_bytes()
            )
            .unwrap(),
            "carrier: true\nopening: |\n  hi\n"
        );
    }
}

/// The store keeps its own audit types' schemas as text, since it can't
/// reach `Described`: they must be what describing them gives.
mod audit {
    use crate::schema::{Described, Nature, Observed, Shape};

    /// Credentials that used the node, as the store's audit keeps them.
    const LOGIN: Described = Described::new(
        "trust.Login.v1.state",
        "a set of credentials that has used the node, kept from its first use on, so the list still shows who once had access",
        &[
            Observed {
                name: "name",
                shape: Shape::Text,
                nature: Nature::Fact,
                description: "the credentials' name",
            },
            Observed {
                name: "permission",
                shape: Shape::List(&Shape::Text),
                nature: Nature::Fact,
                description: "the permissions they hold",
            },
            Observed {
                name: "first",
                shape: Shape::Integer {
                    min: 0,
                    max: i64::MAX,
                },
                nature: Nature::Fact,
                description: "when they were first used, in seconds since the Unix epoch",
            },
            Observed {
                name: "revoked",
                shape: Shape::Bool,
                nature: Nature::Fact,
                description: "true once a revocation names their serial",
            },
        ],
    );

    /// A refusal, as the store's audit keeps it.
    const REFUSAL: Described = Described::new(
        "trust.Refusal.v1.state",
        "what the node refused one caller: a type and letter, how often, first and last",
        &[
            Observed {
                name: "caller",
                shape: Shape::Text,
                nature: Nature::Fact,
                description: "who was refused",
            },
            Observed {
                name: "type",
                shape: Shape::Text,
                nature: Nature::Fact,
                description: "the type it asked for",
            },
            Observed {
                name: "letter",
                shape: Shape::Text,
                nature: Nature::Fact,
                description: "the letter it lacked",
            },
            Observed {
                name: "held",
                shape: Shape::List(&Shape::Text),
                nature: Nature::Fact,
                description: "the permissions the caller held",
            },
            Observed {
                name: "count",
                shape: Shape::Integer {
                    min: 0,
                    max: i64::MAX,
                },
                nature: Nature::Fact,
                description: "how many times",
            },
            Observed {
                name: "first",
                shape: Shape::Integer {
                    min: 0,
                    max: i64::MAX,
                },
                nature: Nature::Fact,
                description: "the first time, in seconds since the Unix epoch",
            },
            Observed {
                name: "last",
                shape: Shape::Integer {
                    min: 0,
                    max: i64::MAX,
                },
                nature: Nature::Fact,
                description: "the latest time, in seconds since the Unix epoch",
            },
        ],
    );

    #[test]
    fn the_stores_audit_types_are_described() {
        assert_eq!(store::audit::LOGIN_SCHEMA, LOGIN.published(&[], &[]));
        assert_eq!(store::audit::REFUSAL_SCHEMA, REFUSAL.published(&[], &[]));
    }
}

/// A value read from outside, with a line break in it, stays one line:
/// it can't start a field its schema doesn't describe.
#[test]
fn a_rendered_value_stays_on_its_line() {
    use crate::schema::{Described, Nature, Observed, Shape};
    const SAID: Described = Described::new(
        "test.Said.v1.state",
        "something said, for the test",
        &[Observed {
            name: "text",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "what was said",
        }],
    );
    let value = "sh -c a\nmood=odd\r\n".to_owned();
    let written = SAID.write(&[(crate::field!(SAID, "text"), value.clone())], "kernel");
    // A line break stays in its value: one field, read back as it was.
    let read = SAID.read_record(&written.to_bytes());
    assert_eq!(read.get(crate::field!(SAID, "text")), Some(value.as_str()));
    assert_eq!(read.source(), Some("kernel"));
}

/// A file another program keeps, read as a type's fields: YAML taken, a
/// list's items each; not YAML refused; a field the type doesn't describe
/// refused, naming it; its cause left out.
#[test]
fn a_file_reads_as_its_types_fields() {
    use crate::schema::{Described, Nature, Observed, Shape};
    const FILE: Described = Described::new(
        "lab.File.v1.state",
        "a file for the test",
        &[
            Observed {
                name: "state",
                shape: Shape::Text,
                nature: Nature::Fact,
                description: "its state",
            },
            Observed {
                name: "tag",
                shape: Shape::List(&Shape::Text),
                nature: Nature::Fact,
                description: "its tags",
            },
        ],
    );
    let read = FILE
        .fields_of_file("state: running\ntag:\n  - a\n  - b\nsource: kernel\n")
        .unwrap();
    let names: Vec<(String, String)> = read
        .into_iter()
        .map(|(name, value)| (FILE.name(name).to_owned(), value))
        .collect();
    assert_eq!(
        names,
        [
            ("state".to_owned(), "running".to_owned()),
            ("tag".to_owned(), "a".to_owned()),
            ("tag".to_owned(), "b".to_owned()),
        ]
    );
    assert!(
        FILE.fields_of_file("state=running\n")
            .unwrap_err()
            .contains("it is not YAML")
    );
    let other = FILE
        .fields_of_file("state: running\nmood: fine\n")
        .unwrap_err();
    assert!(other.contains("describes no field mood"), "{other}");
}

/// A proposal reads back as its intake wrote it: its document, or the
/// namespace it empties, and each value its expressions read, exactly, an
/// ID with a slash and a value with a line break, `=`, `#` and `: ` too.
/// The section of `type/id#field=value` lines before YAML is refused.
#[test]
fn a_proposal_reads_back_its_document_and_what_it_read() {
    let document = "api:\n  namespace: network\n  kind: Hostname\n  version: v1\n  facet: configuration\nspec:\n  hostname: node-${network.Address.v1.state/eth0:10.0.2.15/24#prefix}\n";
    let read = vec![
        crate::Reference {
            r#type: "network.Address.v1.state".to_owned(),
            id: "eth0:10.0.2.15/24".to_owned(),
            field: "prefix".to_owned(),
            value: "24".to_owned(),
        },
        crate::Reference {
            r#type: "storage.Disk.v1.state".to_owned(),
            id: "vda".to_owned(),
            field: "model".to_owned(),
            value: "a=b #c: d\nsecond line".to_owned(),
        },
    ];
    let proposed = crate::proposed(&crate::proposal(document, &read)).unwrap();
    assert_eq!(
        proposed.document,
        Some(crate::parse(document).unwrap().remove(0))
    );
    assert_eq!(proposed.references, read);
    assert_eq!(proposed.emptied, None);
    // No references: the document alone.
    assert_eq!(crate::proposal(document, &[]), document);
    let emptied = crate::proposed(&crate::emptied("time")).unwrap();
    assert_eq!(
        (emptied.document, emptied.emptied),
        (None, Some("time".to_owned()))
    );
    let old = format!("{document}=== references\nnetwork.Address.v1.state/eth0#prefix=24\n");
    assert!(crate::proposed(&old).is_err());
}

mod marks {
    use crate::schema::{Described, Field, Kind, Nature, Observed, Shape};
    use store::links::{Mark, Step};

    static ITEM: Shape = Shape::Map(&[Field {
        name: "record",
        shape: Shape::Text,
        required: false,
        description: "what it reads",
    }]);
    static POINTER: Shape = Shape::Map(&[
        Field {
            name: "name",
            shape: Shape::Text,
            required: true,
            description: "its name",
        },
        Field {
            name: "link",
            shape: Shape::Text,
            required: false,
            description: "the link it names",
        },
        Field {
            name: "reads",
            shape: Shape::List(&ITEM),
            required: false,
            description: "what it reads",
        },
    ]);
    const KIND: Kind = Kind::new("lab.Pointer.v1", "a pointer, for the test", &POINTER).linked(&[
        ("link", "network.Link.v1.state"),
        ("reads.record", "record"),
    ]);

    fn ways(published: &str) -> Vec<(Vec<Step>, Mark)> {
        let shape = store::described::shape(published).unwrap();
        store::links::marks(&shape)
    }

    #[test]
    fn a_config_kinds_marks_are_published_at_their_fields() {
        let published = format!("class: intent\n{}", KIND.published());
        assert_eq!(
            ways(&published),
            [
                (
                    vec![Step::Field("link".into())],
                    Mark::Type("network.Link.v1.state".into())
                ),
                (
                    vec![
                        Step::Field("reads".into()),
                        Step::Items,
                        Step::Field("record".into())
                    ],
                    Mark::Record
                ),
                (vec![Step::Field("source".into())], Mark::Record),
            ]
        );
        // Unmarked, it publishes what it did before.
        let plain = Kind::new("lab.Pointer.v1", "a pointer, for the test", &POINTER);
        assert_eq!(
            plain.published(),
            crate::schema::published(&POINTER, "a pointer, for the test")
        );
    }

    #[test]
    fn a_config_kind_says_how_its_documents_are_shown() {
        use crate::schema::{About, Mark};
        const SHOWN: Kind = KIND.observed_by("lab.Pointer.v1.state").shown(
            &[(About::Tab, "Pointers"), (About::Label, "arrow")],
            &[
                ("link", Mark::Shown, "yes"),
                ("link", Mark::Label, "points at"),
            ],
        );
        let published = SHOWN.published();
        assert!(
            published.starts_with(
                "description: a pointer, for the test\ntab: Pointers\nlabel: arrow\nobserved-by: lab.Pointer.v1.state\ntype: map\n"
            ),
            "{published}"
        );
        let field = "  - name: link\n    type: text\n    link: network.Link.v1.state\n    shown: yes\n    label: points at\n    required: false\n";
        assert!(published.contains(field), "{published}");
        store::described::check(&published, store::described::Kind::Config).unwrap();
        let nowhere = std::panic::catch_unwind(|| KIND.shown(&[], &[("away", Mark::Shown, "yes")]));
        assert_eq!(
            refusal(nowhere),
            "a config kind marks only fields its shape holds"
        );
    }

    /// What a build-time refusal said: the panic's text.
    fn refusal(caught: std::thread::Result<impl Sized>) -> String {
        match caught {
            Ok(_) => "taken".to_owned(),
            Err(panic) => panic
                .downcast_ref::<&str>()
                .map(|text| (*text).to_owned())
                .or_else(|| panic.downcast_ref::<String>().cloned())
                .unwrap_or_default(),
        }
    }

    #[test]
    fn a_mark_on_a_field_the_shape_doesnt_hold_or_a_bad_mark_fails_the_build() {
        const FIELD: &str = "a config kind marks only fields its shape holds";
        const STATE_FIELD: &str = "a described type marks only fields it describes";
        const MARK: &str = "a link mark is record, condition or a type's name";
        // Each case, and what the kind's and the state type's refusals say
        // (the state type's field is `reads`, as the kind's list).
        for (path, mark, kind, state) in [
            ("nowhere", "record", FIELD, STATE_FIELD),
            ("reads.nowhere", "record", FIELD, STATE_FIELD),
            ("name.below", "record", FIELD, STATE_FIELD),
            // A list of maps, which can't hold an address.
            ("reads", "record", FIELD, STATE_FIELD),
            ("link", "somewhere", MARK, STATE_FIELD),
            ("reads.record", "Network.Link.v1", MARK, MARK),
            ("reads.record", "network.Link.v1.spec", MARK, MARK),
        ] {
            let links: &'static [(&'static str, &'static str)] = Box::leak(Box::new([(
                &*Box::leak(path.to_owned().into_boxed_str()),
                &*Box::leak(mark.to_owned().into_boxed_str()),
            )]));
            let built = std::panic::catch_unwind(|| {
                Kind::new("lab.Pointer.v1", "a pointer, for the test", &POINTER).linked(links)
            });
            assert_eq!(refusal(built), kind, "{path}: {mark}");
            let described = std::panic::catch_unwind(|| {
                Described::new("lab.Run.v1.state", "a run, for the test", &READS).linked(links)
            });
            assert_eq!(refusal(described), state, "{path}: {mark}");
        }
    }

    /// A `grants` mark is held where `link` is: on a field the shape holds
    /// that can hold a value or a list of values; a path that ends on a map,
    /// or on a list of maps, fails the build.
    #[test]
    fn a_grants_mark_where_no_value_can_sit_fails_the_build() {
        const FIELD: &str = "a config kind marks only fields its shape holds";
        for (path, said) in [
            ("nowhere", FIELD),
            // A list of maps.
            ("reads", FIELD),
            ("reads.nowhere", FIELD),
            ("link", "taken"),
            ("reads.record", "taken"),
        ] {
            let grants: &'static [&'static str] =
                Box::leak(Box::new([&*Box::leak(path.to_owned().into_boxed_str())]));
            let built = std::panic::catch_unwind(|| {
                Kind::new("lab.Pointer.v1", "a pointer, for the test", &POINTER).granting(grants)
            });
            assert_eq!(refusal(built), said, "{path}");
        }
    }

    static READS: [Observed; 1] = [Observed {
        name: "reads",
        shape: Shape::List(&ITEM),
        nature: Nature::Fact,
        description: "what it reads",
    }];
    static TURNS: [Observed; 1] = [Observed {
        name: "turns",
        shape: Shape::List(&ITEM),
        nature: Nature::Fact,
        description: "each turn",
    }];

    #[test]
    fn a_state_types_mark_below_a_field_is_published_there() {
        const RUN: Described = Described::new("lab.Run.v1.state", "a run, for the test", &TURNS)
            .linked(&[("turns.record", "record")]);
        let published = format!("class: state\n{}", RUN.published(&[], &[]));
        assert_eq!(
            ways(&published)[0],
            (
                vec![
                    Step::Field("turns".into()),
                    Step::Items,
                    Step::Field("record".into())
                ],
                Mark::Record
            )
        );
    }

    /// Every kind an owner holds claims with its checked schema (including
    /// `permanent: yes`, `link` at depth, `grants: x`, and descriptions
    /// holding `: `), published right at the claim, and the owner's outputs
    /// list no `.schema` types.
    #[test]
    fn an_owners_kinds_claim_with_their_checked_schemas() {
        static SPEC: Shape = Shape::Map(&[
            Field {
                name: "name",
                shape: Shape::Text,
                required: true,
                description: "its name",
            },
            Field {
                name: "link",
                shape: Shape::Text,
                required: false,
                description: "its link",
            },
            Field {
                name: "reads",
                shape: Shape::List(&ITEM),
                required: false,
                description: "what it reads",
            },
            Field {
                name: "intents",
                shape: Shape::List(&Shape::Text),
                required: false,
                description: "the intents it grants",
            },
        ]);
        let owner = crate::owner::Owner::new(
            &crate::schema::Namespace::new("lab", "a namespace for the test"),
            &[
                Kind::new(
                    "lab.Setting.v1",
                    "a setting: with a colon in its description",
                    &SPEC,
                )
                .linked(&[
                    ("link", "network.Link.v1.state"),
                    ("reads.record", "record"),
                ])
                .granting(&["intents"]),
                Kind::new(
                    "lab.Revocation.v1",
                    "a permanent revocation: cannot be taken back",
                    &SPEC,
                ),
            ],
        )
        .permanent(&["lab.Revocation.v1"]);

        assert!(
            owner
                .outputs()
                .iter()
                .all(|collection| !collection.r#type.ends_with(".schema")),
            "{:?}",
            owner.outputs()
        );

        let store = store::Store::new();
        let w = store.writer();
        for (collection, schema) in owner.intents() {
            store
                .claim_intent(w, std::slice::from_ref(&collection), None, &schema)
                .unwrap();
            let key = store::Key::new(
                collection.namespace(),
                &format!("{}.schema", collection.r#type),
                crate::ONLY,
            );
            let record = store.get(&key).expect("schema present right after claim");
            let text = String::from_utf8(record.spec).unwrap();
            assert_eq!(text, format!("class: intent\n{schema}"));
            store::described::published(&text).unwrap();
        }
        let rev = store
            .get(&store::Key::only("lab.Revocation.v1.schema"))
            .unwrap();
        let rev_text = String::from_utf8(rev.spec).unwrap();
        assert!(rev_text.contains("\npermanent: yes\n"), "{rev_text}");
        assert!(
            rev_text.contains("description: \"a permanent revocation: cannot be taken back\"\n"),
            "{rev_text}"
        );
        let setting = store
            .get(&store::Key::only("lab.Setting.v1.schema"))
            .unwrap();
        let setting_text = String::from_utf8(setting.spec).unwrap();
        assert!(
            setting_text.contains("link: network.Link.v1.state\n"),
            "{setting_text}"
        );
        assert!(setting_text.contains("grants: x\n"), "{setting_text}");
    }

    /// Every word `yaml::shape::render` and config's builders (`Kind`,
    /// `Described`, `About`, `Mark`, `schema::published`) can write is a
    /// part-written row in `store::described::WORDS`, and every schema they
    /// emit passes the gate.
    #[test]
    fn every_builder_word_is_a_part_row_in_the_schema_table() {
        use std::collections::BTreeSet;

        use crate::schema::{About, Field, IPV4, Mark as FieldMark};
        use store::described::{
            Kind as SchemaKind, Place, WORDS, Writer, check, fields, published,
        };

        let is_part_word = |name: &str| {
            WORDS
                .iter()
                .any(|row| row.name == name && row.writer == Writer::Part)
        };

        // Every typed key enum variant matches a part row at its place.
        for about in About::ALL {
            let word = about.word();
            assert!(
                store::described::word_at(word, Place::Top)
                    .is_some_and(|row| row.writer == Writer::Part),
                "About::{about:?} ({word}) is not a part word at top"
            );
        }
        for mark in FieldMark::ALL {
            let word = mark.word();
            assert!(
                store::described::word_at(word, Place::TopField)
                    .is_some_and(|row| row.writer == Writer::Part),
                "Mark::{mark:?} ({word}) is not a part word on a field"
            );
        }

        // Gather every key from a rendered YAML value tree.
        fn collect_keys(value: &crate::yaml::Value, out: &mut BTreeSet<String>) {
            match value {
                crate::yaml::Value::Map(entries) => {
                    for (key, val) in entries {
                        out.insert(key.clone());
                        collect_keys(val, out);
                    }
                }
                crate::yaml::Value::List(items) => {
                    for item in items {
                        collect_keys(item, out);
                    }
                }
                crate::yaml::Value::Scalar(_) => {}
            }
        }

        // Exercise every `yaml::shape::Shape` variant, including nested `items` under `items`.
        static INNER_MAP: Shape = Shape::Map(&[Field {
            name: "target",
            shape: Shape::Text,
            required: false,
            description: "a nested target",
        }]);
        static MATRIX_ROW: Shape = Shape::List(&Shape::Integer { min: 0, max: 10 });
        static EVERY_SHAPE: Shape = Shape::Map(&[
            Field {
                name: "text",
                shape: Shape::Text,
                required: true,
                description: "plain text",
            },
            Field {
                name: "secret",
                shape: Shape::Sensitive,
                required: false,
                description: "sensitive text",
            },
            Field {
                name: "flag",
                shape: Shape::Bool,
                required: false,
                description: "a boolean",
            },
            Field {
                name: "count",
                shape: Shape::Integer { min: -5, max: 100 },
                required: false,
                description: "an integer",
            },
            Field {
                name: "choice",
                shape: Shape::Choice(&["one", "two"]),
                required: false,
                description: "a closed choice",
            },
            Field {
                name: "addr",
                shape: Shape::Check(&IPV4),
                required: false,
                description: "a formatted text",
            },
            Field {
                name: "intents",
                shape: Shape::List(&Shape::Text),
                required: false,
                description: "a list of texts",
            },
            Field {
                name: "secrets",
                shape: Shape::List(&Shape::Sensitive),
                required: false,
                description: "a list of sensitive texts",
            },
            Field {
                name: "choices_list",
                shape: Shape::List(&Shape::Choice(&["a", "b"])),
                required: false,
                description: "a list of choices",
            },
            Field {
                name: "addrs",
                shape: Shape::List(&Shape::Check(&IPV4)),
                required: false,
                description: "a list of formatted texts",
            },
            Field {
                name: "matrix",
                shape: Shape::List(&MATRIX_ROW),
                required: false,
                description: "a list of lists of integers",
            },
            Field {
                name: "nested",
                shape: Shape::Map(&[Field {
                    name: "peer",
                    shape: Shape::Text,
                    required: false,
                    description: "a nested map field",
                }]),
                required: false,
                description: "a nested map",
            },
            Field {
                name: "entries",
                shape: Shape::List(&INNER_MAP),
                required: false,
                description: "a list of maps",
            },
        ]);

        // Every key produced by `yaml::shape::render`.
        let rendered = crate::schema::render(&EVERY_SHAPE);
        let mut keys = BTreeSet::new();
        collect_keys(&rendered, &mut keys);
        for key in &keys {
            assert!(
                is_part_word(key),
                "yaml::shape::render emitted non-part key `{key}`"
            );
        }

        // `Kind::published` (with `linked`, `granting`, `shown`, and `permanent: yes`).
        const KIND: Kind = Kind::new("lab.Every.v1", "exercises every shape", &EVERY_SHAPE)
            .linked(&[
                ("text", "record"),
                ("nested.peer", "condition"),
                ("entries.target", "record"),
            ])
            .granting(&["intents"])
            .shown(
                &[(About::Tab, "Lab"), (About::Label, "sample")],
                &[
                    ("count", FieldMark::Shown, "yes"),
                    ("count", FieldMark::Label, "how many"),
                ],
            );
        let kind_text = KIND.published();
        fields(&kind_text).unwrap();
        check(&kind_text, SchemaKind::Config).unwrap();
        published(&format!("class: intent\npermanent: yes\n{kind_text}")).unwrap();

        // `yaml::shape::published` (for lifetime intents).
        let ask_text = crate::schema::published(&EVERY_SHAPE, "exercises every shape");
        check(&ask_text, SchemaKind::Ask).unwrap();
        published(&format!("class: intent\nlifetime: 60\n{ask_text}")).unwrap();

        // `Described::published` exercising every `About`, `Mark`, `Nature`, and `linked`.
        static OBSERVED_FIELDS: [Observed; 3] = [
            Observed {
                name: "bytes",
                shape: Shape::Integer {
                    min: 0,
                    max: i64::MAX,
                },
                nature: Nature::Measurement,
                description: "bytes fetched",
            },
            Observed {
                name: "size",
                shape: Shape::Integer {
                    min: 0,
                    max: i64::MAX,
                },
                nature: Nature::Fact,
                description: "total bytes",
            },
            Observed {
                name: "phase",
                shape: Shape::Text,
                nature: Nature::Fact,
                description: "current phase",
            },
        ];
        const STATE: Described = Described::new(
            "lab.Every.v1.state",
            "exercises every observed mark",
            &OBSERVED_FIELDS,
        )
        .linked(&[("phase", "record")]);
        for about in [
            (About::Line, "Lab"),
            (About::Tab, "Lab"),
            (About::Label, "sample"),
        ] {
            let state_text = STATE.published(
                &[about],
                &[
                    ("bytes", FieldMark::Progress, "size"),
                    ("bytes", FieldMark::Unit, "bytes"),
                    ("bytes", FieldMark::Shareable, "yes"),
                    ("size", FieldMark::Unit, "bytes"),
                    ("phase", FieldMark::Shown, "yes"),
                    ("phase", FieldMark::Label, "how it goes"),
                    ("phase", FieldMark::Good, "ready"),
                    ("phase", FieldMark::Bad, "failed"),
                    ("phase", FieldMark::Shareable, "stand-in id"),
                ],
            );
            check(&state_text, SchemaKind::State).unwrap();
            published(&format!("class: state\n{state_text}")).unwrap();
            let parsed = crate::yaml::parse(&state_text).unwrap().pop().unwrap().1;
            let mut state_keys = BTreeSet::new();
            collect_keys(&parsed, &mut state_keys);
            for key in &state_keys {
                assert!(
                    is_part_word(key),
                    "Described::published emitted non-part key `{key}`"
                );
            }
        }
    }
}

#[test]
fn an_explicit_name_cannot_alias_the_unnamed_slot() {
    let ty = "network.Link.v1.configuration";
    let unnamed = crate::Document::deletion(ty).unwrap();
    assert_eq!(unnamed.key(), store::Key::only(ty));
    assert_eq!(store::configuration::document_key(ty), Some(unnamed.key()));
    for name in ["default", "*", "eth0#up"] {
        let id = format!("{ty}/{name}");
        assert!(crate::Document::deletion(&id).is_err());
        assert!(store::configuration::document_key(&id).is_none());
        let named = format!(
            "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\nspec:\n  name: {name}\n  up: true\n"
        );
        assert!(parse(&named).is_err());
    }
}
