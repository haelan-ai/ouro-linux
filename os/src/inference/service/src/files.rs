// SPDX-License-Identifier: MPL-2.0

//! The files on the models partition, a cache of what documents named: a
//! file stays when no document names it any more, so naming it again
//! loads it at once, and goes only when a new one needs its room, the one
//! used longest ago first, or when someone purges it.
//!
//! Each is published, `inference.File.v1.state/<sha256>` (`bytes`,
//! `named`, each document that names it, `cached` when none does,
//! and `used`, when one last did), persisted, so which went unused longest
//! outlives a reboot, and `holding: yes`, so the cluster's members may
//! fetch them from this node (`held`). `inference.Purge.v1.action` takes a file
//! no document names off the partition, or every such file, at once.

use std::{collections::BTreeMap, path::Path, thread, time::Duration};

use config::schema::{Described, Nature, Observed};
use config::{
    schema::{Field, Shape},
    yaml::Value,
};
use inference::{NAMESPACE, SHA256, evictable, file_state_schema, files_record, hex, to_hex};
use store::{Collection, Event, Key, Record, SOCKET, client::Client};

use super::{Shared, lock};

/// The files on the partition.
pub use inference::FILE_STATE;
/// The intent that takes files off it.
pub const PURGE: &str = "inference.Purge.v1.action";
/// How long the store keeps a purge and its answer.
const LIFETIME: Duration = Duration::from_secs(60 * 60);
static SHAPE: Shape = Shape::Map(&[Field {
    name: "sha256",
    shape: Shape::Check(&SHA256),
    required: false,
    description: "the file to take off, which no document may name; left out, every file no document names",
}]);
const DESCRIPTION: &str = "takes files no document names off the models partition, freeing their room at once; what it took is in inference.Purge.v1.result";

/// The longest the files' writer waits for the history to put the node's
/// kept records back.
const RESTORE: Duration = Duration::from_secs(45);

/// What a file's record says it was last used, from its text.
fn used_in(text: &str) -> Option<u64> {
    inference::FILES
        .read_record(text.as_bytes())
        .get(config::field!(inference::FILES, "used"))?
        .parse()
        .ok()
}

/// What wakes the files' writer.
pub enum Wake {
    /// The loader changed what's on the partition, or what names it.
    Changed,
    /// Someone asked for a purge.
    Purge(Record),
}

/// Wakes the files' writer, once it's running, to publish them again.
pub fn changed(shared: &Shared) {
    if let Some(sender) = lock(&shared.files).as_ref() {
        let _ = sender.send(Wake::Changed);
    }
}

/// Publishes the files, and takes purges, forever, starting again on a
/// fresh connection if one breaks.
pub fn run(shared: &Shared) -> ! {
    loop {
        if let Err(err) = serve(shared) {
            println!("inference: keeping the files' records failed: {err}; again in a second");
        }
        thread::sleep(Duration::from_secs(1));
    }
}

/// A purge's answer, and each field it may hold.
const PURGED: Described = Described::new(
    "inference.Purge.v1.result",
    "a purge asked for: the cached files it took off the models partition, and the room it freed",
    &[
        Observed {
            name: "phase",
            shape: Shape::Choice(&["running", "done", "failed"]),
            nature: Nature::Fact,
            description: "running while it works, then done, or failed",
        },
        Observed {
            name: "reason",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "why it failed",
        },
        Observed {
            name: "purged",
            shape: Shape::List(&Shape::Text),
            nature: Nature::Fact,
            description: "each file it took off, by its SHA-256",
        },
        Observed {
            name: "freed",
            shape: Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            nature: Nature::Fact,
            description: "the room it freed, in bytes",
        },
        Observed {
            name: "requester",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "who asked",
        },
    ],
);

