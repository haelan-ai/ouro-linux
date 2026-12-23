// SPDX-License-Identifier: MPL-2.0

//! Test the store's public operations as well as the instant between a
//! transport looking up the writer and the store taking the claim lock.
use super::*;
use crate::Key;

const ABOUT: &str = "description: Water at the roots.\n";
const REPORT: &str = "garden.Moisture.v1.state";

#[test]
fn matching_numbers_do_not_make_two_stores_the_same_issuer() {
    let here = Store::new();
    let there = Store::new();
    let local = here.writer();
    let foreign = there.writer();
    assert_eq!(local.0, foreign.0);
    assert_ne!(local, foreign);
    let key = Key::new("garden", REPORT, "bed");
    let report = key.collection();
    let batch = std::slice::from_ref(&report);
    assert!(here.claim_described(foreign, batch, ABOUT).is_err());
    here.claim_described(local, batch, ABOUT).unwrap();
    let value = b"level: 8\n".to_vec();
    assert!(here.create(foreign, key.clone(), value.clone()).is_err());
    here.release(foreign);
    assert_eq!(here.claimant(&report), Some(local));
    here.create(local, key, value).unwrap();
}

#[test]
fn a_disconnected_peer_cannot_finish_a_late_claim() {
    let db = Store::new();
    let listener = Arc::default();
    let another = Arc::default();
    assert!(db.connect(&listener, None).is_err());
    let writer = db.connect(&listener, Some(101)).unwrap();
    assert!(db.resume(&listener, Some(102), writer.0).is_none());
    assert!(db.resume(&another, Some(101), writer.0).is_none());
    assert!(db.resume(&listener, None, writer.0).is_none());
    let pending = db.resume(&listener, Some(101), writer.0).unwrap();
    let report = Collection::new("garden", REPORT);
    let batch = std::slice::from_ref(&report);
    db.claim_described(writer, batch, ABOUT).unwrap();
    assert!(db.claimed_by(&listener, 101, &report));
    assert!(!db.claimed_by(&another, 101, &report));
    db.release(writer);
    assert!(db.resume(&listener, Some(101), writer.0).is_none());
    assert!(db.claim_described(pending, batch, ABOUT).is_err());
    let next = db.connect(&listener, Some(101)).unwrap();
    db.claim_described(next, batch, ABOUT).unwrap();
    db.release(pending);
    assert_eq!(db.claimant(&report), Some(next));
}

#[test]
fn a_repeat_declaration_is_distinct_from_a_new_acquisition() {
    let db = Store::new();
    let primary = db.writer();
    let spare = db.writer();
    let report = Collection::new("garden", REPORT);
    let light = Collection::new("garden", "garden.Light.v1.state");
    let batch = std::slice::from_ref(&report);
    db.claim_described(primary, batch, ABOUT).unwrap();
    let generation = || db.state().claims.generation(&report);
    assert_eq!(generation(), Some(1));
    db.claim_described(primary, batch, ABOUT).unwrap();
    assert_eq!(generation(), Some(1));
    assert!(
        db.claim_described(spare, &[light.clone(), report.clone()], ABOUT)
            .is_err()
    );
    assert!(db.claimant(&light).is_none());
    assert_eq!(db.claimant(&report), Some(primary));
    db.release(primary);
    assert_eq!(generation(), None);
    db.claim_described(primary, batch, ABOUT).unwrap();
    assert_eq!(generation(), Some(2));
}
