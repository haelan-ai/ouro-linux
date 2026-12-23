// SPDX-License-Identifier: MPL-2.0

/// Counts for the sparse index. 'seen' includes the current token.
/// The layout checks that width is nonzero. Only complete blocks can
/// enter the index, and the budget counts tokens, not blocks.
pub fn counts(seen: usize, width: usize, budget: usize) -> (usize, usize) {
    let complete = seen / width;
    let allowed = budget / width;
    let keep = if allowed < complete {
        allowed
    } else {
        complete
    };
    (complete, keep)
}
