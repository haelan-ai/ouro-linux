// SPDX-License-Identifier: MPL-2.0

//! One change to one address, from a proposal to a visible outcome.
//!
//! An instrument can leave and another can take its place. Its last
//! revision must survive removal, even when neither the body nor the
//! instrument survives. The table owns that memory and every live body.
//!
//! A host authenticates the participant and resolves the current grants.
//! The Ring checks the writer and binds validation to the destination.
//! Only this module installs an admitted change. Keep the same exclusive
//! access through the decision, its receipt and delivery to observers.
use crate::foundation::record::{ScopedAddress, Stored};
use crate::{Address, Phase, Record};
use std::collections::BTreeMap;
use std::ops::Deref;

// Keep address selection and stamping inside this module. A host chooses
// its body and phase types. It cannot supply a stamp that moves a value
// to a different address after admission.
mod sealed {
    pub trait Entry {}
    impl Entry for super::Record {}
    impl<B, P> Entry for super::Stored<B, P> {}
}

/// A host can choose how to represent a body. It cannot supply the
/// authoritative version, cleanup owners or withdrawal state.
pub trait Entry: sealed::Entry + Clone {
    /// The complete address, including the instance within its collection.
    type Key: Clone + Ord;
    /// Where this value belongs.
    fn key(&self) -> &Self::Key;
    /// A checked, unambiguous name is required even for recovery and
    /// host-authorized writes that do not come from a declaration.
    fn name(&self) -> Option<crate::foundation::record::RecordName<'_>>;
    /// Project accepted metadata onto a host's representation.
    fn stamp(&mut self, number: u64, withdrawn: bool, labels: impl Iterator<Item = String>);
}

impl Entry for Record {
    type Key = Address;
    fn key(&self) -> &Address {
        &self.address
    }
    fn name(&self) -> Option<crate::foundation::record::RecordName<'_>> {
        crate::foundation::record::RecordName::new(&self.address.type_name, &self.address.id)
    }
    // Portable readers obtain metadata separately through a tracking grant.
    fn stamp(&mut self, _: u64, _: bool, _: impl Iterator<Item = String>) {}
}

/// Translate the portable withdrawal decision into a transport's phase.
pub trait Stage: Clone {
    /// A withdrawn record may still be needed for cleanup.
    fn from_withdrawal(withdrawn: bool) -> Self;
}

impl<B: Clone, P: Stage> Entry for Stored<B, P> {
    type Key = ScopedAddress;
    fn key(&self) -> &Self::Key {
        &self.key
    }
    fn name(&self) -> Option<crate::foundation::record::RecordName<'_>> {
        self.key.name()
    }
    fn stamp(&mut self, number: u64, withdrawn: bool, labels: impl Iterator<Item = String>) {
        self.version = number;
        self.phase = P::from_withdrawal(withdrawn);
        self.finalizers = labels.collect();
    }
}

/// Which earlier observation a writer is relying on.
#[derive(Clone, Copy, Debug)]
pub enum Expect {
    /// An instrument with permission to report an entire new observation.
    Report,
    /// Recovery needs an address with no prior lifetime in this run.
    Unseen,
    /// No record may occupy this address, even one waiting for cleanup.
    Vacant,
    /// Only the revision that the caller actually observed.
    Version(u64),
}

/// Who has responsibility for the final removal?
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Removal {
    /// The writer will ask to remove a withdrawn record in a separate step.
    Explicit,
    /// The writer asks to remove it as soon as every obligation is complete.
    WhenClear,
}

/// A proposal for one address. The host supplies an authenticated holder
/// separately from the human-readable label on a cleanup obligation.
pub enum Mutation<R, H> {
    /// Submit a complete value against a vacancy, version or report grant.
    Write {
        /// Candidate value.
        value: R,
        /// Evidence required by the operation.
        expected: Expect,
        /// First tick at which the report ceases to be fresh.
        expires_at: Option<u64>,
    },
    /// Reserve a cleanup obligation while the record is live.
    Hold(u64, String, H),
    /// Complete one's own obligation on a withdrawn record.
    Finish(u64, String, H),
    /// Freeze the value and decide when removal should take place.
    Withdraw(u64, Removal),
    /// Remove an already withdrawn record once all holders have finished.
    Remove(u64),
}

/// A refused transition leaves the entire previous entry intact.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rejected {
    /// Creation requires vacancy.
    Occupied,
    /// The operation requires a record.
    Absent,
    /// The target has changed. Carries the current number.
    Conflict(u64),
    /// The target is frozen.
    Withdrawn,
    /// Removal or completion requires prior withdrawal.
    Active,
    /// An obligation still belongs to somebody.
    Pending,
    /// A different participant owns this obligation.
    WrongHolder,
    /// The obligation is already registered by this participant.
    Held,
    /// There is no obligation under this label.
    Unheld,
    /// Reusing the first revision after overflow would revive stale edits.
    Exhausted,
    /// The candidate names another address.
    WrongAddress,
}

/// Only installed changes are eligible for delivery to observers.
#[derive(Debug)]
pub enum Transition<R> {
    /// First report of a new lifetime, possibly at a reused address.
    Created(R),
    /// Value or metadata changed.
    Updated(R),
    /// Last record as it left the table.
    Deleted(R),
}

pub(crate) use crate::ring::mutation::Admitted;
use crate::ring::mutation::{Life, Update};

