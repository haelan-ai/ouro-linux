// SPDX-License-Identifier: MPL-2.0

//! config: keeps the node's config across reboots.
//!
//! The config lives on the GPT partition labeled `state`, which it finds
//! through the storage plugin's `storage.Partition.v1.state`, in two slots
//! (see `config::saved`). At boot it loads the newest whole slot and
//! applies it through the intake like any client, so every owner judges it
//! as usual. From then on it watches the store, and whenever the config in
//! force changes, saves it to the older slot.
//!
//! It publishes what it did as `config.Saved.v1.state`:
//!
//! ```text
//! device=/dev/vda2
//! generation=4
//! loaded=true
//! ```
//!
//! `loaded` says whether a saved config was applied at boot; a stand-in
//! config source waits for it, and applies its own only if not. While no
//! config is applied, none loaded and none applied since, `why=` says
//! why: no state partition is open, it holds no saved config, or the node
//! took none of what it holds. That is the node's install mode: the
//! network brings its links up on its own, and the console says how to
//! install the node.

mod expand;
mod history;

use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::PathBuf,
    process, thread,
    time::{Duration, Instant},
};

use config::{NAMESPACE, SAVED, saved};
use platform::Volume;
use store::{Collection, Key, SOCKET, client::Client};

/// How long to wait for the storage plugin to publish the state
/// partition, and for the owners to take the saved config.
const TIMEOUT: Duration = Duration::from_secs(15);

/// The state partition: its device and size.
struct Partition {
    device: PathBuf,
    size: u64,
}

/// Each slot's size: the first two MiB of the partition, the history after.
const SLOT: u64 = 1 << 20;

impl Partition {
    /// Where slot `n`, 0 or 1, starts.
    fn slot(&self, n: usize) -> u64 {
        n as u64 * SLOT
    }

    fn read(&self, n: usize) -> Option<saved::Slot> {
        let mut file = File::open(&self.device).ok()?;
        file.seek(SeekFrom::Start(self.slot(n))).ok()?;
        let mut header = [0; saved::HEADER];
        file.read_exact(&mut header).ok()?;
        let length = saved::length(&header)?;
        if (saved::HEADER + length) as u64 > SLOT {
            return None;
        }
        let mut bytes = header.to_vec();
        bytes.resize(saved::HEADER + length, 0);
        file.read_exact(&mut bytes[saved::HEADER..]).ok()?;
        saved::decode(&bytes)
    }

    /// Writes `text` as slot `n` with `generation`, and waits for it to
    /// reach the disk.
    fn write(
        &self,
        _permission: &config::persistence::Writable,
        n: usize,
        generation: u64,
        text: &str,
    ) -> std::io::Result<()> {
        let bytes = saved::encode(generation, text);
        if bytes.len() as u64 > SLOT {
            return Err(std::io::Error::other("the config is larger than a slot"));
        }
        let mut file = OpenOptions::new().write(true).open(&self.device)?;
        file.seek(SeekFrom::Start(self.slot(n)))?;
        file.write_all(&bytes)?;
        file.sync_all()
    }
}

/// `record` with its sensitive values as they are, where a watch gave it
/// masked: config's to read, as it keeps every apply.
pub fn real(store: &mut Client, record: store::Record) -> store::Record {
    if !String::from_utf8_lossy(&record.spec).contains(config::schema::MASK) {
        return record;
    }
    match store.get_sensitive(&record.key) {
        Ok(Some(real)) => real,
        _ => record,
    }
}

