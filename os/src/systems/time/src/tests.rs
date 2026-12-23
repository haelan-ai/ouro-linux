// SPDX-License-Identifier: MPL-2.0

//! The time namespace's config, judged by the same harness as the
//! network's: documents drawn from `Sync`'s schema, with the property
//! that whatever is accepted is something the plugin can ask, and that
//! it is accepted again at boot.

use harness::{
    judge::{Judge, saved},
    property,
    sample::{self, Pool},
    world::World,
};

use crate::{configured, owner};

fn judge() -> Judge {
    Judge {
        owner: owner(),
        validate: |_| Ok(()),
    }
}

/// What expressions can read: a lease that names a time server.
fn world() -> World {
    let mut world = World::default();
    world.set("network.Lease.v1.state", "eth0", "timeserver", "10.0.2.2");
    world
}

fn pool() -> Pool {
    Pool::default().references(world().references())
}

/// A server the plugin can ask: an IPv4 address, or a DNS name it can
/// look up.
fn askable(server: &str) -> bool {
    let label = |part: &str| {
        (1..=63).contains(&part.len())
            && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !part.starts_with('-')
            && !part.ends_with('-')
    };
    server.parse::<std::net::Ipv4Addr>().is_ok()
        || (server.len() <= 253 && server.split('.').all(label))
}

#[test]
fn accepted_servers_can_be_asked() {
    property(
        "accepted time servers can be asked",
        |rng| sample::documents(rng, &owner().kinds(), &pool(), 1, true),
        |edit| {
            let Ok(expanded) = judge().judge(&edit.0, &world()) else {
                return Ok(());
            };
            let servers = configured(&expanded).unwrap_or_default();
            match servers.iter().find(|s| !askable(s)) {
                Some(server) => Err(format!(
                    "accepted {server:?}, which is neither an address nor a name"
                )),
                None => Ok(()),
            }
        },
    );
}

#[test]
fn accepted_config_is_accepted_again_at_boot() {
    property(
        "accepted config is accepted again at boot",
        |rng| sample::documents(rng, &owner().kinds(), &pool(), 1, false),
        |edit| {
            if judge().judge(&edit.0, &world()).is_err() {
                return Ok(());
            }
            let saved = config::parse(&saved(&edit.0))
                .map_err(|why| format!("the saved config doesn't parse: {why}"))?;
            // At boot, the leases come from config applied in the same breath.
            judge()
                .judge(&saved, &World::default())
                .map(drop)
                .map_err(|why| format!("refused at boot: {why}"))
        },
    );
}

