// SPDX-License-Identifier: MPL-2.0

//! Recovery is a decision about the present, made with evidence from
//! the past. A checkpoint can propose values. It cannot enroll an actor,
//! choose a writer, declare a collection or bring back an old grant.
//!
//! Start with [Batch::prepare]. The host supplies authenticated history,
//! a current declaration and the evidence for the live writer. Keep the
//! same exclusive access until every prepared change is installed.

mod checkpoint;
use super::records::{Entry, Records};
pub use checkpoint::Checkpoint;
pub(crate) use checkpoint::{contract, decode};
use std::collections::BTreeMap;

/// Whether a report belongs in the next durable snapshot. A program
/// withdrawing a report has already said it should cease to be live,
/// even while another participant still has cleanup to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Retention {
    /// This collection has no current persistence declaration. An older
    /// saved value may still be waiting for its writer.
    Undeclared,
    /// Save the report with its declaration.
    Keep,
    /// Omit a withdrawn report and remove any older saved value.
    Forget,
}

impl Retention {
    /// Choose the disposition from the admitted policy and current phase.
    pub fn of(persistent: bool, withdrawn: bool) -> Self {
        match (persistent, withdrawn) {
            (false, _) => Self::Undeclared,
            (true, true) => Self::Forget,
            (true, false) => Self::Keep,
        }
    }
}

/// Evidence about the live destination, independent of any saved bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    /// A live writer or persistence declaration is still missing.
    Waiting,
    /// This kind of record cannot be recovered as an observation.
    Forbidden,
    /// A current writer has opted into persistence for this declaration.
    Ready,
}

/// A checkpoint contributes at most one body per address and one
/// declaration per collection. Duplicates invalidate the entire batch.
#[derive(Debug, PartialEq, Eq)]
pub struct Batch<K, V, D> {
    declaration: Option<D>,
    rows: BTreeMap<K, V>,
    ambiguous: bool,
}

impl<K, V, D> Default for Batch<K, V, D> {
    fn default() -> Self {
        Self {
            declaration: None,
            rows: BTreeMap::new(),
            ambiguous: false,
        }
    }
}

/// Nothing from a failed preparation may be installed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rejected {
    /// The host needs a current claim and persistence policy.
    Waiting,
    /// A protected collection, duplicate, or malformed declaration.
    Invalid,
    /// Saved and admitted meanings differ.
    Incompatible,
    /// At least one candidate failed admission.
    Refused,
}

/// All the per-address decisions, produced together or not at all.
pub struct Prepared<T>(Vec<T>);

impl<T> Prepared<T> {
    /// Consume the decisions under the same exclusive access.
    pub fn into_changes(self) -> Vec<T> {
        self.0
    }
}

impl<K: Ord, V, D> Batch<K, V, D> {
    /// Record the historical contract. It has no power to install a schema.
    pub fn describe(&mut self, declaration: D) {
        self.ambiguous |= self.declaration.replace(declaration).is_some();
    }

    /// Record a historical value, in any arrival order.
    pub fn insert(&mut self, key: K, value: V) {
        self.ambiguous |= self.rows.insert(key, value).is_some();
    }

    /// Reject conflicting input even if the duplicate happened to agree.
    pub fn ambiguous(&self) -> bool {
        self.ambiguous
    }

    /// Inspect the declaration when admitting a later claim.
    pub fn declaration(&self) -> Option<&D> {
        self.declaration.as_ref()
    }

    /// Is any value still needed? A late arrival must respect deletions too.
    pub fn needed<R: Entry<Key = K>, H: Clone + Eq>(&self, table: &Records<R, H>) -> bool {
        self.rows.keys().any(|key| !table.witnessed(key))
    }

    /// Validate the entire collection against the same live table.
    /// The callback must only check a proposed change. No checked prefix
    /// escapes if the final row fails. Occupied and retired addresses
    /// belong to this run and are left alone.
    pub fn prepare<R: Entry<Key = K>, H: Clone + Eq, T>(
        &self,
        table: &Records<R, H>,
        destination: Destination,
        compatible: impl FnOnce(Option<&D>) -> bool,
        check: impl Fn(&K, &V) -> Option<T>,
    ) -> Result<Prepared<T>, Rejected> {
        if self.ambiguous || destination == Destination::Forbidden {
            return Err(Rejected::Invalid);
        }
        if destination == Destination::Waiting {
            return Err(Rejected::Waiting);
        }
        if !compatible(self.declaration()) {
            return Err(Rejected::Incompatible);
        }
        self.rows
            .iter()
            .filter(|(key, _)| !table.witnessed(key))
            .map(|(key, value)| check(key, value).ok_or(Rejected::Refused))
            .collect::<Result<Vec<_>, _>>()
            .map(Prepared)
    }
}
