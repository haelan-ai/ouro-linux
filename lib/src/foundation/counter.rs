// SPDX-License-Identifier: MPL-2.0

//! The shared contract for cumulative event counts.
//!
//! A number needs a meaning before we can interpret its change. A unit
//! must lead to the standard count and then to measurement. The writer
//! supplies the observations. The reader supplies evidence that they
//! belong together. Neither the unit nor a rate grants access to data.
use std::time::Duration;

/// A standard term shared by catalogs with different address representations.
pub struct Term {
    /// Name in the standard library.
    pub name: &'static str,
    /// The precise edition required by the contract.
    pub version: u32,
    /// The explanation that accompanies this edition.
    pub description: &'static str,
}

/// The nature of a value observed at a point in time.
pub const MEASUREMENT: Term = Term {
    name: "measurement",
    version: 1,
    description: "A measurement that can vary between observations.",
};

/// The quantity to which every event unit must refer.
pub const COUNT: Term = Term {
    name: "count",
    version: 1,
    description: "How many items have been observed.",
};

/// The parts of an admitted definition relevant to interpreting a counter.
/// Each adapter supplies a single parent only when there is exactly one.
#[derive(Debug)]
pub enum Meaning<'a, K: ?Sized> {
    /// A contributed unit and its quantity.
    Unit(&'a K),
    /// A quantity with its explanation and the nature it measures.
    Quantity(&'a str, &'a K),
    /// A root nature with no prerequisites.
    Nature(&'a str),
}

// An entry only borrows its parents. Copying that view never requires
// copying the catalog's keys, which may be unsized strings.
impl<K: ?Sized> Copy for Meaning<'_, K> {}
impl<K: ?Sized> Clone for Meaning<'_, K> {
    fn clone(&self) -> Self {
        *self
    }
}

/// Resolve three exact entries. Checking only a unit's immediate parent
/// would allow an unavailable or substituted root to justify a rate.
pub fn is_count<'a, K: Eq + ?Sized + 'a>(
    unit: &K,
    count: &K,
    measurement: &K,
    lookup: impl Fn(&K) -> Option<Meaning<'a, K>>,
) -> bool {
    matches!(lookup(unit), Some(Meaning::Unit(parent)) if parent == count)
        && matches!(lookup(count), Some(Meaning::Quantity(text, parent))
            if text == COUNT.description && parent == measurement)
        && matches!(lookup(measurement), Some(Meaning::Nature(text))
            if text == MEASUREMENT.description)
}

/// A cumulative field and the restrictions on interpreting it. The schema
/// stores this declaration under the source field's name. A rate always
/// inherits the source's visibility and cannot be supplied by a writer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Counter {
    /// Smallest value a report can contain, inclusive.
    pub min: u64,
    /// Largest value the reporting format can represent, inclusive.
    pub max: u64,
    /// Whether a report may omit this count. Zero is always a present value.
    pub optional: bool,
    /// Require a separate grant for this field in addition to ordinary inspection.
    pub sensitive: bool,
    /// An optional name for a reader's derived whole-event rate per second.
    pub rate: Option<String>,
}

impl Default for Counter {
    fn default() -> Self {
        Self::bounded(u64::MAX)
    }
}

impl Counter {
    /// A required, ordinary count from zero through the given maximum.
    pub const fn bounded(max: u64) -> Self {
        Self {
            min: 0,
            max,
            optional: false,
            sensitive: false,
            rate: None,
        }
    }

    /// Test a reported count, preserving the distinction between missing and zero.
    pub fn accepts(&self, value: Option<u64>) -> bool {
        self.min <= self.max && value.map_or(self.optional, |n| (self.min..=self.max).contains(&n))
    }
}

/// A rate may require stricter disclosure than its source. Publishing
/// a less restricted rate would disclose changes in the hidden count.
pub fn permits_rate(source_sensitive: bool, rate_sensitive: bool) -> bool {
    !source_sensitive || rate_sensitive
}

/// Display a rate in the unit of the contributing counter per second.
pub fn rate_unit(unit: &str) -> String {
    format!("{unit}/s")
}

/// Whole events per second. Use the whole interval and round once, to
/// nearest with ties up. Division by zero, decreases and overflow have
/// no numeric result.
pub fn per_second(previous: u64, current: u64, elapsed: Duration) -> Option<u64> {
    let change = current.checked_sub(previous)?;
    let nanos = elapsed.as_nanos();
    // Scaling a u64 by a billion and adding half a Duration fit in u128.
    let scaled = u128::from(change) * 1_000_000_000;
    u64::try_from((scaled + nanos / 2).checked_div(nanos)?).ok()
}

/// Evidence needed from the source of a sequence of observations.
pub trait Observation {
    /// The cumulative value at this instant.
    fn count(&self) -> u64;
    /// Time since the supplied observation, absent on clock reversal.
    fn elapsed_since(&self, earlier: &Self) -> Option<Duration>;
    /// Can these two readings stand next to each other in this series?
    fn follows(&self, earlier: &Self) -> bool;
}

/// Calculate over a complete ordered window. Callers preserve every
/// missing observation as None. The endpoints alone cannot tell us
/// whether a reset, replacement or outage occurred in between.
pub fn window<T: Observation>(
    readings: impl IntoIterator<Item = Option<T>>,
    maximum_gap: Duration,
) -> Option<u64> {
    let mut points = readings.into_iter();
    let first = points.next()??;
    let mut previous = None;
    for point in points {
        let next = point?;
        let last = previous.as_ref().unwrap_or(&first);
        let gap = next.elapsed_since(last)?;
        if !next.follows(last) || gap.is_zero() || gap >= maximum_gap || next.count() < last.count()
        {
            return None;
        }
        previous = Some(next);
    }
    // At least two observations are necessary. Dividing the total change
    // by total time gives each interval its proper weight.
    let last = previous?;
    per_second(first.count(), last.count(), last.elapsed_since(&first)?)
}
