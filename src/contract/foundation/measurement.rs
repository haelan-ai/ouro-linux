// SPDX-License-Identifier: MPL-2.0

//! Interpret a count in an admitted vocabulary. A unit of volume and a
//! count of drops can both be numbers. Only the latter counts events.

use super::{Catalog, Definition, Key, standard};
use std::time::Duration;

/// The three definitions a counter's schema draws on, in order.
#[derive(Debug, PartialEq, Eq)]
pub struct Count {
    pub unit: Key,
    pub quantity: Key,
    pub nature: Key,
}

impl Catalog {
    /// Follow the exact, versioned edges. Neither a spelling nor a unit
    /// supplied by a caller can replace an entry already in the catalog.
    pub fn count(&self, supplied: Definition) -> Result<Count, String> {
        let invalid = || format!("{} needs a declared unit of count", supplied.key.address());
        if self.declarations.get(&supplied.key) != Some(&supplied)
            || !self
                .vocabulary()
                .is_some_and(|v| v.counts_events(&supplied.key.into()))
        {
            return Err(invalid());
        }
        Ok(Count {
            unit: supplied.key,
            quantity: standard::COUNT.key,
            nature: standard::READING.key,
        })
    }
}

// The collector has already grouped samples by instrument identity.
// Supplying None preserves a missed observation within that sequence.
struct Reading(std::time::Instant, u64);

impl super::counter::Observation for Reading {
    fn count(&self) -> u64 {
        self.1
    }

    fn elapsed_since(&self, earlier: &Self) -> Option<Duration> {
        self.0.checked_duration_since(earlier.0)
    }

    fn follows(&self, _: &Self) -> bool {
        // Adjacency here comes from the order of the collector's frames.
        true
    }
}

/// A complete window from one instrument, ordered by collection.
pub fn window_rate(
    readings: impl IntoIterator<Item = Option<(std::time::Instant, u64)>>,
    maximum_gap: Duration,
) -> Option<u64> {
    let frames = readings
        .into_iter()
        .map(|frame| frame.map(|(at, count)| Reading(at, count)));
    super::counter::window(frames, maximum_gap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::foundation::{Category, per_second};
    crate::library! { GARDEN in "garden" {
        PETALS: "petals", 1, Category::Unit, "Petals observed", [standard::COUNT.key];
        VOLUME: "volume", 1, Category::Quantity, "Water volume", [standard::READING.key];
        LITERS: "liters", 1, Category::Unit, "Volume in liters", [VOLUME.key];
    }}

    #[test]
    fn a_contributed_unit_follows_the_same_chain() {
        let base = Catalog::default().extend(standard::ALL, |_| true).unwrap();
        assert!(base.count(PETALS).is_err());
        let garden = base.extend(GARDEN, |k| k.namespace == "garden").unwrap();
        assert_eq!(
            garden.count(PETALS).unwrap(),
            Count {
                unit: PETALS.key,
                quantity: standard::COUNT.key,
                nature: standard::READING.key
            }
        );
        assert!(garden.count(LITERS).is_err());
        assert!(
            garden
                .count(Definition {
                    uses: LITERS.uses,
                    ..PETALS
                })
                .is_err()
        );
        assert!(
            garden
                .count(Definition {
                    key: Key::new("garden", "petals", 2),
                    ..PETALS
                })
                .is_err()
        );
        let counterfeit = Definition {
            key: Key::new("garden", "count", 1),
            ..standard::COUNT
        };
        const MIMIC: &[Key] = &[Key::new("garden", "count", 1)];
        let mimic = Definition {
            key: Key::new("garden", "petals", 2),
            uses: MIMIC,
            ..PETALS
        };
        let later = garden.extend(&[counterfeit, mimic], |_| true).unwrap();
        assert!(later.count(mimic).is_err());
        assert_eq!(later.count(PETALS), garden.count(PETALS));
    }

    #[test]
    fn rates_match_the_model() {
        use std::{fmt::Write, time::Instant};
        let start = Instant::now();
        let values = [None, Some(0u64), Some(1), Some(3), Some(30), Some(u64::MAX)];
        let show = |n: Option<u64>| n.map_or_else(|| "-".to_owned(), |v| v.to_string());
        let mut rows = String::from("before\tafter\tnanos\tperSecond\n");
        for before in values {
            for after in values {
                for nanos in [
                    0,
                    1,
                    500_000_000,
                    1_000_000_000,
                    1_500_000_000,
                    1_999_999_999,
                    2_000_000_000,
                    3_000_000_000,
                ] {
                    let elapsed = Duration::from_nanos(nanos);
                    let rate = window_rate(
                        [
                            before.map(|v| (start, v)),
                            after.map(|v| (start + elapsed, v)),
                        ],
                        Duration::from_secs(2),
                    );
                    if rate.is_some() {
                        assert!(before.is_some() && after.is_some() && before <= after);
                        assert!(!elapsed.is_zero() && elapsed < Duration::from_secs(2));
                    }
                    writeln!(
                        rows,
                        "{}\t{}\t{nanos}\t{}",
                        show(before),
                        show(after),
                        show(rate)
                    )
                    .unwrap();
                }
            }
        }
        assert_eq!(rows.lines().count(), 289);
        if let Some(path) = std::env::var_os("RATES_OUT") {
            std::fs::write(path, rows).unwrap();
        }
    }

    #[test]
    fn rate_uses_elapsed_time_and_does_not_invent_a_sample() {
        use Duration as D;
        assert_eq!(per_second(100, 130, D::from_millis(1500)), Some(20));
        assert_eq!(per_second(1, 2, D::from_secs(2)), Some(1));
        assert_eq!(per_second(10, 10, D::from_secs(1)), Some(0));
        assert_eq!(per_second(10, 0, D::from_secs(1)), None);
        assert_eq!(per_second(0, 1, D::ZERO), None);
        assert_eq!(per_second(0, u64::MAX, D::from_secs(1)), Some(u64::MAX));
        assert_eq!(per_second(0, u64::MAX, D::from_nanos(1)), None);
    }
}
