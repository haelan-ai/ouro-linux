// SPDX-License-Identifier: MPL-2.0

//! Admission and progress during a handoff. The host owns the clock,
//! verifies receipts, and decides which operations require a handoff.
//! Another observation is safe after silence. Another submission is not.

/// Derived from the currently admitted operation and its owner's report.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Phase {
    /// No transition holds the reservation.
    Serving,
    /// One owner is staging a transition.
    Preparing,
    /// Protect the path to a durable checkpoint.
    Quiescing,
}

/// Work that competes with a transition. Essential work includes reading
/// status and writing, authenticating and recovering the checkpoint.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Work {
    /// Reserve another transition.
    Transition,
    /// Admit an ordinary mutation.
    Change,
    /// Open an expensive snapshot.
    BulkRead,
    /// Check status or complete the handoff.
    Essential,
}

impl Phase {
    /// A reservation excludes competing transitions immediately. Its owner
    /// can stage an image while bulk reads are still available.
    pub fn admits(self, work: Work) -> bool {
        match work {
            Work::Essential => true,
            Work::Transition | Work::Change => self == Self::Serving,
            Work::BulkRead => self != Self::Quiescing,
        }
    }
}

/// A single attempt. Claim the submission before crossing the transport
/// boundary. Even an error leaves the attempt in observation mode.
#[derive(Debug, Default)]
pub struct Attempt {
    sent: bool,
}

impl Attempt {
    /// Empty after the first call, including when the first reply was lost.
    pub fn submit<T>(&mut self, send: impl FnOnce() -> T) -> Option<T> {
        if self.sent {
            return None;
        }
        self.sent = true;
        Some(send())
    }

    /// Once submitted, do not switch to another basis for proceeding.
    pub fn sent(&self) -> bool {
        self.sent
    }
}

/// The caller supplies a proof only after verifying its content, identity
/// and binding to this attempt. Missing data and a lost reply both mean
/// there is no proof yet. A refusal is conclusive.
#[derive(Debug, Eq, PartialEq)]
pub enum Decision<T, E> {
    /// Look for evidence again.
    Observe,
    /// The expected evidence arrived within the budget.
    Confirmed(T),
    /// The observer found a terminal error.
    Rejected(E),
    /// The wait ended without a timely proof.
    Unconfirmed,
}

/// A deadline limits waiting. It cannot supply the missing witness.
pub fn decide<T, E>(result: Result<Option<T>, E>, within_budget: bool) -> Decision<T, E> {
    match result {
        Err(reason) => Decision::Rejected(reason),
        Ok(_) if !within_budget => Decision::Unconfirmed,
        Ok(None) => Decision::Observe,
        Ok(Some(proof)) => Decision::Confirmed(proof),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_lost_reply_never_reopens_submission() {
        let mut attempt = Attempt::default();
        assert_eq!(attempt.submit(|| Err::<(), _>("lost")), Some(Err("lost")));
        for _ in 0..100 {
            assert_eq!(attempt.submit(|| unreachable!()), None::<()>);
            assert!(attempt.sent());
            assert_eq!(decide(Ok::<Option<u8>, ()>(None), true), Decision::Observe);
        }
        assert_eq!(decide(Ok::<_, ()>(Some(7)), true), Decision::Confirmed(7));
        for proof in [None, Some(7)] {
            assert_eq!(decide(Ok::<_, ()>(proof), false), Decision::Unconfirmed);
        }
        for open in [false, true] {
            assert_eq!(
                decide::<(), _>(Err("changed"), open),
                Decision::Rejected("changed")
            );
        }
    }

    #[test]
    fn preserve_the_path_to_completion() {
        for phase in [Phase::Serving, Phase::Preparing, Phase::Quiescing] {
            assert!(phase.admits(Work::Essential));
            assert_eq!(phase.admits(Work::Transition), phase == Phase::Serving);
            assert_eq!(phase.admits(Work::Change), phase == Phase::Serving);
            assert_eq!(phase.admits(Work::BulkRead), phase != Phase::Quiescing);
        }
    }
}
