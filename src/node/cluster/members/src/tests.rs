// SPDX-License-Identifier: MPL-2.0

//! The cluster's config and appraisal, on the host.

use attest::Verified;
use config::schema;

use crate::{Answer, MEMBER_SPEC, Member, Standing, Tier, appraise, distinct, members, signed};

const IMAGE: [u8; 32] = [7; 32];

fn key(byte: u8) -> Vec<u8> {
    let mut key = vec![byte; 65];
    key[0] = 4;
    key
}

fn verified(key: Vec<u8>, image: [u8; 32]) -> Verified {
    Verified {
        key,
        image: Some(image),
        recovered: false,
        locked: true,
        programs: Vec::new(),
        history: Some([9; 32]),
        checkpoint: None,
        release: None,
    }
}

fn document(name: &str, address: &str, key: &str) -> String {
    format!(
        "api:\n  namespace: cluster\n  kind: Member\n  version: v1\n  facet: configuration\nspec:\n  name: {name}\n  address: {address}\n  key: {key}\n"
    )
}

#[test]
fn a_member_document_reads_back_as_written() {
    let hex = crate::hex(&key(1));
    let documents = config::parse(&document("node-2", "10.0.2.2:50001", &hex)).unwrap();
    schema::check(&documents[0].spec, &MEMBER_SPEC, "spec").unwrap();
    assert_eq!(
        members(&documents),
        [Member {
            name: "node-2".to_owned(),
            address: "10.0.2.2:50001".to_owned(),
            key: key(1),
            permissions: Vec::new(),
        }]
    );
}

#[test]
fn the_schema_refuses_bad_addresses_and_keys() {
    let good = crate::hex(&key(0xab));
    for (address, key) in [
        ("10.0.2.2", good.as_str()),
        ("10.0.2.2:0", good.as_str()),
        ("10.0.2.2:65536", good.as_str()),
        ("-bad.test:50000", good.as_str()),
        ("node.test:50000", "04ab"),
        ("node.test:50000", &good.replacen("04", "05", 1)),
        ("node.test:50000", &good.to_uppercase()),
    ] {
        let documents = config::parse(&document("n", address, key)).unwrap();
        assert!(
            schema::check(&documents[0].spec, &MEMBER_SPEC, "spec").is_err(),
            "{address} {key} passed"
        );
    }
    let documents = config::parse(&document("n", "node.test:50000", &good)).unwrap();
    schema::check(&documents[0].spec, &MEMBER_SPEC, "spec").unwrap();
}

#[test]
fn members_are_admitted_only_where_config_is_signed() {
    let pem = "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n";
    let anchors = |config: bool| {
        pki::Anchors {
            release: pem.to_owned(),
            release_root: None,
            access: pem.to_owned(),
            config: config.then(|| pem.to_owned()),
            node: None,
            db: None,
        }
        .encode()
    };
    let hex = crate::hex(&key(1));
    let documents = config::parse(&document("n", "node.test:50000", &hex)).unwrap();
    assert!(signed(&documents, Some(anchors(true).as_bytes())));
    assert!(!signed(&documents, Some(anchors(false).as_bytes())));
    assert!(!signed(&documents, None));
    // No members at all keeps it anywhere, so the namespace can be emptied.
    assert!(signed(&[], None));
}

#[test]
fn a_member_as_pinned_on_a_vouched_image_is_affirming() {
    let appraisal = appraise(&key(1), &[IMAGE], Answer::Verified(verified(key(1), IMAGE)));
    assert_eq!(appraisal.tier, Tier::Affirming);
    assert_eq!(appraisal.image, Some(IMAGE));
    assert_eq!(appraisal.history, Some([9; 32]));
}

#[test]
fn another_key_or_image_is_contraindicated() {
    let wrong_key = appraise(&key(1), &[IMAGE], Answer::Verified(verified(key(2), IMAGE)));
    assert_eq!(wrong_key.tier, Tier::Contraindicated);
    assert!(wrong_key.reason.contains("key"), "{}", wrong_key.reason);

    let wrong_image = appraise(
        &key(1),
        &[IMAGE],
        Answer::Verified(verified(key(1), [8; 32])),
    );
    assert_eq!(wrong_image.tier, Tier::Contraindicated);
    assert!(
        wrong_image.reason.contains("image"),
        "{}",
        wrong_image.reason
    );

    let refuted = appraise(
        &key(1),
        &[IMAGE],
        Answer::Refuted("a log was changed".to_owned()),
    );
    assert_eq!(refuted.tier, Tier::Contraindicated);
    assert_eq!(refuted.reason, "a log was changed");
}