fn main() {
    // init's word to stop, taken before any thread starts, so the history
    // ends in order.
    history::hear_stop();
    // Expressions, kept expanded, on a thread of their own.
    std::thread::spawn(|| {
        controller::run(
            expand::Expand::default(),
            std::path::Path::new(store::SOCKET),
        )
    });
    let mut store = connect();
    if let Err(why) = config::foundation::publish(
        &mut store,
        "foundation.Definition.v1.definition",
        "node.Program.v1.state/config",
        &config::foundation::Catalog::default(),
        &config::foundation::distribution(),
    ) {
        fail(format!("publishing the Foundation library: {why}"));
    }
    if let Err(why) = config::schema::Namespace::new(
        "foundation",
        "the definitions shared by this release, including the vocabulary and units its records use",
    )
    .describe(&mut store, &[])
    {
        fail(format!("describing the Foundation library: {why}"));
    }
    let state = Key::only(SAVED);
    if let Err(err) = store.claim_described(
        &[Collection::of(SAVED)],
        &SAVED_DESCRIBED.published(&[], &[]),
    ) {
        fail(format!("claiming {SAVED}: {err}"));
    }

    let Some(partition) = find(&mut store) else {
        println!("config: no partition is labeled state; the config won't survive a reboot");
        publish(
            &mut store,
            &state,
            &SAVED_DESCRIBED.write(
                &[
                    (
                        config::field!(SAVED_DESCRIBED, "loaded"),
                        "false".to_owned(),
                    ),
                    (
                        config::field!(SAVED_DESCRIBED, "why"),
                        config::NO_PARTITION.to_owned(),
                    ),
                ],
                "kernel",
            ),
        );
        loop {
            thread::park();
        }
    };

    // Load: the newest whole slot's applies, again, each through the
    // intake with its signature, so a signing node checks each again.
    let slots = [partition.read(0), partition.read(1)];
    let installation = match &slots {
        [Some(slot), None] => saved::installation::checkpoint(slot),
        _ => None,
    };
    let found = saved::newest(slots);
    // A blank installer has no history to restore. Its shutdown must
    // never append a frame over the newly written disk or TPM commitment.
    if found.is_some() {
        let (device, size) = (partition.device.clone(), partition.size);
        thread::spawn(move || history::keep(device, size, installation));
    }
    let (mut slot, mut generation) = match &found {
        Some((at, saved)) => (*at, saved.generation),
        None => (1, 0),
    };
    let signing = std::fs::read(pki::ANCHORS)
        .ok()
        .and_then(|bytes| pki::Anchors::decode(&bytes))
        .is_some_and(|anchors| anchors.config.is_some());
    let device = partition.device.display();
    // A slot this release can't read is said, never passed over silently,
    // and loads nothing.
    let mut kept = match found.map(|(_, saved)| saved::decode_applies(&saved.text)) {
        Some(Ok(kept)) => kept,
        Some(Err(why)) => {
            println!("config: generation {generation} on {device}: {why}");
            Vec::new()
        }
        None => Vec::new(),
    };
    let (loaded, complete) = if kept.is_empty() {
        (false, false)
    } else {
        load(&mut store, &kept)
    };
    if loaded {
        println!("config: loaded config generation {generation} from {device}");
    } else {
        println!("config: no saved config on {device}");
    }
    // Why no config is applied, while none is.
    let mut why = match (loaded, kept.is_empty()) {
        (true, _) => None,
        (false, true) => Some(config::EMPTY),
        (false, false) => Some(REFUSED),
    };
    publish(
        &mut store,
        &state,
        &status(&device, generation, loaded, complete, why, &kept, signing),
    );

    // The signed replay above needs no write privilege. Only the current
    // installation may start the saver. A fresh watch includes applies
    // that arrived between the firmware observation and subscription.
    let permission = loop {
        match store.list(&config::persistence::slots()) {
            Ok(rows) => {
                if let config::persistence::Access::Current(proof) =
                    config::persistence::observe(&rows)
                {
                    break proof;
                }
            }
            Err(err) => fail(format!("reading the boot selection: {err}")),
        }
        thread::sleep(Duration::from_millis(250));
    };

    // Save: each apply that sets config, as the intake records it, with
    // its signature, over the ones it replaces.
    let mut applied = match Client::connect(SOCKET)
        .and_then(|client| client.watch(&Collection::of(config::APPLIED)))
    {
        Ok(watch) => watch,
        Err(err) => fail(format!("watching the applies: {err}")),
    };
    let mut done = 0u64;
    while let Ok(event) = applied.next_event() {
        let arrived = match event {
            store::Event::Snapshot(records) => records,
            store::Event::Created(record) => vec![record],
            _ => continue,
        };
        // The watch masks sensitive values: each apply as it is, to keep.
        let arrived: Vec<_> = arrived
            .into_iter()
            .map(|record| real(&mut store, record))
            .collect();
        let mut arrived: Vec<_> = arrived
            .into_iter()
            .filter_map(|r| Some((r.key.id.parse::<u64>().ok()?, r.spec)))
            .filter(|(number, _)| *number > done)
            .collect();
        arrived.sort_by_key(|(number, _)| *number);
        let mut changed = false;
        for (number, spec) in arrived {
            done = number;
            if let Some(apply) = saved::Apply::from_applied(&String::from_utf8_lossy(&spec)) {
                saved::supersede(&mut kept, apply);
                changed = true;
            }
        }
        if !changed {
            continue;
        }
        why = None;
        let text = saved::encode_applies(&kept);
        // The older slot, so the newest whole one stays until this is
        // written; a save that fails leaves both as they were, and says
        // so, as `config/saved`, which node/ready rolls up.
        if let Err(err) = partition.write(&permission, 1 - slot, generation + 1, &text) {
            println!("config: saving the config to {device} failed: {err}");
            let reason = format!(
                "the applied config isn't saved to {device}, so a reboot goes back to generation {generation}: {err}"
            );
            let _ = config::NAMESPACE_DESCRIBED.describe(
                &mut store,
                &[config::SAVED_CONDITION, config::EXPANDED_CONDITION],
            );
            let _ = store.set_condition_from(NAMESPACE, "saved", false, &reason, &saved_from());
            continue;
        }
        slot = 1 - slot;
        generation += 1;
        let _ = config::NAMESPACE_DESCRIBED.describe(
            &mut store,
            &[config::SAVED_CONDITION, config::EXPANDED_CONDITION],
        );
        let _ = store.set_condition_from(
            NAMESPACE,
            "saved",
            true,
            &format!("generation {generation}"),
            &saved_from(),
        );
        println!("config: saved config generation {generation} to {device}");
        publish(
            &mut store,
            &state,
            &status(&device, generation, loaded, complete, why, &kept, signing),
        );
    }
    fail("the watch of the applies ended".to_owned())
}