fn serve(shared: &Shared) -> Result<(), Box<dyn std::error::Error>> {
    let socket = Path::new(SOCKET);
    let mut writer = Client::connect(socket)?;
    let files = Collection::of(FILE_STATE);
    writer.claim_holdings(std::slice::from_ref(&files), true, &file_state_schema())?;
    writer.claim_request(
        &Collection::of(PURGE),
        LIFETIME,
        &config::schema::published(&SHAPE, DESCRIPTION),
        PURGED.r#type(),
    )?;
    let answers = PURGED.r#type();
    writer.claim_unmarked_described(
        &[Collection::new(NAMESPACE, answers)],
        &PURGED.published(&[], &[]),
    )?;
    // When each file was last used, and each one's dm-verity root and
    // tree, as the node kept them: once the history has put them back,
    // which it says by publishing its anchor, and before anything is
    // written over them, since it puts back only what wasn't written
    // since. A node with no history to wait for waits a little.
    let anchor = Key::only("history.Anchor.v1.state");
    let waited = std::time::Instant::now();
    while writer.get(&anchor).ok().flatten().is_none() && waited.elapsed() < RESTORE {
        thread::sleep(Duration::from_millis(250));
    }
    {
        let (mut used, mut verity) = (lock(&shared.used), lock(&shared.verity));
        for record in writer.list(&files)? {
            let text = String::from_utf8_lossy(&record.spec);
            let Some(sha256) = hex(&record.key.id) else {
                continue;
            };
            if let Some(at) = used_in(&text) {
                used.entry(sha256).or_insert(at);
            }
            if let Some(kept) = inference::Verity::read(&text) {
                verity.entry(sha256).or_insert(kept);
            }
        }
    }
    *lock(&shared.adopted) = true;
    shared.adoption.notify_all();
    let mut purges = Client::connect(socket)?.watch(&Collection::of(PURGE))?;
    // Woken by the loader's changes, and by purges, which come on a thread
    // of their own.
    let (sender, woken) = std::sync::mpsc::channel();
    *lock(&shared.files) = Some(sender.clone());
    thread::spawn(move || {
        while let Ok(event) = purges.next_event() {
            if let Event::Created(intent) = event
                && sender.send(Wake::Purge(intent)).is_err()
            {
                return;
            }
        }
    });
    loop {
        publish(shared, &mut writer, &files)?;
        // Or every minute, as a lease is renewed.
        if let Ok(Wake::Purge(intent)) = woken.recv_timeout(Duration::from_secs(60)) {
            let answer = purge(shared, &intent.spec);
            let key = Key::new(NAMESPACE, answers, &intent.key.id);
            let written = PURGED.write(&answer, &intent.key.to_string());
            writer.create(key, written)?;
        }
    }
}

/// Every file on the partition, as a record each; those gone, gone.
fn publish(
    shared: &Shared,
    writer: &mut Client,
    files: &Collection,
) -> Result<(), Box<dyn std::error::Error>> {
    let (wanted, device) = {
        let wanted = lock(&shared.wanted);
        (wanted.0.clone(), wanted.1.clone())
    };
    let Some(device) = device else {
        return Ok(());
    };
    let index = {
        let _held = lock(&shared.disk);
        models::read(&mut std::fs::File::open(&device)?)?
    };
    let used = lock(&shared.used).clone();
    let verity = lock(&shared.verity).clone();
    let source = Key::of("storage.Partition.v1.state", &lock(&shared.partition)).to_string();
    let mut published: BTreeMap<String, (Vec<u8>, u64)> = writer
        .list(files)?
        .into_iter()
        .map(|r| (r.key.id, (r.spec, r.version)))
        .collect();
    for file in &index.models {
        let id = to_hex(&file.sha256);
        let text = files_record(
            file,
            &wanted,
            used.get(&file.sha256).copied(),
            &source,
            &verity,
        );
        let key = Key::of(FILE_STATE, &id);
        match published.remove(&id) {
            Some((spec, _)) if spec == text.to_bytes() => {}
            Some((_, version)) => drop(writer.update(&key, version, text)?),
            None => drop(writer.create(key, text)?),
        }
    }
    for (id, (_, version)) in published {
        writer.delete(&Key::of(FILE_STATE, &id), version)?;
    }
    Ok(())
}

