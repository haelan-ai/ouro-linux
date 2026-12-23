// SPDX-License-Identifier: MPL-2.0

//! A release describes what can be installed. An upgrade is one particular
//! attempt to run it. Two attempts may have the same contents, and two
//! compositions of the same base may carry different grants.
//!
//! Follow [Expected] through [Staged], [Admitted] and [Committed]. The
//! host authenticates evidence before supplying it. This module compares
//! the identities, independent of how the host signs or measures programs.

pub mod lifecycle;
pub mod persistence;

/// Everything a destination must remember about one completed transfer.
/// A selection describes an observation. It carries no approval by itself.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Selection {
    image: String,
    measurement: String,
    transfer: String,
    slot: String,
}

impl Selection {
    /// These are opaque identifiers. Their encodings belong to the host.
    pub fn new(image: &str, measurement: &str, transfer: &str, slot: &str) -> Option<Self> {
        if [image, measurement, transfer, slot]
            .iter()
            .any(|v| v.trim().is_empty())
        {
            return None;
        }
        Some(Self {
            image: image.into(),
            measurement: measurement.into(),
            transfer: transfer.into(),
            slot: slot.into(),
        })
    }

    /// The common base shared by one or more compositions.
    pub fn image(&self) -> &str {
        &self.image
    }
    /// The measured identity of this particular composition.
    pub fn measurement(&self) -> &str {
        &self.measurement
    }
    /// The occurrence of the transfer, even if identical bytes arrive again.
    pub fn transfer(&self) -> &str {
        &self.transfer
    }
    /// The location that received this transfer.
    pub fn slot(&self) -> &str {
        &self.slot
    }

    /// A request naming a particular transfer must match every part.
    /// The receiver obtains the physical location from its own inventory.
    pub fn matches(&self, image: &str, measurement: &str, transfer: &str) -> bool {
        self.image == image && self.measurement == measurement && self.transfer == transfer
    }
}

/// The installation and composition the caller independently approved.
/// An expectation can be consumed by only one matching transfer.
pub struct Expected<I> {
    installation: I,
    image: String,
    measurement: String,
}

impl<I> Expected<I> {
    /// The host checks the authority of the source of this expectation.
    pub fn new(installation: I, image: &str, measurement: &str) -> Self {
        Self {
            installation,
            image: image.into(),
            measurement: measurement.into(),
        }
    }

    /// Compare the completion report with the transfer the sender finished.
    /// An old report for identical contents cannot satisfy a fresh transfer.
    pub fn staged(self, transfer: &str, selection: Selection) -> Option<Staged<I>> {
        selection
            .matches(&self.image, &self.measurement, transfer)
            .then_some(Staged {
                installation: self.installation,
                selection,
            })
    }
}

/// A checked composition at a known location. It has yet to be started.
#[must_use]
pub struct Staged<I> {
    installation: I,
    selection: Selection,
}

impl<I> Staged<I> {
    /// Bind the original admission evidence. The host obtains this key
    /// from the accepted request and retains it across the restart.
    pub fn admit<K>(self, key: K) -> Admitted<I, K> {
        Admitted { staged: self, key }
    }
}

/// Only the owner can report the final disposition of the trial.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trial {
    /// The new selection was accepted for continued use.
    Committed,
    /// The previous selection is in force.
    RolledBack,
    /// There is no affirmative completion.
    Incomplete,
}

/// A running or finished request. Neither acceptance nor a slot name
/// establishes that the new composition survived the trial.
#[must_use]
pub struct Admitted<I, K> {
    staged: Staged<I>,
    key: K,
}

impl<I: Eq, K: Eq> Admitted<I, K> {
    /// Only a positive result from the original destination for the
    /// original admission and exact contents can authorize the next check.
    pub fn finish(
        self,
        installation: &I,
        key: &K,
        actual: &Selection,
        trial: Trial,
    ) -> Option<Committed<I, K>> {
        (trial == Trial::Committed
            && self.staged.installation == *installation
            && self.key == *key
            && self.staged.selection == *actual)
            .then_some(Committed(self))
    }
}

/// A successful trial. A later measurement may describe a different boot.
///
/// ```compile_fail,E0423
/// use ouro::engine::upgrade::{Admitted, Committed};
/// fn skip_trial(work: Admitted<u8, u8>) -> Committed<u8,u8> {
///     Committed(work)
/// }
/// ```
#[must_use]
pub struct Committed<I, K>(Admitted<I, K>);

impl<I: Eq, K> Committed<I, K> {
    /// Retain the exact location even when a later observation fails.
    pub fn selection(&self) -> &Selection {
        &self.0.staged.selection
    }

    /// Identify the original request in a report about this trial.
    pub fn key(&self) -> &K {
        &self.0.key
    }

    /// The host verifies freshness and origin of the new measurement.
    /// One successful trial can authorize at most one confirmation.
    pub fn confirm(self, installation: &I, measured: &str) -> Option<Selection> {
        let staged = self.0.staged;
        (staged.installation == *installation && staged.selection.measurement == measured)
            .then_some(staged.selection)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_transfer_and_one_observed_installation_can_complete_the_trial() {
        let selected = Selection::new("program", "reader", "second", "east").unwrap();
        let expect = || Expected::new("garden", "program", "reader");
        assert!(expect().staged("first", selected.clone()).is_none());
        let request = || {
            expect()
                .staged("second", selected.clone())
                .unwrap()
                .admit(80)
        };
        for state in [Trial::Incomplete, Trial::RolledBack] {
            assert!(request().finish(&"garden", &80, &selected, state).is_none());
        }
        let done = || {
            request()
                .finish(&"garden", &80, &selected, Trial::Committed)
                .unwrap()
        };
        assert_eq!(done().key(), &80);
        assert!(done().confirm(&"elsewhere", "reader").is_none());
        assert!(done().confirm(&"garden", "operator").is_none());
        assert_eq!(done().confirm(&"garden", "reader"), Some(selected));
    }

    #[test]
    fn an_empty_identifier_is_never_an_answer() {
        for missing in 0..4 {
            let mut fields = ["program", "reader", "delivery", "east"];
            fields[missing] = "  ";
            let [i, m, t, s] = fields;
            assert!(Selection::new(i, m, t, s).is_none());
        }
    }
}