#[test]
fn recovery_or_an_unlocked_disk_is_a_warning() {
    let mut recovered = verified(key(1), IMAGE);
    recovered.recovered = true;
    assert_eq!(
        appraise(&key(1), &[IMAGE], Answer::Verified(recovered)).tier,
        Tier::Warning
    );
    let mut unlocked = verified(key(1), IMAGE);
    unlocked.locked = false;
    assert_eq!(
        appraise(&key(1), &[IMAGE], Answer::Verified(unlocked)).tier,
        Tier::Warning
    );
}

#[test]
fn no_answer_is_none_not_contraindicated() {
    let silent = appraise(
        &key(1),
        &[IMAGE],
        Answer::Silent("connection refused".to_owned()),
    );
    assert_eq!(silent.tier, Tier::None);
}

#[test]
fn quarantine_holds_through_later_affirming_appraisals() {
    let member = Member {
        name: "node-2".to_owned(),
        address: "10.0.2.2:50001".to_owned(),
        key: key(1),
        permissions: Vec::new(),
    };
    let mut standing = Standing::admitted(member);
    assert!(!standing.quarantined);
    standing.after(
        appraise(&key(1), &[IMAGE], Answer::Verified(verified(key(2), IMAGE))),
        Some([3; 32]),
        "2026-12-13T10:00:00Z".to_owned(),
    );
    assert!(standing.quarantined);
    // Only a member that affirms is known by its certificate.
    assert_eq!(standing.certificate, None);
    standing.after(
        appraise(&key(1), &[IMAGE], Answer::Verified(verified(key(1), IMAGE))),
        Some([3; 32]),
        "2026-12-13T10:01:00Z".to_owned(),
    );
    // It keeps the line while quarantined; whoever reads it checks both.
    assert_eq!(standing.certificate, Some([3; 32]));
    assert_eq!(standing.appraisal.tier, Tier::Affirming);
    assert!(
        standing.quarantined,
        "an affirming answer lifted quarantine"
    );
}

#[test]
fn only_proof_of_tampering_quarantines() {
    let mut standing = Standing::admitted(Member {
        name: "node-2".to_owned(),
        address: "10.0.2.2:50001".to_owned(),
        key: key(1),
        permissions: Vec::new(),
    });
    // Another build than this node's, as during a rolling upgrade:
    // contraindicated, and no more than that.
    standing.after(
        appraise(
            &key(1),
            &[IMAGE],
            Answer::Verified(verified(key(1), [8; 32])),
        ),
        None,
        "2026-12-13T10:00:00Z".to_owned(),
    );
    assert_eq!(standing.appraisal.tier, Tier::Contraindicated);
    assert!(!standing.quarantined);
    standing.after(
        appraise(&key(1), &[IMAGE], Answer::Verified(verified(key(1), IMAGE))),
        None,
        "2026-12-13T10:01:00Z".to_owned(),
    );
    assert_eq!(standing.appraisal.tier, Tier::Affirming);
    assert!(!standing.quarantined);
    // Evidence that doesn't verify is tampering.
    standing.after(
        appraise(
            &key(1),
            &[IMAGE],
            Answer::Refuted("a log was changed".to_owned()),
        ),
        None,
        "2026-12-13T10:02:00Z".to_owned(),
    );
    assert!(standing.quarantined);
    // No answer never is.
    let mut quiet = Standing::admitted(standing.member.clone());
    quiet.after(
        appraise(&key(1), &[IMAGE], Answer::Silent("refused".to_owned())),
        None,
        "2026-12-13T10:03:00Z".to_owned(),
    );
    assert!(!quiet.quarantined);
}