/// The partition labeled `state`, once the volume plugin has opened it:
/// its device, which dm-crypt decrypts, and that device's size.
fn find(store: &mut Client) -> Option<Partition> {
    // Decided once volumes has tried every partition (`storage/opened`), or
    // at the timeout, a backstop.
    for (namespace, name) in <platform::Storage as platform::Want>::MET {
        let _ = Client::connect(SOCKET)
            .map(|watcher| watcher.wait_for_condition(namespace, name, TIMEOUT));
    }
    let deadline = Instant::now() + Duration::from_millis(500);
    loop {
        let volume = store
            .get(&Key::new(Volume::TYPE.0, Volume::TYPE.1, "state"))
            .ok()
            .flatten();
        if let Some(volume) = volume
            && let Some(Volume { path, .. }) = Volume::read(&volume.spec)
        {
            let device = PathBuf::from(path);
            let size = File::open(&device).and_then(|mut file| file.seek(SeekFrom::End(0)));
            if let Ok(size) = size {
                return Some(Partition { device, size });
            }
        }
        if Instant::now() >= deadline {
            return None;
        }
        thread::sleep(Duration::from_millis(100));
    }
}

/// Puts `kept` back in one step (`Client::restore_config`), waiting for
/// the owners to be there: the intake checks each apply's signature on its
/// own and merges them, so owners judge the config the node had, never a
/// state between. An unsigned one a signing node refuses, such as a
/// break-glass edit, is said so and passed over: it lasts only until a
/// signed apply replaces it. Returns whether the config came back.
fn load(store: &mut Client, kept: &[saved::Apply]) -> (bool, bool) {
    let kept: Vec<store::client::Kept> = kept
        .iter()
        .map(|apply| store::client::Kept {
            documents: apply.documents.clone(),
            namespace: apply.namespace.clone(),
            parent: apply.parent.clone(),
            signature: apply.signature.clone(),
            certificate: apply.certificate.clone(),
            envelope: apply.envelope.clone(),
        })
        .collect();
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match store.restore_config(&kept) {
            Ok((true, verdicts)) => {
                for refused in verdicts.iter().filter_map(|v| v.rejection.as_deref()) {
                    println!("config: a saved apply was passed over: {refused}");
                }
                return (true, verdicts.iter().all(|v| v.rejection.is_none()));
            }
            Ok((false, verdicts)) if Instant::now() >= deadline => {
                println!("config: the saved config was refused: {verdicts:?}");
                return (false, false);
            }
            Err(err) if Instant::now() >= deadline => {
                println!("config: putting the saved config back failed: {err}");
                return (false, false);
            }
            _ => thread::sleep(Duration::from_millis(100)),
        }
    }
}

