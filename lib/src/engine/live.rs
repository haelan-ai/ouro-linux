// SPDX-License-Identifier: MPL-2.0

//! A decision occupies one place in the history, even if it changes several
//! records. Read submit from top to bottom. No host callback can interleave
//! another decision between judgment, installation and the receipt.

use super::Engine;

/// Only implementations inside the Engine can supply a plan and consume it.
/// A participant can present evidence. It cannot implement a different judge.
pub(super) trait Governed {
    type Origin<'a>;
    type Proposal;
    type Trace;
    type Plan;
    type Output;
    type Error;

    fn exhausted() -> Self::Error;
    fn judge(
        &self,
        origin: Self::Origin<'_>,
        proposal: Self::Proposal,
    ) -> (Self::Trace, Result<Self::Plan, Self::Error>);

    // A complete event needs one slot. A host that retains a receipt for
    // each affected address needs a contiguous interval for the whole batch.
    fn width(_: &Self::Trace) -> usize {
        1
    }

    fn install_plan(&mut self, trace: &Self::Trace, plan: Self::Plan) -> Self::Output;
    fn record(
        &mut self,
        first: u64,
        trace: Self::Trace,
        result: &Result<Self::Output, Self::Error>,
    );
}

impl<S> Engine<S> {
    // All entry points, including launch and recovery, converge here.
    // Only the private plan can reach the installer. Its type has no lifetime
    // tied to the host and no API through which it can be saved for later.
    pub(super) fn submit(
        &mut self,
        origin: S::Origin<'_>,
        change: S::Proposal,
    ) -> Result<S::Output, S::Error>
    where
        S: Governed,
    {
        // 1. Read the preceding state once. Preserve a trace even for a denial.
        let (trace, decision) = self.state.judge(origin, change);

        // 2. Reserve every receipt before touching a record. A position can
        // never wrap or refer to two different decisions in the same run.
        let width = u64::try_from(S::width(&trace)).map_err(|_| S::exhausted())?;
        if width == 0 {
            return Err(S::exhausted());
        }
        let last = self.sequence.checked_add(width).ok_or_else(S::exhausted)?;
        let first = self.sequence + 1;

        // 3. Installation is infallible. A refusal skips it altogether.
        // With exclusive access, the first possible observer sees the whole
        // decision, including the record of why it happened.
        let result = decision.map(|plan| self.state.install_plan(&trace, plan));
        self.state.record(first, trace, &result);
        self.sequence = last;
        result
    }
}
