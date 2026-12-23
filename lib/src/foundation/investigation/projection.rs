// SPDX-License-Identifier: MPL-2.0

//! Predict selection after adding one alternative to a ranked set.
//! The caller supplies a known best match and uses the same ranking for
//! both inputs. This model has no tie breaker and no way to run a change.

/// What a proposed addition contributes to this one question.
#[derive(Debug, PartialEq, Eq)]
pub enum Addition<T> {
    /// The answer depends on information we lack.
    Unknown,
    /// The addition does not apply to this question.
    Outside,
    /// A matching alternative and its priority. Larger ranks win.
    Ranked(u8, T),
}

/// A conditional choice. Neither branch certifies a subsequent observation.
#[derive(Debug, PartialEq, Eq)]
pub enum Prediction<T> {
    /// No reliable comparison is available.
    Unknown,
    /// Both alternatives match with equal priority.
    Tie,
    /// The original selection would remain.
    Retained(T),
    /// The added alternative would win.
    Added(T),
}

/// Check the value predicted from the same current selection. A new
/// winner may supply the old value. A tie or missing prediction leaves
/// the question open. Even a different value cannot certify recovery.
pub fn changes_value<T: Eq>(current: &T, prediction: &Prediction<T>) -> Option<bool> {
    match prediction {
        Prediction::Unknown | Prediction::Tie => None,
        Prediction::Retained(_) => Some(false),
        Prediction::Added(value) => Some(value != current),
    }
}

/// Project one addition against a disclosed winner. A missing winner
/// means the basis is unknown, even when the addition looks decisive.
/// The result borrows its value from exactly one of the two inputs.
pub fn project<'a, T>(
    current: &'a Option<(u8, T)>,
    addition: &'a Addition<T>,
) -> Prediction<&'a T> {
    let Some((rank, original)) = current else {
        return Prediction::Unknown;
    };
    match addition {
        Addition::Unknown => Prediction::Unknown,
        Addition::Outside => Prediction::Retained(original),
        Addition::Ranked(new, value) if *new > *rank => Prediction::Added(value),
        Addition::Ranked(new, _) if *new < *rank => Prediction::Retained(original),
        Addition::Ranked(..) => Prediction::Tie,
    }
}
