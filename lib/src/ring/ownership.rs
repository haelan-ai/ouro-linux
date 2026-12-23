// SPDX-License-Identifier: MPL-2.0

//! Eligibility, current ownership and permission to write an address are
//! separate decisions. No relationship between records supplies any of them.
use super::{Effect, Refusal, Right, Ring};
use crate::engine::{Claim, Origin};
use crate::{Address, Record};

impl Ring<'_> {
    // The collection is the complete type, including its version and facet. The
    // schema chooses whether it needs a writer. A spare meter can have exactly the
    // same grants as the primary and still fail this check.
    pub(super) fn owns_if_required(&self, target: &Address) -> bool {
        let Origin::Call(chain, proof) = self.origin else {
            return false;
        };
        let Some(schema) = self.state.language.schema(&target.type_name) else {
            return false;
        };
        if !schema.requires_claim() {
            return proof.is_none();
        }
        // Only the last person or instrument in the chain is the writer. The other
        // participants must pass the independent address check in
        // Ring::may_operate.
        let (Some(handle), Some(last)) = (proof, chain.last()) else {
            return false;
        };
        self.state.principal(last).is_some_and(|participant| {
            participant
                .grants
                .contains(&Right::Claim(target.type_name.clone()))
                && last.name() == handle.claim().writer
                && handle.current(self.state, &target.type_name)
        })
    }

    // The decision itself produces data. Check that data against its startup
    // schema before returning an effect to the Engine.
    fn checked_ownership(&self, claim: &Claim) -> Result<Record, Refusal> {
        let record = claim.record();
        self.state
            .language
            .accepts(&record)
            .then_some(record)
            .ok_or(Refusal::InvalidRecord)
    }

    pub(super) fn acquire(&self, collection: &str) -> Result<Effect, Refusal> {
        // A participant takes responsibility in its own name. An existing writer
        // handle cannot acquire a second collection on someone else's behalf.
        let Origin::Call([actor], None) = self.origin else {
            return Err(Refusal::Denied);
        };
        if !self.holds(&Right::Claim(collection.into())) {
            return Err(Refusal::Denied);
        }
        let mut claim = self.state.ownership(collection);
        claim.generation = claim.slot().acquire(actor.name()).ok_or(Refusal::Denied)?;
        claim.writer = actor.name().into();
        let record = self.checked_ownership(&claim)?;
        Ok(Effect::Ownership(claim, record))
    }

    pub(super) fn relinquish(&self, collection: &str) -> Result<Effect, Refusal> {
        // Someone returning an old handle must never be able to evict a later
        // writer, even if both handles bear the same name.
        let Origin::Call([actor], Some(handle)) = self.origin else {
            return Err(Refusal::Denied);
        };
        if !handle.current(self.state, collection)
            || handle.claim().writer != actor.name()
            || !self.holds(&Right::Claim(collection.into()))
        {
            return Err(Refusal::Denied);
        }
        let mut claim = handle.claim().clone();
        if !claim
            .slot()
            .release(&actor.name(), handle.claim().generation)
        {
            return Err(Refusal::Denied);
        }
        claim.writer.clear();
        let record = self.checked_ownership(&claim)?;
        Ok(Effect::Ownership(claim, record))
    }

    // Taking eligibility away from the incumbent also ends the claim.
    // Revoking a waiting participant's grant leaves the incumbent alone.
    pub(super) fn vacancy(&self, actor: &str, right: &Right) -> Result<Option<Record>, Refusal> {
        if let Right::Claim(collection) = right {
            let mut claim = self.state.ownership(collection);
            if claim.slot().release(&actor, claim.generation) {
                claim.writer.clear();
                return self.checked_ownership(&claim).map(Some);
            }
        }
        Ok(None)
    }
}
