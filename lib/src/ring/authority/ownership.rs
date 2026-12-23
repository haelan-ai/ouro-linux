// SPDX-License-Identifier: MPL-2.0

//! A grant lets a participant compete for a collection. A slot records
//! who won. Keeping the generation when a slot becomes vacant prevents
//! a returning writer from making its old reports current again.
use std::collections::BTreeMap;

/// The state of a single exclusive collection. Only a successful
/// acquisition advances the generation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Slot<H> {
    holder: Option<H>,
    generation: u64,
}

impl<H> Default for Slot<H> {
    fn default() -> Self {
        Self {
            holder: None,
            generation: 0,
        }
    }
}

impl<H: Eq> Slot<H> {
    // The Engine already has a managed ownership record. Reconstruct the
    // state for one decision instead of maintaining a second mutable index.
    pub(crate) fn recorded(holder: Option<H>, generation: u64) -> Self {
        Self { holder, generation }
    }

    /// Current holder, if any.
    pub fn holder(&self) -> Option<&H> {
        self.holder.as_ref()
    }

    /// Number of successful acquisitions, including those already ended.
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// The host has checked eligibility. A conflicting owner or exhausted
    /// generation still refuses the acquisition without changing the slot.
    pub fn acquire(&mut self, writer: H) -> Option<u64> {
        if self.holder.is_some() {
            return None;
        }
        let generation = self.generation.checked_add(1)?;
        self.holder = Some(writer);
        self.generation = generation;
        Some(generation)
    }

    /// Does the supplied evidence still match this particular acquisition?
    pub fn current(&self, writer: &H, generation: u64) -> bool {
        self.holder() == Some(writer) && self.generation == generation
    }

    /// A late departure cannot vacate another generation.
    pub fn release(&mut self, writer: &H, generation: u64) -> bool {
        if !self.current(writer, generation) {
            return false;
        }
        self.holder = None;
        true
    }
}

/// An ordered set of exclusive collections for a host that accepts a
/// batch of schemas together. Retired slots are invisible to readers.
pub struct Claims<K, H>(BTreeMap<K, Slot<H>>);

impl<K, H> Default for Claims<K, H> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<K: Clone + Ord, H: Clone + Eq> Claims<K, H> {
    /// A repeat declaration by the current writer affirms its existing
    /// acquisition. A new acquisition requires a vacant slot.
    pub fn check<'a>(&self, writer: &H, keys: &'a [K]) -> Result<(), &'a K> {
        for key in keys {
            if let Some(slot) = self.0.get(key) {
                match slot.holder() {
                    Some(owner) if owner != writer => return Err(key),
                    None if slot.generation() == u64::MAX => return Err(key),
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// Hold the exclusive borrow throughout the check and installation.
    /// A repeated key in the same batch cannot advance a generation twice.
    pub fn acquire<'a>(&mut self, writer: &H, keys: &'a [K]) -> Result<(), &'a K> {
        self.check(writer, keys)?;
        for key in keys {
            let slot = self.0.entry(key.clone()).or_default();
            if slot.holder().is_none() {
                slot.acquire(writer.clone()).expect("checked vacant slot");
            }
        }
        Ok(())
    }

    /// End the departing session's claims. Return precisely the collections
    /// whose records the host must clean up under the same exclusive borrow.
    pub fn release(&mut self, writer: &H) -> Vec<K> {
        self.0
            .iter_mut()
            .filter_map(|(key, slot)| slot.release(writer, slot.generation()).then(|| key.clone()))
            .collect()
    }

    /// Who can supply this collection now?
    pub fn get(&self, key: &K) -> Option<&H> {
        self.0.get(key)?.holder()
    }

    /// Select a live generation for evidence that outlives a single write.
    pub fn generation(&self, key: &K) -> Option<u64> {
        let slot = self.0.get(key)?;
        slot.holder().map(|_| slot.generation())
    }

    /// Keep a long-lived request tied to the original turn as writer.
    /// Returning with the same identity does not revive that turn.
    pub fn current(&self, key: &K, writer: &H, generation: u64) -> bool {
        self.0
            .get(key)
            .is_some_and(|slot| slot.current(writer, generation))
    }

    /// A vacant slot has no active writer.
    pub fn contains_key(&self, key: &K) -> bool {
        self.get(key).is_some()
    }

    /// Only live claims, in collection order.
    pub fn iter(&self) -> impl Iterator<Item = (&K, &H)> {
        self.0
            .iter()
            .filter_map(|(key, slot)| Some((key, slot.holder()?)))
    }

    /// The collections which have a writer.
    pub fn keys(&self) -> impl Iterator<Item = &K> {
        self.iter().map(|(k, _)| k)
    }
}

#[cfg(test)]
mod tests {
    use super::Slot;

    #[test]
    fn a_generation_cannot_wrap_back_to_the_first_meter() {
        let mut slot = Slot::recorded(None, u64::MAX);
        assert_eq!(slot.acquire("meter"), None);
        assert_eq!(slot.holder(), None);
    }
}
