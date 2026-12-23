// SPDX-License-Identifier: MPL-2.0

//! A request reserves its answer before the owner starts work. Reporting
//! progress discloses something about both records, even when there is no
//! answer yet. Check the pair against the same snapshot as the grants.
use super::{Grant, Reader, Record, Service};
use crate::request::Reservation;
use protocol::{client::submission::observe, request::Stage};
use std::time::Instant;

impl Service {
    /// A requester can have permission to run a check and read its
    /// answer without permission to see the question. Verify continuity
    /// internally. Never send a stage or a reason for an absent answer.
    pub(in crate::server) fn read_report(
        &self,
        held: Option<&Grant>,
        asker: &str,
        receipt: &Reservation,
    ) -> Option<Record> {
        let mut state = self.store.state();
        let reader = self.reader(&mut state, held);
        let output = &receipt.result;
        if !reader.permits(&output.collection()) {
            drop(state);
            if let Some(grant) = held {
                crate::audit::refused(&self.store, asker, &output.r#type, 'r', grant);
            }
            return None;
        }
        reader.state.matching(receipt)?;
        reader.report_at(receipt, Instant::now())
    }

    pub(in crate::server) fn read_outcome(
        &self,
        held: Option<&Grant>,
        asker: &str,
        receipt: &Reservation,
    ) -> Option<(Stage, Option<Record>)> {
        let mut state = self.store.state();
        let reader = self.reader(&mut state, held);
        let (request, result) = (&receipt.request, &receipt.result);
        let [input, output] = [request, result].map(|key| {
            let access = reader.access(key.namespace(), &key.r#type);
            access.inspects()
                && access.tracks()
                && !reader.state.secrets.contains(&key.collection())
        });
        let answer = reader.outcome_at(receipt, input, output, Instant::now());
        drop(state);
        // Audit the addresses the caller supplied, including a denial on
        // an absent pair. The audit must never identify a hidden partner.
        if let Some(grant) = held {
            for (key, allowed) in [(request, input), (result, output)] {
                if !allowed {
                    crate::audit::refused(&self.store, asker, &key.r#type, 'r', grant);
                }
            }
        }
        answer
    }
}

impl Reader<'_> {
    fn outcome_at(
        &self,
        receipt: &Reservation,
        input: bool,
        output: bool,
        now: Instant,
    ) -> Option<(Stage, Option<Record>)> {
        let pending = self.state.matching(receipt)?;
        let (request, result) = (&receipt.request, &receipt.result);
        let stage = observe(
            result,
            &pending.result,
            input,
            output,
            Some(self.state.stage_at(request, pending, now)),
        )?;
        if self
            .masks
            .of(result.namespace(), &result.r#type)
            .is_some_and(|names| names.contains("phase"))
        {
            return None;
        }
        let Stage::Reported(_) = stage else {
            return Some((stage, None));
        };
        Some((stage, Some(self.report_at(receipt, now)?)))
    }

    /// Both read paths must disclose precisely the same rendering. Only
    /// the joint observation can additionally reveal the reservation stage.
    fn report_at(&self, receipt: &Reservation, now: Instant) -> Option<Record> {
        let (_, record) = self.state.response_at(&receipt.request, now).ok()??;
        let shown = self.record(&record, None)?;
        // A mask or a filtered link can hide the very field that determined
        // the stage. Exposing the stage would undo that protection.
        let fields = crate::Read::of(&shown.spec);
        let phase = fields.get("phase")?;
        if phase == crate::sensitive::MASK
            || Some(phase) != crate::Read::of(&record.spec).get("phase")
        {
            return None;
        }
        Some(shown)
    }
}