/// Takes what a purge asks for off the partition, as its answer says.
fn purge(shared: &Shared, spec: &[u8]) -> Vec<(config::schema::Name, String)> {
    let asked = config::yaml::parse(&String::from_utf8_lossy(spec))
        .ok()
        .and_then(|documents| documents.into_iter().next())
        .and_then(|(_, value)| match value.get("sha256") {
            Some(Value::Scalar(sha256)) => Some(sha256.trim().to_owned()),
            _ => None,
        });
    let (wanted, device) = {
        let wanted = lock(&shared.wanted);
        (wanted.0.clone(), wanted.1.clone())
    };
    let failed = |reason: String| {
        vec![
            (config::field!(PURGED, "phase"), "failed".to_owned()),
            (config::field!(PURGED, "reason"), reason),
        ]
    };
    let Some(device) = device else {
        return failed("there's no partition labeled models".to_owned());
    };
    let _held = lock(&shared.disk);
    let opened = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&device);
    let mut partition = match opened {
        Ok(partition) => partition,
        Err(err) => return failed(format!("{device}: {err}")),
    };
    let index = match models::read(&mut partition) {
        Ok(index) => index,
        Err(err) => return failed(format!("{device}: {err}")),
    };
    let targets: Vec<models::Model> = match asked {
        Some(text) => {
            let Some(sha256) = hex(&text) else {
                return failed(format!("{text} is not a SHA-256"));
            };
            let Some(file) = index.find(&sha256) else {
                return failed(format!("the partition holds no file {text}"));
            };
            if let Some(w) = wanted.iter().find(|w| w.holds(&sha256)) {
                return failed(format!(
                    "the document {} names it: delete the document first",
                    w.name
                ));
            }
            vec![file.clone()]
        }
        None => evictable(
            &index.models,
            &wanted,
            &BTreeMap::new(),
            &lock(&shared.verity).clone(),
        ),
    };
    // The disk lock excludes new verification readers until the purge ends.
    // Check the whole batch before removing its first file.
    if targets
        .iter()
        .any(|file| lock(&shared.serving).contains_key(&file.sha256))
    {
        return failed("a requested file is still in use".into());
    }
    let mut lines = vec![(config::field!(PURGED, "phase"), "done".to_owned())];
    let mut freed = 0;
    for file in &targets {
        if let Err(err) = remove(shared, &mut partition, &file.sha256) {
            return failed(format!("{device}: {err}"));
        }
        println!("inference: purged {}", to_hex(&file.sha256));
        freed += file.length;
        lines.push((config::field!(PURGED, "purged"), to_hex(&file.sha256)));
        lock(&shared.used).remove(&file.sha256);
    }
    if let Err(err) = partition.sync_all() {
        return failed(format!("{device}: {err}"));
    }
    lines.push((config::field!(PURGED, "freed"), freed.to_string()));
    lines
}

/// Takes the file `sha256` off the partition's index, and with it its
/// dm-verity tree; a tree taken alone leaves its file to be checked whole
/// again, and a new tree made. Returns the new index.
pub fn remove(
    shared: &Shared,
    partition: &mut std::fs::File,
    sha256: &[u8; 32],
) -> std::io::Result<models::Index> {
    let mut index = models::remove(partition, sha256)?;
    let mut verity = lock(&shared.verity);
    if let Some(gone) = verity.remove(sha256) {
        index = models::remove(partition, &gone.tree)?;
        println!("inference: removed {}, its tree", to_hex(&gone.tree));
    }
    verity.retain(|_, kept| kept.tree != *sha256);
    Ok(index)
}

/// Seconds since the epoch.
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
