// SPDX-License-Identifier: MPL-2.0

//! These tests act as a host. They exercise the portable decisions
//! directly, with no privileged access to the Engine's own directory.
use ouro::Behavior;
use ouro::ring::authority::{Claims, Directory, Slot, permission, permits};

#[test]
fn a_reused_name_cannot_recover_or_end_a_new_enrollment() {
    let mut garden = Directory::default();
    let mut other = Directory::default();
    let first = garden.enroll("meter", 13).unwrap();
    assert!(garden.enroll("meter", 42).is_none());
    let foreign = other.enroll("meter", 13).unwrap();
    assert_eq!(garden.authenticate(&"meter", foreign), None);
    assert_eq!(garden.authenticate(&"valve", first), None);
    assert!(!garden.withdraw(&"meter", foreign));
    assert_eq!(garden.resume(&"meter", |peer| *peer == 42), None);
    assert!(garden.withdraw(&"meter", first));
    let next = garden.enroll("meter", 13).unwrap();
    assert_ne!(next, first);
    assert_eq!(garden.authenticate(&"meter", first), None);
    assert!(!garden.withdraw(&"meter", first));
    assert_eq!(garden.authenticate(&"meter", next), Some(&13));
    assert_eq!(garden.resume(&"meter", |peer| *peer == 13), Some(next));
}

#[test]
fn an_empty_chain_and_an_empty_grant_are_both_refusals() {
    assert!(!permits([], |_: bool| true));
    assert!(!permits([true, false, true], |ok| ok));
    assert!(permits([true, true, true], |ok| ok));
    assert!(!permission::delegated(&[], true, &[vec![]], |g| !g.is_empty()));
}

#[test]
fn a_specific_spelling_cannot_supply_missing_consent() {
    let broad = vec!["r:garden".into()];
    let specific = vec!["r:garden.Passcode".into()];
    let read = |lines: &[String]| {
        permission::may(lines, 'r', "garden.Passcode.v1.secret", Behavior::Secret)
    };
    let common = permission::intersect(&broad, &specific);
    assert!(read(&common)); // The spelling alone would permit too much.
    assert!(!permission::delegated(
        &common,
        false,
        &[specific.clone(), broad.clone()],
        read
    ));
    assert!(!permission::delegated(&[], true, &[broad], read));
    assert!(permission::delegated(
        &specific,
        false,
        std::slice::from_ref(&specific),
        read
    ));
}

#[test]
fn grants_follow_the_declared_behavior_and_exact_namespace() {
    let inner = ["w:garden.beds.Light".into()];
    let target = "garden.beds.Light.v1.state";
    assert!(permission::may(
        &inner,
        'w',
        target,
        Behavior::Configuration
    ));
    assert!(!permission::may(&inner, 'w', target, Behavior::Observation));
    assert!(!permission::may(
        &["r:garden".into()],
        'r',
        target,
        Behavior::Observation
    ));
    assert!(permission::may_read_config(&inner, Some("garden.beds")));
    assert!(!permission::may_read_config(&inner, Some("garden")));
}

#[test]
fn either_every_collection_is_available_or_nothing_changes() {
    let mut claims = Claims::default();
    claims.acquire(&1, &["light", "light"]).unwrap();
    assert_eq!(claims.acquire(&2, &["water", "light"]), Err(&"light"));
    assert_eq!(claims.get(&"water"), None);
    claims.acquire(&1, &["light"]).unwrap();
    assert_eq!(claims.generation(&"light"), Some(1));
    assert_eq!(claims.release(&1), vec!["light"]);
    assert_eq!(claims.generation(&"light"), None);
    claims.acquire(&2, &["water", "light"]).unwrap();
    assert_eq!(claims.generation(&"water"), Some(1));
    assert_eq!(claims.generation(&"light"), Some(2));
    assert!(claims.release(&1).is_empty());
    assert_eq!(claims.get(&"light"), Some(&2));
}

#[test]
fn an_old_departure_cannot_vacate_a_returning_writers_slot() {
    let mut slot = Slot::default();
    let first = slot.acquire("primary").unwrap();
    assert!(slot.release(&"primary", first));
    let next = slot.acquire("primary").unwrap();
    assert!(!slot.release(&"primary", first));
    assert!(slot.current(&"primary", next));
}
