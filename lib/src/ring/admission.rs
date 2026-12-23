// SPDX-License-Identifier: MPL-2.0

//! The gardener wants two settings to change together. Check them against
//! the same starting point, including every ordinary write permission.
//! The Engine borrows that state exclusively throughout admission and
//! installation. A host waiting on other participants must additionally
//! carry their generations and the basis of their verdicts in the review.
use super::{Effect, Refusal, Ring, lifecycle::Condition};
use crate::engine::admission::{Blocked, Item, Review, Submission, classify};
use crate::{Behavior, Record};

impl Ring<'_> {
    pub(super) fn configure(&self, settings: &[Record]) -> Result<Effect, Refusal> {
        // Check access before using the declaration to classify a
        // document. The spelling of its address never selects the route.
        if settings.iter().any(|r| !self.may_operate(&r.address, None)) {
            return Err(Refusal::Denied);
        }
        let route = classify(
            settings.iter().map(|r| {
                match self
                    .state
                    .language
                    .schema(&r.address.type_name)
                    .and_then(|s| s.behavior())
                {
                    Some(Behavior::Request) => Item::Request,
                    _ => Item::Setting,
                }
            }),
            false,
        );
        if route != Ok(Submission::Configuration) {
            return Err(Refusal::InvalidRecord);
        }
        let review = Review::open(settings.iter().map(|record| (&record.address, record)), ())
            .map_err(|_| Refusal::InvalidRecord)?;
        let plan = review
            .admit_with(&(), |_, record| {
                let Effect::Put { admitted, .. } = self.report(record, None, Condition::Report)?
                else {
                    return Err(Refusal::Denied);
                };
                if self
                    .state
                    .language
                    .schema(&record.address.type_name)
                    .and_then(|s| s.behavior())
                    != Some(Behavior::Configuration)
                {
                    return Err(Refusal::InvalidRecord);
                }
                Ok(admitted)
            })
            .map_err(|reason| match reason {
                Blocked::Refused(why) => why,
                _ => Refusal::InvalidRecord,
            })?;
        Ok(Effect::Configuration(plan.into_changes()))
    }
}
