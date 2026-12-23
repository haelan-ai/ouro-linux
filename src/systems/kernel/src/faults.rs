// SPDX-License-Identifier: MPL-2.0

//! A driver's faults, as records: each line of the kernel's own log that
//! fits a fault line the image's driver set declares (`fault` in
//! `platform::drivers::PATH`), as `kernel.Fault.v1.telemetry/<driver>.<device>.<code>`,
//! one per driver, device and code (and per crash, for the boot before's):
//!
//! ```text
//! driver=nvidia
//! device=PCI:000f:01:00
//! code=119
//! name=GSP RPC timeout
//! text=Timeout after 7s of waiting for RPC response from GPU0 GSP!
//! count=2
//! at=1797792354
//! source=kernel
//! ```
//!
//! Only the kernel's own lines count: those init's journal `dmesg` keeps
//! with the kernel's facility, which no program can give a line it writes
//! into the kernel's log. It follows that journal through the store, from
//! the boot's start, so a fault before it started is counted too.
//!
//! The boot before's dumps, as `crashes` keeps them, are matched the same
//! way: a fault found in one gives a record of its own, its ID the fault's
//! and then the crash's (`<driver>.<device>.<code>@<crash>`), whose source
//! is that `kernel.Crash.v1.telemetry` record, a link, and whose `at` is when
//! the kernel wrote the dump: so a fault of the boot that crashed never
//! reads as one of this boot, nor adds to one.
//!
//! The records persist, as the crashes do, so the history keeps each one;
//! a repeat raises `count` and moves `at` and `text`, which are
//! measurements, so only a fault's first appearance changes the history,
//! and a repeat writes nothing to the disk itself (the history records
//! persisted records only when a fact moved, a minute apart at most, and
//! measurements alone as the node goes down).
//!
//! At its start it reconciles: this boot's faults are worked out from the
//! journal as it stands, records that already say them are left as they
//! are (so a restart within a boot changes nothing and loses no count),
//! and a live record of a boot before, which the history put back at boot
//! and keeps, is taken out. Until then, between the store's start and this
//! program's, the live records the node shows are the boot before's, and
//! only their `at` says so. A dump's record goes when its crash's record
//! does, so its source never leads nowhere.
//!
//! Each driver keeps at most its entries' `keep`, applied before a record
//! is first written: past it, the record seen longest ago goes, and one
//! line in this program's log says so. Nothing here names a driver, a
//! vendor or a code: a set without `fault` gives nothing.

use std::{
    collections::BTreeMap,
    error::Error,
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    thread,
    time::{Duration, SystemTime},
};

use platform::{
    drivers::{Fault, Matched, Step, Stored, crash_of, fits, id, reconcile, tally},
    journal::KERNEL,
};
use store::{Collection, Key, SOCKET, client::Client};

use crate::{NAMESPACE, crashes::CRASH_STATE};

pub const FAULT_STATE: &str = "kernel.Fault.v1.telemetry";

/// A dump of the boot before, as `crashes` kept it: its record's ID, when
/// the kernel wrote it, and its text.
pub struct Dump {
    pub id: String,
    pub when: SystemTime,
    pub text: String,
}

/// What reaches the one writer of the records.
enum Seen {
    /// A line of the kernel's own, live: when, since boot, and what fit.
    Line(Duration, usize, Matched),
    /// A dump of the boot before.
    Dump(Dump),
    /// A crash's record gone, by its ID.
    CrashGone(String),
}

/// Starts keeping the faults the image's driver set declares: where
/// `crashes` sends the dumps it keeps. With none declared, the writer still
/// starts, to take out what a boot before left; only the journal isn't
/// followed.
pub fn keep() -> Sender<Dump> {
    let (dumps, received) = mpsc::channel();
    let faults = match std::fs::read_to_string(platform::drivers::PATH) {
        Ok(text) => match platform::drivers::parse(&text) {
            Ok(devices) => devices.faults,
            Err(err) => {
                println!("kernel: {}: {err}", platform::drivers::PATH);
                Vec::new()
            }
        },
        // No driver set: nothing to look for.
        Err(_) => Vec::new(),
    };
    let (seen, lines) = mpsc::channel();
    if !faults.is_empty() {
        follow(faults.clone(), seen.clone());
    }
    crashes_gone(seen.clone());
    thread::spawn(move || {
        for dump in received {
            if seen.send(Seen::Dump(dump)).is_err() {
                return;
            }
        }
    });
    thread::spawn(move || write(&faults, &lines));
    dumps
}

