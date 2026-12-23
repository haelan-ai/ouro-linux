// SPDX-License-Identifier: MPL-2.0

//! Recovery asks two independent questions. Did the steward approve
//! this exact checkpoint? Would today's writer be allowed to install
//! every report that the current run has not already superseded?
use super::{Effect, Origin, Refusal, Ring, lifecycle::Condition};
use crate::engine::recovery::{Destination, contract, decode};

impl Ring<'_> {
    pub(super) fn recover(
        &self,
        collection: &str,
        expected: &[u8; 32],
        received: &[u8; 32],
    ) -> Result<Effect, Refusal> {
        let Origin::Recovery([steward, actor], writer, bytes) = self.origin else {
            return Err(Refusal::Denied);
        };
        if !self.state.governs(Origin::Call(&[steward], None))
            || self.state.principal(actor).is_none()
            || writer.claim().writer != actor.name()
            || !writer.current(self.state, collection)
        {
            return Err(Refusal::Denied);
        }
        if expected != received
            || self
                .state
                .selected(collection)
                .is_some_and(|selected| selected != *expected)
        {
            return Err(Refusal::Conflict);
        }
        let schema = self
            .state
            .language
            .schema(collection)
            .filter(|s| s.persists())
            .ok_or(Refusal::InvalidDefinition)?;
        let current = contract(self.state, schema);
        let batch = decode(schema, bytes).ok_or(Refusal::InvalidRecord)?;
        let participants = [actor];
        let writer = Ring::new(self.state, Origin::Call(&participants, Some(writer)));
        let plan = batch
            .prepare(
                &self.state.records,
                Destination::Ready,
                |saved| saved.is_some_and(|old| current.preserves(old)),
                |_, row| {
                    // An editor must still see and track the destination.
                    // Fresh reports still require all of their link grants.
                    match writer.report(row, None, Condition::Recover).ok()? {
                        Effect::Put {
                            admitted,
                            protected: false,
                        } => Some(admitted),
                        _ => None,
                    }
                },
            )
            .map_err(|_| Refusal::Denied)?;
        Ok(Effect::Recovery(plan.into_changes()))
    }
}
