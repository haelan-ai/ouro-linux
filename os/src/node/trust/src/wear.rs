// SPDX-License-Identifier: MPL-2.0

//! The TPM's wear, made visible: TPMs don't say how often their flash has
//! been written, and a low-end one is rated for some 100,000 writes, so
//! trust counts its own. `trust.Tpm.v1.state`: who made the TPM
//! and its firmware, as it says itself (`manufacturer`, `vendor`,
//! `firmware`), so its rated endurance can be looked up; `nv-writes`, the
//! writes to its flash this boot (the history's hourly checkpoint);
//! `nv-writes-total`, over the node's life, kept across reboots as a
//! persisted record. The history's extends of its orderly index aren't
//! counted: they stay in the TPM's RAM, so they don't wear it, and the
//! history records each one already; counting them here made each a change
//! to this persisted record, which the history then recorded again. The
//! two counts are measurements, so a count that moved alone makes no change
//! the history records: it rides with the next change that records a fact,
//! and with the last one as the node goes down; else the hourly checkpoint
//! would checkpoint only its own count.

use std::{
    sync::atomic::{AtomicU64, Ordering},
    thread,
    time::Duration,
};

use config::schema::{Described, Nature, Observed, Shape};
use store::{Collection, Key, SOCKET, client::Client};

const TPM: &str = "trust.Tpm.v1.state";

static FLASH: AtomicU64 = AtomicU64::new(0);

/// The TPM's wear, described.
const WEAR: Described = Described::new(
    "trust.Tpm.v1.state",
    "the node's TPM: who made it, and how many times the node wrote its flash, this boot and over its life",
    &[
        Observed {
            name: "manufacturer",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the TPM's manufacturer, as it says",
        },
        Observed {
            name: "vendor",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "its vendor string, as it says",
        },
        Observed {
            name: "firmware",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "its firmware version, as it says",
        },
        Observed {
            name: "nv-writes",
            shape: Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            nature: Nature::Measurement,
            description: "writes to its flash this boot",
        },
        Observed {
            name: "nv-writes-total",
            shape: Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            nature: Nature::Measurement,
            description: "writes to its flash over the node's life",
        },
    ],
);

/// A write to the TPM's flash.
pub fn flash() {
    FLASH.fetch_add(1, Ordering::Relaxed);
}

/// Publishes the count once a minute while it changes, from the total the
/// history put back, once it has: `identity` is the TPM's own words.
pub fn publish(identity: (String, String, String)) {
    thread::spawn(move || {
        if let Err(err) = run(&identity) {
            println!("trust: publishing the TPM's wear failed: {err}");
        }
    });
}

fn run(identity: &(String, String, String)) -> Result<(), Box<dyn std::error::Error>> {
    let mut store = Client::connect_waiting(SOCKET, Duration::from_secs(30))?;
    // Give the store a writer as soon as we connect. Recovery can then
    // validate the saved counter in either startup order. Waiting for the
    // public change list here would hold the entire trial open, and a
    // read before claiming could mistake a pending counter for zero.
    store.claim_persisted_described(&[Collection::of(TPM)], true, &WEAR.published(&[], &[]))?;
    // The claim alone says nothing about whether a prior total exists.
    // Wait for history before reading it or publishing this boot's writes.
    let anchor = Key::only("history.Anchor.v1.state");
    while store.get(&anchor)?.is_none() {
        thread::sleep(Duration::from_secs(1));
    }
    let key = Key::only(TPM);
    let before: u64 = match store.get(&key)? {
        Some(record) => store::Read::of(&record.spec)
            .get("nv-writes-total")
            .ok_or("the saved TPM write counter has no lifetime total")?
            .parse()?,
        None => 0,
    };
    let mut said: Option<store::Written> = None;
    loop {
        let spec = spec(identity, before, FLASH.load(Ordering::Relaxed));
        if said.as_ref() != Some(&spec) {
            match store.get(&key)? {
                None => drop(store.create(key.clone(), spec.clone())?),
                Some(old) => drop(store.update(&key, old.version, spec.clone())?),
            }
            said = Some(spec);
        }
        thread::sleep(Duration::from_secs(60));
    }
}

/// The record: who made the TPM, and its flash writes, this boot's
/// (`flash`) and over its life (`before` them, plus these).
fn spec(identity: &(String, String, String), before: u64, flash: u64) -> store::Written {
    let (manufacturer, vendor, firmware) = identity;
    WEAR.write(
        &[
            (config::field!(WEAR, "manufacturer"), manufacturer.clone()),
            (config::field!(WEAR, "vendor"), vendor.clone()),
            (config::field!(WEAR, "firmware"), firmware.clone()),
            (config::field!(WEAR, "nv-writes"), flash.to_string()),
            (
                config::field!(WEAR, "nv-writes-total"),
                (before + flash).to_string(),
            ),
        ],
        "kernel",
    )
}

#[cfg(test)]
mod tests {
    use super::{WEAR, spec};

    #[test]
    fn only_a_write_to_the_flash_changes_the_record() {
        let identity = ("IFX".to_owned(), "SLB9672".to_owned(), "16.13".to_owned());
        let before = spec(&identity, 40, 1);
        // The history extending its orderly index touches nothing here: the
        // record is the same however many extends there are.
        assert_eq!(spec(&identity, 40, 1), before);
        let text = before.text();
        assert!(!text.contains("orderly"), "{text}");
        // A checkpoint is one write to the flash: one change.
        let after = spec(&identity, 40, 2);
        assert_ne!(after, before);
        let read = store::Read::of(&after.to_bytes());
        assert_eq!(read.get("nv-writes"), Some("2"), "{}", after.text());
        assert_eq!(read.get("nv-writes-total"), Some("42"), "{}", after.text());
    }

    #[test]
    fn the_counts_are_measurements_and_who_made_it_facts() {
        let measures = config::schema::measurements(&WEAR.published(&[], &[]));
        assert_eq!(
            measures.into_iter().collect::<Vec<_>>(),
            ["nv-writes", "nv-writes-total"]
        );
    }
}
