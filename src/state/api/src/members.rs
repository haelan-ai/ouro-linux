// SPDX-License-Identifier: MPL-2.0

//! What another node may do here: the permissions its signed
//! `cluster.Member.v1.configuration` document lists, as the cluster plugin publishes them
//! on the member's observed state (`permission=` lines), there only while
//! it affirms and isn't quarantined, and found by the certificate its
//! session showed (`certificate=sha256:`). Kept current from a watch, so
//! each call reads it at once. A node no member's state names holds
//! nothing here; it may still attest, as every node may, which is how the
//! cluster appraises a newcomer.

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex, OnceLock},
    thread,
    time::Duration,
};

use store::{SOCKET, client};

/// A member as this node knows it: its name, and what it may do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub name: String,
    pub permissions: Vec<String>,
}

type Known = Arc<Mutex<BTreeMap<String, Member>>>;

static KNOWN: OnceLock<Known> = OnceLock::new();

/// The member whose session showed `certificate`, if one affirms here, not
/// quarantined.
pub fn of(certificate: &[u8]) -> Option<Member> {
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA256, certificate);
    let line = format!("sha256:{}", release::hex(digest.as_ref()));
    KNOWN
        .get()?
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .get(&line)
        .cloned()
}

/// Starts keeping the members current, once.
pub fn follow() {
    KNOWN.get_or_init(|| {
        let known = Known::default();
        let kept = Arc::clone(&known);
        thread::spawn(move || watch(&kept));
        known
    });
}

fn watch(kept: &Known) {
    let collection = store::Collection::new("cluster", "cluster.Member.v1.state");
    loop {
        let watched = client::Client::connect_waiting(SOCKET, Duration::from_secs(30))
            .and_then(|store| store.watch(&collection));
        let Ok(mut watch) = watched else {
            thread::sleep(Duration::from_secs(1));
            continue;
        };
        let mut all: BTreeMap<String, String> = BTreeMap::new();
        while let Ok(event) = watch.next_event() {
            match event {
                store::Event::Snapshot(records) => {
                    all = records
                        .into_iter()
                        .map(|r| {
                            (
                                r.key.id.clone(),
                                String::from_utf8_lossy(&r.spec).into_owned(),
                            )
                        })
                        .collect();
                }
                store::Event::Created(r) | store::Event::Updated(r) => {
                    all.insert(
                        r.key.id.clone(),
                        String::from_utf8_lossy(&r.spec).into_owned(),
                    );
                }
                store::Event::Deleted(r) => {
                    all.remove(&r.key.id);
                }
                _ => {}
            }
            *kept.lock().unwrap_or_else(|p| p.into_inner()) = cluster::by_certificate(&all)
                .into_iter()
                .map(|(certificate, (name, permissions))| {
                    (certificate, Member { name, permissions })
                })
                .collect();
        }
        // The watch ended, as when the store restarts: nothing is known
        // until it's read again.
        kept.lock().unwrap_or_else(|p| p.into_inner()).clear();
    }
}
