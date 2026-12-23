// SPDX-License-Identifier: MPL-2.0

//! The decoder admits a bounded, contiguous slice and restores each expert
//! contribution to its original token and rank before reducing it.

pub fn portion(remaining: usize) -> usize {
    if remaining < 64 { remaining } else { 64 }
}

/// The checked model has at least one selected expert per routed token.
pub fn owner(slot: usize, width: usize) -> (usize, usize) {
    (slot / width, slot % width)
}

/// All four facts must hold for one checkpoint of this loaded model.
pub fn reuse(fresh: bool, same_caller: bool, static_prefix: bool, same_tokens: bool) -> bool {
    fresh && same_caller && static_prefix && same_tokens
}

/// Admit a consecutive append at the committed history length. Return the
/// number of leading rows for which the entire visible prefix fits in top.
/// Compare with the remaining capacity before forming any end position.
pub fn attention(start: usize, len: usize, capacity: usize, top: usize) -> Option<usize> {
    if len == 0 || len > 64 || top == 0 || start > capacity || len > capacity - start {
        return None;
    }
    if start >= top {
        return Some(0);
    }
    let dense = top - start;
    Some(if dense < len { dense } else { len })
}

/// Exclusive history bound for a row of an admitted attention batch.
pub fn visible(start: usize, row: usize) -> usize {
    start + row + 1
}

#[cfg(test)]
mod tests {
    use super::{attention, visible};

    #[test]
    fn every_row_sees_its_own_prefix_even_when_a_batch_crosses_the_cutoff() {
        for len in 1..=64 {
            for top in [1, 2, 65, 2048, usize::MAX] {
                for start in [0, 1, 64, 2017, 2048, usize::MAX - len] {
                    let capacity = start + len;
                    let dense = attention(start, len, capacity, top).unwrap();
                    for row in 0..len {
                        assert_eq!(row < dense, visible(start, row) <= top);
                        assert_eq!(visible(start, row), capacity - (len - row - 1));
                    }
                    assert_eq!(attention(start, len, capacity - 1, top), None);
                }
            }
        }
    }

    #[test]
    fn invalid_attention_ranges_fail_before_advancing_history() {
        assert_eq!(attention(0, 0, 64, 1), None);
        assert_eq!(attention(0, 65, 128, 1), None);
        assert_eq!(attention(0, 1, 64, 0), None);
        assert_eq!(attention(usize::MAX, 1, 0, 1), None);
        assert_eq!(attention(usize::MAX, 1, usize::MAX, 1), None);
    }
}
