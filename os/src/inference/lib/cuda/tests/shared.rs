// SPDX-License-Identifier: MPL-2.0

// Exercise the driver's sizing decision on hosts without libcuda.
#[path = "../src/shared.rs"]
mod shared;

use shared::limit;

#[test]
fn a_larger_context_needs_an_opt_in_at_the_first_extra_score() {
    let fixed = 32 * 4;
    let current = 48 * 1024 - fixed;
    let total = 99 * 1024;
    assert_eq!(limit(4 * 12_256, current, fixed, total), current);
    assert_eq!(limit(4 * 12_257, current, fixed, total), current + 4);
    assert_eq!(limit(4 * 16_384, current, fixed, total), 65_536);
}

#[test]
fn the_compiled_allocation_counts_toward_the_device_limit() {
    let total = 64 * 1024;
    let fixed = 256;
    let current = 48 * 1024 - fixed;
    assert_eq!(limit(65_536, current, fixed, total), total - fixed);
    assert_eq!(limit(usize::MAX, current, fixed, total), total - fixed);
    assert_eq!(limit(65_536, current, fixed, 0), current);
    assert_eq!(limit(4, 65_536, fixed, 99 * 1024), 65_536);
}
