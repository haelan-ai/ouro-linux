// SPDX-License-Identifier: MPL-2.0

//! The cluster system's members program: asks each member of the node's
//! cluster to attest, appraises what it sends, and publishes the result.
//!
//! It owns the `cluster` namespace and its one kind, `Member`, which the
//! organization's config signers apply alike on every member:
//!
//! ```yaml
//! api:
//!   namespace: cluster
//!   kind: Member
//!   version: v1
//!   facet: configuration
//! spec:
//!   name: node-2
//!   address: 10.0.0.2:50000
//!   key: 04ab…   # its TPM's attestation key, as ouro pins it
//! ```
//!
//! A node finds itself in the list by its own attestation key, which it
//! learns by attesting to itself through the store, and asks every other
//! member. It reaches a member's api over mutual TLS as the node it is,
//! with the certificate the node CA gave it at install, and checks the
//! member's the same way, by the node CA stamped into its own image. It
//! sends a fresh nonce, which the member's TPM quotes with the session's
//! exporter value, so the quote can't have been relayed from another
//! session; has trust verify the evidence that comes back, and
//! appraises it (`cluster::appraise`): affirming when the key is the one
//! pinned and the image is one this node vouches for, which so far is the
//! image it booted itself. It publishes each member's result as
//! `cluster.Member.v1.state/<name>`, and whether this node can appraise
//! at all, knowing itself and holding its identity, as the namespace's
//! condition `appraising`: a member down is that member's state, never
//! this node's readiness. A member whose evidence proves tampering is
//! quarantined by this node until its document changes.
//!
//! Members are asked when the plugin starts, when the documents change,
//! and every minute; one that didn't answer, every ten seconds.

mod results;

use std::{
    collections::BTreeMap,
    error::Error,
    fs::File,
    io::{self, Read},
    path::Path,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    thread,
    time::{Duration, SystemTime},
};

use cluster::{
    APPRAISING, Answer, Appraisal, CANDIDATE_STATE, CANDIDATES, Candidate, HEARD, MEMBER_STATE,
    MEMBERS, Member, NAMESPACE, RESULT_STATE, RESULTS, SELF_STATE, SELVES, Sighting, Standing,
    Tier, appraise, candidate, identity, members, owner, sightings,
};
use controller::{Controller, Trigger};
use store::{Collection, Key, SOCKET, TRUST_SOCKET, client::Client};

/// How often members are asked, and one that didn't answer.
const EVERY: Duration = Duration::from_secs(60);
const AGAIN: Duration = Duration::from_secs(10);

/// How long a member has to answer.
const TIMEOUT: Duration = Duration::from_secs(10);

/// What the controller and the thread that asks share.
#[derive(Default)]
struct Shared {
    /// The members config names, and whether they changed since the thread
    /// last looked.
    members: Mutex<(Vec<Member>, bool)>,
    changed: Condvar,
    /// Each other member's standing, by name.
    standings: Mutex<BTreeMap<String, Standing>>,
    /// Whether this node can appraise, and why not: `None` until it has
    /// tried.
    appraising: Mutex<Option<(bool, String)>>,
    /// The nodes heard announcing the API that aren't members, which the
    /// thread attests; a change sets the members' flag, to wake it.
    sightings: Mutex<Vec<Sighting>>,
    /// Each as appraised, by its ID.
    candidates: Mutex<BTreeMap<String, Candidate>>,
    /// This node's attestation key, once it has attested to itself.
    key: Mutex<Option<Vec<u8>>>,
    /// Each member's result for each envelope, checked, by its ID, with
    /// its record.
    results: Mutex<BTreeMap<String, (cluster::envelopes::Outcome, store::Written)>>,
}

#[derive(Default)]
struct Cluster {
    shared: Arc<Shared>,
}

/// This node, as it knows itself: its attestation key and the image it
/// booted.
struct Itself {
    key: Vec<u8>,
    image: [u8; 32],
}

impl Controller for Cluster {
    fn name(&self) -> &str {
        "cluster"
    }

    /// Config, and the nodes the network plugin heard announcing the API.
    fn inputs(&self) -> Vec<Collection> {
        let mut inputs = owner().inputs();
        inputs.push(Collection::new(HEARD.0, HEARD.1));
        inputs
    }

    fn intents(&self) -> Vec<(Collection, String)> {
        owner().intents()
    }