/// Follows the kernel's journal through the store, sending each of the
/// kernel's own lines that fits a fault line.
fn follow(faults: Vec<Fault>, seen: Sender<Seen>) {
    thread::spawn(move || {
        loop {
            // The kernel's journal alone, by its name, never every
            // program's. The store checks no permission on reading logs
            // today; once it does, the declaration needs a line for this.
            let followed = Client::connect_waiting(Path::new(SOCKET), Duration::from_secs(30))
                .and_then(|store| store.follow_logs(Some(DMESG), 0));
            match followed {
                Ok(mut logs) => loop {
                    match logs.next_entry() {
                        Ok(Some(entry)) if entry.facility == Some(KERNEL) => {
                            if let Some((at, matched)) = fits(&faults, &entry.text)
                                && seen.send(Seen::Line(entry.time, at, matched)).is_err()
                            {
                                return;
                            }
                        }
                        Ok(Some(_)) => {}
                        Ok(None) => break,
                        Err(err) => {
                            println!("kernel: following the kernel's journal failed: {err}");
                            break;
                        }
                    }
                },
                Err(err) => println!("kernel: following the kernel's journal failed: {err}"),
            }
            // From the start again: the writer counts each line once.
            thread::sleep(Duration::from_secs(10));
        }
    });
}

/// Watches the crashes' records, sending the ID of each that goes.
fn crashes_gone(seen: Sender<Seen>) {
    thread::spawn(move || {
        loop {
            let watched = Client::connect_waiting(Path::new(SOCKET), Duration::from_secs(30))
                .and_then(|store| store.watch(&Collection::new(NAMESPACE, CRASH_STATE)));
            match watched {
                Ok(mut watch) => loop {
                    match watch.next_event() {
                        Ok(store::Event::Deleted(record)) => {
                            if seen.send(Seen::CrashGone(record.key.id)).is_err() {
                                return;
                            }
                        }
                        Ok(_) => {}
                        Err(err) => {
                            println!("kernel: watching the crashes' records failed: {err}");
                            break;
                        }
                    }
                },
                Err(err) => println!("kernel: watching the crashes' records failed: {err}"),
            }
            thread::sleep(Duration::from_secs(10));
        }
    });
}

/// The journal init keeps of the kernel's log.
const DMESG: &str = "dmesg";

/// A fault record as kept: its version, and its fields.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Kept {
    version: u64,
    driver: String,
    device: Option<String>,
    code: String,
    name: Option<String>,
    text: String,
    count: u64,
    at: u64,
    source: String,
}

impl Kept {
    fn spec(&self) -> store::Written {
        let mut lines = vec![(config::field!(FAULTED, "driver"), self.driver.clone())];
        if let Some(device) = &self.device {
            lines.push((config::field!(FAULTED, "device"), device.clone()));
        }
        lines.push((config::field!(FAULTED, "code"), self.code.clone()));
        if let Some(name) = &self.name {
            lines.push((config::field!(FAULTED, "name"), name.clone()));
        }
        lines.extend([
            (config::field!(FAULTED, "text"), self.text.clone()),
            (config::field!(FAULTED, "count"), self.count.to_string()),
            (config::field!(FAULTED, "at"), self.at.to_string()),
        ]);
        FAULTED.write(&lines, &self.source)
    }

    fn read(record: &store::Record) -> Option<Self> {
        let read = store::Read::of(&record.spec);
        let text = |name: &str| read.get(name).map(str::to_owned);
        Some(Self {
            version: record.version,
            driver: text("driver")?,
            device: text("device"),
            code: text("code")?,
            name: text("name"),
            text: text("text").unwrap_or_default(),
            count: read.get("count")?.parse().ok()?,
            at: read.get("at")?.parse().ok()?,
            source: read.source().unwrap_or("kernel").to_owned(),
        })
    }
}

/// The one writer of `kernel.Fault.v1.telemetry`: what `lines` brings, kept
/// as records, again from the store's records whenever it starts over.
fn write(faults: &[Fault], lines: &Receiver<Seen>) {
    loop {
        match run(faults, lines) {
            Ok(()) => return,
            Err(err) => println!("kernel: keeping the faults failed: {err}; again in 10 s"),
        }
        thread::sleep(Duration::from_secs(10));
    }
}

