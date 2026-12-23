// SPDX-License-Identifier: MPL-2.0

//! A submission asks the system to decide once. The answer can get lost
//! on the way back. Asking again could open a second work order.
//!
//! [submit] separates preparation from delivery. A [Decision] describes
//! admission. Later, [observe] connects a report to one admitted request
//! under the reader's current permissions. Neither grants a write.
//!
//! A viewer has no submission methods. The host must supply a path to
//! admission, such as [crate::Engine::submitter].
mod local;
pub use crate::ring::LocalReceipt;
pub use crate::ring::disclosure::request_stage as observe;
pub use local::Submitter;

use crate::foundation::record::{identifier, names};
use std::fmt;

/// A complete answer from the system. The details of a refusal may have
/// a different type from a receipt. Both can carry ordered verdicts.
#[derive(Clone, Debug, Eq, PartialEq)]
#[must_use]
pub enum Decision<A, R = A> {
    /// The system accepted the submission. Work may still be in progress.
    Accepted(A),
    /// Admission succeeded. The evidence for history has yet to reach
    /// its readers. Preserve the receipt and never resubmit this work.
    AwaitingPublication(A),
    /// The system returned a negative decision. It can include an owner's
    /// failure report after work began.
    Refused(R),
}

impl<A, R> Decision<A, R> {
    /// Keep the admission result alone. Both affirmative states mean the
    /// caller has already spent this submission. Inspect the variant first
    /// when reporting publication or deciding whether to wait for history.
    pub fn into_result(self) -> Result<A, R> {
        match self {
            Self::Accepted(receipt) | Self::AwaitingPublication(receipt) => Ok(receipt),
            Self::Refused(reason) => Err(reason),
        }
    }
}

/// A caller that cannot express a pending publication must still tell
/// the person that the change took effect.
pub const PENDING: &str =
    "The change was accepted. Publication for history is pending. Do not submit it again.";

/// Why the caller lacks a decision. A preparatory read can fail before a
/// write is sent. A timeout during delivery has a different meaning.
#[derive(Debug, Eq, PartialEq)]
pub enum Failure<E> {
    /// Preparation failed before this submission reached its sender.
    NotSent(E),
    /// Delivery began but no trustworthy decision came back.
    Unknown(E),
}

impl<E: fmt::Display> fmt::Display for Failure<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotSent(e) => write!(f, "submission was not sent ({e})"),
            Self::Unknown(e) => write!(
                f,
                "submission outcome is unknown ({e}). Check before submitting again"
            ),
        }
    }
}

impl<E: std::error::Error + 'static> std::error::Error for Failure<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(match self {
            Self::NotSent(e) | Self::Unknown(e) => e,
        })
    }
}

/// Cross the delivery boundary at most once. The sender consumes the
/// prepared message. Any retry requires a new decision by the caller.
/// This counts invocations of the sender. A transport must also honor
/// that contract if it can reconnect or forward a message.
pub fn submit<I, A, R, E>(
    prepared: Result<I, E>,
    send: impl FnOnce(I) -> Result<Decision<A, R>, E>,
) -> Result<Decision<A, R>, Failure<E>> {
    let message = prepared.map_err(Failure::NotSent)?;
    send(message).map_err(Failure::Unknown)
}

/// The owner's judgment on one document in a batch.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Verdict {
    /// The document address, or an empty string for the entire submission.
    pub document: String,
    /// An individual acceptance cannot override a refusal of the batch.
    pub rejection: Option<String>,
}

impl Decision<Vec<Verdict>> {
    /// Decode an atomic decision. A refusal may carry favorable verdicts
    /// or no explanation. A positive reply contradicting any verdict is
    /// unusable. Partial recovery reports have a different contract.
    pub fn batch(accepted: bool, rows: Vec<Verdict>) -> Option<Self> {
        Self::reported(accepted, false, rows)
    }

    /// Only a positive decision can have evidence waiting for publication.
    /// A conflicting reply leaves the outcome unknown. Neither history
    /// status changes the permission needed to read the owner's answer.
    pub fn reported(accepted: bool, pending: bool, rows: Vec<Verdict>) -> Option<Self> {
        if !accepted {
            (!pending).then_some(Self::Refused(rows))
        } else if rows.iter().any(|row| row.rejection.is_some()) {
            None
        } else if pending {
            Some(Self::AwaitingPublication(rows))
        } else {
            Some(Self::Accepted(rows))
        }
    }

    /// Follow a single accepted request of the expected type. Never pick
    /// the first of several matches or use an ID supplied by a refusal.
    /// The caller supplies the declared type. An ID carries no permissions.
    pub fn request_id(&self, expected: &str) -> Option<&str> {
        let (Self::Accepted(rows) | Self::AwaitingPublication(rows)) = self else {
            return None;
        };
        accepted_id(rows, expected)
    }
}

/// Extract the identity from verdicts whose overall acceptance the caller
/// already checked. Use [Decision::request_id] when the decision is available.
pub fn accepted_id<'a>(rows: &'a [Verdict], expected: &str) -> Option<&'a str> {
    let [row] = rows else { return None };
    let (ty, id) = row.document.split_once('/')?;
    (row.rejection.is_none() && ty == expected && names::is_type(ty) && identifier(id))
        .then_some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_exact_accepted_address_identifies_a_request() {
        let ty = "garden.Vent.v1.check";
        let row = |document: &str| Verdict {
            document: document.into(),
            rejection: None,
        };
        let good = row("garden.Vent.v1.check/1.2");
        let rows = vec![good.clone()];
        assert_eq!(Decision::Accepted(rows.clone()).request_id(ty), Some("1.2"));
        assert_eq!(
            Decision::AwaitingPublication(rows.clone()).request_id(ty),
            Some("1.2")
        );
        assert_eq!(Decision::Refused(rows.clone()).request_id(ty), None);
        assert_eq!(
            Decision::Accepted(vec![good.clone(), good]).request_id(ty),
            None
        );
        for doc in [
            "garden.Vent.v1.check/",
            "garden.Vent.v1.check/1/2",
            "garden.Vent.v1.check/1 2",
            "garden.Vent.v1.result/1.2",
            "garden.Vent.v1.check",
        ] {
            assert_eq!(Decision::Accepted(vec![row(doc)]).request_id(ty), None);
        }
    }

    #[test]
    fn partial_verdicts_do_not_imply_partial_commit() {
        let rows = vec![
            Verdict {
                document: "east".into(),
                rejection: None,
            },
            Verdict {
                document: "west".into(),
                rejection: Some("closed".into()),
            },
        ];
        assert_eq!(
            Decision::batch(false, rows.clone()),
            Some(Decision::Refused(rows.clone()))
        );
        assert_eq!(Decision::batch(true, rows), None);
        assert_eq!(
            Decision::batch(true, vec![]),
            Some(Decision::Accepted(vec![]))
        );
    }
}
