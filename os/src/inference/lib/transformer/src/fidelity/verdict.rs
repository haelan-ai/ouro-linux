// SPDX-License-Identifier: MPL-2.0

//! The decision extracted by Aeneas. Measurements stay outside this module.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Agree,
    NearTie,
    Reject,
}

pub fn assess(bounded: bool, same: bool, native_close: bool, reference_close: bool) -> Verdict {
    if !bounded {
        Verdict::Reject
    } else if same {
        Verdict::Agree
    } else if native_close && reference_close {
        Verdict::NearTie
    } else {
        Verdict::Reject
    }
}

/// A passing prefix cannot certify an incomplete trace.
pub fn finish(required: usize, checked: usize, accumulated: Verdict) -> Verdict {
    if required != 0 && checked == required {
        accumulated
    } else {
        Verdict::Reject
    }
}

/// A reference with exact agreement must keep it on every replay.
/// Supply the completed suite verdict and the measured error predicate.
pub fn exact(completed: Verdict, zero_error: bool, ties: usize) -> Verdict {
    match completed {
        Verdict::Agree if zero_error && ties == 0 => Verdict::Agree,
        _ => Verdict::Reject,
    }
}

pub fn combine(left: Verdict, right: Verdict) -> Verdict {
    match (left, right) {
        (Verdict::Reject, _) | (_, Verdict::Reject) => Verdict::Reject,
        (Verdict::NearTie, _) | (_, Verdict::NearTie) => Verdict::NearTie,
        _ => Verdict::Agree,
    }
}

/// A file may supply only a nonempty interval contained in that file.
pub fn contains(start: usize, end: usize, first: usize, past: usize) -> bool {
    start <= first && first < past && past <= end
}

/// Both engines must cover the entire suite on the same loaded model.
pub fn paired(
    same_model: bool,
    required: usize,
    cpu: usize,
    gpu: usize,
    left: Verdict,
    right: Verdict,
) -> Verdict {
    if same_model {
        combine(finish(required, cpu, left), finish(required, gpu, right))
    } else {
        Verdict::Reject
    }
}
