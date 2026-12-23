// SPDX-License-Identifier: MPL-2.0

//! A writer presents a live claim alongside the ordinary credential chain.
//! The journal retains only its description. Replaying that data cannot
//! reconstruct the Engine-bound handle.
use super::{Engine, Identity, Origin, Outcome, State};
use crate::{Address, Change, Record, Refusal, Ring, Value, standard};
use std::sync::Arc;

/// Public information about a claim. Each successful acquisition advances
/// the generation, even if the same participant returns.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Claim {
    /// Exact namespace, kind, version and facet.
    pub collection: String,
    /// The principal responsible for producing records.
    pub writer: String,
    /// A number local to this collection in this Engine.
    pub generation: u64,
}

impl Claim {
    pub(crate) fn slot(&self) -> crate::ring::authority::Slot<&str> {
        crate::ring::authority::Slot::recorded(
            (!self.writer.is_empty()).then_some(self.writer.as_str()),
            self.generation,
        )
    }

    pub(crate) fn record(&self) -> Record {
        Record::new(standard::ownership(&self.collection))
            .with("writer", Value::Text(self.writer.clone()))
            .with("generation", Value::Count(self.generation))
    }
}

/// Evidence issued for one acquisition. The Ring checks this handle, the
/// current owner and all operation grants again on every use.
///
/// ```compile_fail
/// fn forge(claim: ouro::Claim) -> ouro::Writer {
///     ouro::Writer { claim, engine: std::sync::Arc::new(()) }
/// }
/// ```
#[derive(Debug)]
pub struct Writer {
    claim: Claim,
    engine: Arc<()>,
}

impl Writer {
    /// A description that can be retained after withdrawal.
    pub fn claim(&self) -> &Claim {
        &self.claim
    }

    /// Check the current grants for a proposed write. The last credential
    /// must belong to the writer. Earlier participants are its callers.
    pub fn ring<'a>(&'a self, engine: &'a Engine, chain: &'a [&'a Identity]) -> Ring<'a> {
        Ring::new(&engine.state, Origin::Call(chain, Some(self)))
    }

    /// Submit a direct or routed write with this claim. The handle cannot
    /// be used for unrelated changes or to replace a missing credential.
    pub fn apply(
        &self,
        engine: &mut Engine,
        chain: &[&Identity],
        change: Change,
    ) -> Result<(), Refusal> {
        engine
            .submit(Origin::Call(chain, Some(self)), change)
            .map(|_| ())
    }

    /// Yield ownership while retaining eligibility to claim again.
    /// Dropping a local handle alone never changes the shared store.
    pub fn relinquish(&self, engine: &mut Engine, actor: &Identity) -> Result<(), Refusal> {
        self.apply(
            engine,
            &[actor],
            Change::Relinquish(self.claim.collection.clone()),
        )
    }

    // Two greenhouses can both have a first writer called "primary". The private
    // allocation identifies the issuing engine before we compare the public parts
    // of the claim.
    pub(crate) fn current(&self, state: &State, collection: &str) -> bool {
        Arc::ptr_eq(&self.engine, &state.instance)
            && self.claim.collection == collection
            && state
                .ownership(collection)
                .slot()
                .current(&self.claim.writer.as_str(), self.claim.generation)
    }
}

impl Engine {
    /// Acquire a vacant collection as the named participant.
    pub fn claim(&mut self, actor: &Identity, collection: &str) -> Result<Writer, Refusal> {
        match self.apply(&[actor], Change::Claim(collection.into()))? {
            Outcome::Claimed(writer) => Ok(writer),
            _ => unreachable!("claim admission issues a writer"),
        }
    }
}

impl State {
    // The managed record is the authority for this collection. No second
    // mutable directory of writers can disagree with the published data.
    pub(crate) fn ownership(&self, collection: &str) -> Claim {
        // The first acquisition starts from a vacant collection at generation
        // zero. On withdrawal, preserve the generation and clear only the writer.
        // Enrollment forbids an empty participant name.
        let mut claim = Claim {
            collection: collection.into(),
            writer: String::new(),
            generation: 0,
        };
        if let Some(record) = self.records.get(&standard::ownership(collection)) {
            let (Value::Text(writer), Value::Count(generation)) =
                (&record.fields["writer"], &record.fields["generation"])
            else {
                unreachable!("admission checks the managed ownership schema");
            };
            claim.writer.clone_from(writer);
            claim.generation = *generation;
        }
        claim
    }

    // Acquisition and departure both replace the ownership record. Only
    // acquisition returns a handle, and only after the new record is visible to
    // the next decision.
    pub(super) fn install_claim(&mut self, claim: Claim, record: Record) -> Outcome {
        self.publish_managed(record);
        if claim.writer.is_empty() {
            Outcome::Applied
        } else {
            Outcome::Claimed(Writer {
                claim,
                engine: self.instance.clone(),
            })
        }
    }

    // Stored observations retain their provenance. They disappear from
    // live reads as soon as their writer's generation ends.
    pub(super) fn writer_current(&self, address: &Address) -> bool {
        if !self
            .language
            .schema(&address.type_name)
            .is_some_and(|s| s.requires_claim())
        {
            return true;
        }
        // A new owner may have arrived before its first report. Keep the old
        // reading out of both the live view and rate calculations in that
        // interval.
        let owner = self.ownership(&address.type_name);
        !owner.writer.is_empty()
            && self
                .revisions
                .get(address)
                .is_some_and(|revision| revision.generation == Some(owner.generation))
    }
}
