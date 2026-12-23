// SPDX-License-Identifier: MPL-2.0

use std::time::{Duration, UNIX_EPOCH};

use crate::{LEN, Refusal, Timestamp, answer, reply, request};

/// 2026-01-01T00:00:00Z.
fn time(seconds: u64) -> std::time::SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_767_225_600 + seconds)
}

#[test]
fn timestamps_count_from_1900() {
    assert_eq!(Timestamp::from_system(UNIX_EPOCH).0 >> 32, 2_208_988_800);
    let half = Timestamp::from_system(UNIX_EPOCH + Duration::from_millis(500));
    assert_eq!(half.0 & 0xffff_ffff, 1 << 31);
    assert_eq!(
        half.to_system(time(0)),
        UNIX_EPOCH + Duration::from_millis(500)
    );
}

#[test]
fn a_request_carries_the_clients_time() {
    let sent = Timestamp::from_system(time(0));
    let message = request(sent);
    assert_eq!(message.len(), LEN);
    assert_eq!(message[0], 0b00_100_011);
    assert_eq!(message[40..48], sent.0.to_be_bytes());
}

#[test]
fn a_reply_gives_the_offset_and_the_delay() {
    // Our clock is 10 s behind the server's; the request takes 20 ms each
    // way.
    let sent = Timestamp::from_system(time(0));
    let mut message = answer(
        &request(sent),
        Timestamp::from_system(time(10) + Duration::from_millis(20)),
    )
    .unwrap();
    // The server takes 1 ms before replying.
    let transmit = Timestamp::from_system(time(10) + Duration::from_millis(21));
    message[40..48].copy_from_slice(&transmit.0.to_be_bytes());
    let received = Timestamp::from_system(time(0) + Duration::from_millis(41));

    let sample = reply(&message, sent, received).unwrap();
    let near = |value: i64, want: i64| (value - want).abs() < 1_000;
    assert!(
        near(sample.offset, 10_000_000_000),
        "offset {}",
        sample.offset
    );
    assert!(near(sample.delay, 40_000_000), "delay {}", sample.delay);
    assert_eq!(sample.stratum, 1);
}

#[test]
fn a_clock_decades_off_still_finds_its_offset() {
    // A machine with no real-time clock starts at 1970.
    let sent = Timestamp::from_system(UNIX_EPOCH);
    let message = answer(&request(sent), Timestamp::from_system(time(0))).unwrap();
    let sample = reply(&message, sent, sent).unwrap();
    assert_eq!(sample.offset, 1_767_225_600 * 1_000_000_000);
}

#[test]
fn replies_that_cant_be_used_say_why() {
    let sent = Timestamp::from_system(time(0));
    let good = answer(&request(sent), sent).unwrap();

    let other = Timestamp::from_system(time(1));
    assert_eq!(reply(&good, other, other), Err(Refusal::NotAReply));
    assert_eq!(reply(&good[..40], sent, sent), Err(Refusal::NotAReply));

    let mut kiss = good;
    kiss[1] = 0;
    kiss[12..16].copy_from_slice(b"RATE");
    assert_eq!(
        reply(&kiss, sent, sent),
        Err(Refusal::Kiss("RATE".to_owned()))
    );

    let mut unsynchronized = good;
    unsynchronized[0] |= 0b11 << 6;
    assert_eq!(
        reply(&unsynchronized, sent, sent),
        Err(Refusal::Unsynchronized)
    );

    assert_eq!(answer(&good, sent), None);
}
