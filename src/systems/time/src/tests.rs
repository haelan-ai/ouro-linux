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
