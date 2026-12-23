// SPDX-License-Identifier: MPL-2.0

//! What can a counter claim if part of its explanation is missing?
//! Exercise the library through two variations of a small garden catalog.
use ouro::foundation::counter::{COUNT, MEASUREMENT, Meaning, is_count, permits_rate};
use std::collections::BTreeMap;

#[test]
fn every_step_must_match_the_admitted_meaning() {
    let unit = "garden.drops.v1";
    let count = "foundation.count.v1";
    let measurement = "foundation.measurement.v1";
    let mut terms = BTreeMap::from([
        (unit, Meaning::Unit(count)),
        (count, Meaning::Quantity(COUNT.description, measurement)),
        (measurement, Meaning::Nature(MEASUREMENT.description)),
    ]);
    // Lookup returns only a borrowed view of each entry. The vocabulary
    // at the call site chooses which editions to trust.
    let valid = |terms: &BTreeMap<&str, Meaning<'_, str>>| {
        is_count(unit, count, measurement, |address| {
            terms.get(address).copied()
        })
    };
    assert!(valid(&terms));
    for address in [unit, count, measurement] {
        let entry = terms.remove(address).unwrap();
        assert!(!valid(&terms));
        terms.insert(address, entry);
    }
    for (address, replacement) in [
        (unit, Meaning::Unit("garden.count.v1")),
        (
            count,
            Meaning::Quantity(COUNT.description, "foundation.measurement.v2"),
        ),
        (
            count,
            Meaning::Quantity("A different meaning.", measurement),
        ),
        (measurement, Meaning::Nature("A different meaning.")),
        (measurement, Meaning::Unit(count)),
    ] {
        let old = terms.insert(address, replacement).unwrap();
        assert!(!valid(&terms));
        terms.insert(address, old);
    }
}

#[test]
fn a_rate_can_be_more_private_than_its_source() {
    // The arguments describe sensitivity of the source and then the rate.
    assert!(permits_rate(false, false));
    assert!(permits_rate(false, true));
    assert!(permits_rate(true, true));
    assert!(!permits_rate(true, false));
}
