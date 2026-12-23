// SPDX-License-Identifier: MPL-2.0

//! Each member's result for each envelope (`cluster::envelopes`): this
//! node's own, from its heads, vouched for by its TPM; and every other
//! member's, read through the carrier from whichever members it reaches,
//! kept once its vouch verifies against the key that member's Member
//! document pins. So a member learns how a rollout stands from its
//! neighbors, and none can report for another.

use std::{
    collections::BTreeMap,
    sync::Arc,
    thread,
    time::{Duration, SystemTime},
};

use cluster::{
    RESULT_STATE,
    envelopes::{Outcome, newer},
};
use controller::Trigger;
use store::{Collection, SOCKET, TRUST_SOCKET, client::Client, member_socket};

use crate::{Shared, lock};

/// How often it looks.
const EVERY: Duration = Duration::from_secs(5);

/// Runs for as long as the program does, pulling `trigger` when the
/// results change, for the controller to publish them.
pub fn run(shared: Arc<Shared>, trigger: Trigger) {
    thread::spawn(move || {
        let mut said = String::new();
        loop {
            match round(&shared) {
                Ok(true) => {
                    if !trigger.pull() {
                        return;
                    }
                }
                Ok(false) => {}
                Err(why) => {
                    if why != said {
                        println!("cluster: results: {why}");
                        said = why;
                    }
                }
            }
            thread::sleep(EVERY);
        }
    });
}

/// One look: whether the results changed.
fn round(shared: &Shared) -> Result<bool, String> {
    let Some(key) = lock(&shared.key).clone() else {
        return Ok(false);
    };
    let members = lock(&shared.members).0.clone();
    let Some(me) = members
        .iter()
        .find(|m| m.key == key)
        .map(|m| m.name.clone())
    else {
        return Ok(false);
    };
    let held = lock(&shared.results).clone();
    let mut results: BTreeMap<String, (Outcome, store::Written)> = BTreeMap::new();

    // Its own, one an envelope it holds a head of.
    let mut store = Client::connect(SOCKET).map_err(|err| err.to_string())?;
    for head in store
        .list(&Collection::new("config", "config.Envelope.v1.state"))
        .map_err(|err| err.to_string())?
    {
        let spec = String::from_utf8_lossy(&head.spec).into_owned();
        let read = store::Read::of(spec.as_bytes());
        let field = |name: &str| read.get(name).map(str::to_owned);
        // The serial its phase is about: a waiting one's, else the head's.
        let about = |name: &str| field(&format!("target-{name}")).or_else(|| field(name));
        let (Some(serial), Some(header), Some(content)) = (
            about("serial").and_then(|s| s.parse().ok()),
            about("header"),
            about("content"),
        ) else {
            continue;
        };
        let mut outcome = Outcome {
            member: me.clone(),
            envelope: head.key.id.clone(),
            serial,
            header,
            content,
            phase: field("phase").unwrap_or_else(|| "applied".to_owned()),
            why: field("why"),
            since: store::utc(SystemTime::now()),
        };
        let id = outcome.id();
        // Vouched for once for what it says; its time is when it first said it.
        if let Some((before, spec)) = held.get(&id)
            && before.statement() == outcome.statement()
        {
            results.insert(id, (before.clone(), spec.clone()));
            continue;
        }
        let evidence = attest::Evidence::from(
            Client::connect_waiting(TRUST_SOCKET, Duration::from_secs(10))
                .map_err(|err| err.to_string())?
                .vouch(&outcome.statement())
                .map_err(|err| format!("vouching for {id}: {err}"))?,
        );
        outcome.since = store::utc(SystemTime::now());
        let spec = outcome.state(&evidence.quote);
        results.insert(id, (outcome, spec));
    }

    // Every other member's, as the members it reaches hold them.
    let pinned: BTreeMap<String, Vec<u8>> = members
        .iter()
        .map(|m| (m.name.clone(), m.key.clone()))
        .collect();
    for (id, (outcome, spec)) in &held {
        if outcome.member != me && pinned.contains_key(&outcome.member) {
            results.insert(id.clone(), (outcome.clone(), spec.clone()));
        }
    }
    let reached: Vec<String> = lock(&shared.standings)
        .iter()
        .filter(|(_, s)| s.certificate.is_some() && !s.quarantined)
        .map(|(name, _)| name.clone())
        .collect();
    for member in reached {
        let Ok(mut peer) = Client::connect(member_socket(&member)) else {
            continue;
        };
        peer.set_timeout(Some(Duration::from_secs(10)));
        let Ok(records) = peer.list(&Collection::new(cluster::NAMESPACE, RESULT_STATE)) else {
            continue;
        };
        for record in records {
            let Some((outcome, quote)) = Outcome::read(&String::from_utf8_lossy(&record.spec))
            else {
                continue;
            };
            if outcome.member == me {
                continue;
            }
            let Some(key) = pinned.get(&outcome.member) else {
                continue;
            };
            let id = outcome.id();
            if !newer(&outcome, results.get(&id).map(|(o, _)| o)) {
                continue;
            }
            // Only what the member's own TPM said.
            if attest::verify_vouched(&quote, &outcome.statement()).as_ref() != Ok(key) {
                continue;
            }
            let spec = outcome.state(&quote);
            results.insert(id, (outcome, spec));
        }
    }
    let changed = results != held;
    *lock(&shared.results) = results;
    Ok(changed)
}
