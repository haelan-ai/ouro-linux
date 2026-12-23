// SPDX-License-Identifier: MPL-2.0

//! Keep the initial clock at least as recent as the image that started it.

use std::time::Duration;

/// The earliest the clock may start: when this image's source was last
/// committed (`SOURCE_DATE_EPOCH`, which xtask passes), else 2026-12-01.
const CLOCK_FLOOR: u64 = match option_env!("SOURCE_DATE_EPOCH") {
    Some(epoch) => parse_epoch(epoch),
    None => 1_796_083_200,
};

/// Seconds since 1970 as text, at compile time.
const fn parse_epoch(text: &str) -> u64 {
    let bytes = text.as_bytes();
    let mut value = 0u64;
    let mut at = 0;
    while at < bytes.len() {
        assert!(
            bytes[at].is_ascii_digit(),
            "SOURCE_DATE_EPOCH isn't seconds"
        );
        value = value * 10 + (bytes[at] - b'0') as u64;
        at += 1;
    }
    value
}

/// Never lets the clock start before the image was made: a board whose
/// real-time clock has no battery, as the Jetson dev kit's, starts at
/// 1970, where no certificate is valid yet, so the API would refuse every
/// client until time is synchronized. It's stepped forward to
/// `CLOCK_FLOOR`, and synchronizing corrects it from there.
pub(super) fn floor_clock() {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let floor = Duration::from_secs(CLOCK_FLOOR);
    if now >= floor {
        return;
    }
    let behind = (floor - now).as_nanos() as i64;
    match syscall::clock::step(behind) {
        Ok(()) => say!(
            "init: the clock read {} s, before this image was made: set to {CLOCK_FLOOR}",
            now.as_secs()
        ),
        Err(err) => say!("init: setting the clock forward failed: {err}"),
    }
}