    /// Its observed state's fields: what an appraisal found are facts;
    /// when it ran, and the history it saw, move on their own.
    fn described(&self) -> Vec<(Collection, String)> {
        vec![
            (
                Collection::new(NAMESPACE, MEMBER_STATE),
                MEMBERS.published(&[], MEMBER_MARKS),
            ),
            (
                Collection::new(NAMESPACE, CANDIDATE_STATE),
                CANDIDATES.published(&[], CANDIDATE_MARKS),
            ),
            (
                Collection::new(NAMESPACE, SELF_STATE),
                SELVES.published(&[], SELF_MARKS),
            ),
            (
                Collection::new(NAMESPACE, RESULT_STATE),
                RESULTS.published(&[], RESULT_MARKS),
            ),
        ]
        .into_iter()
        .chain(owner().described())
        .collect()
    }

    /// Asks on a thread of its own, so a member slow to answer never
    /// holds up config, and runs the controller again after each round to
    /// publish it.
    fn start(&mut self, trigger: Trigger) {
        results::run(Arc::clone(&self.shared), trigger.clone());
        let shared = Arc::clone(&self.shared);
        thread::spawn(move || {
            let mut itself = None;
            let mut identified = None;
            loop {
                let members = {
                    let mut members = lock(&shared.members);
                    members.1 = false;
                    members.0.clone()
                };
                let found = itself.get_or_insert_with(knowing);
                if let Ok(me) = &found {
                    *lock(&shared.key) = Some(me.key.clone());
                }
                let credentials = identified.get_or_insert_with(identity::credentials);
                let mut round = BTreeMap::new();
                for member in members {
                    if let Ok(me) = &found
                        && me.key == member.key
                    {
                        continue;
                    }
                    let (appraisal, certificate) = match (&found, &credentials) {
                        (Err(why), _) => (
                            silent(format!("this node can't attest itself: {why}")),
                            None,
                        ),
                        (_, Err(why)) => {
                            (silent(format!("this node has no identity: {why}")), None)
                        }
                        (Ok(me), Ok(credentials)) => {
                            let (answer, certificate) = ask(&member, credentials);
                            (appraise(&member.key, &[me.image], answer), certificate)
                        }
                    };
                    round.insert(member.name.clone(), (member, appraisal, certificate));
                }
                // Then each node heard that isn't one of them.
                let heard = lock(&shared.sightings).clone();
                let mut candidates = BTreeMap::new();
                if let (Ok(me), Ok(credentials)) = (&found, &credentials) {
                    let time = store::utc(SystemTime::now());
                    for sighting in heard {
                        let stranger = Member {
                            name: sighting.name.clone(),
                            address: sighting.address.clone(),
                            key: Vec::new(),
                            permissions: Vec::new(),
                        };
                        let (appraisal, key) =
                            candidate(&[me.image], ask(&stranger, credentials).0);
                        // Itself, or a member at another address: not a candidate.
                        let known = |key: &Vec<u8>| {
                            *key == me.key || round.values().any(|(m, _, _)| m.key == *key)
                        };
                        if key.as_ref().is_some_and(known) {
                            continue;
                        }
                        let candidate = Candidate {
                            sighting,
                            appraisal,
                            key,
                            appraised: time.clone(),
                        };
                        candidates.insert(candidate.id(fingerprint), candidate);
                    }
                }
                *lock(&shared.candidates) = candidates;
                *lock(&shared.appraising) = Some(match (&found, &credentials) {
                    (Ok(_), Ok(_)) => (true, String::new()),
                    (Err(why), _) => (false, format!("it can't attest itself: {why}")),
                    (_, Err(why)) => (false, format!("it has no identity: {why}")),
                });
                // Learn about itself again next round if it couldn't now.
                if found.is_err() {
                    itself = None;
                }
                if credentials.is_err() {
                    identified = None;
                }
                let next = {
                    let mut standings = lock(&shared.standings);
                    standings.retain(|name, _| round.contains_key(name));
                    let time = store::utc(SystemTime::now());
                    for (name, (member, appraisal, certificate)) in round {
                        let standing = standings
                            .entry(name)
                            .or_insert_with(|| Standing::admitted(member.clone()));
                        // A changed document admits the member again.
                        if standing.member != member {
                            *standing = Standing::admitted(member);
                        }
                        standing.after(appraisal, certificate, time.clone());
                    }
                    if standings.values().any(|s| s.appraisal.tier == Tier::None) {
                        AGAIN
                    } else {
                        EVERY
                    }
                };
                if !trigger.pull() {
                    return;
                }
                let members = lock(&shared.members);
                let _ = shared
                    .changed
                    .wait_timeout_while(members, next, |members| !members.1);
            }
        });
    }