fn run(faults: &[Fault], lines: &Receiver<Seen>) -> Result<(), Box<dyn Error>> {
    let mut store = Client::connect_waiting(Path::new(SOCKET), Duration::from_secs(30))?;
    // Persisted, as the crashes are, so the history keeps each fault: the
    // history puts the persisted records back first.
    let anchor = Key::new("history", "history.Anchor.v1.state", "default");
    while store.get(&anchor)?.is_none() {
        thread::sleep(Duration::from_secs(1));
    }
    let collection = Collection::new(NAMESPACE, FAULT_STATE);
    // Unmarked, as the crashes are: a fault appearing doesn't make the node
    // read as other than the one marked good.
    store.claim_persisted_described(
        std::slice::from_ref(&collection),
        true,
        &FAULTED.published(
            &[],
            &[(
                "at",
                config::schema::Mark::Unit,
                config::schema::UNIX_SECONDS,
            )],
        ),
    )?;
    let booted = boot()?;
    // This boot's faults, from the kernel's journal as it stands: the
    // kernel's own lines alone.
    let journal = Client::connect_waiting(Path::new(SOCKET), Duration::from_secs(30))?
        .logs(Some(DMESG), 0)?;
    let counted = journal.last().map(|entry| entry.time);
    let own: Vec<&platform::journal::Entry> = journal
        .iter()
        .filter(|entry| entry.facility == Some(KERNEL))
        .collect();
    let this_boot = tally(faults, own.iter().map(|entry| entry.text.as_str()), None);
    // When each of this boot's faults was seen last.
    let last_seen = |found: &platform::drivers::Tally| {
        own.iter()
            .rev()
            .find(|entry| {
                fits(faults, &entry.text).is_some_and(|(at, matched)| {
                    id(
                        &faults[at].driver,
                        matched.device.as_deref(),
                        &matched.code,
                        None,
                    ) == found.id
                })
            })
            .map_or(booted, |entry| booted + entry.time.as_secs())
    };
    let crashes: Vec<String> = store
        .list(&Collection::new(NAMESPACE, CRASH_STATE))?
        .into_iter()
        .map(|record| record.key.id)
        .collect();
    let mut kept: BTreeMap<String, Kept> = BTreeMap::new();
    for record in store.list(&collection)? {
        match Kept::read(&record) {
            Some(fault) => drop(kept.insert(record.key.id.clone(), fault)),
            // Not a fault record as this program writes one, as one an
            // older program wrote: it goes, and the history keeps it.
            None => {
                store.delete(&record.key, record.version)?;
                println!(
                    "kernel: {FAULT_STATE}/{} doesn't read as a fault record: it goes, and the history keeps it",
                    record.key.id
                );
            }
        }
    }
    let stored: Vec<Stored> = kept
        .iter()
        .map(|(id, fault)| Stored {
            id: id.clone(),
            count: fault.count,
            at: fault.at,
        })
        .collect();
    let this_boot: Vec<(platform::drivers::Tally, u64)> = this_boot
        .into_iter()
        .map(|found| {
            let at = last_seen(&found);
            (found, at)
        })
        .collect();
    // A writer started again within this process is no first start.
    let first = !RECONCILED.load(Ordering::Relaxed) && first_start(&mut store)?;
    for step in reconcile(first, &stored, &this_boot, &crashes) {
        match step {
            Step::Remove(id) => {
                if let Some(fault) = kept.remove(&id) {
                    store.delete(&Key::new(NAMESPACE, FAULT_STATE, &id), fault.version)?;
                    println!(
                        "kernel: {FAULT_STATE}/{id} isn't this boot's, seen last at {}: the history keeps it",
                        fault.at
                    );
                }
            }
            Step::Write { found, count, at } => match kept.get_mut(&found.id) {
                Some(fault) => {
                    fault.count = count;
                    fault.at = at;
                    fault.text = found.matched.text.clone();
                    let key = Key::new(NAMESPACE, FAULT_STATE, &found.id);
                    fault.version = store.update(&key, fault.version, fault.spec())?.version;
                }
                None => record(
                    &mut store,
                    &mut kept,
                    faults,
                    &faults[found.entry],
                    &found.matched,
                    (count, at),
                    ("kernel", None),
                )?,
            },
        }
    }
    RECONCILED.store(true, Ordering::Relaxed);
    // The follower starts from the boot's start each time it does: what the
    // journal held here is counted.
    let mut counted = counted;
    // What is waiting is taken together, each fault written once however
    // many of its lines came, its count exact.
    while let Ok(first) = lines.recv() {
        let mut burst: BTreeMap<String, (usize, Matched, u64, Duration)> = BTreeMap::new();
        for seen in std::iter::once(first).chain(lines.try_iter()) {
            match seen {
                Seen::Line(time, at, matched) => {
                    if counted.is_some_and(|counted| time <= counted) {
                        continue;
                    }
                    counted = Some(time);
                    let fault = &faults[at];
                    let id = id(
                        &fault.driver,
                        matched.device.as_deref(),
                        &matched.code,
                        None,
                    );
                    let entry = burst.entry(id).or_insert((at, matched.clone(), 0, time));
                    entry.1 = matched;
                    entry.2 += 1;
                    entry.3 = time;
                }
                other => took(&mut store, &mut kept, faults, other)?,
            }
        }
        for (_, (at, matched, count, time)) in burst {
            // By the wall clock now, which may have been set since boot.
            let when = boot()? + time.as_secs();
            record(
                &mut store,
                &mut kept,
                faults,
                &faults[at],
                &matched,
                (count, when),
                ("kernel", None),
            )?;
        }
    }
    Ok(())
}

