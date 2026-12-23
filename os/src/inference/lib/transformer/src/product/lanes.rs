// SPDX-License-Identifier: MPL-2.0

//! Routing for paired Q8_0 blocks. Extracted by the fidelity target.

/// Four consecutive products in each half feed the same lane.
pub fn group(byte: usize) -> usize {
    (byte / 4) % 4
}

/// Adjacent blocks must use independent accumulators.
pub fn bank(block: usize) -> usize {
    block % 2
}