/// The Engine's live records. Read operations borrow the map. There is
/// no mutable map accessor, including for restoration and housekeeping.
///
/// ```compile_fail
/// let mut records = ouro::engine::records::Records::<ouro::Record, String>::default();
/// records.clear();
/// ```
pub struct Records<R: Entry, H> {
    live: BTreeMap<R::Key, R>,
    clock: BTreeMap<R::Key, Life<H>>,
}

impl<R: Entry, H> Default for Records<R, H> {
    fn default() -> Self {
        Self {
            live: BTreeMap::new(),
            clock: BTreeMap::new(),
        }
    }
}

impl<R: Entry, H> Deref for Records<R, H> {
    type Target = BTreeMap<R::Key, R>;
    fn deref(&self) -> &Self::Target {
        &self.live
    }
}

impl<R: Entry, H: Clone + Eq> Records<R, H> {
    /// Submit one host-authorized proposal, checking and installing it
    /// under a single exclusive borrow.
    pub fn apply(
        &mut self,
        key: &R::Key,
        change: Mutation<R, H>,
    ) -> Result<Transition<R>, Rejected> {
        let admitted = self.admit(key, change)?;
        Ok(self.install(admitted))
    }

    /// Check the same rules before admitting a batch. A host must keep
    /// exclusive access until publication and check each address once.
    pub fn check(&self, key: &R::Key, change: Mutation<R, H>) -> Result<(), Rejected> {
        self.admit(key, change).map(drop)
    }

    /// Has a transition ever installed a value here in this run?
    /// Removal leaves the clock intact. A delayed checkpoint therefore
    /// cannot mistake a deliberate deletion for an unused address.
    pub fn witnessed(&self, key: &R::Key) -> bool {
        self.clock.contains_key(key)
    }

    /// Did the last value come from a checkpoint? Changes to cleanup
    /// obligations do not turn an old reading into a new sample.
    pub fn recovered(&self, key: &R::Key) -> bool {
        self.life(key).is_some_and(|life| life.recovered)
    }

    /// Evaluate freshness against a host clock and current writer evidence.
    pub fn phase(&self, key: &R::Key, now: u64, writer_current: bool) -> Option<Phase> {
        self.life(key).map(|life| life.phase(now, writer_current))
    }

    pub(crate) fn life(&self, key: &R::Key) -> Option<&Life<H>> {
        self.live.get(key)?;
        self.clock.get(key)
    }

    // Withdrawal may have left only a clock. The Ring must see it too.
    pub(crate) fn previous(&self, key: &R::Key) -> Life<H> {
        self.clock
            .get(key)
            .cloned()
            .unwrap_or_else(|| Life::vacant(0))
    }

    // 3. The single mutation boundary. The record and its metadata change
    // together before the caller can publish an event.
    pub(crate) fn install(&mut self, admitted: Admitted<R, H>) -> Transition<R> {
        let (key, life, update) = admitted.consume();
        let stamp =
            |body: &mut R| body.stamp(life.number, life.withdrawn(), life.holders.keys().cloned());
        if matches!(update, Update::Remove) {
            let mut last = self.live.remove(&key).expect("admitted removal");
            stamp(&mut last);
            self.clock.insert(key, Life::vacant(life.number));
            return Transition::Deleted(last);
        }
        let created = !self.live.contains_key(&key);
        if let Update::Write(body) = update {
            self.live.insert(key.clone(), body);
        }
        let body = self.live.get_mut(&key).expect("admitted record");
        stamp(body);
        self.clock.insert(key, life);
        if created {
            Transition::Created(body.clone())
        } else {
            Transition::Updated(body.clone())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(key: &Address) -> Mutation<Record, u32> {
        Mutation::Write {
            value: Record::new(key.clone()),
            expected: Expect::Report,
            expires_at: Some(5),
        }
    }

    #[test]
    fn selectors_and_invalid_declarations_cannot_enter_the_table() {
        let mut table = Records::default();
        for (ty, id) in [
            ("garden.Light.v1.state", "*"),
            ("garden.Light.v1.state", "east#lit"),
            ("garden.Light.v1.state.schema", "east"),
            ("garden.Light.v0", "east"),
            ("garden/garden.Light.v1.state", "east"),
        ] {
            let key = Address::new(ty, id);
            assert!(matches!(
                table.apply(&key, report(&key)),
                Err(Rejected::WrongAddress)
            ));
            assert!(!table.witnessed(&key));
        }
        assert!(table.is_empty());
    }

    #[test]
    fn neither_retargeting_nor_exhaustion_can_replace_a_body() {
        let mut table = Records::default();
        let key = Address::new("garden.Light.v1.state", "east");
        let other = Address::new("garden.Light.v1.state", "west");
        assert!(matches!(
            table.apply(&other, report(&key)),
            Err(Rejected::WrongAddress)
        ));
        assert!(table.is_empty());
        table.apply(&key, report(&key)).unwrap();
        table.clock.get_mut(&key).unwrap().number = u64::MAX;
        let before = table[&key].clone();
        assert!(matches!(
            table.apply(&key, Mutation::Hold(u64::MAX, "duty".into(), 1)),
            Err(Rejected::Exhausted)
        ));
        assert!(matches!(
            table.apply(&key, report(&key)),
            Err(Rejected::Exhausted)
        ));
        assert_eq!(table[&key], before);
        assert!(table.life(&key).unwrap().holders.is_empty());
        assert_eq!(table.phase(&key, 4, true), Some(Phase::Live));
        assert_eq!(table.phase(&key, 5, true), Some(Phase::Expired));
        assert_eq!(table.phase(&key, 4, false), Some(Phase::WriterGone));
    }
}
