// SPDX-License-Identifier: MPL-2.0

//! Durations as config writes them: a whole number and its unit, `30s`,
//! `10m` or `1h`. One check and one reader, for every kind that takes a
//! span of time (an envelope's soak, and any plugin's kind that names the
//! format) and for the grammar that writes one.

use crate::schema::Check;

/// A span of time: a whole number and its unit, `s`, `m` or `h`, such as
/// `10m`.
pub const DURATION: Check = Check {
    format: "duration",
    check: |text| {
        seconds(text)
            .map(drop)
            .ok_or_else(|| format!("{text} is not a duration, such as 30s, 10m or 1h"))
    },
    prefix: |text| {
        let digits = text.trim_end_matches(['s', 'm', 'h']);
        digits.bytes().all(|b| b.is_ascii_digit()) && text.len() - digits.len() <= 1
    },
};

/// A duration's seconds: `30s`, `10m` or `1h`.
pub fn seconds(text: &str) -> Option<u64> {
    let unit = text.chars().last()?;
    let number: u64 = text[..text.len() - unit.len_utf8()]
        .parse()
        .ok()
        .filter(|n| *n > 0)?;
    number.checked_mul(match unit {
        's' => 1,
        'm' => 60,
        'h' => 3600,
        _ => return None,
    })
}
