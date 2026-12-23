// SPDX-License-Identifier: MPL-2.0

//! Test program for the time plugin: an SNTP server on `127.0.0.123`
//! whose clock runs 30 seconds ahead of the machine's at its start, so the
//! check needs no internet and sees the clock move.
//!
//! Its clock counts from that start on the monotonic clock, so once the
//! machine's clock has been stepped to agree, it stays agreeing.

use std::{
    net::UdpSocket,
    process,
    time::{Duration, Instant, SystemTime},
};

use ntp::Timestamp;

const ADDRESS: &str = "127.0.0.123:123";

/// How far ahead its clock starts.
const AHEAD: Duration = Duration::from_secs(30);

fn main() {
    let socket = match UdpSocket::bind(ADDRESS) {
        Ok(socket) => socket,
        Err(err) => {
            println!("timeserver: listening on {ADDRESS} failed: {err}");
            process::exit(1)
        }
    };
    let (start, base) = (Instant::now(), SystemTime::now() + AHEAD);
    println!("timeserver: answering on {ADDRESS}, 30 s ahead");

    let mut buf = [0; 512];
    loop {
        let Ok((len, from)) = socket.recv_from(&mut buf) else {
            continue;
        };
        let now = Timestamp::from_system(base + start.elapsed());
        if let Some(reply) = ntp::answer(&buf[..len], now) {
            let _ = socket.send_to(&reply, from);
        }
    }
}
