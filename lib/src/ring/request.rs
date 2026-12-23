// SPDX-License-Identifier: MPL-2.0

//! A request can outlive the call that created it. Keep the exact result
//! address, writer generation and deadline with the admitted work. Every
//! answer still requires a live writer handle and an ordinary write grant.
use super::{Effect, Refusal, Ring, lifecycle::Condition};
use crate::engine::request::{Request, Stage};
use crate::{Address, Record, Reply, Right, Version};
use std::fmt;

/// Evidence of one accepted question. Giving another reader a copy
/// supplies no permission to inspect the question or its answer.
///
/// ```compile_fail
/// fn forge(version: ouro::Version) -> ouro::client::submission::LocalReceipt {
///     ouro::client::submission::LocalReceipt(version)
/// }
/// ```
#[derive(Clone, Eq, PartialEq)]
pub struct LocalReceipt(Version);

impl LocalReceipt {
    /// The address the caller submitted. It can recur after a restart.
    pub fn address(&self) -> &Address {
        self.0.address()
    }
}

// Permission to submit need not include permission to track revisions.
impl fmt::Debug for LocalReceipt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalReceipt")
            .field("address", self.address())
            .finish_non_exhaustive()
    }
}

impl Ring<'_> {
    pub(super) fn ask(&self, input: &Record) -> Result<Effect, Refusal> {
        // The caller can propose the input. The admitted schema alone
        // selects where the answer goes and how long the request lasts.
        let key = &input.address;
        let Effect::Put { admitted: row, .. } = self.report(input, None, Condition::Request)?
        else {
            return Err(Refusal::Denied);
        };
        let schema = self
            .state
            .language
            .schema(&key.type_name)
            .ok_or(Refusal::InvalidRecord)?;
        let output = schema.result().ok_or(Refusal::InvalidDefinition)?;
        let until = self
            .state
            .now
            .checked_add(schema.fresh_ticks().ok_or(Refusal::InvalidTime)?)
            .ok_or(Refusal::InvalidTime)?;
        let owner = self.state.ownership(output);
        if owner.writer.is_empty() {
            return Err(Refusal::Denied);
        }
        let result = Address::new(output, &key.id);
        let vacant = !self.state.records.witnessed(&result);
        let reservation =
            Request::reserve(key, result, owner.writer, owner.generation, until, vacant)
                .ok_or(Refusal::Conflict)?;
        Ok(Effect::Request {
            key: key.clone(),
            reservation,
            row,
        })
    }

    pub(super) fn answer(
        &self,
        key: &Address,
        report: &Record,
        reply: Reply,
    ) -> Result<Effect, Refusal> {
        // Check the writer before revealing whether the request exists.
        // The reporter needs permission to see the input independently.
        if !self.may_operate(&report.address, None) || !self.holds(&Right::See(key.clone())) {
            return Err(Refusal::Denied);
        }
        let mut reservation = self
            .state
            .requests
            .get(key)
            .cloned()
            .ok_or(Refusal::Denied)?;
        let owner = self.state.ownership(&reservation.result.type_name);
        let current = reservation.current(&owner.writer, owner.generation);
        if !reservation.accepts(&report.address, &self.state.now, current, reply) {
            return Err(Refusal::Denied);
        }
        let Effect::Put { admitted: row, .. } =
            self.report(report, None, Condition::Answer(reservation.until))?
        else {
            return Err(Refusal::Denied);
        };
        reservation.observe(&report.address, true, current, Some(reply));
        Ok(Effect::Request {
            key: key.clone(),
            reservation,
            row,
        })
    }

    // Called under the submitter's exclusive borrow immediately after
    // admission. The input stays at this version while the owner writes
    // progress and completion to the separate result address.
    pub(crate) fn receipt(&self, key: &Address) -> LocalReceipt {
        let status = self
            .state
            .status(key)
            .expect("admission installed the question");
        LocalReceipt(status.version)
    }

    /// Follow one admitted request across reads. The version checks
    /// the Engine instance, address and input revision. Every reader
    /// must still qualify for disclosure of both sides of the request.
    pub fn follow(&self, receipt: &LocalReceipt) -> Option<Stage> {
        let key = receipt.address();
        if self.status(key)?.version != receipt.0 {
            return None;
        }
        self.outcome(key)
    }

    /// Inspect the current reservation at this address. Use [Self::follow]
    /// to check continuity with a particular submission.
    ///
    /// Tracking the request alone cannot reveal a private reply. Inspect
    /// and track both endpoints before learning whether work has finished.
    pub fn outcome(&self, key: &Address) -> Option<Stage> {
        let (admitted, pending) = self.state.requests.get_key_value(key)?;
        let permits = |address| {
            let access = self.disclosure(address);
            access.inspects() && access.tracks()
        };
        let owner = self.state.ownership(&pending.result.type_name);
        let stage = pending.stage(
            &self.state.now,
            pending.current(&owner.writer, owner.generation),
        );
        super::disclosure::request_stage(
            key,
            admitted,
            permits(admitted),
            permits(&pending.result),
            Some(stage),
        )
    }
}
