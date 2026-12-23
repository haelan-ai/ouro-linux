// SPDX-License-Identifier: MPL-2.0

//! Test program for init's shutdown.
//!
//! Ignores SIGTERM, waits for the client to finish, then asks init to shut
//! down by sending it SIGTERM, and keeps running. init asks every process to stop, and this one
//! won't, so init has to send SIGKILL once the grace period is over.
//! `cargo xtask run` checks that it did.

use std::{
    process, thread,
    time::{Duration, Instant},
};

use store::{Key, SOCKET, client::Client};

use syscall::{
    process::Pid,
    signal::{self, Signal},
};

/// The note the client writes when it has finished its checks.
const DONE: (&str, &str, &str) = ("fixture", "fixture.Note.v1", "done");

/// The longest to wait for it, so a client that never finishes still ends
/// the run.
const LIMIT: Duration = Duration::from_secs(60);

fn main() {
    if let Err(err) = signal::ignore(Signal::TERM) {
        println!("holdout: ignoring SIGTERM failed: {err}");
        process::exit(1)
    }

    let done = Key::new(DONE.0, DONE.1, DONE.2);
    let deadline = Instant::now() + LIMIT;
    while Instant::now() < deadline {
        let finished = Client::connect(SOCKET)
            .ok()
            .and_then(|mut store| store.get(&done).ok().flatten())
            .is_some();
        if finished {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }

    println!("holdout: asking init to shut down");
    if let Err(err) = signal::send(Pid::INIT, Signal::TERM) {
        println!("holdout: sending SIGTERM to init failed: {err}");
        process::exit(1)
    }

    loop {
        thread::sleep(Duration::from_secs(60));
    }
}
