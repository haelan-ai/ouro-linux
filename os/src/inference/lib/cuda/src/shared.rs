// SPDX-License-Identifier: MPL-2.0

/// The device's opt-in limit covers both the fixed allocation in the
/// compiled kernel and the dynamic bytes requested at launch. CUDA's
/// function attribute counts only the latter. Never lower an existing
/// allowance, even on a device without extra opt-in space.
pub(super) fn limit(wanted: usize, current: i32, fixed: i32, total: i32) -> i32 {
    let dynamic = total.saturating_sub(fixed);
    let requested = i32::try_from(wanted).unwrap_or(i32::MAX);
    current.max(requested.min(dynamic))
}