#[test]
fn the_state_says_the_tier_and_where_it_comes_from() {
    let member = Member {
        name: "node-2".to_owned(),
        address: "10.0.2.2:50001".to_owned(),
        key: key(1),
        permissions: Vec::new(),
    };
    let mut standing = Standing::admitted(member);
    standing.after(
        appraise(&key(1), &[IMAGE], Answer::Verified(verified(key(1), IMAGE))),
        Some([5; 32]),
        "2026-12-13T10:00:00Z".to_owned(),
    );
    assert_eq!(
        standing.state().text(),
        format!(
            "tier: affirming\nimage: sha256:{}\nhistory: {}\ncertificate: sha256:{}\nappraised: 2026-12-13T10:00:00Z\nquarantined: false\nsource: cluster/cluster.Member.v1.configuration/node-2\n",
            crate::hex(&IMAGE),
            crate::hex(&[9; 32]),
            crate::hex(&[5; 32])
        )
    );
}

#[test]
fn no_two_members_share_a_key() {
    let (one, two) = (crate::hex(&key(1)), crate::hex(&key(2)));
    let documents = |second: &str| {
        config::parse(&format!(
            "{}---\n{}",
            document("a", "10.0.2.2:50001", &one),
            document("b", "10.0.2.2:50002", second)
        ))
        .unwrap()
    };
    assert!(distinct(&documents(&two)));
    assert!(!distinct(&documents(&one)));
}

#[test]
fn nodes_heard_announcing_the_api_are_sighted_once_per_address() {
    let heard = |r#type: &str, announced: bool| {
        format!(
            "name: node-2\ntype: {type}\nport: 50000\nannounced: {announced}\nhost: node-2.local\naddress:\n  - 192.168.7.2\n  - 10.0.0.2\nheard: 2026-12-15T13:00:00Z\nsource: network/network.Service.v1.configuration/node-1\n",
            type = r#type
        )
    };
    let records = vec![
        ("node-2._node._tcp".to_owned(), heard("_node._tcp", false)),
        // The node's own, and another type: not sighted.
        ("node-1._node._tcp".to_owned(), heard("_node._tcp", true)),
        ("printer._ipp._tcp".to_owned(), heard("_ipp._tcp", false)),
    ];
    let seen = crate::sightings(&records);
    assert_eq!(
        seen.iter().map(|s| s.address.as_str()).collect::<Vec<_>>(),
        ["192.168.7.2:50000", "10.0.0.2:50000"]
    );
    assert_eq!(seen[0].name, "node-2");
    assert_eq!(
        seen[0].record,
        "network/network.Service.v1.state/node-2._node._tcp"
    );
}

