// SPDX-License-Identifier: MPL-2.0

//! A platform can check the language of a release before starting any
//! writers. A successful check yields meanings and their descriptions.
//! It creates no identity, record in a live store or writer claim.
use super::{Definition, Foundation, Key, Record};

/// A checked vocabulary with the self-described schema layout in force.
/// There is no public constructor for an empty or partly checked value.
///
/// ```compile_fail
/// let unchecked = ouro::foundation::Vocabulary::default();
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Vocabulary(std::sync::Arc<Foundation>);

impl Vocabulary {
    pub(super) fn catalog(&self) -> &super::Catalog {
        &self.0.catalog
    }

    /// Check the exact standard prelude and any additional terms. The
    /// caller supplies an independent publication decision for each key.
    /// A valid subset cannot silently replace the standard library.
    pub fn bootstrap(batch: &[Definition], granted: impl Fn(&Key) -> bool) -> Option<Self> {
        Self(std::sync::Arc::new(Foundation::empty())).extend(batch, granted)
    }

    /// Use the same atomic publication as the Engine. A failed extension
    /// leaves every previous term and layout unchanged.
    pub fn extend(&self, batch: &[Definition], granted: impl Fn(&Key) -> bool) -> Option<Self> {
        if !batch.iter().all(|term| granted(&term.key)) {
            return None;
        }
        Some(Self(std::sync::Arc::new(self.0.publish(batch)?.language)))
    }

    /// The checked edition, including its contract and exact references.
    pub fn get(&self, key: &Key) -> Option<&Definition> {
        self.0.catalog.get(key)
    }

    /// The record describing the layout of a managed type, including
    /// the layout of schemas themselves.
    pub fn description(&self, ty: &str) -> Option<Record> {
        Some(self.0.schema(ty)?.description_record())
    }

    /// Resolve a refinement to the exact root of its nature.
    pub fn nature(&self, key: &Key) -> Option<Key> {
        self.0.catalog.nature(key)
    }

    /// Check whether the supplied unit describes a count of events.
    pub fn counts_events(&self, unit: &Key) -> bool {
        self.0.catalog.counts_events(unit)
    }

    /// Check the entire path using the caller's current evidence. A term
    /// retained for version continuity may no longer be readable or live.
    pub fn available(&self, key: &Key, live: impl Fn(&Key) -> bool) -> bool {
        self.0.visible(key, live, |_, _| true)
    }
}
