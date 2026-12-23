// SPDX-License-Identifier: MPL-2.0

//! A local caller gets a synchronous answer. There is no connection to
//! lose, so the only alternatives here are acceptance and refusal.
use super::{Decision, LocalReceipt, submit};
use crate::{Change, Engine, Identity, Record, Refusal, Ring};
use std::convert::Infallible;

/// A caller may offer settings or ask for work. It receives no access to
/// the Engine's administrative methods or its other participants.
///
/// ```compile_fail,E0382
/// fn repeat(sender: ouro::client::submission::Submitter<'_>, question: ouro::Record) {
///     let _ = sender.ask(question.clone());
///     let _ = sender.ask(question);
/// }
/// ```
pub struct Submitter<'a> {
    engine: &'a mut Engine,
    chain: &'a [&'a Identity],
}

impl Engine {
    /// Lend the named participants an intake for one submission. The Ring
    /// still judges the entire chain against the change they propose.
    pub fn submitter<'a>(&'a mut self, chain: &'a [&'a Identity]) -> Submitter<'a> {
        Submitter {
            engine: self,
            chain,
        }
    }
}

impl Submitter<'_> {
    /// Decide all the supplied settings together.
    pub fn configure(self, settings: Vec<Record>) -> Decision<(), Refusal> {
        self.deliver(Change::Configure(settings), |_| ())
    }

    /// Collect evidence of this admission. Inspect its progress through
    /// [Ring::follow] even if a different reader picks up the receipt.
    pub fn ask(self, question: Record) -> Decision<LocalReceipt, Refusal> {
        let key = question.address.clone();
        self.deliver(Change::Ask(question), |ring| ring.receipt(&key))
    }

    fn deliver<T>(
        self,
        change: Change,
        receipt: impl FnOnce(Ring<'_>) -> T,
    ) -> Decision<T, Refusal> {
        // Only the two changes above can arrive here. Neither issues a
        // credential. Admission and journaling happen inside Engine::apply.
        let answer = submit(Ok::<_, Infallible>(change), |proposal| {
            Ok(match self.engine.apply(self.chain, proposal) {
                Ok(_) => Decision::Accepted(receipt(self.engine.ring(self.chain))),
                Err(reason) => Decision::Refused(reason),
            })
        });
        match answer {
            Ok(decision) => decision,
            Err(super::Failure::NotSent(never) | super::Failure::Unknown(never)) => match never {},
        }
    }
}