#[test]
fn time_kind_claims_with_its_schema() {
    let store = store::Store::new();
    let w = store.writer();
    let intents = owner().intents();
    assert_eq!(intents.len(), 1);
    for (collection, schema) in intents {
        store
            .claim_intent(w, std::slice::from_ref(&collection), None, &schema)
            .unwrap();
        let key = store::Key::new(
            collection.namespace(),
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

mod polls {
    use std::{sync::Arc, time::Duration};

    use config::observation::Criterion;
    use store::{Key, Phase, Read, Record};

    use crate::{
        NAMESPACE, SYNC,
        poll::{Poll, Polls, SYNC_MARKS, SYNC_STATE, SYNCED, Servers},
    };

    fn record(kind: &str, version: u64, spec: &str) -> Record {
        Record {
            key: Key::new(NAMESPACE, kind, config::ONLY),
            version,
            spec: spec.as_bytes().to_vec(),
            phase: Phase::Active,
            finalizers: vec![],
        }
    }

    fn servers(version: u64, dns: bool) -> Servers {
        let r = record(SYNC, version, "servers:\n  - time.example.test\n");
        Servers::new(
            vec!["time.example.test".into()],
            r.key.to_string(),
            dns,
            Some(&r),
        )
    }

    fn complete(polls: &mut Polls, asked: &Arc<Servers>, synced: bool) -> Read {
        polls
            .complete(asked, || Poll {
                fields: vec![(
                    config::field!(SYNCED, "synced"),
                    u8::from(synced).to_string(),
                )],
                delay: Duration::ZERO,
                stepped: false,
            })
            .unwrap();
        let (state, condition) = polls.report().unwrap();
        assert_eq!(*condition, synced);
        Read::of(&state.to_bytes())
    }

    #[test]
    fn a_step_reports_the_adjustment_and_leaves_the_check_to_the_next_poll() {
        let mut polls = Polls::default();
        let asked = polls.configure(servers(7, true)).unwrap();
        let delay = polls.complete(&asked, || Poll {
            fields: vec![
                (config::field!(SYNCED, "synced"), "0".into()),
                (config::field!(SYNCED, "offset"), "0.250000".into()),
            ],
            delay: Duration::ZERO,
            stepped: true,
        });
        assert_eq!(delay, Some(Duration::ZERO));
        let (report, synced) = polls.report().unwrap();
        assert!(!*synced);
        let state = Read::of(&report.to_bytes());
        assert!(state.holds(&[("synced", "0"), ("offset", "0.250000")]));
        assert_eq!(state.get("observation"), None);
        assert_eq!(state.get("revision"), None);

        // The same delay and synced value can also accompany a real failure.
        let failed = complete(&mut polls, &asked, false);
        assert!(failed.holds(&[("synced", "0"), ("revision", "7"), ("observation", "1")]));
        let confirmed = complete(&mut polls, &asked, true);
        assert!(confirmed.holds(&[("synced", "1"), ("revision", "7"), ("observation", "2")]));
    }

    #[test]
    fn completed_polls_under_one_revision_have_distinct_numbers() {
        let mut polls = Polls::default();
        let asked = polls.configure(servers(7, true)).unwrap();
        assert!(polls.report().is_none());
        let failure = complete(&mut polls, &asked, false);
        assert!(failure.holds(&[("synced", "0"), ("revision", "7"), ("observation", "1")]));
        assert!(polls.configure(servers(7, true)).is_none());
        let success = complete(&mut polls, &asked, true);
        assert!(success.holds(&[
            ("synced", "1"),
            ("observation", "2"),
            ("servers", "time.example.test")
        ]));

        let schema = record(
            &format!("{SYNC_STATE}.schema"),
            1,
            &format!("class: state\n{}", SYNCED.published(&[], SYNC_MARKS)),
        );
        let row = record(SYNC_STATE, 1, &polls.report().unwrap().0.text());
        let criterion = Criterion::declared(row.key.clone(), "synced", &schema).unwrap();
        let source = Key::only(SYNC).to_string();
        assert_eq!(criterion.confirmation(&row, &source, 7), Some(2));
        assert_eq!(criterion.confirmation(&row, &source, 8), None);

        let later = complete(&mut polls, &asked, true);
        assert_eq!(later.get("observation"), Some("3"));
    }

    #[test]
    fn an_edit_with_the_same_servers_supersedes_the_poll_before_correction() {
        let mut polls = Polls::default();
        let old = polls.configure(servers(7, true)).unwrap();
        complete(&mut polls, &old, true);
        let new = polls.configure(servers(8, true)).unwrap();
        assert!(
            polls
                .complete(&old, || panic!("corrected a stale clock sample"))
                .is_none()
        );
        assert!(polls.report().is_none());
        let next = complete(&mut polls, &new, false);
        assert!(next.holds(&[("synced", "0"), ("revision", "8"), ("observation", "1")]));
    }

    #[test]
    fn waiting_for_dns_does_not_count_a_poll_or_reset_the_sequence() {
        let mut polls = Polls::default();
        let old = polls.configure(servers(7, true)).unwrap();
        complete(&mut polls, &old, true);
        let waiting = polls.configure(servers(7, false)).unwrap();
        let state = complete(&mut polls, &waiting, false);
        assert_eq!(state.get("observation"), None);
        assert_eq!(state.get("revision"), None);
        let ready = polls.configure(servers(7, true)).unwrap();
        assert!(
            polls
                .complete(&old, || panic!("old input reused"))
                .is_none()
        );
        assert_eq!(
            complete(&mut polls, &ready, true).get("observation"),
            Some("2")
        );
    }

    #[test]
    fn unverified_inputs_never_claim_a_revision() {
        let r = record(SYNC, 7, "servers:\n  - other.example.test\n");
        for input in [
            servers(0, true),
            Servers::new(
                vec!["time.example.test".into()],
                r.key.to_string(),
                true,
                Some(&record(
                    SYNC,
                    7,
                    "servers:\n  - ${lab.Server.v1.state#name}\n",
                )),
            ),
            Servers::new(
                vec!["time.example.test".into()],
                r.key.to_string(),
                true,
                Some(&r),
            ),
            Servers::new(
                vec!["time.example.test".into()],
                "kernel".into(),
                true,
                None,
            ),
            Servers::new(
                vec!["time.example.test".into()],
                "network.Lease.v1.state/eth0".into(),
                true,
                None,
            ),
        ] {
            let mut polls = Polls::default();
            let asked = polls.configure(input).unwrap();
            let state = complete(&mut polls, &asked, true);
            assert_eq!(state.get("observation"), None);
            assert_eq!(state.get("revision"), None);
        }
    }
}