#[test]
fn a_candidate_is_drafted_from_the_key_it_showed() {
    let sighting = crate::Sighting {
        name: "node-2".to_owned(),
        address: "192.168.7.2:50000".to_owned(),
        record: "network/network.Service.v1.state/node-2._node._tcp".to_owned(),
    };
    let (appraisal, shown) = crate::candidate(&[IMAGE], Answer::Verified(verified(key(4), IMAGE)));
    assert_eq!(appraisal.tier, Tier::Affirming);
    let candidate = crate::Candidate {
        sighting: sighting.clone(),
        appraisal,
        key: shown,
        appraised: "2026-12-15T13:00:00Z".to_owned(),
    };
    // The drafted document is a valid Member, naming the key it showed.
    let document = candidate.document().unwrap();
    let parsed = config::parse(&document).unwrap();
    assert_eq!(parsed.len(), 1);
    assert_eq!(parsed[0].r#type(), crate::MEMBER);
    schema::check(&parsed[0].spec, &MEMBER_SPEC, "spec").unwrap();
    assert_eq!(members(&parsed)[0].key, key(4));
    assert_eq!(members(&parsed)[0].address, "192.168.7.2:50000");
    // It grants what this image's cluster needs of a member, no more.
    assert_eq!(
        members(&parsed)[0].permissions,
        crate::NEEDS.map(str::to_owned)
    );
    let state = candidate.state().text();
    assert!(
        state.starts_with("tier: affirming\nname: node-2\naddress: 192.168.7.2:50000\n"),
        "{state}"
    );
    assert!(
        state.contains("document: |\n  api:\n    namespace: cluster\n    kind: Member\n"),
        "{state}"
    );
    assert!(state.ends_with("source: network/network.Service.v1.state/node-2._node._tcp\n"));
    // Its ID is its key's, not where it was heard.
    assert_eq!(candidate.id(|_| [0xab; 32]), "abababababababab");

    // One that didn't answer has nothing to draft, and is known by where.
    let (appraisal, shown) = crate::candidate(&[IMAGE], Answer::Silent("refused".to_owned()));
    let silent = crate::Candidate {
        sighting,
        appraisal,
        key: shown,
        appraised: String::new(),
    };
    assert_eq!(silent.appraisal.tier, Tier::None);
    assert_eq!(silent.document(), None);
    assert_eq!(silent.id(|_| [0; 32]), "node-2-192-168-7-2-50000");
}

#[test]
fn a_member_holds_its_permissions_only_while_it_affirms_unquarantined() {
    let hex = crate::hex(&key(0xab));
    let text = format!(
        "{}  permissions:\n  - r:inference.Model\n  - x:inference.Ask\n",
        document("node-2", "10.0.2.2:50000", &hex)
    );
    let documents = config::parse(&text).unwrap();
    schema::check(&documents[0].spec, &MEMBER_SPEC, "spec").unwrap();
    let member = members(&documents).remove(0);
    assert_eq!(member.permissions, ["r:inference.Model", "x:inference.Ask"]);
    // Spelled as a certificate's, or refused.
    let wrong = format!(
        "{}  permissions:\n  - fetch\n",
        document("node-2", "10.0.2.2:50000", &hex)
    );
    let wrong = config::parse(&wrong).unwrap();
    assert!(schema::check(&wrong[0].spec, &MEMBER_SPEC, "spec").is_err());

    let pinned = member.key.clone();
    let mut standing = Standing::admitted(member);
    let holds = |standing: &Standing| standing.state().text().contains("  - x:inference.Ask\n");
    standing.after(
        appraise(&pinned, &[IMAGE], Answer::Silent("refused".to_owned())),
        None,
        "2026-12-15T21:00:00Z".to_owned(),
    );
    assert!(
        !holds(&standing),
        "a member that didn't answer holds nothing"
    );
    standing.after(
        appraise(
            &pinned,
            &[IMAGE],
            Answer::Verified(verified(pinned.clone(), IMAGE)),
        ),
        Some([3; 32]),
        "2026-12-15T21:01:00Z".to_owned(),
    );
    assert!(holds(&standing));
    // Proof of tampering quarantines it: nothing, though it affirms again.
    standing.after(
        appraise(
            &pinned,
            &[IMAGE],
            Answer::Refuted("a log was changed".to_owned()),
        ),
        None,
        "2026-12-15T21:02:00Z".to_owned(),
    );
    standing.after(
        appraise(
            &pinned,
            &[IMAGE],
            Answer::Verified(verified(pinned.clone(), IMAGE)),
        ),
        Some([3; 32]),
        "2026-12-15T21:03:00Z".to_owned(),
    );
    assert!(!holds(&standing));
}

#[test]
fn only_an_affirming_unquarantined_member_is_known_by_its_certificate() {
    use std::collections::BTreeMap;
    let state = |tier: &str, quarantined: bool| {
        format!(
            "tier: {tier}\ncertificate: sha256:ab\npermission:\n  - x:inference.Ask\nquarantined: {quarantined}\nsource: cluster/cluster.Member.v1.configuration/node-2\n"
        )
    };
    let one = |spec: String| crate::by_certificate(&BTreeMap::from([("node-2".to_owned(), spec)]));
    assert_eq!(
        one(state("affirming", false)).get("sha256:ab"),
        Some(&("node-2".to_owned(), vec!["x:inference.Ask".to_owned()]))
    );
    assert!(one(state("affirming", true)).is_empty());
    assert!(one(state("contraindicated", false)).is_empty());
    assert!(one("tier: affirming\nquarantined: false\n".to_owned()).is_empty());
}

#[test]
fn an_image_its_organization_stamped_is_vouched_for_as_its_own() {
    let other = [8; 32];
    let shown = |release| Verified {
        release,
        ..verified(key(1), other)
    };
    // Another board's image, stamped by the organization: affirming, and
    // the state names its release.
    let stamped = appraise(
        &key(1),
        &[IMAGE],
        Answer::Verified(shown(Some(Ok("jetson-7/jetson".to_owned())))),
    );
    assert_eq!(stamped.tier, Tier::Affirming);
    assert_eq!(stamped.release.as_deref(), Some("jetson-7/jetson"));
    // A stamp that didn't hold says why, and doesn't quarantine.
    let refused = appraise(
        &key(1),
        &[IMAGE],
        Answer::Verified(shown(Some(Err(
            "its stamp names another image than the one it booted".to_owned(),
        )))),
    );
    assert_eq!(refused.tier, Tier::Contraindicated);
    assert!(
        refused
            .reason
            .ends_with("its stamp names another image than the one it booted"),
        "{}",
        refused.reason
    );
    assert!(!refused.tampered);
    // No stamp at all, on an image not its own.
    let bare = appraise(&key(1), &[IMAGE], Answer::Verified(shown(None)));
    assert_eq!(bare.tier, Tier::Contraindicated);
    assert!(bare.reason.contains("showed no stamp"), "{}", bare.reason);
    // A stamp never stands in for the pinned key.
    let posing = appraise(
        &key(2),
        &[IMAGE],
        Answer::Verified(shown(Some(Ok("jetson-7/jetson".to_owned())))),
    );
    assert!(posing.tampered);
}

#[test]
fn only_an_affirming_unquarantined_member_is_reachable_pinned_to_its_certificate() {
    use std::collections::BTreeMap;
    let hex = crate::hex(&key(1));
    let documents = config::parse(&format!(
        "{}---\n{}",
        document("a", "10.0.0.1:50000", &hex),
        document("b", "10.0.0.2:50000", &crate::hex(&key(2)))
    ))
    .unwrap();
    let digest = "ab".repeat(32);
    let states = BTreeMap::from([
        (
            "a".to_owned(),
            format!("tier: affirming\ncertificate: sha256:{digest}\nquarantined: false\n"),
        ),
        (
            "b".to_owned(),
            format!("tier: affirming\ncertificate: sha256:{digest}\nquarantined: true\n"),
        ),
    ]);
    assert_eq!(
        crate::reachable(&states, &documents),
        vec![store::carry::Member {
            name: "a".to_owned(),
            address: "10.0.0.1:50000".to_owned(),
            certificate: [0xab; 32],
        }]
    );
}

#[test]
fn a_node_knows_which_member_it_is_by_its_own_key() {
    let documents = config::parse(&format!(
        "{}---\n{}",
        document("rosey", "10.0.0.1:50000", &crate::hex(&key(1))),
        document("conception", "10.0.0.2:50000", &crate::hex(&key(2)))
    ))
    .unwrap();
    let members = crate::members(&documents);
    let mine = crate::itself(&key(2), &members).text();
    assert!(
        mine.lines().any(|line| line == "name: conception"),
        "{mine}"
    );
    assert!(
        mine.lines()
            .any(|line| line == "source: cluster/cluster.Member.v1.configuration/conception")
    );
    let stranger = crate::itself(&key(3), &members).text();
    assert!(!stranger.lines().any(|line| line.starts_with("name:")));
    assert!(stranger.ends_with("source: kernel\n"));
}

#[test]
fn cluster_kind_claims_with_its_schema() {
    let store = store::Store::new();
    let w = store.writer();
    let intents = crate::owner().intents();
    assert_eq!(intents.len(), 1);
    for (collection, schema) in intents {
        store
            .claim_intent(w, std::slice::from_ref(&collection), None, &schema)
            .unwrap();
        let key = store::Key::new(
            &collection.namespace,
            &format!("{}.schema", collection.r#type),
            config::ONLY,
        );
        let published = String::from_utf8(
            store
                .get(&key)
                .expect("schema present right after claim")
                .spec,
        )
        .unwrap();
        assert_eq!(published, format!("class: intent\n{schema}"));
        store::described::published(&published).unwrap();
    }
}
