// SPDX-License-Identifier: MPL-2.0

//! A number alone cannot tell a reader whether it counts events, measures
//! a quantity at an instant or simply labels something.
use super::Key;

/// An attribute of a subject. Refinements can add more specific meanings.
pub fn fact() -> Key {
    FACT.key.into()
}

/// An observation that may vary between samples.
pub fn measurement() -> Key {
    READING.key.into()
}

/// The quantity used by event counters. Units belong to the contributor.
pub fn count() -> Key {
    COUNT.key.into()
}

/// The unit expressing a proportion in hundredths.
pub fn percent() -> Key {
    PERCENT.key.into()
}

use super::super::{
    Category,
    Category::{Nature, Quantity, Unit},
    Comparison, counter,
};

crate::library! { pub MEASUREMENTS in "foundation" {
    FACT: "fact", 2, Nature, "An observed attribute of a subject.", [];
    READING: counter::MEASUREMENT.name, counter::MEASUREMENT.version, Nature, counter::MEASUREMENT.description, [];
    COUNT: counter::COUNT.name, counter::COUNT.version, Quantity, counter::COUNT.description, [READING.key];
    IDENTIFIER: "identifier", 1, Nature, "A value distinguishing one instance from another.", [FACT.key];
    ADDRESS: "address", 1, Nature, "A location at which something can be reached.", [FACT.key];
    EXPLANATION: "explanation", 1, Nature, "An account of what something means or why it happened.", [FACT.key];
    STATUS: "status", 1, Nature, "The condition observed at a particular moment.", [FACT.key];
    CHANGE: "change", 1, Category::Comparison(Comparison::Change), "A difference signals a change.", [FACT.key];
    SAMPLE: "sample", 1, Category::Comparison(Comparison::Sample), "Keep the sample without independently signaling a change.", [READING.key];
    RATIO: "ratio", 1, Quantity, "The proportion of one quantity relative to another.", [READING.key];
    PERCENT: "percent", 1, Unit, "One hundredth of a whole.", [RATIO.key];
}}
