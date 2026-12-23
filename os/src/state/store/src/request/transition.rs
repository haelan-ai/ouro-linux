// SPDX-License-Identifier: MPL-2.0

//! The active owner reserves the transition. A saved row, an unrelated
//! result with the same name or a replacement writer cannot close intake.

use super::{Record, Reply, Reservation, Stage, State, Store};
use protocol::upgrade::lifecycle::Phase;
use std::time::Instant;

pub(crate) struct Transition {
    pub(crate) receipt: Reservation,
    pub(crate) quiesces: fn(&Record) -> bool,
}

impl State {
    pub(crate) fn lifecycle(&self, now: Instant) -> Phase {
        let Some(transition) = &self.transition else {
            return Phase::Serving;
        };
        let receipt = &transition.receipt;
        let Some(pending) = self.matching(receipt) else {
            return Phase::Serving;
        };
        match self.stage_at(receipt.request(), pending, now) {
            Stage::Waiting => Phase::Preparing,
            Stage::Reported(Reply::Running | Reply::Acknowledged) => {
                if self
                    .records
                    .get(&receipt.result)
                    .is_some_and(transition.quiesces)
                {
                    Phase::Quiescing
                } else {
                    Phase::Preparing
                }
            }
            Stage::Reported(Reply::Failed | Reply::Done) | Stage::Expired | Stage::Closed => {
                Phase::Serving
            }
        }
    }
}

impl Store {
    /// Re-evaluate current authority and progress on each admission.
    pub fn lifecycle(&self) -> Phase {
        self.state().lifecycle(Instant::now())
    }
}