/// Takes what isn't a live line: a crash's record gone, or a dump.
fn took(
    store: &mut Client,
    kept: &mut BTreeMap<String, Kept>,
    faults: &[Fault],
    seen: Seen,
) -> Result<(), Box<dyn Error>> {
    match seen {
        Seen::Line(..) => {}
        Seen::CrashGone(crash) => {
            let gone: Vec<String> = kept
                .keys()
                .filter(|id| crash_of(id) == Some(crash.as_str()))
                .cloned()
                .collect();
            for id in gone {
                if let Some(fault) = kept.remove(&id) {
                    store.delete(&Key::new(NAMESPACE, FAULT_STATE, &id), fault.version)?;
                    println!("kernel: {CRASH_STATE}/{crash} went, and {FAULT_STATE}/{id} with it");
                }
            }
        }
        Seen::Dump(dump) => {
            let source = format!("{NAMESPACE}/{CRASH_STATE}/{}", dump.id);
            // When the kernel wrote the dump: its lines' own times count
            // from the start of a boot that's gone.
            let when = dump
                .when
                .duration_since(SystemTime::UNIX_EPOCH)
                .map_or(0, |since| since.as_secs());
            let lines = dump.text.lines().filter_map(pstore::kernels);
            for found in tally(faults, lines, Some(&dump.id)) {
                // Kept from this dump already, before a restart.
                if kept.contains_key(&found.id) {
                    continue;
                }
                record(
                    store,
                    kept,
                    faults,
                    &faults[found.entry],
                    &found.matched,
                    (found.count, when),
                    (&source, Some(&dump.id)),
                )?;
            }
        }
    }
    Ok(())
}

/// Keeps `matched`, a fault of `fault`'s driver seen `count` times, the
/// latest at `when`: a new record from `source`, or a repeat of one. A
/// fault from the dump of the boot that crashed, `crash`, is that crash's
/// own record.
fn record(
    store: &mut Client,
    kept: &mut BTreeMap<String, Kept>,
    faults: &[Fault],
    fault: &Fault,
    matched: &Matched,
    (count, when): (u64, u64),
    (source, crash): (&str, Option<&str>),
) -> Result<(), Box<dyn Error>> {
    let id = id(
        &fault.driver,
        matched.device.as_deref(),
        &matched.code,
        crash,
    );
    let key = Key::new(NAMESPACE, FAULT_STATE, &id);
    if let Some(old) = kept.get_mut(&id) {
        old.count += count;
        if when >= old.at {
            old.at = when;
            old.text = matched.text.clone();
        }
        let written = store.update(&key, old.version, old.spec())?;
        old.version = written.version;
        return Ok(());
    }
    // A driver keeps at most the smallest `keep` of its entries: the one
    // seen longest ago makes room.
    let bound = faults
        .iter()
        .filter(|other| other.driver == fault.driver)
        .map(|other| other.keep)
        .min()
        .unwrap_or(fault.keep);
    let mut theirs: Vec<(u64, String, u64)> = kept
        .iter()
        .filter(|(_, other)| other.driver == fault.driver)
        .map(|(id, other)| (other.at, id.clone(), other.version))
        .collect();
    theirs.sort();
    while theirs.len() >= bound {
        let (at, gone, version) = theirs.remove(0);
        store.delete(&Key::new(NAMESPACE, FAULT_STATE, &gone), version)?;
        kept.remove(&gone);
        println!(
            "kernel: {} keeps {bound} fault records at most: {FAULT_STATE}/{gone}, last seen at {at}, goes",
            fault.driver
        );
    }
    let new = Kept {
        version: 0,
        driver: fault.driver.clone(),
        device: matched.device.clone(),
        code: matched.code.clone(),
        name: fault.code(&matched.code).map(|code| code.name.clone()),
        text: matched.text.clone(),
        count,
        at: when,
        source: source.to_owned(),
    };
    let written = store.create(key, new.spec())?;
    println!(
        "kernel: {} fault {} on {}: {FAULT_STATE}/{id}",
        new.driver,
        new.code,
        new.device.as_deref().unwrap_or("no device it names")
    );
    kept.insert(
        id,
        Kept {
            version: written.version,
            ..new
        },
    );
    Ok(())
}

