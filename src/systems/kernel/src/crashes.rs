// SPDX-License-Identifier: MPL-2.0

//! Why the boot before died, when the kernel did: each dump pstore kept
//! (`pstore`, from init's mount at `pstore::DIR`), published as
//! `kernel.Crash.v1.telemetry/<when>`, persisted, so the history keeps it
//! across reboots like any persisted record, and its hash with it. Only
//! once the history holds the record (its blob is among the history's
//! objects) are the dump's files erased, which frees the firmware's
//! variables they're kept in; a boot that ends before then finds them
//! again, and the record is the same.
//!
//! ```text
//! when=2026-12-18T10:39:44Z
//! reason=oops
//! release=7.3.8-ouro-linux
//! build=#1
//! sha256=9f2c…
//! text=<1>[   12.4] Unable to handle kernel NULL pointer dereference
//! text=…
//! source=kernel
//! ```

use std::{error::Error, path::Path, sync::mpsc::Sender, thread, time::Duration};

use store::{Collection, Key, SOCKET, client::Client};

use crate::{NAMESPACE, faults::Dump};

pub const CRASH_STATE: &str = "kernel.Crash.v1.telemetry";

/// Keeps the boot before's crashes, on a thread of its own: the history
/// puts the persisted records back first, and erasing waits on it. Each
/// dump read goes to `faults` too, once its record is there.
pub fn keep(faults: Sender<Dump>) {
    thread::spawn(move || {
        loop {
            match run(&faults) {
                Ok(()) => return,
                Err(err) => {
                    println!("kernel: keeping the last boot's crashes failed: {err}; again in 10 s")
                }
            }
            thread::sleep(Duration::from_secs(10));
        }
    });
}

fn run(faults: &Sender<Dump>) -> Result<(), Box<dyn Error>> {
    let mut store = Client::connect_waiting(Path::new(SOCKET), Duration::from_secs(30))?;
    // What the history keeps comes back once it says how its anchoring
    // went: a crash kept before is then here already.
    let anchor = Key::new("history", "history.Anchor.v1.state", "default");
    while store.get(&anchor)?.is_none() {
        thread::sleep(Duration::from_secs(1));
    }
    store.claim_persisted_described(
        &[Collection::new(NAMESPACE, CRASH_STATE)],
        true,
        &CRASHED.published(&[], &[]),
    )?;
    // No pstore, as on a kernel without it: nothing to keep.
    let crashes = match pstore::read(Path::new(pstore::DIR)) {
        Ok(crashes) => crashes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(format!("reading {}: {err}", pstore::DIR).into()),
    };
    let mut waiting = Vec::new();
    for crash in crashes {
        let id = store::utc(crash.when);
        let spec = spec(&crash, &id);
        let key = Key::new(NAMESPACE, CRASH_STATE, &id);
        match store.get(&key)? {
            None => drop(store.create(key, spec.clone())?),
            Some(record) if record.spec != spec.to_bytes() => {
                drop(store.update(&key, record.version, spec.clone())?);
            }
            Some(_) => {}
        }
        println!(
            "kernel: the boot before ended in a kernel {} at {id} ({}), kept as {CRASH_STATE}/{id}",
            crash.reason,
            crash.release.as_deref().unwrap_or("its release unknown"),
        );
        let blob = protocol::history::Object::Blob(spec.text())
            .hash()
            .to_string();
        // A driver set with no fault lines takes none.
        let _ = faults.send(Dump {
            id: id.clone(),
            when: crash.when,
            text: crash.text.clone(),
        });
        waiting.push((id, blob, crash.files));
    }
    // Erase each dump once the history holds its record.
    while !waiting.is_empty() {
        let mut still = Vec::new();
        for (id, blob, files) in waiting {
            if store
                .get(&Key::new("history", "history.Object.v1.state", &blob))?
                .is_none()
            {
                still.push((id, blob, files));
                continue;
            }
            for file in &files {
                let path = Path::new(pstore::DIR).join(file);
                if let Err(err) = std::fs::remove_file(&path)
                    && err.kind() != std::io::ErrorKind::NotFound
                {
                    println!("kernel: erasing {} failed: {err}", path.display());
                }
            }
            println!("kernel: the history holds {CRASH_STATE}/{id} ({blob}): its dump is erased");
        }
        waiting = still;
        if !waiting.is_empty() {
            thread::sleep(Duration::from_secs(10));
        }
    }
    Ok(())
}

/// `kernel.Crash.v1.telemetry`'s fields.
const CRASH: &[config::schema::Observed] = &[
    fact("when", "when the kernel wrote the dump, in UTC"),
    fact(
        "reason",
        "why it dumped, as the kernel says: oops, panic or another",
    ),
    fact("release", "the kernel that died, as its log names it"),
    fact("build", "its build number, as its log names it"),
    fact(
        "sha256",
        "the SHA-256 of the raw dump as read: what it claims, not proof",
    ),
    fact(
        "text",
        "the end of the kernel's log, its lines oldest first",
    ),
];

const fn fact(name: &'static str, description: &'static str) -> config::schema::Observed {
    config::schema::Observed {
        name,
        shape: config::schema::Shape::Text,
        nature: config::schema::Nature::Fact,
        description,
    }
}

/// A crash, described.
const CRASHED: config::schema::Described = config::schema::Described::new(
    CRASH_STATE,
    "a crash the kernel kept in pstore before a reboot, as the node read it back",
    CRASH,
);

/// `crash` as its record's spec, `when` its time as the node writes
/// times: `text=` a line for each line of the log.
fn spec(crash: &pstore::Crash, when: &str) -> store::Written {
    let mut lines = vec![
        (config::field!(CRASHED, "when"), when.to_owned()),
        (config::field!(CRASHED, "reason"), crash.reason.clone()),
    ];
    if let Some(release) = &crash.release {
        lines.push((config::field!(CRASHED, "release"), release.clone()));
    }
    if let Some(build) = &crash.build {
        lines.push((config::field!(CRASHED, "build"), build.clone()));
    }
    lines.push((config::field!(CRASHED, "sha256"), crash.sha256.clone()));
    // The end of the kernel's log, one text, its lines as they came.
    lines.push((config::field!(CRASHED, "text"), crash.text.clone()));
    CRASHED.write(&lines, "kernel")
}
