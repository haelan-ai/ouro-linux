// SPDX-License-Identifier: MPL-2.0

//! SNTP, RFC 4330: the simple form of NTP a client uses to ask one server
//! the time. Messages only, as bytes, with no sockets, so it is tested on
//! the host.
//!
//! A message is 48 bytes. Times in it are NTP timestamps: seconds since
//! 1900 in the high 32 bits and a binary fraction of a second in the low
//! 32. The client puts its clock's time in the request; the server copies
//! it back, with the times it got the request and sent the reply. With the
//! time the reply arrived, that gives the clock's offset from the server
//! and the round trip's delay.

#[cfg(test)]
mod tests;

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The length of a message without extensions.
pub const LEN: usize = 48;

/// The port servers listen on.
pub const PORT: u16 = 123;

/// Seconds from 1900, NTP's epoch, to 1970, Unix's.
const UNIX_OFFSET: u64 = 2_208_988_800;

const VERSION: u8 = 4;
const MODE_CLIENT: u8 = 3;
const MODE_SERVER: u8 = 4;
/// The leap indicator that says the server's own clock isn't synchronized.
const LEAP_UNSYNCHRONIZED: u8 = 3;

/// A time as NTP writes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timestamp(pub u64);

impl Timestamp {
    /// `time` as an NTP timestamp. Timestamps repeat every 136 years, so
    /// only the differences between them are meaningful, which is all the
    /// arithmetic here uses.
    pub fn from_system(time: SystemTime) -> Self {
        let since = time.duration_since(UNIX_EPOCH).unwrap_or_default();
        let seconds = since.as_secs().wrapping_add(UNIX_OFFSET);
        let fraction = (u64::from(since.subsec_nanos()) << 32) / 1_000_000_000;
        Self((seconds << 32) | fraction)
    }

    /// The timestamp as a time, taking the era nearest `near`.
    pub fn to_system(self, near: SystemTime) -> SystemTime {
        let nanoseconds = Timestamp::from_system(near).until(self);
        let magnitude = Duration::from_nanos(nanoseconds.unsigned_abs());
        if nanoseconds >= 0 {
            near + magnitude
        } else {
            near - magnitude
        }
    }

    /// Nanoseconds from `self` to `later`, which may be earlier: correct
    /// when the two are within 68 years of each other, whatever the era.
    fn until(self, later: Timestamp) -> i64 {
        let ticks = later.0.wrapping_sub(self.0) as i64;
        ((i128::from(ticks) * 1_000_000_000) >> 32) as i64
    }
}

/// What one exchange with a server found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sample {
    /// How far the server's clock is ahead of ours, in nanoseconds; behind
    /// if negative. Adding it to our clock makes them agree.
    pub offset: i64,
    /// The round trip's time on the network, in nanoseconds.
    pub delay: i64,
    /// The server's distance from a reference clock: 1 for a server with
    /// one attached, 2 for one that asks such a server, and so on.
    pub stratum: u8,
}

/// A request, sent at `sent` by the client's clock.
pub fn request(sent: Timestamp) -> [u8; LEN] {
    let mut out = [0; LEN];
    out[0] = (VERSION << 3) | MODE_CLIENT;
    out[40..48].copy_from_slice(&sent.0.to_be_bytes());
    out
}

/// Why a reply can't be used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Too short, not from a server, or not an answer to our request.
    NotAReply,
    /// The server says its own clock isn't synchronized.
    Unsynchronized,
    /// The server asks us to stop, or go elsewhere: a "kiss of death",
    /// with its four-letter code, such as `RATE`.
    Kiss(String),
}

/// Reads `bytes`, the reply to a request sent at `sent` and received at
/// `received`, both by the client's clock.
pub fn reply(bytes: &[u8], sent: Timestamp, received: Timestamp) -> Result<Sample, Refusal> {
    if bytes.len() < LEN {
        return Err(Refusal::NotAReply);
    }
    let leap = bytes[0] >> 6;
    let mode = bytes[0] & 0b111;
    let stratum = bytes[1];
    let timestamp = |at: usize| {
        Timestamp(u64::from_be_bytes(
            bytes[at..at + 8].try_into().expect("8 bytes"),
        ))
    };
    let (originate, receive, transmit) = (timestamp(24), timestamp(32), timestamp(40));

    // The server copies our request's time back: a reply without it isn't
    // an answer to this request.
    if mode != MODE_SERVER || originate != sent || transmit.0 == 0 {
        return Err(Refusal::NotAReply);
    }
    if stratum == 0 {
        let code = String::from_utf8_lossy(&bytes[12..16]).into_owned();
        return Err(Refusal::Kiss(code));
    }
    if leap == LEAP_UNSYNCHRONIZED {
        return Err(Refusal::Unsynchronized);
    }

    // RFC 4330: offset = ((T2 - T1) + (T3 - T4)) / 2, delay = (T4 - T1) -
    // (T3 - T2), with T1 sent, T2 the server's receive, T3 its transmit and
    // T4 received.
    let offset = (sent.until(receive) + received.until(transmit)) / 2;
    let delay = sent.until(received) - receive.until(transmit);
    Ok(Sample {
        offset,
        delay,
        stratum,
    })
}

/// A server's reply to `request`, for a server whose clock reads `now`
/// for both receiving and sending: what a test server sends. `None` if
/// `request` isn't a client's request.
pub fn answer(request: &[u8], now: Timestamp) -> Option<[u8; LEN]> {
    if request.len() < LEN || request[0] & 0b111 != MODE_CLIENT {
        return None;
    }
    let mut out = [0; LEN];
    out[0] = (VERSION << 3) | MODE_SERVER;
    // Stratum 1, with a made-up reference.
    out[1] = 1;
    out[12..16].copy_from_slice(b"TEST");
    out[24..32].copy_from_slice(&request[40..48]);
    out[32..40].copy_from_slice(&now.0.to_be_bytes());
    out[40..48].copy_from_slice(&now.0.to_be_bytes());
    Some(out)
}
