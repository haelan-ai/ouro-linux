// SPDX-License-Identifier: MPL-2.0

//! What remains true about a record after it leaves the live view?
//!
//! The last report may still be stored while its writer is absent, its
//! deadline has passed or someone is finishing cleanup. Removing the
//! record leaves its address counter and private history intact.
use super::records::Admitted;
use super::{Revision, State};
use crate::{Address, Cause, Record};
use std::sync::Arc;

/// Evidence of the exact revision a participant saw. The Ring checks the
/// engine and address as well as the number. A copy grants no authority.
///
/// ```compile_fail
/// fn forge(mut v: ouro::Version) {
///     v.number += 1;
/// }
/// ```
#[derive(Clone, Debug)]
pub struct Version {
    instance: Arc<()>,
    address: Address,
    number: u64,
}

impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        // Two independent launches can each have version one of the same address.
        Arc::ptr_eq(&self.instance, &other.instance)
            && self.address == other.address
            && self.number == other.number
    }
}

impl Eq for Version {}

impl Version {
    /// The particular record this version belongs to.
    pub fn address(&self) -> &Address {
        &self.address
    }

    /// An address-local sequence. Events elsewhere never advance it.
    pub fn number(&self) -> u64 {
        self.number
    }
}

/// Why a stored record is available or absent from ordinary reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    /// A current report. Ordinary reading grants still apply.
    Live,
    /// The clock has reached the deadline for the most recent report.
    Expired,
    /// The writer that issued the report no longer holds the collection.
    WriterGone,
    /// The record is frozen until cleanup and explicit removal.
    Withdrawn,
}

/// Information disclosed through the independent tracking grant.
/// A version covers edits and cleanup decisions. Time and writer eligibility
/// are evaluated afresh whenever a caller asks for the phase.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Status {
    /// The revision to supply with a conditional change.
    pub version: Version,
    /// The record's availability at the time of the query.
    pub phase: Phase,
    /// The first tick at which the last report is too old.
    pub expires_at: Option<u64>,
    /// How many participants still have cleanup obligations.
    pub pending: usize,
    /// The last report came from history and has yet to be reported afresh.
    pub recovered: bool,
}

impl State {
    // Every reader uses the same clock and writer evidence. Managed
    // records also live in the table but have no user tracking entry.
    pub(crate) fn current(&self, address: &Address) -> bool {
        self.records
            .phase(address, self.now, self.writer_current(address))
            == Some(Phase::Live)
    }

    pub(crate) fn status(&self, address: &Address) -> Option<Status> {
        self.revisions.get(address)?;
        let life = self.records.life(address)?;
        Some(Status {
            version: Version {
                instance: self.instance.clone(),
                address: address.clone(),
                number: life.number,
            },
            phase: life.phase(self.now, self.writer_current(address)),
            expires_at: life.expires_at,
            pending: life.holders.len(),
            recovered: self.records.recovered(address),
        })
    }

    // Record the first loss of freshness in the same event that advances
    // time. Jumping over several deadlines has one cause. Later ticks do
    // not report the same loss again.
    pub(super) fn expiring(&self, to: u64) -> Vec<Address> {
        self.revisions
            .keys()
            .filter(|address| {
                self.records
                    .life(address)
                    .and_then(|life| life.expires_at)
                    .is_some_and(|end| end <= to)
                    && self.current(address)
            })
            .cloned()
            .collect()
    }

    // A restored counter is evidence of an earlier reading. Its recovery
    // time cannot serve as the time at which the instrument was sampled.
    pub(super) fn install_report(
        &mut self,
        admitted: Admitted<Record, String>,
        cause: &Cause,
        generation: Option<u64>,
    ) {
        // Check continuity BEFORE installing the new report. A gap matters
        // even when nobody happened to sample the meter while it was silent.
        let key = admitted.key();
        self.index_change(key);
        let previous = self
            .revisions
            .get(key)
            .filter(|old| {
                self.current(key)
                    && !self.records.recovered(key)
                    && old.generation == generation
                    && &self.history[old.event].cause == cause
            })
            .map(|old| old.event);
        self.revisions.insert(
            key.clone(),
            Revision {
                event: self.history.len(),
                previous,
                generation,
            },
        );
        self.records.install(admitted);
    }
}
