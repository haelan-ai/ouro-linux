// SPDX-License-Identifier: MPL-2.0

//! Integer decisions shared by encoder admission, attention and pooling.
//! The fidelity check extracts these same functions with Aeneas.

pub fn admits(tokens: usize, context: usize) -> bool {
    tokens > 0 && tokens <= context
}

pub fn accepts(id: usize, vocabulary: usize) -> bool {
    id < vocabulary
}

/// A zero width rejects a missing or incomplete head.
pub fn head_width(hidden: usize, heads: usize) -> usize {
    if heads == 0 {
        return 0;
    }
    let tail = hidden % heads;
    if tail == 0 { hidden / heads } else { 0 }
}

/// The number of leading rows used by GGUF mean (1) or CLS (2) pooling.
/// Zero rejects an empty input or an unsupported pooling mode.
pub fn pool_rows(pooling: usize, tokens: usize) -> usize {
    if pooling == 1 {
        tokens
    } else if pooling == 2 && tokens > 0 {
        1
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn boundaries_are_checked_before_looking_up_a_row() {
        assert!(!admits(0, 512));
        assert!(admits(512, 512));
        assert!(!admits(513, 512));
        assert!(!accepts(0, 0));
        assert!(accepts(30_521, 30_522));
        assert!(!accepts(30_522, 30_522));
    }

    #[test]
    fn head_partition_and_pooling_never_round_up() {
        assert_eq!(head_width(384, 12), 32);
        assert_eq!(head_width(385, 12), 0);
        assert_eq!(head_width(0, 12), 0);
        assert_eq!(head_width(usize::MAX, 0), 0);
        assert_eq!(head_width(usize::MAX, 1), usize::MAX);
        for n in [0, 1, 2, usize::MAX] {
            assert_eq!(pool_rows(1, n), n);
            assert_eq!(pool_rows(2, n), n.min(1));
            assert_eq!(pool_rows(0, n), 0);
            assert_eq!(pool_rows(3, n), 0);
        }
    }
}