    fn reconcile(&mut self, store: &mut Client) -> Result<(), Box<dyn Error>> {
        let owner = owner();
        owner.run(store, |_| Ok(()))?;
        let members = members(&owner.documents(store, |_| Ok(()))?);
        {
            let mut shared = lock(&self.shared.members);
            if shared.0 != members {
                *shared = (members.clone(), true);
                self.shared.changed.notify_one();
            }
        }

        // The nodes heard announcing the API, not at a member's address.
        let heard: Vec<(String, String)> = store
            .list(&Collection::new(HEARD.0, HEARD.1))?
            .into_iter()
            .map(|record| {
                (
                    record.key.id,
                    String::from_utf8_lossy(&record.spec).into_owned(),
                )
            })
            .collect();
        let mut seen = sightings(&heard);
        seen.retain(|sighting| {
            !members
                .iter()
                .any(|member| member.address == sighting.address)
        });
        if *lock(&self.shared.sightings) != seen {
            *lock(&self.shared.sightings) = seen;
            lock(&self.shared.members).1 = true;
            self.shared.changed.notify_one();
        }
        let candidates = lock(&self.shared.candidates).clone();
        let published: Vec<(String, store::Written)> = candidates
            .iter()
            .map(|(id, candidate)| (id.clone(), candidate.state()))
            .collect();
        publish(store, CANDIDATE_STATE, &published)?;

        let standings: Vec<(String, store::Written)> = lock(&self.shared.standings)
            .iter()
            .map(|(name, standing)| (name.clone(), standing.state()))
            .collect();
        publish(store, MEMBER_STATE, &standings)?;
        // This node, by its own key: which member it is, if one.
        let me: Vec<(String, store::Written)> = lock(&self.shared.key)
            .as_deref()
            .map(|key| ("default".to_owned(), cluster::itself(key, &members)))
            .into_iter()
            .collect();
        publish(store, SELF_STATE, &me)?;
        let results: Vec<(String, store::Written)> = lock(&self.shared.results)
            .iter()
            .map(|(id, (_, spec))| (id.clone(), spec.clone()))
            .collect();
        publish(store, RESULT_STATE, &results)?;
        let (status, reason) = lock(&self.shared.appraising)
            .clone()
            .unwrap_or_else(|| (false, "it hasn't tried yet".to_owned()));
        cluster::NAMESPACE_DESCRIBED.describe(store, &[cluster::APPRAISING_CONDITION])?;
        // About this node alone: its own key and image, as it publishes
        // them.
        let itself = [format!("{NAMESPACE}/{SELF_STATE}/default")];
        store.set_condition_from(NAMESPACE, APPRAISING, status, &reason, &itself)?;
        Ok(())
    }
}

