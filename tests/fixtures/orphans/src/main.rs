// SPDX-License-Identifier: MPL-2.0

//! Test program for init's reaping.
//!
//! Starts three children and exits at once. The children outlive it, so the
//! kernel reparents them to PID 1, and init has to collect each one when it
//! exits. `cargo xtask run` checks that init reaped every PID printed here.
//!
//! Each child is this same program again, started with `child <n>`.
//!
//! Once init has restarted it three times, by the count in init's status
//! file, it stays up instead: init has shown its restarts, and a service
//! that never stays up would keep the node from being ready.
//!
//! Each time it starts it publishes `fixture.Start.v1.state/orphans`,
//! `start=<restarts>`, as a plugin publishes its state: the store takes it
//! away when this program goes, and the next start must claim its type
//! again and write it anew, so the client checks a restarted program's
//! state comes back.

use std::{
    env, fs, process,
    process::Command,
    thread,
    time::{Duration, Instant},
};

use store::{Collection, Key, SOCKET, client::Client};

/// Claims its state's type and writes this start's, as a restarted plugin
/// must, waiting a little for the store to let go of the last start's
/// claim; the connection holds the claim.
fn publish(restarts: u32) -> Option<Client> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let attempt = Client::connect(SOCKET)
            .map_err(store::client::Error::from)
            .and_then(|mut store| {
                store.claim_described(
                    &[Collection::new("fixture", STATE)],
                    &STARTED.published(&[], &[]),
                )?;
                store.create(
                    Key::new("fixture", STATE, "orphans"),
                    STARTED.write(
                        &[(config::field!(STARTED, "start"), restarts.to_string())],
                        "node/node.Program.v1.state/orphans",
                    ),
                )?;
                Ok(store)
            });
        match attempt {
            Ok(store) => return Some(store),
            Err(err) if Instant::now() >= deadline => {
                println!("orphans: publishing start {restarts} failed: {err}");
                return None;
            }
            Err(_) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Its state's type.
const STATE: &str = "fixture.Start.v1.state";

/// Its state, described.
const STARTED: config::schema::Described = config::schema::Described::new(
    STATE,
    "which start of the orphans fixture this is, so the client sees a restarted plugin claim its type again",
    &[config::schema::Observed {
        name: "start",
        shape: config::schema::Shape::Integer {
            min: 0,
            max: i64::MAX,
        },
        nature: config::schema::Nature::Fact,
        description: "how many times init restarted it",
    }],
);

/// Init's status file for this program.
const STATUS: &str = "/run/node/run/init/orphans";

/// How much longer each child lives than the one before it.
const STEP: Duration = Duration::from_millis(100);

fn main() {
    let args: Vec<String> = env::args().collect();
    if let [_, mode, nth] = args.as_slice()
        && mode == "child"
    {
        child(nth.parse().unwrap_or(1));
    }

    let restarts = fs::read(STATUS)
        .ok()
        .and_then(|status| {
            store::Read::of(&status)
                .get("restarts")?
                .parse::<u32>()
                .ok()
        })
        .unwrap_or(0);
    // Held for as long as this program runs: its state goes with it.
    let _store = publish(restarts);
    if restarts >= 3 {
        println!("orphans: restarted {restarts} times, staying up");
        loop {
            thread::park();
        }
    }

    let mut pids = Vec::new();
    for nth in 1..=3 {
        match Command::new(&args[0])
            .args(["child", &nth.to_string()])
            .spawn()
        {
            // Dropping the Child neither waits for it nor stops it.
            Ok(child) => pids.push(child.id().to_string()),
            Err(err) => {
                println!("orphans: starting a child failed: {err}");
                process::exit(1)
            }
        }
    }

    println!("orphans: started {}, exiting", pids.join(" "));
}

/// Sleeps long enough to outlive the parent, then exits.
fn child(nth: u32) -> ! {
    thread::sleep(STEP * nth);
    println!("orphans: {} exiting", process::id());
    process::exit(0)
}