/// Whether this process has reconciled the records once.
static RECONCILED: AtomicBool = AtomicBool::new(false);

/// Whether this is this program's first start this boot, as init counts
/// its starts in its record (`node.Program.v1.state/kernel`, `restarts`),
/// once that record names this process: not by the clock.
fn first_start(store: &mut Client) -> Result<bool, Box<dyn Error>> {
    let key = Key::new("node", "node.Program.v1.state", "kernel");
    let pid = std::process::id().to_string();
    for _ in 0..60 {
        if let Some(record) = store.get(&key)?
            && platform::plugin::status::field(&record.spec, "pid").as_deref() == Some(pid.as_str())
        {
            return Ok(
                platform::plugin::status::field(&record.spec, "restarts").as_deref() == Some("0"),
            );
        }
        thread::sleep(Duration::from_millis(500));
    }
    Err(format!("{key} doesn't name this process ({pid}) yet").into())
}

/// When the node booted, in seconds since the Unix epoch, by the wall
/// clock now.
fn boot() -> Result<u64, Box<dyn Error>> {
    Ok(crate::boot_time()?
        .duration_since(SystemTime::UNIX_EPOCH)?
        .as_secs())
}

/// `kernel.Fault.v1.telemetry`'s fields.
const FAULT: &[config::schema::Observed] = {
    use config::schema::{
        Nature::{Fact, Measurement},
        Observed, Shape,
    };
    const fn field(
        name: &'static str,
        shape: Shape,
        nature: config::schema::Nature,
        description: &'static str,
    ) -> Observed {
        Observed {
            name,
            shape,
            nature,
            description,
        }
    }
    &[
        field(
            "driver",
            Shape::Text,
            Fact,
            "the driver whose fault it is, as its driver set's fault entry names it",
        ),
        field(
            "device",
            Shape::Text,
            Fact,
            "the device the fault line names, as the driver writes it; absent when the line names none",
        ),
        field(
            "code",
            Shape::Text,
            Fact,
            "the fault's code, as the driver writes it: a number, or a word where the driver's codes aren't numbers",
        ),
        field(
            "name",
            Shape::Text,
            Fact,
            "what the driver set's table of codes calls the code; absent when the table doesn't list it",
        ),
        field(
            "text",
            Shape::Text,
            Measurement,
            "the latest fault line's own words, as the driver wrote them",
        ),
        field(
            "count",
            Shape::Integer {
                min: 1,
                max: i64::MAX,
            },
            Measurement,
            "how many times the fault was seen: in the kernel's log since boot, and in a dump of the boot before",
        ),
        field(
            "at",
            Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            Measurement,
            "when it was seen last, in seconds since 1970: for a line of this boot, when the kernel wrote it; for a line of a dump of the boot before, when the kernel wrote that dump, since the line's own time counts from a boot whose start isn't known",
        ),
    ]
};

/// A fault, described.
const FAULTED: config::schema::Described = config::schema::Described::new(
    FAULT_STATE,
    "a driver's fault, as a line of the kernel's own log fit the fault line its driver set declares: one per driver, device and code",
    FAULT,
);