/// Publishes `records` (ID, spec) as the records of `r#type`, the only
/// ones: each written where it changed, and the rest deleted.
fn publish(
    store: &mut Client,
    r#type: &str,
    records: &[(String, store::Written)],
) -> Result<(), Box<dyn Error>> {
    for (id, spec) in records {
        let key = Key::new(NAMESPACE, r#type, id);
        match store.get(&key)? {
            None => drop(store.create(key, spec.clone())?),
            Some(published) if published.spec != spec.to_bytes() => {
                drop(store.update(&key, published.version, spec.clone())?);
            }
            Some(_) => {}
        }
    }
    for published in store.list(&Collection::new(NAMESPACE, r#type))? {
        if !records.iter().any(|(id, _)| *id == published.key.id) {
            store.delete(&published.key, published.version)?;
        }
    }
    Ok(())
}

/// The SHA-256 of `key`, through trust, for a candidate's ID; zeros if
/// trust can't say, which only gives a worse ID.
fn fingerprint(key: &[u8]) -> [u8; 32] {
    Client::connect_waiting(TRUST_SOCKET, TIMEOUT)
        .ok()
        .and_then(|mut trust| trust.sha256(&mut &key[..]).ok())
        .unwrap_or_default()
}

/// What came of asking `member` to attest, as this node with
/// `credentials`: its evidence, checked by trust; and when it verified, the
/// SHA-256 of the certificate the member showed in the session the quote
/// was bound to.
fn ask(member: &Member, credentials: &pki::Credentials) -> (Answer, Option<[u8; 32]>) {
    let nonce = match nonce() {
        Ok(nonce) => nonce,
        Err(err) => return (Answer::Silent(format!("making a nonce: {err}")), None),
    };
    // The evidence, and the exporter value and certificate of the session
    // it came over: the member's TPM quoted the exporter with the nonce.
    let (evidence, exporter, certificate) =
        match Client::connect_tls(&member.address, credentials, Some(TIMEOUT)).and_then(
            |mut peer| {
                let evidence =
                    attest::Evidence::from(peer.attest(&nonce).map_err(io::Error::other)?);
                Ok((evidence, peer.exporter(), peer.certificate()))
            },
        ) {
            Ok(answered) => answered,
            Err(err) => {
                let why = format!("asking {}: {err}", member.address);
                return (Answer::Silent(why), None);
            }
        };
    match Client::connect_waiting(TRUST_SOCKET, TIMEOUT)
        .map_err(|err| err.to_string())
        .and_then(|mut trust| {
            let verified = trust
                .verify_evidence(evidence.into(), &nonce, &exporter)
                .map_err(|err| err.to_string())?
                .map(attest::Verified::from);
            let shown = match certificate.is_empty() {
                true => None,
                false => Some(
                    trust
                        .sha256(&mut &certificate[..])
                        .map_err(|err| err.to_string())?,
                ),
            };
            Ok((verified, shown))
        }) {
        Ok((Ok(verified), shown)) => (Answer::Verified(verified), shown),
        Ok((Err(why), _)) => (Answer::Refuted(why), None),
        // trust didn't answer: nothing is known of the member.
        Err(why) => (Answer::Silent(format!("asking trust: {why}")), None),
    }
}

/// This node's own key and image, from its own attestation, through the
/// store and trust as any member's.
fn knowing() -> Result<Itself, String> {
    let nonce = nonce().map_err(|err| format!("making a nonce: {err}"))?;
    let evidence = attest::Evidence::from(
        Client::connect(SOCKET)
            .map_err(|err| err.to_string())?
            .attest(&nonce)
            .map_err(|err| err.to_string())?,
    );
    let verified = Client::connect_waiting(TRUST_SOCKET, TIMEOUT)
        .map_err(|err| err.to_string())?
        // On the node's own socket there's no session, so no exporter.
        .verify_evidence(evidence.into(), &nonce, &[])
        .map_err(|err| err.to_string())?
        .map(attest::Verified::from)?;
    Ok(Itself {
        key: verified.key,
        image: verified.image.ok_or("its firmware measured no image")?,
    })
}

fn silent(why: String) -> Appraisal {
    appraise(&[], &[], Answer::Silent(why))
}

/// 32 random bytes, from the kernel.
fn nonce() -> io::Result<[u8; 32]> {
    let mut nonce = [0; 32];
    File::open("/dev/urandom")?.read_exact(&mut nonce)?;
    Ok(nonce)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn main() {
    controller::run(Cluster::default(), Path::new(SOCKET))
}

/// What of a candidate may leave the node in an anonymized export.
const CANDIDATE_MARKS: &[(&str, config::schema::Mark, &str)] = &[
    ("tier", config::schema::Mark::Shareable, "yes"),
    ("name", config::schema::Mark::Shareable, "stand-in hostname"),
    (
        "address",
        config::schema::Mark::Shareable,
        "stand-in address",
    ),
    ("key", config::schema::Mark::Shareable, "stand-in id"),
    ("image", config::schema::Mark::Shareable, "stand-in id"),
];

const RESULT_MARKS: &[(&str, config::schema::Mark, &str)] = &[
    (
        "member",
        config::schema::Mark::Shareable,
        "stand-in hostname",
    ),
    ("envelope", config::schema::Mark::Shareable, "yes"),
    ("serial", config::schema::Mark::Shareable, "yes"),
    ("phase", config::schema::Mark::Shareable, "yes"),
];

const SELF_MARKS: &[(&str, config::schema::Mark, &str)] = &[
    ("key", config::schema::Mark::Shareable, "stand-in id"),
    ("name", config::schema::Mark::Shareable, "stand-in hostname"),
];

/// What of a member may leave the node in an anonymized export: its tier
/// and quarantine as they are, and what names it, by a stand-in.
const MEMBER_MARKS: &[(&str, config::schema::Mark, &str)] = &[
    ("tier", config::schema::Mark::Shareable, "yes"),
    ("quarantined", config::schema::Mark::Shareable, "yes"),
    ("image", config::schema::Mark::Shareable, "stand-in id"),
    ("release", config::schema::Mark::Shareable, "yes"),
    ("history", config::schema::Mark::Shareable, "stand-in id"),
    (
        "certificate",
        config::schema::Mark::Shareable,
        "stand-in id",
    ),
];