/// `config.Saved.v1.state`'s fields: how many applies have been saved and
/// how full a slot is move with every apply, so they're measurements, not
/// news to compare with a known-good mark.
/// The saved config's state, described.
const SAVED_DESCRIBED: config::schema::Described = config::schema::Described::new(
    SAVED,
    "where the node keeps its config across reboots, its generation, and whether it was loaded at boot",
    SAVED_FIELDS,
);

const SAVED_FIELDS: &[config::schema::Observed] = {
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
            "device",
            Shape::Text,
            Fact,
            "the state partition the config is kept on",
        ),
        field(
            "generation",
            Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            Measurement,
            "the newest save's number, one more each save",
        ),
        field(
            "loaded",
            Shape::Bool,
            Fact,
            "whether the saved config was loaded at boot",
        ),
        field(
            "complete",
            Shape::Bool,
            Fact,
            "whether this boot restored all saved configuration without any refusal",
        ),
        field(
            "kept-bytes",
            Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            Measurement,
            "how much of a slot the kept applies take",
        ),
        field(
            "slot-bytes",
            Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            Fact,
            "how much a slot holds",
        ),
        field(
            "why",
            Shape::Text,
            Fact,
            "why no config is applied, while none is",
        ),
        field(
            "unsigned",
            Shape::List(&Shape::Text),
            Fact,
            "each namespace whose kept config no one signed",
        ),
    ]
};

/// Why no config is applied, for `why=`, beside `config::NO_PARTITION`.
const REFUSED: &str = "the node took none of its saved config";

/// What `config.Saved.v1.state` says: where the config is kept,
/// its generation, whether it was loaded, why no config is applied while
/// none is, and on a node that takes only
/// signed config, each namespace whose kept config no one signed, a
/// break-glass edit, an `unsigned=` line, for `ouro config sign`.
fn status(
    device: &impl std::fmt::Display,
    generation: u64,
    loaded: bool,
    complete: bool,
    why: Option<&str>,
    kept: &[saved::Apply],
    signing: bool,
) -> store::Written {
    let mut lines = vec![
        (
            config::field!(SAVED_DESCRIBED, "device"),
            device.to_string(),
        ),
        (
            config::field!(SAVED_DESCRIBED, "generation"),
            generation.to_string(),
        ),
        (
            config::field!(SAVED_DESCRIBED, "loaded"),
            loaded.to_string(),
        ),
        (
            config::field!(SAVED_DESCRIBED, "complete"),
            complete.to_string(),
        ),
    ];
    // How much the kept applies take of a slot, for the intake to refuse an
    // apply that wouldn't fit before it commits.
    let kept_bytes = saved::encode(generation, &saved::encode_applies(kept)).len();
    lines.push((
        config::field!(SAVED_DESCRIBED, "kept-bytes"),
        kept_bytes.to_string(),
    ));
    lines.push((
        config::field!(SAVED_DESCRIBED, "slot-bytes"),
        SLOT.to_string(),
    ));
    if let Some(why) = why {
        lines.push((config::field!(SAVED_DESCRIBED, "why"), why.to_owned()));
    }
    if signing {
        let unsigned: std::collections::BTreeSet<String> = kept
            .iter()
            .filter(|apply| apply.signature.is_none())
            .flat_map(saved::Apply::namespaces)
            .collect();
        for namespace in unsigned {
            lines.push((config::field!(SAVED_DESCRIBED, "unsigned"), namespace));
        }
    }
    SAVED_DESCRIBED.write(&lines, "kernel")
}

/// What `config/saved` is judged from: a write to the partition, which
/// `config.Saved.v1.state` publishes.
fn saved_from() -> [String; 1] {
    [Key::only(SAVED).to_string()]
}

/// Makes `config.Saved.v1.state` say `spec`.
fn publish(store: &mut Client, key: &Key, spec: &store::Written) {
    let written = match store.get(key) {
        Ok(None) => store.create(key.clone(), spec.clone()).map(drop),
        Ok(Some(old)) if old.spec != spec.to_bytes() => {
            store.update(key, old.version, spec.clone()).map(drop)
        }
        Ok(Some(_)) => Ok(()),
        Err(err) => Err(err),
    };
    if let Err(err) = written {
        fail(format!("publishing {key}: {err}"));
    }
}

/// Connects to stored, waiting for it to listen.
fn connect() -> Client {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match Client::connect(SOCKET) {
            Ok(client) => return client,
            Err(err) if Instant::now() >= deadline => fail(format!("connecting: {err}")),
            Err(_) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

fn fail(why: String) -> ! {
    println!("config: {why}");
    process::exit(1)
}
