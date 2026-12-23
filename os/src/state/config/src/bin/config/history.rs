// SPDX-License-Identifier: MPL-2.0

//! The node's history, kept: every apply that took, as the intake records
//! it (`config.Applied.v1.state`), becomes a change in the history library's
//! terms, kept on the `state` partition past the config's slots, and
//! published for any client to read with `read`:
//!
//! - `history.Change.v1.state/<number>`: `hash=`, `parent=`, `tree=`, `time=`,
//!   `requester=`, `intent=` if it was one, a `verdict=` line a document,
//!   and `added=`, `removed=` or `changed=` a line for each document it
//!   changed.
//! - `history.Checkpoint.v1.state/<id>` confirms a persisted handoff and
//!   names the exact change containing it. The ID is the request ID for
//!   upgrades and a digest for other transitions. The receipt is volatile.
//! - `history.Tree.v1.state/<hash>`: the config after a change, a line
//!   `<address>=<blob hash>` a document.
//! - `history.Blob.v1.state/<hash>`: a document's spec, as it was.
//! - `history.Object.v1.state/<hash>`: each object's exact text, whose SHA-256
//!   is its name: a change, its tree and its blobs, as the history library
//!   encodes them (`blob`, `tree` or `change`, then its body).
//!
//! The config at change n is change n's tree; a document's before and
//! after are its blobs in the parent's tree and in this one.
//!
//! Each change's hash extends the TPM's NV index for the history
//! (`platform::history::INDEX`) through trust. The history rebuilds this
//! index from the changes it can prove, and attestation certifies it.
//! The oldest change the history still keeps
//! says, as `anchor=`, what the index held before it (each segment keeps
//! it in its header), so a verifier replays every change kept from there,
//! but those set aside.
//!
//! The index is orderly: kept in the TPM's RAM and saved on an orderly
//! shutdown, which the kernel's TPM2_Shutdown is on every clean reboot, so
//! each change costs the TPM's flash nothing. A power cut can roll it back
//! to the value last saved. At boot, hourly and at a handoff,
//! the newest change's hash also extends the ordinary checkpoint index
//! (`platform::history::CHECKPOINT`), recorded as a `checkpointed` frame on the
//! partition before the TPM is written: `checkpointed=` the checkpoint
//! index after it, on the change. Only the checkpoint carries proof across
//! boots. When the program restarts on the same boot, the orderly index
//! can prove later changes too. After an unclean shutdown, every change
//! past the proven point is set aside. Each is kept and
//! published (`set-aside=yes`), never acted on (its records aren't put
//! back, a mark of it isn't a baseline), left out of the index, until the
//! history forgets it; `history.Anchor.v1.state` says how it went.
//! Whether the boot before ended in order rests on the checkpoint index
//! alone: the last thing an orderly shutdown records is a `down` frame,
//! which extends it, and each boot's `boot` frame spends that and says how
//! the boot before ended ([`Frame`], [`ended`]). The program writes it on
//! its own stop signal, which init sends before it stops the store and
//! trust: the persisted records as the store lists them then, recorded if
//! they moved, then the `down` frame, then the program ends ([`STOP`]).
//! The config in force is unaffected: it comes back from the signed applies
//! the slots keep, every signature checked again.
//!
//! Once the history sees `node/ready` hold on the same configuration for
//! an uninterrupted minute, it marks the node good. A new configuration
//! needs its own observation even if readiness never fell. The mark's
//! `observed=` blob keeps the state at that moment, address by address,
//! so the agent can compare a broken node with it. Only records of class
//! state are included, excluding types their writers claimed unmarked.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::PathBuf,
};

mod archive;
mod trial;
mod window;

use config::APPLIED;
use config::handoff::{Admissions, CHECKPOINT, Handoff};
use config::schema::{Described, Nature, Observed, Shape};
use protocol::history::{Hash, History, segment};
use store::{Collection, Event, Key, SOCKET, client::Client};

/// Where the history starts on the `state` partition: past the config's
/// two slots.
pub const START: u64 = 2 << 20;
/// How often the newest change extends the checkpoint index: often enough
/// that little is unproven after a power cut, rarely enough to spare the
/// TPM's flash, about 8,800 writes a year.
const CHECKPOINT_EVERY: std::time::Duration = std::time::Duration::from_secs(60 * 60);
/// Ordinary updates share a snapshot to bound write volume. A pending
/// upgrade and the final shutdown flush can force an earlier snapshot.
const RECORDS_EVERY: std::time::Duration = std::time::Duration::from_secs(60);
/// The frames the partition keeps beside the history's objects, which the
/// history passes over: a checkpoint (the change's hash, then the
/// checkpoint index after it), and a change set aside.
const CHECKPOINTED: &str = "checkpointed ";
const ASIDE: &str = "aside ";
/// Two more frames that extend the checkpoint index: `down`, a boot's
/// orderly end, the last thing it records, and `boot`, a boot's start, with
/// how the boot before it ended; see [`Frame`].
const DOWN: &str = "down ";
const BOOTED: &str = "boot ";
/// Set once the program is asked to stop, as init asks every program the
/// node keeps going before the store and trust: the history then records
/// the persisted records as they stand, writes its `down` frame and ends
/// the program, so nothing follows the frame.
pub static STOP: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Whether a history is kept at all: with none, a stop has nothing to
/// write, and the program ends at once.
pub static KEEPING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// How the history's anchoring went this boot.
/// The history namespace, as it says what it is.
const HISTORY_DESCRIBED: config::schema::Namespace = config::schema::Namespace::new(
    HISTORY,
    "the history of every change: each change, the config after it as a tree, each spec once as a blob, each raw object, and the anchor that says how the boot before ended",
);
const ANCHOR: &str = "history.Anchor.v1.state";
/// How many segments it's cut into.
const SEGMENTS: u64 = 4;

const HISTORY: &str = "history";
/// How long `node/ready` must hold before the node is marked good.
const SETTLED: std::time::Duration = std::time::Duration::from_secs(60);
const CHANGE: &str = "history.Change.v1.state";
const TREE: &str = "history.Tree.v1.state";
const BLOB: &str = "history.Blob.v1.state";
const OBJECT: &str = "history.Object.v1.state";

/// A change, described.
const CHANGE_RECORD: Described = Described::new(
    "history.Change.v1.state",
    "a change to the node's config, an intent, or a mark of a known-good node, chained to the change before by its hash",
    &[
        Observed {
            name: "hash",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the change's SHA-256, its name",
        },
        Observed {
            name: "parent",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the change before it, by its hash",
        },
        Observed {
            name: "anchor",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "for the oldest change shown, what the TPM's index held before it",
        },
        Observed {
            name: "set-aside",
            shape: Shape::Choice(&["yes"]),
            nature: Nature::Fact,
            description: "yes when no checkpoint vouches for it, so it's kept and never acted on",
        },
        Observed {
            name: "checkpointed",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the TPM's checkpoint index after this change extended it",
        },
        Observed {
            name: "tree",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the config after it, by its tree's hash",
        },
        Observed {
            name: "time",
            shape: Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            nature: Nature::Fact,
            description: "when, in seconds since the Unix epoch",
        },
        Observed {
            name: "requester",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "who made it",
        },
        Observed {
            name: "intent",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the intent it was, if one",
        },
        Observed {
            name: "signer",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "who signed it",
        },
        Observed {
            name: "verdict",
            shape: Shape::List(&Shape::Text),
            nature: Nature::Fact,
            description: "each document's verdict",
        },
        Observed {
            name: "based-on",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the address of the record whose proposal it applied, if any",
        },
        Observed {
            name: "memory",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the agent's memory or investigation it records, by its blob's hash",
        },
        Observed {
            name: "observed",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "for a known-good mark, every observed record then, by its blob's hash",
        },
        Observed {
            name: "frame",
            shape: Shape::List(&Shape::Text),
            nature: Nature::Fact,
            description: "what extended the checkpoint index on it, in the order written, each as the partition keeps it: checkpointed, down or boot first, then its change and the index",
        },
        Observed {
            name: "added",
            shape: Shape::List(&Shape::Text),
            nature: Nature::Fact,
            description: "a document it added",
        },
        Observed {
            name: "removed",
            shape: Shape::List(&Shape::Text),
            nature: Nature::Fact,
            description: "a document it removed",
        },
        Observed {
            name: "changed",
            shape: Shape::List(&Shape::Text),
            nature: Nature::Fact,
            description: "a document it changed",
        },
    ],
)
.linked(&[
    ("based-on", "record"),
    ("added", "document"),
    ("changed", "document"),
    ("removed", "document"),
]);

fn change_schema() -> String {
    use config::schema::{Mark, UNIX_SECONDS};

    CHANGE_RECORD.published(
        &[],
        &[
            ("time", Mark::Unit, UNIX_SECONDS),
            ("added", Mark::Relation, "change"),
            ("changed", Mark::Relation, "change"),
            ("removed", Mark::Relation, "change"),
            ("based-on", Mark::Relation, "cause"),
        ],
    )
}

/// A tree, described: its lines are addresses, not fields.
const TREE_RECORD: Described = Described::new(
    "history.Tree.v1.state",
    "the config after a change: each document's address and its blob's hash, a line each",
    &[],
);

/// A blob, described: its text is a spec.
const BLOB_RECORD: Described = Described::new(
    "history.Blob.v1.state",
    "a document's spec, stored once by its SHA-256",
    &[],
);

/// An object, described: its text is what its hash is of.
const OBJECT_RECORD: Described = Described::new(
    "history.Object.v1.state",
    "an object exactly as its SHA-256 is taken, for anyone to check the history's hashes",
    &[],
);

/// The anchoring, described.
const ANCHOR_RECORD: Described = Described::new(
    "history.Anchor.v1.state",
    "how the history's anchoring went this boot: the shutdown before, what the TPM proves, and what's set aside",
    &[
        Observed {
            name: "shutdown",
            shape: Shape::Choice(&["orderly", "unclean"]),
            nature: Nature::Fact,
            description: "whether the boot before ended cleanly",
        },
        Observed {
            name: "proven",
            shape: Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            nature: Nature::Fact,
            description: "the newest change the TPM's checkpoint vouches for",
        },
        Observed {
            name: "checkpoint",
            shape: Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            nature: Nature::Fact,
            description: "the change the checkpoint index was last extended with",
        },
        Observed {
            name: "checkpoint-index",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the checkpoint index's value",
        },
        Observed {
            name: "lost",
            shape: Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            nature: Nature::Fact,
            description: "changes lost to an unclean shutdown",
        },
        Observed {
            name: "set-aside",
            shape: Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            nature: Nature::Fact,
            description: "changes kept but set aside, since nothing vouches for them",
        },
    ],
);

/// Exchange only disposable features off the history path. The single
/// segment owner serializes writes. No cache failure can refuse a checkpoint.
struct FeatureCache {
    request: std::sync::mpsc::SyncSender<u64>,
    reply: std::sync::mpsc::Receiver<store::api::store::CachePage>,
    saved: u64,
    last: Option<std::time::Instant>,
}

impl FeatureCache {
    fn new(mut warm: Option<Vec<u8>>) -> Self {
        let (request, rx) = std::sync::mpsc::sync_channel(1);
        let (tx, reply) = std::sync::mpsc::sync_channel(1);
        let _ = std::thread::Builder::new()
            .name("encoder-cache".into())
            .spawn(move || {
                while let Ok(known) = rx.recv() {
                    let Ok(mut c) = Client::connect_once(SOCKET) else {
                        continue;
                    };
                    c.set_timeout(Some(std::time::Duration::from_secs(5)));
                    if let Some(data) = warm.take() {
                        let _ = c.index_cache(store::api::store::CacheRequest {
                            known,
                            restore: Some(data),
                        });
                    }
                    if let Ok(page) = c.index_cache(store::api::store::CacheRequest {
                        known,
                        restore: None,
                    }) && page.generation != known
                        && tx.send(page).is_err()
                    {
                        break;
                    }
                }
            });
        Self {
            request,
            reply,
            saved: 0,
            last: None,
        }
    }

    fn advance(&mut self, region: &Region) {
        if let Ok(page) = self.reply.try_recv()
            && page.generation != self.saved
            && let Some((slot, sequence, end)) = region.current
            && let Some((offset, data)) = store::features::pack(
                region.size,
                sequence,
                end + segment::FRAME_HEADER as u64,
                page.snapshot,
            )
            && region.write(region.at(slot, offset), &data).is_ok()
        {
            self.saved = page.generation;
        }
        if self.last.is_none_or(|at| at.elapsed() >= RECORDS_EVERY) {
            let _ = self.request.try_send(self.saved);
            self.last = Some(std::time::Instant::now());
        }
    }
}

/// Where the history goes on disk, and where the next frame does.
struct Region {
    archive: Option<archive::Publication>,
    device: PathBuf,
    size: u64,
    /// The segment being written, its sequence and where its next frame
    /// goes; `None` before the first.
    current: Option<(u64, u64, u64)>,
}

impl Region {
    fn at(&self, segment: u64, offset: u64) -> u64 {
        START + segment * self.size + offset
    }

    fn write(&self, at: u64, bytes: &[u8]) -> std::io::Result<()> {
        let mut file = OpenOptions::new().write(true).open(&self.device)?;
        file.seek(SeekFrom::Start(at))?;
        file.write_all(bytes)?;
        // On the disk before the TPM is told: a change, or the frame of a
        // checkpoint, a power cut doesn't take once its index moved.
        file.sync_data()
    }

    /// Keeps `objects`, a change's new ones, after carrying the segment on
    /// from `head`, the change before, when a new one starts, with
    /// `anchor`, what the history's index held before `head`.
    fn keep(
        &mut self,
        history: &History,
        head: Option<Hash>,
        anchor: [u8; 32],
        objects: &[Vec<u8>],
    ) -> std::io::Result<()> {
        if let Some(archive) = &self.archive {
            archive.begin();
        }
        let frames: Vec<Vec<u8>> = objects.iter().map(|o| segment::frame(o)).collect();
        let needed: u64 =
            frames.iter().map(|r| r.len() as u64).sum::<u64>() + segment::FRAME_HEADER as u64;
        let fits = self
            .current
            .is_some_and(|(_, _, offset)| offset + needed <= self.size);
        if !fits {
            let (segment, sequence) = match self.current {
                Some((segment, sequence, _)) => ((segment + 1) % SEGMENTS, sequence + 1),
                None => (0, 0),
            };
            // Refuse before touching the next segment. A carry plus a
            // rollback record must never reach into the following segment.
            let carry = head.map(|head| history.snapshot(&head)).unwrap_or_default();
            let occupied = segment::HEADER as u64
                + carry
                    .iter()
                    .map(|object| (segment::FRAME_HEADER + object.len()) as u64)
                    .sum::<u64>();
            if occupied + needed > self.size {
                return Err(std::io::Error::other(
                    "history segment cannot hold both the previous checkpoint and the new frames",
                ));
            }
            self.write(self.at(segment, 0), &segment::header(sequence, anchor))?;
            let mut offset = segment::HEADER as u64;
            for object in carry {
                let frame = segment::frame(&object);
                self.write(self.at(segment, offset), &frame)?;
                offset += frame.len() as u64;
            }
            self.current = Some((segment, sequence, offset));
        }
        let (segment, sequence, mut offset) = self.current.expect("set above");
        for frame in &frames {
            self.write(self.at(segment, offset), frame)?;
            offset += frame.len() as u64;
        }
        // An empty frame ends what's written, over whatever was there.
        if offset + segment::FRAME_HEADER as u64 <= self.size {
            self.write(self.at(segment, offset), &[0; segment::FRAME_HEADER])?;
        }
        self.current = Some((segment, sequence, offset));
        OpenOptions::new()
            .write(true)
            .open(&self.device)?
            .sync_all()?;
        if let Some(archive) = &self.archive {
            archive.commit(segment, sequence, offset);
        }
        Ok(())
    }
}

/// Keeps the history on `device`, `size` bytes, forever: loads it, then
/// records each apply the intake reports.
pub fn keep(device: PathBuf, size: u64, installation: Option<[u8; 32]>) -> ! {
    KEEPING.store(true, std::sync::atomic::Ordering::SeqCst);
    // When the node is marked good, kept across a start again, as across a
    // new watch, so a spell already marked isn't marked twice.
    let mut marking = Marking::default();
    loop {
        match run(&device, size, &mut marking, installation) {
            Ok(()) => {
                println!("config: the history wrote its down frame; ending");
                std::process::exit(0);
            }
            Err(err) if STOP.load(std::sync::atomic::Ordering::SeqCst) => {
                // Ended without its down frame: init says the code it
                // reaps, and the next boot reads this one as unclean.
                println!("config: keeping the history failed while stopping: {err}; ending");
                std::process::exit(1);
            }
            Err(err) => {
                // This run lost its reader. A new one must establish
                // readiness again, even if the last report was positive.
                marking.interrupted();
                println!("config: keeping the history failed: {err}; again in a second");
            }
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}

/// Takes SIGTERM, init's word to stop, as [`STOP`]: blocked first, before
/// any thread starts, so every thread inherits the block and none is
/// killed by it; then one thread waits for it. With no history kept, the
/// program ends at once.
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
pub fn hear_stop() {
    use syscall::signal::{self, Signal, SignalSet};
    let term = SignalSet::NONE.with(Signal::TERM);
    signal::block(term);
    std::thread::spawn(move || {
        loop {
            if let Ok(Some((Signal::TERM, from))) = signal::wait(term, None) {
                println!("config: SIGTERM from {from}, stopping");
                STOP.store(true, std::sync::atomic::Ordering::SeqCst);
                if !KEEPING.load(std::sync::atomic::Ordering::SeqCst) {
                    std::process::exit(0);
                }
            }
        }
    });
}

/// Off the node, as when the library is built for a client, there's no
/// stop to take.
#[cfg(not(all(target_os = "linux", target_arch = "aarch64")))]
pub fn hear_stop() {}

fn run(
    device: &PathBuf,
    size: u64,
    marking: &mut Marking,
    installation: Option<[u8; 32]>,
) -> Result<(), Box<dyn std::error::Error>> {
    let segment_size = (size.saturating_sub(START) / SEGMENTS) & !4095;
    if segment_size < 64 << 10 {
        return Err("the state partition has no room for the history".into());
    }
    let mut segments = Vec::new();
    let mut file = File::open(device)?;
    for n in 0..SEGMENTS {
        let mut bytes = vec![0u8; segment_size as usize];
        file.seek(SeekFrom::Start(START + n * segment_size))?;
        file.read_exact(&mut bytes)?;
        segments.push(bytes);
    }
    let mut history = History::new();
    let ordered = segment::order(&segments);
    let objects = ordered.iter().map(|s| s.objects.len()).sum::<usize>();
    let mut checkpointed = BTreeMap::new();
    let mut frames = Vec::new();
    let mut aside = std::collections::BTreeSet::new();
    for segment in &ordered {
        for object in &segment.objects {
            let text = String::from_utf8_lossy(object);
            if let Some(rest) = text.strip_prefix(CHECKPOINTED) {
                if let Some((hash, value)) = rest.split_once(' ')
                    && let (Some(hash), Some(value)) = (unhex32(hash), unhex32(value))
                {
                    checkpointed.insert(Hash(hash), value);
                    frames.push(Frame {
                        kind: Kind::Checkpointed,
                        head: Hash(hash),
                        before: None,
                        after: value,
                    });
                }
            } else if let Some(frame) = Frame::parse(&text) {
                frames.push(frame);
            } else if let Some(hash) = text.strip_prefix(ASIDE) {
                if let Some(hash) = unhex32(hash) {
                    aside.insert(Hash(hash));
                }
            } else {
                history.insert(object);
            }
        }
    }
    // The chain: what the history's index held before and after each
    // change, from the oldest segment's anchor.
    let mut chain = Chain {
        // The orderly index is rebuilt every boot from the changes kept,
        // from zeros: a reboot doesn't keep its value.
        anchor: [0; 32],
        latest: None,
        before: BTreeMap::new(),
        after: BTreeMap::new(),
        aside,
        checkpointed,
        frames,
    };
    let hashes: Vec<Hash> = history.changes().map(|(hash, _)| hash).collect();
    for hash in &hashes {
        chain.add(*hash);
    }
    // No cache bytes are parsed as history or enter its publication.
    let warm = ordered
        .last()
        .and_then(|s| {
            store::features::unpack(&segments[s.index], s.sequence, s.end, segment::FRAME_HEADER)
        })
        .map(<[u8]>::to_vec);
    drop(segments);
    let publication = archive::Publication::new(&ordered);
    let mut region = Region {
        archive: Some(publication),
        device: device.clone(),
        size: segment_size,
        current: ordered
            .last()
            .map(|segment| (segment.index as u64, segment.sequence, segment.end as u64)),
    };
    println!(
        "config: the history holds {} changes, from {}",
        history.changes().count(),
        device.display()
    );

    // The proven point, from the TPM's two indexes; after an unclean
    // shutdown, what came after it set aside, and the orderly index caught
    // up with what's proven.
    let mut trust =
        Client::connect_waiting(store::TRUST_SOCKET, std::time::Duration::from_secs(30))?;
    let (orderly, checkpoint) = trust.history_indexes()?;
    let boot = platform::boot_id();
    let empty = empty_at_start(objects, &chain.frames, checkpoint);
    if checkpoint.is_none() && (installation.is_some() || !empty) {
        return Err("the retained history has no TPM checkpoint".into());
    }
    let installing = accepts_installation(empty, installation, checkpoint);
    let anchoring = if installing {
        println!("config: the TPM confirms this replacement installation");
        Anchoring {
            clean: true,
            proven: None,
            lost: 0,
            again: false,
            found: None,
        }
    } else {
        prove(
            &mut chain,
            &mut region,
            &history,
            &hashes,
            orderly,
            checkpoint,
            &boot,
        )?
    };
    // The orderly index, rebuilt from zeros with every change kept but
    // those set aside: it anchors this boot's changes as they come.
    trust.reset_history()?;
    for hash in hashes.iter().filter(|hash| !chain.aside.contains(*hash)) {
        trust.extend_history(hash.0)?;
    }
    let mut checkpoint_value = checkpoint.unwrap_or([0; 32]);
    // This boot's start, with how the boot before it ended, before anything
    // acts on the anchor: unless the program only started again on this
    // boot, whose start is already written.
    if !anchoring.again {
        extend_frame(
            &mut chain,
            &mut region,
            &history,
            &mut trust,
            &mut checkpoint_value,
            Kind::Booted {
                boot: boot.clone(),
                orderly: anchoring.clean,
            },
        )?;
        if installing && trust.history_indexes()?.1 != Some(checkpoint_value) {
            return Err("the TPM did not confirm the installation's first boot".into());
        }
    }

    let mut store = Client::connect(SOCKET)?;
    // The persisted records, as the newest change names them, put back
    // before anything else is done with the store.
    // As they were, without the salts the history keeps them with.
    // The newest change not set aside's: what came after isn't trusted.
    let trusted = hashes.iter().rev().find(|hash| !chain.aside.contains(hash));
    let previous = trusted
        .map(|hash| history.recovery_snapshot(hash))
        .transpose()?
        .unwrap_or_default();
    let kept = unsalted(previous.clone());
    // Submit even an empty snapshot. Until the authenticated restore
    // arrives, a quiet store cannot know there is nothing to recover.
    {
        let records: Vec<(Key, Vec<u8>)> = kept
            .iter()
            .map(|(address, spec)| {
                let key = key_of(address).ok_or("invalid address in saved records")?;
                Ok::<_, &str>((key, spec.clone().into_bytes()))
            })
            .collect::<Result<_, _>>()?;
        let count = records
            .iter()
            .filter(|(key, _)| !key.r#type.ends_with(".schema"))
            .count();
        store.restore(records)?;
        println!("config: submitted {count} saved records for restoration");
    }
    // Its own records: a mark of them would only repeat the history.
    for (r#type, mut schema, observation) in [
        (CHANGE, change_schema(), false),
        (CHECKPOINT.r#type(), CHECKPOINT.published(&[], &[]), false),
        (TREE, TREE_RECORD.published(&[], &[]), false),
        (BLOB, BLOB_RECORD.published(&[], &[]), false),
        (OBJECT, OBJECT_RECORD.published(&[], &[]), false),
        (ANCHOR, ANCHOR_RECORD.published(&[], &[]), true),
    ] {
        if !observation {
            schema.insert_str(0, "reference: no\n");
        }
        store.claim_unmarked_described(&[Collection::new(HISTORY, r#type)], &schema)?;
    }
    HISTORY_DESCRIBED.describe(&mut store, &[])?;
    // The newest changes, shown in the store, then the anchor last: a
    // reader that sees the anchor sees every change it speaks for.
    let mut window = window::Window::default();
    for hash in hashes.iter().skip(hashes.len().saturating_sub(SHOWN)) {
        window.publish(&mut store, &history, hash, &chain)?;
    }
    put(
        &mut store,
        Key::only(ANCHOR),
        anchoring.spec(&history, &chain),
    )?;
    // And the newest change checkpointed now, at boot.
    checkpoint_now(
        &mut chain,
        &mut region,
        &history,
        &mut trust,
        &mut checkpoint_value,
    )?;
    if let Some(publication) = &region.archive {
        publication.serve(device.clone(), segment_size);
    }
    // No application watches, eviction, marks, or final live snapshot
    // until this boot owns shared state. The trial sees the original
    // checkpoint and can report its own failure, even during shutdown.
    let mut gate = trial::Gate {
        window: &mut window,
        chain: &mut chain,
        region: &mut region,
        history: &mut history,
        trust: &mut trust,
        value: &mut checkpoint_value,
        store: &mut store,
        boot: &boot,
    };
    let Some(_permission) = gate.await_selection(previous, trusted.copied())? else {
        return Ok(());
    };
    // A trial cannot modify shared state before the selection gate.
    let mut features = FeatureCache::new(if installing { None } else { warm });
    let mut checkpointed_at = std::time::Instant::now();
    let mut recorded_at: Option<std::time::Instant> = None;
    // A restored rollback describes a past trial. Only a new transition
    // can ask this boot to checkpoint it. Other handoffs include a boot ID.
    // A sample of an acknowledged handoff must not spend another TPM write.
    let mut acknowledged: Vec<_> = pending(&kept, &boot)
        .filter(|(address, _)| address.starts_with("boot.Try.v1.state/"))
        .map(|(_, handoff)| handoff)
        .collect();
    let mut admissions = Admissions::default();
    let mut published = false;
    // Once the node says it's going down, nothing more is recorded on the
    // clock and no mark is made: the stop records what's left, last.
    let mut stopping = false;

    // Marks: when node/ready has held long enough, once a ready spell.
    let (readies, ready) = std::sync::mpsc::channel();
    let (downs, going_down) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || watch_ready(&readies, &downs));
    // Only a persisted type may request an individual history entry.
    let (entries, remembered) = std::sync::mpsc::channel::<(String, String)>();

    let mut applied = Client::connect(SOCKET)?.watch(&Collection::of(APPLIED))?;
    let (events, arriving) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(event) = applied.next_event() {
            if events.send(event).is_err() {
                return;
            }
        }
    });
    // The persisted records, as a watch keeps them, and since they were
    // last recorded whether a compared field changed or only a sample.
    let persisted = std::sync::Arc::new(std::sync::Mutex::new(Persisted {
        records: kept,
        ..Persisted::default()
    }));
    {
        let persisted = std::sync::Arc::clone(&persisted);
        std::thread::spawn(move || watch_persisted(&persisted, &entries));
    }
    let budget = (segment_size / 2) as usize;
    let mut done = 0u64;
    loop {
        // Asked to stop: the persisted records as the store lists them
        // now, not as the watch last heard them, recorded if they moved,
        // the latest readings with them; then the boot's orderly end.
        let stop = STOP.load(std::sync::atomic::Ordering::SeqCst);
        let listed = if stop {
            let held: BTreeSet<String> = persisted
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .records
                .keys()
                .cloned()
                .collect();
            // Rows and their declarations come from one instant. Avoid
            // subscribing again while the writers are disconnecting.
            let records = Client::connect(SOCKET)?.persisted_snapshot()?;
            Some((records, held))
        } else {
            None
        };
        if going_down.try_recv().is_ok() {
            stopping = true;
        }
        // Hourly, so a power cut leaves little unproven, the newest change
        // extends the checkpoint index.
        if !stop && checkpointed_at.elapsed() >= CHECKPOINT_EVERY {
            checkpoint_now(
                &mut chain,
                &mut region,
                &history,
                &mut trust,
                &mut checkpoint_value,
            )?;
            checkpointed_at = std::time::Instant::now();
        }
        // Ordinary changes are batched. A handoff cannot wait for the
        // shutdown flush because shutdown depends on its receipt.
        let due = !stopping && recorded_at.is_none_or(|at| at.elapsed() >= RECORDS_EVERY);
        let changed = {
            let mut held = persisted.lock().unwrap_or_else(|p| p.into_inner());
            if let Some((records, asked)) = listed {
                held.reconcile(records, asked)?;
            }
            // "Rebooting" suspends ordinary sampling, but a signal can
            // fail. A later handoff still needs a chance to be confirmed.
            let urgent = (held.changed || published)
                && pending(&held.records, &boot)
                    .any(|(_, h)| admissions.admits(&h) && !acknowledged.contains(&h));
            published = false;
            ((due && held.due(false)) || urgent || (stop && held.due(true))).then(|| {
                held.changed = false;
                held.sampled = false;
                let mut records = held.records.clone();
                // The marker watch can win the race with the apply watch.
                // Leave an early marker in the live map and retry as soon
                // as history processes an application. Otherwise a receipt
                // could predate the change that authorized the operation.
                for (address, h) in pending(&held.records, &boot) {
                    if !admissions.admits(&h) && !acknowledged.contains(&h) {
                        records.remove(address);
                    }
                }
                (records, held.order.clone())
            })
        };
        if let Some((records, order)) = changed {
            recorded_at = Some(std::time::Instant::now());
            // A masked watch value is a view, never a saved body. If the
            // owner withdrew it during the read, leave it out of this cut.
            let mut complete = Snapshot::new();
            for (address, mut spec) in records {
                if spec.contains(config::schema::MASK)
                    && let Some(key) = key_of(&address)
                {
                    let Some(record) = store.get_sensitive(&key)? else {
                        continue;
                    };
                    if record.phase == store::Phase::Deleting {
                        continue;
                    }
                    spec = String::from_utf8_lossy(&record.spec).into_owned();
                }
                complete.insert(address, spec);
            }
            let mut records = forget(complete, budget, &order);
            trial::reserve_diagnosis(&mut store, &mut records, &boot)?;
            // Salted as the history keeps every sensitive value.
            let records = salted(records, &history, &mut store);
            let config = history
                .head()
                .and_then(|head| history.change(&head).map(|c| history.config(&c.tree)))
                .unwrap_or_default();
            let head = history.head();
            let time = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            if let Some((hash, objects)) = history.record(
                &config,
                protocol::history::Header {
                    requester: "the node".to_owned(),
                    time,
                    records: Some(records),
                    ..protocol::history::Header::default()
                },
            ) {
                let anchor = head.map_or(chain.anchor, |head| chain.before_of(&head));
                chain.add(hash);
                region.keep(&history, head, anchor, &objects)?;
                // Inspect the retained tree, after filtering and eviction.
                // A watch event alone cannot show what recovery will see.
                let retained: BTreeMap<_, _> = history.saved_entries(&hash).collect();
                let handoffs: Vec<_> = pending(&retained, &boot)
                    .map(|(_, handoff)| handoff)
                    .filter(|h| admissions.admits(h) && !acknowledged.contains(h))
                    .collect();
                if !handoffs.is_empty() {
                    checkpoint_now(
                        &mut chain,
                        &mut region,
                        &history,
                        &mut trust,
                        &mut checkpoint_value,
                    )?;
                    checkpointed_at = std::time::Instant::now();
                    if !confirmed(&chain, hash, trust.history_indexes()?.1) {
                        return Err("the TPM did not confirm the handoff checkpoint".into());
                    }
                }
                window.publish(&mut store, &history, &hash, &chain)?;
                trust.extend_history(hash.0)?;
                for handoff in handoffs {
                    let change = history
                        .change(&hash)
                        .ok_or("missing handoff checkpoint change")?;
                    put(
                        &mut store,
                        handoff.key(),
                        handoff.receipt(change.number, Hash(checkpoint_value)),
                    )?;
                    acknowledged.push(handoff);
                    println!("config: checkpointed a handoff at change {}", change.number);
                }
                println!(
                    "config: recorded the persisted records as change {}",
                    history.change(&hash).map_or(0, |c| c.number)
                );
            }
        }
        while let Ok((address, text)) = remembered.try_recv() {
            // A watch replays its snapshot on reconnect. Equal text under
            // two different keys still represents two separate findings.
            if history.has_entry(&address, &text) {
                continue;
            }
            let config = history
                .head()
                .and_then(|head| history.change(&head).map(|c| history.config(&c.tree)))
                .unwrap_or_default();
            let head = history.head();
            let time = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            if let Some((hash, objects)) = history.record(
                &config,
                protocol::history::Header {
                    requester: address.clone(),
                    time,
                    memory: Some(text),
                    ..protocol::history::Header::default()
                },
            ) {
                let anchor = head.map_or(chain.anchor, |head| chain.before_of(&head));
                chain.add(hash);
                region.keep(&history, head, anchor, &objects)?;
                window.publish(&mut store, &history, &hash, &chain)?;
                trust.extend_history(hash.0)?;
                println!(
                    "config: recorded {address} as change {}",
                    history.change(&hash).map_or(0, |c| c.number)
                );
            }
        }
        loop {
            match ready.try_recv() {
                Ok(Readiness::Report(said)) => marking.ready(said, std::time::Instant::now()),
                Ok(Readiness::Interrupted) => marking.interrupted(),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    return Err("the watch of node/ready ended".into());
                }
            }
        }
        // Never once the node is going down: a change after its `down`
        // frame would make the next boot read it as unclean.
        if marking.due(std::time::Instant::now(), stopping || stop) {
            let observed = observed()?;
            let config = history
                .head()
                .and_then(|head| history.change(&head).map(|c| history.config(&c.tree)))
                .unwrap_or_default();
            let head = history.head();
            let time = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            if let Some((hash, objects)) = history.record(
                &config,
                protocol::history::Header {
                    requester: "history".to_owned(),
                    time,
                    observed: Some(observed),
                    ..protocol::history::Header::default()
                },
            ) {
                let anchor = head.map_or(chain.anchor, |head| chain.before_of(&head));
                chain.add(hash);
                region.keep(&history, head, anchor, &objects)?;
                // On the partition, the mark is kept: a start again shows and
                // extends it as it does every change, and never writes a
                // second.
                marking.marked();
                window.publish(&mut store, &history, &hash, &chain)?;
                trust.extend_history(hash.0)?;
                println!(
                    "config: marked the node good as change {}",
                    history.change(&hash).map_or(0, |c| c.number)
                );
            }
            // A mark the history didn't record isn't tried again this spell;
            // one whose keeping failed is.
            marking.marked();
        }
        // Asked to stop: every apply already heard, recorded before the
        // orderly end, waiting for none.
        let arrived = if stop {
            queued(&arriving)
        } else {
            match arriving.recv_timeout(std::time::Duration::from_millis(250)) {
                Ok(Event::Snapshot(records)) => records,
                Ok(Event::Created(record)) => vec![record],
                Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                    return Err("the watch of the applies ended".into());
                }
            }
        };
        // The watch masks sensitive values: each apply as it is, to keep.
        let arrived: Vec<_> = arrived
            .into_iter()
            .map(|record| crate::real(&mut store, record))
            .collect();
        let mut arrived: Vec<_> = arrived
            .into_iter()
            .filter_map(|r| Some((r.key.id.parse::<u64>().ok()?, r.spec)))
            .filter(|(number, _)| *number > done)
            .collect();
        arrived.sort_by_key(|(number, _)| *number);
        for (number, spec) in arrived {
            done = number;
            let Some((header, config)) = parse(&spec) else {
                continue;
            };
            // This loop cannot process a marker again until region.keep
            // succeeds below or history determines it was an unchanged
            // signed envelope. A storage error ends this worker and drops
            // the window with it.
            admissions.remember(number, &header);
            published = true;
            // Each sensitive value salted, the salt kept while the value is.
            let previous = history
                .head()
                .and_then(|head| history.change(&head).map(|c| history.config(&c.tree)))
                .unwrap_or_default();
            let config = config
                .into_iter()
                .map(|(id, spec)| {
                    // Never publish a value if we cannot identify the schema
                    // that tells us which of its fields must be protected.
                    let key = store::configuration::document_key(&id)
                        .ok_or_else(|| format!("invalid document in apply {number}"))?;
                    let names = sensitive_of(&mut store, key.namespace(), &key.r#type);
                    let spec = if names.is_empty() {
                        spec
                    } else {
                        store::sensitive::salt(&spec, &names, previous.get(&id).map(String::as_str))
                    };
                    Ok((id, spec))
                })
                .collect::<Result<BTreeMap<String, String>, String>>()?;
            let field = |key: &str| header.get(key).map(str::to_owned);
            let verdicts = header.all("verdict").map(str::to_owned).collect();
            let head = history.head();
            let Some((hash, objects)) = history.record(
                &config,
                protocol::history::Header {
                    requester: field("requester").unwrap_or_default(),
                    time: field("time")
                        .and_then(|t| t.parse().ok())
                        .unwrap_or_default(),
                    verdicts,
                    intent: field("intent"),
                    signer: field("signer"),
                    observed: None,
                    memory: None,
                    based_on: field("based-on"),
                    records: None,
                },
            ) else {
                continue;
            };
            // A change of the config itself, not an intent, a sign-off or a
            // reflex's firing, which leave its tree as it was: a mark waits
            // for the node to hold ready a whole SETTLED after it.
            let parent_tree = head.and_then(|head| history.change(&head)).map(|c| c.tree);
            if history.change(&hash).map(|c| c.tree) != parent_tree {
                marking.changed(std::time::Instant::now());
            }
            let anchor = head.map_or(chain.anchor, |head| chain.before_of(&head));
            chain.add(hash);
            region.keep(&history, head, anchor, &objects)?;
            window.publish(&mut store, &history, &hash, &chain)?;
            trust.extend_history(hash.0)?;
            if let Some(change) = history.change(&hash) {
                println!(
                    "config: recorded change {} by {}{}",
                    change.number,
                    change.requester,
                    change
                        .intent
                        .as_deref()
                        .map(|i| format!(", {i}"))
                        .unwrap_or_default()
                );
            }
        }
        if !stopping && !stop {
            features.advance(&region);
        }
        if stop {
            // The last thing this boot records: nothing follows it, since
            // the program ends; it checkpoints the newest change as well.
            extend_frame(
                &mut chain,
                &mut region,
                &history,
                &mut trust,
                &mut checkpoint_value,
                Kind::Down { boot: boot.clone() },
            )?;
            return Ok(());
        }
    }
}

/// The applies `arriving` holds now, in the order heard, without waiting
/// for another.
fn queued(arriving: &std::sync::mpsc::Receiver<Event>) -> Vec<store::Record> {
    let mut records = Vec::new();
    while let Ok(event) = arriving.try_recv() {
        match event {
            Event::Snapshot(snapshot) => records.extend(snapshot),
            Event::Created(record) => records.push(record),
            _ => {}
        }
    }
    records
}

/// An `APPLIED` record's header and the config after it, address → spec.
fn parse(spec: &[u8]) -> Option<(store::Read, BTreeMap<String, String>)> {
    let read = store::Read::of(spec);
    let documents = config::parse(read.get("config").unwrap_or_default()).ok()?;
    let config = documents.iter().map(|d| (d.id(), d.spec_text())).collect();
    Some((read, config))
}

/// How many of the newest changes the store shows: each change's records
/// are its whole tree and objects, so a history of many changes would make
/// the store, and every watch's first snapshot, as large as the history.
/// The partition keeps the rest, the chain and the TPM's proof whole; the
/// oldest change shown says, as `anchor=`, what the index held before it,
/// so a verifier replays the changes shown from there.
const SHOWN: usize = 64;

/// Moving the anchor changes an existing report. Only a new change
/// creates a new report, so a watch never sees an edit twice.
fn publish_change(
    store: &mut Client,
    history: &History,
    hash: &Hash,
    chain: &Chain,
    oldest: bool,
) -> Result<(), store::client::Error> {
    let Some(change) = history.change(hash) else {
        return Ok(());
    };
    let anchor = if oldest {
        Some(chain.before_of(hash))
    } else {
        chain.anchor_of(history, hash)
    };
    let mut lines = vec![(config::field!(CHANGE_RECORD, "hash"), hash.to_string())];
    if let Some(parent) = change.parent {
        lines.push((config::field!(CHANGE_RECORD, "parent"), parent.to_string()));
    }
    // The oldest change kept: what the history's index held before it.
    if let Some(anchor) = anchor {
        lines.push((
            config::field!(CHANGE_RECORD, "anchor"),
            Hash(anchor).to_string(),
        ));
    }
    if chain.aside.contains(hash) {
        lines.push((config::field!(CHANGE_RECORD, "set-aside"), "yes".to_owned()));
    }
    // What extended the checkpoint index on this change, in the order
    // written, so a client can replay it from this list alone: frames from
    // before the node had any change on its first, then a checkpoint of
    // it, then the frames that name it, each as the partition keeps it,
    // its first word saying what it is.
    let frames = |head: Hash| {
        chain
            .frames
            .iter()
            .filter(move |f| f.kind != Kind::Checkpointed && f.head == head)
            .map(|f| (config::field!(CHANGE_RECORD, "frame"), f.text()))
    };
    if change.number == 1 {
        lines.extend(frames(Hash([0; 32])));
    }
    if let Some(value) = chain.checkpointed.get(hash) {
        lines.push((
            config::field!(CHANGE_RECORD, "checkpointed"),
            Hash(*value).to_string(),
        ));
        lines.push((
            config::field!(CHANGE_RECORD, "frame"),
            format!("{CHECKPOINTED}{hash} {}", Hash(*value)),
        ));
    }
    lines.extend(frames(*hash));
    lines.push((
        config::field!(CHANGE_RECORD, "tree"),
        change.tree.to_string(),
    ));
    lines.push((
        config::field!(CHANGE_RECORD, "time"),
        change.time.to_string(),
    ));
    lines.push((
        config::field!(CHANGE_RECORD, "requester"),
        change.requester.to_string(),
    ));
    if let Some(intent) = &change.intent {
        lines.push((config::field!(CHANGE_RECORD, "intent"), intent.to_string()));
    }
    if let Some(signer) = &change.signer {
        lines.push((config::field!(CHANGE_RECORD, "signer"), signer.to_string()));
    }
    for verdict in &change.verdicts {
        lines.push((
            config::field!(CHANGE_RECORD, "verdict"),
            verdict.to_string(),
        ));
    }
    if let Some(based_on) = &change.based_on {
        lines.push((
            config::field!(CHANGE_RECORD, "based-on"),
            based_on.to_string(),
        ));
    }
    if let Some(memory) = change.memory {
        lines.push((config::field!(CHANGE_RECORD, "memory"), memory.to_string()));
    }
    if let Some(observed) = change.observed {
        lines.push((
            config::field!(CHANGE_RECORD, "observed"),
            observed.to_string(),
        ));
    }
    for difference in history.differences(hash) {
        let what = match (&difference.before, &difference.after) {
            (None, _) => config::field!(CHANGE_RECORD, "added"),
            (_, None) => config::field!(CHANGE_RECORD, "removed"),
            _ => config::field!(CHANGE_RECORD, "changed"),
        };
        lines.push((what, difference.address.to_string()));
    }
    let spec = CHANGE_RECORD.write(&lines, "kernel");
    let key = Key::of(CHANGE, &change.number.to_string());
    match store.get(&key)? {
        Some(row) => {
            store.update(&key, row.version, spec)?;
        }
        None => {
            store.create(key, spec)?;
        }
    }
    Ok(())
}

/// Writes `spec` at `key` unless it's there already: objects never change.
fn put(store: &mut Client, key: Key, spec: store::Written) -> Result<(), store::client::Error> {
    if store.get(&key)?.is_none() {
        store.create(key, spec)?;
    }
    Ok(())
}

/// History policy comes from a persisted type's own checked description.
/// Retention orders eviction under pressure. Entries keep the text the
/// normal watch delivered, including any redactions.
#[derive(Clone, Debug, Default)]
struct Policy {
    entry: bool,
    retention: Option<u8>,
    first: Vec<(String, String)>,
    samples: BTreeSet<String>,
}

impl Policy {
    fn read(schema: &str) -> Option<Self> {
        let read = store::Read::of(schema.as_bytes());
        if read.get("persist") != Some("yes") || read.get("class") != Some("state") {
            return None;
        }
        let first = match read.value("fields") {
            Some(config::yaml::Value::List(fields)) => fields
                .iter()
                .filter_map(|field| {
                    Some((
                        field.get("name")?.as_str()?.to_owned(),
                        field.get("discard-first")?.as_str()?.to_owned(),
                    ))
                })
                .collect(),
            _ => Vec::new(),
        };
        Some(Self {
            entry: matches!(read.get("history"), Some("entry" | "proposal")),
            retention: read.get("retention").and_then(|s| s.parse().ok()),
            first,
            samples: store::described::samples(&store::Read::declaration(schema.as_bytes())?),
        })
    }

    fn order(&self, spec: &str) -> (u8, bool, u64) {
        let fields = store::Read::of(spec.as_bytes());
        let first = self
            .first
            .iter()
            .any(|(name, value)| fields.get(name) == Some(value.as_str()));
        let time = fields
            .get("time")
            .and_then(|text| text.parse().ok())
            .unwrap_or_default();
        (self.retention.unwrap_or(3), !first, time)
    }
}

type Order = BTreeMap<String, (u8, bool, u64)>;

/// The persisted records as they stand, by address, and since they were
/// last recorded, whether a compared field changed or only a sample.
#[derive(Default)]
struct Persisted {
    order: Order,
    records: BTreeMap<String, String>,
    changed: bool,
    sampled: bool,
}

impl Persisted {
    /// Check the complete live claim, but checkpoint only the contract
    /// a later reader will need. Replaying the same claim is idempotent.
    fn describe(&mut self, address: String, schema: &str) -> bool {
        let durable = store::Store::retained_declaration(schema);
        if let Some(previous) = self.records.get(&address) {
            if previous == &*durable {
                return true;
            }
            if !store::Store::preserves_declaration(previous.as_bytes(), schema.as_bytes())
                && self.records.keys().any(|key| {
                    key_of(key).and_then(|key| declaration(&key)).as_ref() == Some(&address)
                })
            {
                eprintln!("config: {address} changed while history still holds its records");
                return false;
            }
        }
        self.records.insert(address, durable.into_owned());
        self.changed = true;
        true
    }

    /// Keep the latest value even when only sample fields have moved.
    fn hold(&mut self, address: String, spec: String, samples: &BTreeSet<String>) {
        match moved(
            self.records.get(&address).map(String::as_str),
            &spec,
            samples,
        ) {
            Moved::Nothing => return,
            Moved::Samples => self.sampled = true,
            Moved::Change => self.changed = true,
        }
        self.records.insert(address, spec);
    }

    /// Takes `address` out, a fact that changed when it was held.
    fn remove(&mut self, address: &str) {
        self.order.remove(address);
        if self.records.remove(address).is_some() {
            self.changed = true;
        }
    }

    // Only an admitted declaration can make absence meaningful. A
    // collection still waiting for its writer has no public rows yet.
    fn authoritative(
        &self,
        classes: &BTreeMap<String, (String, Policy)>,
        asked: &mut BTreeSet<String>,
    ) {
        asked.retain(|address| {
            key_of(address)
                .and_then(|key| declaration(&key))
                .is_some_and(|schema| {
                    classes.get(&schema).is_some_and(|(text, _)| {
                        self.records.get(&schema).is_none_or(|old| {
                            store::Store::preserves_declaration(old.as_bytes(), text.as_bytes())
                        })
                    })
                })
        });
    }

    /// A restored collection is private to the store until its writer
    /// claims it and asks for persistence. Only a live persistence
    /// declaration makes a missing row evidence of deletion.
    fn reconcile(
        &mut self,
        records: Vec<store::Record>,
        mut asked: BTreeSet<String>,
    ) -> Result<(), String> {
        let mut classes = BTreeMap::new();
        policies(&mut classes, &records);
        self.authoritative(&classes, &mut asked);
        let mut listed = Vec::new();
        for record in records {
            let Some(schema) = declaration(&record.key) else {
                continue;
            };
            let Some((text, policy)) = classes.get(&schema) else {
                continue;
            };
            if !self.describe(schema.clone(), text) {
                return Err(format!("history: incompatible final declaration {schema}"));
            }
            if retention(&record, &classes) != protocol::recovery::Retention::Keep {
                continue;
            }
            listed.push((
                record.key.to_string(),
                String::from_utf8_lossy(&record.spec).into_owned(),
                Some(policy.clone()),
            ));
        }
        self.refresh(listed, &asked);
        Ok(())
    }

    /// Holds the persisted records as `listed` says them: each held as
    /// [`Persisted::hold`] does, with its type's policy where the type's
    /// schema is published (put back at boot, a record has none until its
    /// writer claims its type), and each of `asked`, those held when the
    /// listing began, that isn't listed taken out. One the watch held since
    /// stays.
    fn refresh(&mut self, listed: Vec<(String, String, Option<Policy>)>, asked: &BTreeSet<String>) {
        let present: BTreeSet<String> =
            listed.iter().map(|(address, ..)| address.clone()).collect();
        for (address, spec, policy) in listed {
            let samples = match policy {
                Some(policy) => {
                    self.order.insert(address.clone(), policy.order(&spec));
                    policy.samples
                }
                None => BTreeSet::new(),
            };
            self.hold(address, spec, &samples);
        }
        let gone: Vec<String> = self
            .records
            .keys()
            .filter(|address| asked.contains(*address) && !present.contains(*address))
            .cloned()
            .collect();
        for address in gone {
            self.remove(&address);
        }
    }

    /// A normal checkpoint needs a change. Shutdown also flushes samples.
    fn due(&self, down: bool) -> bool {
        self.changed || (down && self.sampled)
    }
}

/// What moved in a persisted record.
#[derive(Debug, PartialEq, Eq)]
enum Moved {
    Nothing,
    /// Only fields whose comparison policy is sample.
    Samples,
    /// A compared field that changed, came or
    /// went, the record itself new, or a spec that isn't a map.
    Change,
}

/// Compare the record without its sample-only fields.
fn moved(old: Option<&str>, new: &str, samples: &BTreeSet<String>) -> Moved {
    let Some(old) = old else {
        return Moved::Change;
    };
    if old == new {
        return Moved::Nothing;
    }
    // Each spec is one YAML map.
    let compared = |spec: &str| -> Option<Vec<(String, config::yaml::Value)>> {
        let (_, value) = config::yaml::parse(spec).ok()?.into_iter().next()?;
        let config::yaml::Value::Map(fields) = value else {
            return None;
        };
        Some(
            fields
                .into_iter()
                .filter(|(name, _)| !samples.contains(name))
                .collect(),
        )
    };
    match (samples.is_empty(), compared(old), compared(new)) {
        (false, Some(old), Some(new)) if old == new => Moved::Samples,
        _ => Moved::Change,
    }
}

/// Keeps `persisted` as the store's persisted records stand: those of each
/// type whose published class says `persist: yes`, by address, noting on
/// each update whether a compared field moved or only a sample.
fn watch_persisted(
    persisted: &std::sync::Mutex<Persisted>,
    entries: &std::sync::mpsc::Sender<(String, String)>,
) {
    loop {
        let Ok(mut watch) = Client::connect(SOCKET).and_then(Client::watch_all) else {
            std::thread::sleep(std::time::Duration::from_secs(1));
            continue;
        };
        let mut classes = BTreeMap::new();
        while let Ok(event) = watch.next_event() {
            let mut held = persisted.lock().unwrap_or_else(|p| p.into_inner());
            if !capture(&mut held, &mut classes, event, entries) {
                return;
            }
        }
    }
}

// Pending cleanup keeps a report visible for a while. The next boot
// must never mistake that visibility for an invitation to restore it.
fn retention(
    record: &store::Record,
    classes: &BTreeMap<String, (String, Policy)>,
) -> protocol::recovery::Retention {
    let persistent = declaration(&record.key).is_some_and(|key| classes.contains_key(&key));
    protocol::recovery::Retention::of(persistent, record.phase == store::Phase::Deleting)
}

fn capture(
    held: &mut Persisted,
    classes: &mut BTreeMap<String, (String, Policy)>,
    event: Event,
    entries: &std::sync::mpsc::Sender<(String, String)>,
) -> bool {
    let snapshot = matches!(event, Event::Snapshot(_));
    let (records, gone) = match event {
        Event::Snapshot(records) => {
            classes.clear();
            (records, Vec::new())
        }
        Event::Created(record) | Event::Updated(record) => (vec![record], Vec::new()),
        Event::Deleted(record) => (Vec::new(), vec![record]),
        _ => return true,
    };
    policies(classes, &records);
    if snapshot {
        // A disconnect can hide a removal. A complete snapshot lets us
        // reconcile the gap, but only for the collections it speaks for.
        let mut missing = held.records.keys().cloned().collect();
        held.authoritative(classes, &mut missing);
        for row in &records {
            missing.remove(&row.key.to_string());
        }
        for address in missing {
            held.remove(&address);
        }
    }
    for record in records {
        let Some(schema) = declaration(&record.key) else {
            // A stricter declaration on re-claim changes how history
            // protects existing rows even if none is rewritten.
            let address = record.key.to_string();
            if let Some((text, _)) = classes.get(&address)
                && held.records.contains_key(&address)
            {
                held.describe(address, text);
            }
            continue;
        };
        if let Some((text, policy)) = classes.get(&schema) {
            if !held.describe(schema, text) {
                continue;
            }
            let address = record.key.to_string();
            if retention(&record, classes) == protocol::recovery::Retention::Forget {
                held.remove(&address);
                continue;
            }
            let spec = String::from_utf8_lossy(&record.spec).into_owned();
            held.order.insert(address.clone(), policy.order(&spec));
            if policy.entry {
                let source = record.key.to_string();
                if entries.send((source, spec.clone())).is_err() {
                    return false;
                }
            }
            held.hold(address, spec, &policy.samples);
        }
    }
    for record in gone {
        let address = record.key.to_string();
        if record.key.r#type.ends_with(".schema") {
            classes.remove(&address);
        } else if let Some(schema) = declaration(&record.key)
            && let Some((text, _)) = classes.get(&schema)
            && held.describe(schema, text)
        {
            // A deletion under a refused declaration cannot withdraw a
            // retained row any more than a write can replace it.
            held.remove(&address);
        }
    }
    true
}

/// Resolve every declaration in the same snapshot as its records.
/// In key order the declaration may follow the data.
fn policies(classes: &mut BTreeMap<String, (String, Policy)>, records: &[store::Record]) {
    for record in records {
        if let Some(ty) = record.key.r#type.strip_suffix(".schema")
            && record.key.id == config::ONLY
            && store::names::is_type(ty)
            && store::names::namespace(ty) == record.key.namespace()
        {
            let key = record.key.to_string();
            classes.remove(&key);
            if let Ok(spec) = std::str::from_utf8(&record.spec)
                && let Some(policy) = Policy::read(spec)
            {
                classes.insert(key, (spec.to_owned(), policy));
            }
        }
    }
}

/// While a collection has records in a snapshot, its schema is another
/// object under the same history root. It is never a live store claim.
fn declaration(key: &Key) -> Option<String> {
    (store::names::is_type(&key.r#type) && store::names::namespace(&key.r#type) == key.namespace())
        .then(|| format!("{}.schema", key.r#type))
}

type Snapshot = BTreeMap<String, String>;

/// Recovery needs both the answer and its original declaration.
fn pending<'a, T: AsRef<str> + std::borrow::Borrow<str> + Ord>(
    records: &'a BTreeMap<T, T>,
    boot: &'a str,
) -> impl Iterator<Item = (&'a str, Handoff)> {
    records.iter().filter_map(move |(address, spec)| {
        let key = key_of(address.as_ref())?;
        let handoff = Handoff::pending(&key, spec.as_ref().as_bytes(), boot)?;
        records
            .contains_key(declaration(&key)?.as_str())
            .then_some((address.as_ref(), handoff))
    })
}

/// Missing evidence on both sides must never count as a match.
fn confirmed(chain: &Chain, hash: Hash, read_back: Option<[u8; 32]>) -> bool {
    !chain.aside.contains(&hash)
        && read_back.is_some_and(|value| chain.checkpointed.get(&hash) == Some(&value))
}

fn protections(records: &Snapshot) -> BTreeMap<String, BTreeSet<String>> {
    records
        .iter()
        .filter_map(|(address, schema)| {
            let key = key_of(address)?;
            key.r#type
                .ends_with(".schema")
                .then(|| (address.clone(), store::sensitive::names(schema)))
        })
        .collect()
}

fn unsalted(mut records: Snapshot) -> Snapshot {
    let fields = protections(&records);
    for (address, spec) in &mut records {
        let Some(name) = key_of(address).and_then(|key| declaration(&key)) else {
            continue;
        };
        *spec = match fields.get(&name) {
            Some(names) => store::sensitive::unsalt(spec, names),
            None => store::sensitive::unsalt_any(spec),
        };
    }
    records
}

fn salted(mut records: Snapshot, history: &History, store: &mut Client) -> Snapshot {
    let previous: BTreeMap<_, _> = history
        .head()
        .iter()
        .flat_map(|head| history.saved_entries(head))
        .collect();
    let fields = protections(&records);
    for (address, spec) in &mut records {
        let Some(key) = key_of(address) else { continue };
        let Some(name) = declaration(&key) else {
            continue;
        };
        let legacy;
        let names = match fields.get(&name) {
            Some(names) => names,
            None => {
                legacy = sensitive_of(store, key.namespace(), &key.r#type);
                &legacy
            }
        };
        if !names.is_empty() {
            *spec = store::sensitive::salt(spec, names, previous.get(address.as_str()).copied());
        }
    }
    records
}

/// Drop whole records in the order their schemas declare. Within a
/// priority, discard marked values first and then the oldest records.
fn forget(
    mut records: BTreeMap<String, String>,
    budget: usize,
    order: &Order,
) -> BTreeMap<String, String> {
    // Charge once per shared schema. Never discard the schema ahead
    // of a row that needs it, even when that would meet the budget.
    let mut counts = BTreeMap::new();
    for name in records
        .keys()
        .filter_map(|a| key_of(a).and_then(|k| declaration(&k)))
    {
        *counts.entry(name).or_insert(0usize) += 1;
    }
    let metadata = |a: &str| key_of(a).is_some_and(|k| k.r#type.ends_with(".schema"));
    records.retain(|address, _| !metadata(address) || counts.contains_key(address));
    let mut used: usize = records.iter().map(|(a, s)| a.len() + s.len()).sum();
    if used > budget {
        let mut ranked: Vec<_> = records
            .keys()
            .filter(|a| !metadata(a))
            .map(|address| {
                (
                    order.get(address).copied().unwrap_or((3, true, 0)),
                    address.clone(),
                )
            })
            .collect();
        ranked.sort();
        for (_, address) in ranked {
            if used <= budget {
                break;
            }
            if let Some(spec) = records.remove(&address) {
                used -= address.len() + spec.len();
                if let Some(name) = key_of(&address).and_then(|k| declaration(&k))
                    && let Some(count) = counts.get_mut(&name)
                {
                    *count -= 1;
                    if *count == 0
                        && let Some(schema) = records.remove(&name)
                    {
                        used -= name.len() + schema.len();
                    }
                }
            }
        }
    }
    records
}

/// The sensitive fields `namespace`'s `type` has, as its published schema
/// says.
fn sensitive_of(
    store: &mut Client,
    namespace: &str,
    r#type: &str,
) -> std::collections::BTreeSet<String> {
    let schema = Key::new(namespace, &format!("{type}.schema"), "default");
    store
        .get(&schema)
        .ok()
        .flatten()
        .map(|record| store::sensitive::names(&String::from_utf8_lossy(&record.spec)))
        .unwrap_or_default()
}

/// A record's key from its address, `<type>[/<id>]`.
fn key_of(address: &str) -> Option<Key> {
    store::links::key(address)
}

enum Readiness {
    /// A watch saw a status, or found the condition absent or cleared.
    Report(Option<bool>),
    /// The watch ended. We cannot tell what happened during the gap.
    Interrupted,
}

/// Report readiness on each new watch and as it changes. Tell the
/// history when observation stops, before attempting to reconnect.
fn watch_ready(readies: &std::sync::mpsc::Sender<Readiness>, downs: &std::sync::mpsc::Sender<()>) {
    loop {
        let Ok(mut watch) = Client::connect(SOCKET).and_then(Client::watch_all) else {
            std::thread::sleep(std::time::Duration::from_secs(1));
            continue;
        };
        // Wait for the reports that belong to this snapshot. A second
        // read could see a recovery before this watch delivers an earlier failure.
        let mut opening = true;
        let mut standing = None;
        while let Ok(event) = watch.next_event() {
            // A shutdown always stops marking, even if the source could
            // never establish the completeness of its opening.
            if let Event::Created(record) | Event::Updated(record) = &event
                && matches!(
                    store::Read::of(&record.spec).get("phase"),
                    Some("rebooting" | "shutting-down")
                )
            {
                let _ = downs.send(());
                continue;
            }
            match event {
                Event::Condition(c) if c.namespace == "node" && c.name == "ready" => {
                    standing = Some(c.status);
                }
                Event::Cleared(c) if c.namespace == "node" && c.name == "ready" => {
                    standing = None;
                }
                _ if !opening => continue,
                _ => {}
            }
            if !watch.opening_complete() {
                continue;
            }
            opening = false;
            if readies.send(Readiness::Report(standing)).is_err() {
                return;
            }
        }
        if readies.send(Readiness::Interrupted).is_err() {
            return;
        }
    }
}

/// When the node is marked good: once `node/ready` has held for
/// [`SETTLED`] on one tree, once per uninterrupted spell on that tree,
/// and never during shutdown.
#[derive(Default)]
struct Marking {
    /// Since when it has held, or nothing while it doesn't.
    since: Option<std::time::Instant>,
    /// Whether this spell was marked.
    marked: bool,
}

impl Marking {
    /// Time without a watch cannot count toward a mark. A mark already
    /// written still counts until a report ends that ready spell.
    fn interrupted(&mut self) {
        self.since = None;
    }

    /// `node/ready` as a watch says it, `None` once it's cleared or a new
    /// watch doesn't find it: holding keeps the wait and the mark as they
    /// were, and starts the wait if there was none; anything else ends the
    /// spell.
    fn ready(&mut self, said: Option<bool>, now: std::time::Instant) {
        match said {
            Some(true) => {
                self.since.get_or_insert(now);
            }
            _ => *self = Self::default(),
        }
    }

    /// A new configuration tree invalidates the previous observation.
    /// A change during a watch gap cannot start a ready spell.
    fn changed(&mut self, now: std::time::Instant) {
        self.marked = false;
        if self.since.is_some() {
            self.since = Some(now);
        }
    }

    /// Whether to mark the node good at `now`: the spell has held for
    /// [`SETTLED`], isn't marked yet, and the node isn't `stopping`.
    fn due(&self, now: std::time::Instant, stopping: bool) -> bool {
        !self.marked
            && !stopping
            && self
                .since
                .is_some_and(|since| now.duration_since(since) >= SETTLED)
    }

    /// This spell's mark is written.
    fn marked(&mut self) {
        self.marked = true;
    }
}

/// What a mark keeps: each record of a type whose class is state, as
/// the store publishes it, but those claimed unmarked (`mark: no`), after
/// a line `--- <type>[/<id>]`, its spec.
fn observed() -> Result<String, store::client::Error> {
    Ok(marked(&Client::connect(SOCKET)?.marked_snapshot()?))
}

/// [`observed`], of `records`, a snapshot of visible observations.
fn marked(records: &[store::Record]) -> String {
    let mut text = String::new();
    for record in store::telemetry::select(records, |o| o.marked) {
        let key = &record.key;
        text.push_str(&format!(
            "--- {key}\n{}\n",
            String::from_utf8_lossy(&record.spec).trim_end()
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use store::{Key, Record};

    use super::{Marking, SETTLED};

    #[test]
    fn published_changes_link_named_and_unnamed_settings_to_their_record_ids() {
        use super::CHANGE_RECORD;
        use store::{described, links};
        let schema = super::change_schema();
        described::check(&schema, described::Kind::State).unwrap();
        let shape = described::shape(&schema).unwrap();
        let documents = [
            (
                "network.Hostname.v1.configuration",
                "network.Hostname.v1.configuration",
                config::ONLY,
            ),
            (
                "network.Route.v1.configuration/lab",
                "network.Route.v1.configuration",
                "lab",
            ),
        ];
        for (value, ty, id) in documents {
            let record = CHANGE_RECORD.write(
                &[(config::field!(CHANGE_RECORD, "changed"), value.to_owned())],
                "kernel",
            );
            let values = store::Read::of(&record.to_bytes()).values;
            assert_eq!(
                links::links(&shape, &values),
                vec![(
                    "changed".into(),
                    links::Address::Record {
                        key: Key::new("network", ty, id),
                        field: None
                    }
                )]
            );
        }
        assert!(
            links::address(&links::Mark::Record, "network.Hostname.v1.configuration").is_some()
        );
        assert!(
            links::address(&links::Mark::Document, "network.Route.v1.configuration/").is_none()
        );
    }

    fn at(start: Instant, seconds: u64) -> Instant {
        start + Duration::from_secs(seconds)
    }

    #[test]
    fn a_cleared_ready_ends_the_spell() {
        let start = Instant::now();
        let mut marking = Marking::default();
        marking.ready(Some(true), start);
        marking.ready(None, at(start, 30));
        marking.ready(Some(true), at(start, 31));
        assert!(!marking.due(at(start, 60), false));
        assert!(marking.due(at(start, 91), false));
        marking.marked();
    }

    #[test]
    fn an_interrupted_watch_restarts_the_wait_without_repeating_a_mark() {
        let start = Instant::now();
        let mut marking = Marking::default();
        marking.ready(Some(true), start);
        marking.interrupted();
        let reconnected = at(start, 90);
        assert!(!marking.due(reconnected, false));

        marking.ready(Some(true), reconnected);
        assert!(!marking.due(reconnected + SETTLED - Duration::from_millis(1), false));
        assert!(marking.due(reconnected + SETTLED, false));
        marking.marked();

        marking.interrupted();
        marking.ready(Some(true), at(start, 180));
        assert!(!marking.due(at(start, 180) + SETTLED, false));

        // An explicit absence still ends the marked spell.
        marking.interrupted();
        marking.ready(None, at(start, 250));
        marking.ready(Some(true), at(start, 251));
        assert!(marking.due(at(start, 251) + SETTLED, false));
    }

    #[test]
    fn a_new_watch_reads_ready_as_it_stands() {
        let start = Instant::now();
        // Holding still: the wait goes on from where it was.
        let mut marking = Marking::default();
        marking.ready(Some(true), start);
        marking.ready(Some(true), at(start, 30));
        assert!(marking.due(at(start, 60), false));
        marking.marked();
        // Marked, and holding still on the new watch: no second mark.
        marking.ready(Some(true), at(start, 70));
        assert!(!marking.due(at(start, 200), false));
        // Not there on the new watch: the spell ends.
        let mut marking = Marking::default();
        marking.ready(Some(true), start);
        marking.ready(None, at(start, 30));
        assert!(!marking.due(at(start, 60), false));
        // A first watch that finds it holding starts the wait.
        let mut marking = Marking::default();
        marking.ready(Some(true), at(start, 5));
        assert!(marking.due(at(start, 65), false));
        marking.marked();
    }

    #[test]
    fn no_mark_once_the_node_is_going_down() {
        let start = Instant::now();
        let mut marking = Marking::default();
        marking.ready(Some(true), start);
        assert!(!marking.due(at(start, 60), true));
        assert!(!marking.due(at(start, 61), true));
    }

    #[test]
    fn a_config_change_during_the_wait_starts_it_again() {
        let start = Instant::now();
        let mut marking = Marking::default();
        marking.ready(Some(true), start);
        marking.changed(at(start, 59));
        assert!(!marking.due(at(start, 60), false));
        assert!(!marking.due(at(start, 59) + SETTLED - Duration::from_millis(1), false));
        assert!(marking.due(at(start, 59) + SETTLED, false));
        marking.marked();
        assert!(!marking.due(at(start, 300), false));
    }

    #[test]
    fn a_mark_is_marked_only_once_written() {
        // A mark whose write failed is due again on the next pass, and the
        // state outlives a start again of the history, as a new watch.
        let start = Instant::now();
        let mut marking = Marking::default();
        marking.ready(Some(true), start);
        assert!(marking.due(at(start, 60), false));
        assert!(marking.due(at(start, 61), false));
        marking.marked();
        // Started again: the new watch finds ready holding, and the spell
        // stays marked.
        marking.ready(Some(true), at(start, 62));
        assert!(!marking.due(at(start, 200), false));
    }

    #[test]
    fn a_healthy_change_needs_its_own_mark_exactly_once() {
        // Marks, record-only changes and intents have the same tree.
        // Only a different tree calls changed.
        let start = Instant::now();
        let mut marking = Marking::default();
        marking.ready(Some(true), start);
        assert!(marking.due(at(start, 60), false));
        marking.marked();
        assert!(!marking.due(at(start, 600), false));
        marking.changed(at(start, 601));
        assert!(!marking.due(at(start, 660), false));
        assert!(marking.due(at(start, 601) + SETTLED, false));
        marking.marked();
        assert!(!marking.due(at(start, 800), false));

        marking.interrupted();
        marking.changed(at(start, 801));
        assert!(!marking.due(at(start, 900), false));
        marking.ready(Some(true), at(start, 901));
        assert!(!marking.due(at(start, 902), false));
        assert!(marking.due(at(start, 901) + SETTLED, false));
        // And a change with no spell under way starts nothing.
        let mut marking = Marking::default();
        marking.changed(start);
        assert!(!marking.due(at(start, 120), false));
    }

    fn record(namespace: &str, r#type: &str, id: &str, spec: &str) -> Record {
        Record {
            key: Key::new(namespace, r#type, id),
            version: 1,
            spec: spec.as_bytes().to_vec(),
            phase: store::Phase::Active,
            finalizers: Vec::new(),
        }
    }

    #[test]
    fn a_mark_keeps_state_but_what_is_claimed_unmarked() {
        let snapshot = [
            record(
                "network",
                "network.Rule.v1.condition.schema",
                "default",
                "class: state\n",
            ),
            record(
                "network",
                "network.Rule.v1.condition",
                "reachable",
                "holds=true",
            ),
            record(
                "kernel",
                "kernel.Process.v1.state.schema",
                "default",
                "class: state\nmark: no\n",
            ),
            record("kernel", "kernel.Process.v1.state", "1", "command=init"),
            record(
                "network",
                "network.Link.v1.configuration.schema",
                "default",
                "class: intent\n",
            ),
            record(
                "network",
                "network.Link.v1.configuration",
                "eth0",
                "up: true",
            ),
        ];
        assert_eq!(
            super::marked(&snapshot),
            "--- network.Rule.v1.condition/reachable\nholds=true\n"
        );
    }
}

/// What the history's NV index held before and after each change kept,
/// from `anchor`, what it held before the oldest.
struct Chain {
    anchor: [u8; 32],
    latest: Option<Hash>,
    before: BTreeMap<Hash, [u8; 32]>,
    after: BTreeMap<Hash, [u8; 32]>,
    /// The changes set aside, which never extend the index.
    aside: std::collections::BTreeSet<Hash>,
    /// The changes that extended the checkpoint index, and its value after.
    checkpointed: BTreeMap<Hash, [u8; 32]>,
    /// Every frame that extended the checkpoint index, oldest first.
    frames: Vec<Frame>,
}

impl Chain {
    /// Adds `hash`, the newest change, after the last one added: one set
    /// aside leaves the index as it was.
    fn add(&mut self, hash: Hash) {
        let before = self
            .latest
            .and_then(|latest| self.after.get(&latest).copied())
            .unwrap_or(self.anchor);
        self.before.insert(hash, before);
        let after = if self.aside.contains(&hash) {
            before
        } else {
            protocol::history::extend(before, &hash)
        };
        self.after.insert(hash, after);
        self.latest = Some(hash);
    }

    /// The chain again from its anchor, after changes were set aside.
    fn rebuild(&mut self, hashes: &[Hash]) {
        self.latest = None;
        self.before.clear();
        self.after.clear();
        for hash in hashes {
            self.add(*hash);
        }
    }

    /// What the index held before `hash`.
    fn before_of(&self, hash: &Hash) -> [u8; 32] {
        self.before.get(hash).copied().unwrap_or(self.anchor)
    }

    /// For the oldest change kept, whose parent is gone or never was, what
    /// the index held before it.
    fn anchor_of(&self, history: &History, hash: &Hash) -> Option<[u8; 32]> {
        let change = history.change(hash)?;
        let oldest = change
            .parent
            .is_none_or(|parent| history.change(&parent).is_none());
        oldest.then(|| self.before_of(hash))
    }
}

/// How the history's anchoring went at boot.
struct Anchoring {
    clean: bool,
    proven: Option<Hash>,
    lost: usize,
    /// Whether the program only started again on this boot, whose start
    /// is written already.
    again: bool,
    /// The frame the boot found at the checkpoint index's value as it
    /// started, its change and that value: what `checkpoint=` says, before
    /// this boot writes its own start.
    found: Option<(Hash, [u8; 32])>,
}

impl Anchoring {
    /// `history.Anchor.v1.state`.
    fn spec(&self, history: &History, chain: &Chain) -> store::Written {
        let number = |hash: &Hash| history.change(hash).map_or(0, |change| change.number);
        let mut lines = vec![(
            config::field!(ANCHOR_RECORD, "shutdown"),
            if self.clean { "orderly" } else { "unclean" }.to_owned(),
        )];
        if let Some(proven) = &self.proven {
            lines.push((
                config::field!(ANCHOR_RECORD, "proven"),
                number(proven).to_string(),
            ));
        }
        if let Some((hash, value)) = self.found.or_else(|| {
            history
                .changes()
                .map(|(hash, _)| hash)
                .rev()
                .find_map(|hash| Some((hash, *chain.checkpointed.get(&hash)?)))
        }) {
            lines.push((
                config::field!(ANCHOR_RECORD, "checkpoint"),
                number(&hash).to_string(),
            ));
            lines.push((
                config::field!(ANCHOR_RECORD, "checkpoint-index"),
                Hash(value).to_string(),
            ));
        }
        lines.push((config::field!(ANCHOR_RECORD, "lost"), self.lost.to_string()));
        lines.push((
            config::field!(ANCHOR_RECORD, "set-aside"),
            chain.aside.len().to_string(),
        ));
        ANCHOR_RECORD.write(&lines, "kernel")
    }
}

/// The proven point: the newest change the orderly index or the
/// checkpoint index vouches for. Every change after it, after an unclean
/// shutdown, is set aside, its `aside` frame kept, and the chain built
/// again without them; the changes the orderly index needs to catch up
/// with what's proven, returned to extend it with.
fn prove(
    chain: &mut Chain,
    region: &mut Region,
    history: &History,
    hashes: &[Hash],
    orderly: Option<[u8; 32]>,
    checkpoint: Option<[u8; 32]>,
    boot: &str,
) -> Result<Anchoring, Box<dyn std::error::Error>> {
    let newest = hashes
        .iter()
        .rev()
        .find(|hash| !chain.aside.contains(hash))
        .copied();
    let ended = ended(&chain.frames, checkpoint, newest, boot);
    let found = found(&chain.frames, checkpoint);
    // Only the checkpoint index carries proof across a reboot: the newest
    // change it vouches for, as a count of changes from the oldest. With
    // none ever made, as on a new node, there's nothing to prove against.
    let proven = match checkpoint {
        None if hashes.is_empty() => 0,
        None => return Err("the retained history has no TPM checkpoint".into()),
        Some(value) => match hashes
            .iter()
            .rposition(|hash| chain.checkpointed.get(hash) == Some(&value))
            .map(|at| at + 1)
            .or_else(|| vouched(&chain.frames, hashes, value))
        {
            Some(at) => at,
            None => {
                // Never advance the checkpoint over an unknown base or
                // offer a candidate an unverified tree for restoration.
                return Err("the TPM checkpoint does not match the retained history".into());
            }
        },
    };
    // The orderly index can survive a power cut. Only this boot's own
    // start, vouched for by the checkpoint, says we started again on
    // the same boot and may count extensions past the checkpoint.
    let vouched = match ended {
        Ended::Same(_) => orderly_proven(chain, hashes, orderly).unwrap_or(0),
        _ => 0,
    };
    let again = vouched > proven;
    if again {
        println!(
            "config: the history started again, the TPM's orderly index vouching for {} changes past the last checkpoint, as on the same boot",
            vouched - proven
        );
    }
    let proven = proven.max(vouched);
    // How the boot before ended: in order only where the TPM's checkpoint
    // index holds that boot's `down`, on its newest change; on a first
    // boot, as before, every change proven.
    let clean = match ended {
        Ended::First => proven == hashes.len(),
        Ended::Orderly => true,
        Ended::Same(orderly) => orderly,
        Ended::Unclean => false,
    };
    let unproven: Vec<Hash> = hashes[proven..]
        .iter()
        .filter(|hash| !chain.aside.contains(*hash))
        .copied()
        .collect();
    if !unproven.is_empty() {
        if again {
            println!(
                "config: {} changes the orderly index doesn't vouch for are set aside, not trusted until verified",
                unproven.len()
            );
        } else {
            println!(
                "config: the node went down without its last checkpoint, an unclean shutdown; {} changes after the proven point are set aside, not trusted until verified",
                unproven.len()
            );
        }
        let head = history.head();
        let anchor = head.map_or(chain.anchor, |head| chain.before_of(&head));
        let frames: Vec<Vec<u8>> = unproven
            .iter()
            .map(|hash| format!("{ASIDE}{hash}").into_bytes())
            .collect();
        region.keep(history, head, anchor, &frames)?;
        chain.aside.extend(unproven.iter().copied());
        chain.rebuild(hashes);
    }
    Ok(Anchoring {
        clean,
        proven: proven.checked_sub(1).map(|at| hashes[at]),
        lost: hashes.len() - proven,
        again: matches!(ended, Ended::Same(_)),
        found,
    })
}

/// A crash after syncing the first boot frame can leave it just ahead
/// of the TPM. Only those empty, uncommitted starts may retry.
fn empty_at_start(objects: usize, frames: &[Frame], checkpoint: Option<[u8; 32]>) -> bool {
    objects == frames.len()
        && frames.iter().all(|frame| {
            matches!(frame.kind, Kind::Booted { .. })
                && frame.head == Hash([0; 32])
                && frame.before == Some(checkpoint.unwrap_or_default())
                && frame.holds()
        })
}

fn accepts_installation(
    empty: bool,
    installation: Option<[u8; 32]>,
    checkpoint: Option<[u8; 32]>,
) -> bool {
    empty && installation.is_some() && installation == checkpoint
}

/// How many of `hashes`, from the oldest, the orderly index's value
/// `orderly` vouches for: up to the newest change not set aside after
/// which the chain, from zeros as the index is rebuilt each time the
/// history starts, holds that value; none if it holds none of them.
fn orderly_proven(chain: &Chain, hashes: &[Hash], orderly: Option<[u8; 32]>) -> Option<usize> {
    let value = orderly?;
    hashes
        .iter()
        .rposition(|hash| !chain.aside.contains(hash) && chain.after.get(hash) == Some(&value))
        .map(|at| at + 1)
}

/// A frame that extended the TPM's checkpoint index: a checkpoint of a
/// change, a boot's orderly end, or a boot's start with how the boot
/// before it ended. Each extends the index with its digest, so the TPM's
/// value names the newest that took; `down` and `boot` keep the value
/// before, so each can be checked to have made the value after.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Frame {
    kind: Kind,
    /// The newest change not set aside when it was written, all zeros for
    /// none: what it vouches for.
    head: Hash,
    before: Option<[u8; 32]>,
    after: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    Checkpointed,
    /// The boot `boot` ended in order: the last thing it recorded.
    Down {
        boot: String,
    },
    /// The boot `boot` started, after a boot that ended in order or not.
    Booted {
        boot: String,
        orderly: bool,
    },
}

impl Frame {
    /// What it extends the index with: a checkpoint, its change; the
    /// others, the SHA-256 of what they say.
    fn digest(&self) -> Hash {
        match &self.kind {
            Kind::Checkpointed => self.head,
            Kind::Down { boot } => protocol::history::frame(&self.head, boot, None),
            Kind::Booted { boot, orderly } => {
                protocol::history::frame(&self.head, boot, Some(*orderly))
            }
        }
    }

    /// Whether it made the value after it from the value before, where it
    /// keeps that.
    fn holds(&self) -> bool {
        self.before
            .is_none_or(|before| protocol::history::extend(before, &self.digest()) == self.after)
    }

    /// The frame as the partition keeps it.
    fn text(&self) -> String {
        let before = Hash(self.before.unwrap_or([0; 32]));
        match &self.kind {
            Kind::Checkpointed => format!("{CHECKPOINTED}{} {}", self.head, Hash(self.after)),
            Kind::Down { boot } => format!(
                "{DOWN}{} {} {before} {}",
                self.head,
                word(boot),
                Hash(self.after)
            ),
            Kind::Booted { boot, orderly } => format!(
                "{BOOTED}{} {} {} {before} {}",
                self.head,
                word(boot),
                if *orderly { "orderly" } else { "unclean" },
                Hash(self.after)
            ),
        }
    }

    /// A `down` or `boot` frame from its text.
    fn parse(text: &str) -> Option<Frame> {
        let (kind, rest) = if let Some(rest) = text.strip_prefix(DOWN) {
            (DOWN, rest)
        } else {
            (BOOTED, text.strip_prefix(BOOTED)?)
        };
        let fields: Vec<&str> = rest.split(' ').collect();
        let hash = |text: &str| unhex32(text).map(Hash);
        let boot = |text: &str| {
            if text == "-" {
                String::new()
            } else {
                text.to_owned()
            }
        };
        match (kind, fields.as_slice()) {
            (DOWN, [head, by, before, after]) => Some(Frame {
                kind: Kind::Down { boot: boot(by) },
                head: hash(head)?,
                before: Some(hash(before)?.0),
                after: hash(after)?.0,
            }),
            (BOOTED, [head, by, ended, before, after]) => Some(Frame {
                kind: Kind::Booted {
                    boot: boot(by),
                    orderly: match *ended {
                        "orderly" => true,
                        "unclean" => false,
                        _ => return None,
                    },
                },
                head: hash(head)?,
                before: Some(hash(before)?.0),
                after: hash(after)?.0,
            }),
            _ => None,
        }
    }
}

/// A boot ID as a frame writes it: `-` for none.
fn word(boot: &str) -> &str {
    if boot.is_empty() { "-" } else { boot }
}

/// How the boot before this one ended, as the checkpoint index says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ended {
    /// The index was never extended: no boot before.
    First,
    Orderly,
    Unclean,
    /// The program only started again on this boot, which started after a
    /// boot that ended in order or not.
    Same(bool),
}

/// How the boot before `boot` ended, from `frames` and the TPM's checkpoint
/// index, `checkpoint`, with `newest` the newest change kept: in order
/// only where the index holds that boot's `down`, on the newest change;
/// this boot's own start, reached back through the checkpoints since,
/// where the program only started again. Anything else, unclean.
fn ended(
    frames: &[Frame],
    checkpoint: Option<[u8; 32]>,
    newest: Option<Hash>,
    boot: &str,
) -> Ended {
    let Some(value) = checkpoint else {
        return Ended::First;
    };
    let Some(mut at) = frames.iter().rposition(|f| f.after == value && f.holds()) else {
        return Ended::Unclean;
    };
    loop {
        let frame = &frames[at];
        match &frame.kind {
            Kind::Down { boot: by } if by != boot => {
                return if Some(frame.head) == newest
                    || (newest.is_none() && frame.head == Hash([0; 32]))
                {
                    Ended::Orderly
                } else {
                    Ended::Unclean
                };
            }
            Kind::Booted { boot: by, orderly } if by == boot && !boot.is_empty() => {
                return Ended::Same(*orderly);
            }
            Kind::Booted { .. } => return Ended::Unclean,
            // A checkpoint, or this boot's own end: back to its start.
            Kind::Checkpointed | Kind::Down { .. } => {}
        }
        let digest = frame.digest();
        let earlier = frames[..at].iter().rposition(|f| {
            f.holds()
                && match frame.before {
                    Some(before) => f.after == before,
                    None => protocol::history::extend(f.after, &digest) == frame.after,
                }
        });
        match earlier {
            Some(earlier) => at = earlier,
            None => return Ended::Unclean,
        }
    }
}

/// The frame at the checkpoint index's value `checkpoint`, of any kind:
/// its change and that value, as a boot finds it before writing its own.
fn found(frames: &[Frame], checkpoint: Option<[u8; 32]>) -> Option<(Hash, [u8; 32])> {
    let value = checkpoint?;
    let frame = frames
        .iter()
        .rev()
        .find(|f| f.after == value && f.holds())?;
    Some((frame.head, frame.after))
}

/// How many of `hashes`, from the oldest, a `down` or `boot` frame at the
/// checkpoint index's `value` vouches for: up to its head; none if none is
/// there.
fn vouched(frames: &[Frame], hashes: &[Hash], value: [u8; 32]) -> Option<usize> {
    let frame = frames
        .iter()
        .rev()
        .find(|f| f.kind != Kind::Checkpointed && f.after == value && f.holds())?;
    if frame.head == Hash([0; 32]) {
        return Some(0);
    }
    hashes
        .iter()
        .position(|h| *h == frame.head)
        .map(|at| at + 1)
}

/// Writes a frame of `kind` for the newest change not set aside, kept on
/// the partition first, then extends the checkpoint index with it, as a
/// checkpoint is: a crash between leaves the index behind its frame.
fn extend_frame(
    chain: &mut Chain,
    region: &mut Region,
    history: &History,
    trust: &mut Client,
    value: &mut [u8; 32],
    kind: Kind,
) -> Result<(), Box<dyn std::error::Error>> {
    let newest = history
        .changes()
        .map(|(hash, _)| hash)
        .rfind(|hash| !chain.aside.contains(hash))
        .unwrap_or(Hash([0; 32]));
    let mut frame = Frame {
        kind,
        head: newest,
        before: Some(*value),
        after: [0; 32],
    };
    frame.after = protocol::history::extend(*value, &frame.digest());
    let head = history.head();
    let anchor = head.map_or(chain.anchor, |head| chain.before_of(&head));
    region.keep(history, head, anchor, &[frame.text().into_bytes()])?;
    trust.extend_checkpoint(frame.digest().0)?;
    *value = frame.after;
    chain.frames.push(frame);
    Ok(())
}

/// Extends the checkpoint index with the newest change not set aside,
/// unless it already is: its `checkpointed` frame kept first, so a crash
/// between leaves the index behind its frame, which the next boot passes
/// over to the frame before.
fn checkpoint_now(
    chain: &mut Chain,
    region: &mut Region,
    history: &History,
    trust: &mut Client,
    value: &mut [u8; 32],
) -> Result<(), Box<dyn std::error::Error>> {
    let Some(newest) = history
        .changes()
        .map(|(hash, _)| hash)
        .rfind(|hash| !chain.aside.contains(hash))
    else {
        return Ok(());
    };
    if chain.checkpointed.contains_key(&newest)
        || chain
            .frames
            .iter()
            .any(|f| f.head == newest && f.kind != Kind::Checkpointed)
    {
        return Ok(());
    }
    let after = protocol::history::extend(*value, &newest);
    let head = history.head();
    let anchor = head.map_or(chain.anchor, |head| chain.before_of(&head));
    let frame = format!("{CHECKPOINTED}{newest} {}", Hash(after)).into_bytes();
    region.keep(history, head, anchor, &[frame])?;
    trust.extend_checkpoint(newest.0)?;
    chain.checkpointed.insert(newest, after);
    *value = after;
    Ok(())
}

/// 32 bytes from 64 hex digits.
fn unhex32(text: &str) -> Option<[u8; 32]> {
    let text = text.trim();
    if text.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (at, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(at * 2..at * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod forgetting {
    use super::*;

    #[test]
    fn the_next_checkpoint_needs_no_predecessor_list() {
        let key = Key::of("garden.Tray.v1.state", "seedling");
        let types = [key.collection()];
        let schema = declaration(&key).unwrap();
        let fields = "description: Tray\ntype: map\nfields:\n  - name: seeds\n    type: integer\n    description: Number planted\n";
        let claim = |db: &store::Store, input: &str| {
            let writer = db.writer();
            db.claim_described(writer, &types, input).unwrap();
            db.persist(writer, &types).unwrap();
            writer
        };
        let snapshot = |db: &store::Store| {
            let Event::Snapshot(records) = db.watch_all().recv().unwrap() else {
                panic!()
            };
            records
        };
        let boot = |held: &Persisted| {
            let db = store::Store::new();
            db.restore(
                held.records
                    .iter()
                    .map(|(address, text)| (key_of(address).unwrap(), text.as_bytes().to_vec()))
                    .collect(),
            );
            db
        };
        let before = store::Store::new();
        let w = claim(&before, fields);
        let original = before
            .create(
                w,
                key.clone(),
                store::door::fields(vec![("seeds".into(), "7".into())], None, vec![]),
            )
            .unwrap();
        let mut held = Persisted::default();
        held.reconcile(snapshot(&before), BTreeSet::new()).unwrap();
        let id = store::Store::declaration_digest(held.records[&schema].as_bytes());
        let clean = format!(
            "{fields}  - name: note\n    type: text\n    value: fact\n    description: Label\n"
        );
        let now = boot(&held);
        claim(&now, &format!("{clean}predecessors: {id}\n"));
        assert_eq!(now.get(&key).unwrap().spec, original.spec);

        // Both normal tracking and final shutdown take a complete view.
        // Only the first observation of the new contract is a change.
        let (tx, _) = std::sync::mpsc::channel();
        held.changed = false;
        assert!(capture(
            &mut held,
            &mut BTreeMap::new(),
            Event::Snapshot(snapshot(&now)),
            &tx
        ));
        assert!(held.changed);
        assert!(!held.records[&schema].contains("predecessors:"));
        held.changed = false;
        held.reconcile(snapshot(&now), held.records.keys().cloned().collect())
            .unwrap();
        assert!(!held.changed);
        let after = boot(&held);
        claim(&after, &clean);
        assert_eq!(after.get(&key).unwrap().spec, original.spec);
        assert_eq!(
            after.get(&key_of(&schema).unwrap()).unwrap().spec,
            held.records[&schema].as_bytes()
        );
    }

    #[test]
    fn shutdown_preserves_unclaimed_history_and_forgets_a_real_deletion() {
        let ty = "lab.remote.Volume.v3.telemetry";
        let types = [Collection::new("lab.remote", ty)];
        let key = Key::new("lab.remote", ty, "west:1/2");
        let schema = declaration(&key).unwrap();
        let fields = "description: observed volume\nfields:\n  - name: amount\n    type: integer\n    unit: milliliters\n    value: measurement\n    description: volume\n";
        let shutdown = |store: &store::Store, held: &mut Persisted| {
            let Event::Snapshot(records) = store.watch_all().recv().unwrap() else {
                panic!("the first watch event must be the whole store")
            };
            held.reconcile(records, held.records.keys().cloned().collect())
                .unwrap();
            forget(held.records.clone(), usize::MAX, &held.order)
        };
        let reboot = |saved: &Snapshot| {
            let store = store::Store::new();
            store.restore(
                saved
                    .iter()
                    .map(|(address, text)| (key_of(address).unwrap(), text.as_bytes().to_vec()))
                    .collect(),
            );
            store
        };
        let first = store::Store::new();
        let writer = first.writer();
        first.claim_described(writer, &types, fields).unwrap();
        first.persist(writer, &types).unwrap();
        first
            .create(
                writer,
                key.clone(),
                store::door::fields(vec![("amount".into(), "7".into())], None, vec![]),
            )
            .unwrap();
        first.release(writer);
        let mut held = Persisted::default();
        let saved = shutdown(&first, &mut held);
        assert!(saved.contains_key(&schema));
        assert_eq!(saved[&key.to_string()], "amount: 7\n");

        let second = reboot(&saved);
        assert!(second.get(&key).is_none());
        assert_eq!(shutdown(&second, &mut held), saved);
        let writer = second.writer();
        second.claim_described(writer, &types, fields).unwrap();
        assert!(second.get(&key).is_none());
        assert_eq!(shutdown(&second, &mut held), saved);

        let third = reboot(&saved);
        let writer = third.writer();
        third.claim_described(writer, &types, fields).unwrap();
        third.persist(writer, &types).unwrap();
        let restored = third.get(&key).unwrap();
        assert_eq!(restored.spec, b"amount: 7\n");
        third.delete(writer, &key, restored.version).unwrap();
        third.release(writer);
        let deleted = shutdown(&third, &mut held);
        assert!(deleted.is_empty(), "{deleted:?}");
        let fourth = reboot(&deleted);
        let writer = fourth.writer();
        fourth.claim_described(writer, &types, fields).unwrap();
        fourth.persist(writer, &types).unwrap();
        assert!(fourth.get(&key).is_none());
    }

    #[test]
    fn cleanup_and_missed_deletions_do_not_survive_a_restart() {
        let db = store::Store::new();
        let key = Key::of("lab.Note.v1.state", "west");
        let types = [key.collection()];
        let w = db.writer();
        db.claim_described(w, &types, "description: a note\ntype: map\nfields:\n  - name: message\n    type: text\n    description: text\n").unwrap();
        db.persist(w, &types).unwrap();
        let row = db
            .create(
                w,
                key.clone(),
                store::door::fields(vec![("message".into(), "old".into())], None, vec![]),
            )
            .unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut classes = BTreeMap::new();
        let snap = || db.watch_all().recv().unwrap();
        let mut live = Persisted::default();
        let mut shutdown = Persisted::default();
        let mut reconnect = Persisted::default();
        for held in [&mut live, &mut shutdown, &mut reconnect] {
            assert!(capture(held, &mut classes, snap(), &tx));
            assert!(held.records.contains_key(&key.to_string()));
        }
        db.add_finalizer(&key, "mirror").unwrap();
        db.delete(w, &key, db.get(&row.key).unwrap().version)
            .unwrap();
        let pending = db.get(&key).unwrap();
        assert_eq!(pending.phase, store::Phase::Deleting);
        assert!(capture(
            &mut live,
            &mut classes,
            Event::Updated(pending),
            &tx
        ));
        let Event::Snapshot(rows) = snap() else {
            unreachable!()
        };
        shutdown
            .reconcile(rows, shutdown.records.keys().cloned().collect())
            .unwrap();
        db.remove_finalizer(&key, "mirror").unwrap();
        assert!(db.get(&key).is_none());
        // A reconnect receives only the final snapshot. Nobody delivered
        // a withdrawal or a deletion to this watch.
        assert!(capture(&mut reconnect, &mut classes, snap(), &tx));
        for held in [&live, &shutdown, &reconnect] {
            assert!(!held.records.contains_key(&key.to_string()));
            assert!(!held.order.contains_key(&key.to_string()));
        }
    }

    #[test]
    fn a_new_mask_protects_retained_history_even_without_a_row_update() {
        let store = store::Store::new();
        let key = Key::of("lab.Note.v1.state", "west");
        let schema = declaration(&key).unwrap();
        let fields = "description: a note\nfields:\n  - name: message\n    type: text\n    value: fact\n    description: text\n";
        let types = [key.collection()];
        let writer = store.writer();
        store.claim_described(writer, &types, fields).unwrap();
        store.persist(writer, &types).unwrap();
        store
            .create(
                writer,
                key,
                store::door::fields(vec![("message".into(), "private".into())], None, vec![]),
            )
            .unwrap();
        store.release(writer);
        let mut held = Persisted::default();
        let (tx, _rx) = std::sync::mpsc::channel();
        let mut classes = BTreeMap::new();
        let watch = store.watch_all();
        assert!(capture(&mut held, &mut classes, watch.recv().unwrap(), &tx));
        assert!(protections(&held.records)[&schema].is_empty());
        held.changed = false;
        let writer = store.writer();
        store
            .claim_described(writer, &types, &format!("{fields}    sensitive: true\n"))
            .unwrap();
        assert!(capture(&mut held, &mut classes, watch.recv().unwrap(), &tx));
        assert!(protections(&held.records)[&schema].contains("message"));
        assert!(held.due(false));
    }

    #[test]
    fn a_retained_row_keeps_its_own_declaration_through_compaction_and_boot() {
        let ns = "lab.remote";
        let ty = "lab.remote.Volume.v3.telemetry";
        let key = Key::new(ns, ty, "west:10.0.0.1/24");
        let archived = declaration(&key).unwrap();
        let live = store::Store::new();
        let owner = live.writer();
        let types = [Collection::new(ns, ty)];
        let fields = "description: observed volume\ntype: map\nfields:\n  - name: amount\n    type: integer\n    unit: milliliters\n    value: measurement\n    description: volume\n";
        live.claim_described(owner, &types, fields).unwrap();
        live.persist(owner, &types).unwrap();
        let schema =
            String::from_utf8(live.get(&key_of(&archived).unwrap()).unwrap().spec).unwrap();
        live.create(
            owner,
            key.clone(),
            store::door::fields(vec![("amount".into(), "7".into())], None, vec![]),
        )
        .unwrap();
        let mut held = Persisted::default();
        let (tx, _rx) = std::sync::mpsc::channel();
        let event = live.watch_all().recv().unwrap();
        assert!(capture(&mut held, &mut BTreeMap::new(), event, &tx));
        assert_eq!(held.records[&archived], schema);
        assert_eq!(held.records[&key.to_string()], "amount: 7\n");
        assert!(!held.describe(archived.clone(), &schema.replace("milliliters", "liters")));
        let mut history = History::new();
        let (head, _) = history
            .record(
                &Snapshot::new(),
                protocol::history::Header {
                    records: Some(held.records.clone()),
                    ..Default::default()
                },
            )
            .unwrap();
        let mut second = History::new();
        for object in history.snapshot(&head) {
            second.insert(&object).unwrap();
        }
        let records = unsalted(second.records_at(&head));
        assert_eq!(records, held.records);
        let restored = store::Store::new();
        restored.restore(
            records
                .into_iter()
                .map(|(name, spec)| (key_of(&name).unwrap(), spec.into_bytes()))
                .collect(),
        );
        assert!(restored.get(&key).is_none());
        let writer = restored.writer();
        restored.claim_described(writer, &types, fields).unwrap();
        restored.persist(writer, &types).unwrap();
        assert_eq!(restored.get(&key).unwrap().spec, b"amount: 7\n");
        let mut changed = held.records.clone();
        changed.insert(archived.clone(), schema.replace("milliliters", "liters"));
        let (next, _) = history
            .record(
                &Snapshot::new(),
                protocol::history::Header {
                    records: Some(changed),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_ne!(next, head);
        assert_eq!(history.records_at(&head)[&archived], schema);
        assert_ne!(
            history.records_at(&head)[&archived],
            history.records_at(&next)[&archived]
        );
    }

    #[test]
    fn budgeting_counts_each_declaration_once_and_never_discards_it_first() {
        let mut rows = Snapshot::new();
        let mut used = 0;
        for ty in ["lab.A.v1", "lab.A.v1.reading", "lab.A.v10"] {
            for id in ["1", "2"] {
                let key = Key::new("lab", ty, id);
                rows.insert(key.to_string(), "amount: 7".into());
                rows.insert(
                    declaration(&key).unwrap(),
                    "class: state\npersist: yes\n".into(),
                );
            }
        }
        for (key, text) in &rows {
            used += key.len() + text.len();
        }
        for budget in 0..=used {
            let kept = forget(rows.clone(), budget, &Order::new());
            assert!(kept.iter().map(|(k, s)| k.len() + s.len()).sum::<usize>() <= budget);
            for name in kept.keys() {
                if let Some(schema) = declaration(&key_of(name).unwrap()) {
                    assert!(kept.contains_key(&schema));
                } else {
                    assert!(
                        kept.keys()
                            .any(|k| declaration(&key_of(k).unwrap()).as_ref() == Some(name))
                    );
                }
            }
            if budget == used {
                assert_eq!(kept, rows);
            }
        }
    }

    #[test]
    fn history_only_takes_entries_from_persisted_state_that_asks_for_them() {
        let state = "class: state\npersist: yes\n";
        assert!(Policy::read("class: state\nhistory: entry\n").is_none());
        assert!(Policy::read("class: secret\npersist: yes\nhistory: entry\n").is_none());
        let ordinary = Policy::read(state).unwrap();
        assert!(!ordinary.entry);
        assert_eq!(ordinary.order("time: 42\n"), (3, true, 42));
        for mark in ["entry", "proposal"] {
            let policy = Policy::read(&format!("{state}history: {mark}\n")).unwrap();
            assert!(policy.entry);
        }
    }

    #[test]
    fn a_full_history_forgets_logs_then_episodes_then_untested_hypotheses() {
        let records = BTreeMap::from([
            ("node.Log.v1.state/init".to_owned(), "x".repeat(400)),
            (
                "lab.Hypothesis.v1.state/a".to_owned(),
                format!("verdict: untested\ntime: 1\ntext: {}", "h".repeat(100)),
            ),
            (
                "lab.Hypothesis.v1.state/b".to_owned(),
                format!("verdict: refuted\ntime: 1\ntext: {}", "h".repeat(100)),
            ),
            (
                "lab.Investigation.v1.state/old".to_owned(),
                format!("kind: episodic\ntime: 1\ntext: {}", "y".repeat(200)),
            ),
            (
                "lab.Investigation.v1.state/new".to_owned(),
                format!("kind: episodic\ntime: 9\ntext: {}", "y".repeat(200)),
            ),
            (
                "lab.Memory.v1.state/taught".to_owned(),
                "kind: semantic\nsource: taught\n".to_owned(),
            ),
        ]);
        let policies = [
            ("node.Log.v1.state", "retention: 0"),
            (
                "lab.Investigation.v1.state",
                "retention: 1\nhistory: proposal",
            ),
            (
                "lab.Hypothesis.v1.state",
                "retention: 2\nfields:\n  - name: verdict\n    discard-first: untested",
            ),
            ("lab.Memory.v1.state", "history: entry"),
        ];
        let order: Order = records
            .iter()
            .map(|(address, spec)| {
                let key = key_of(address).unwrap();
                let (_, words) = policies
                    .iter()
                    .find(|(kind, _)| key.r#type == *kind)
                    .unwrap();
                let policy =
                    Policy::read(&format!("class: state\npersist: yes\n{words}\n")).unwrap();
                (address.clone(), policy.order(spec))
            })
            .collect();
        assert!(order["lab.Hypothesis.v1.state/a"] < order["lab.Hypothesis.v1.state/b"]);
        assert!(order["lab.Investigation.v1.state/old"] < order["lab.Investigation.v1.state/new"]);
        let kept = forget(records.clone(), 300, &order);
        let names: Vec<&str> = kept.keys().map(|k| k.rsplit('/').next().unwrap()).collect();
        // Logs, then both investigations, then the untested hypothesis: the
        // decided one and what was taught stay.
        assert_eq!(names, ["b", "taught"]);
        // Within the budget, nothing goes.
        assert_eq!(forget(records.clone(), 10_000, &order), records);
    }
}

#[cfg(test)]
mod proving {
    use super::*;

    /// A chain from zeros over `hashes`, `aside` set aside, as the history
    /// builds it at its start.
    fn chain_of(hashes: &[Hash], aside: &[Hash]) -> Chain {
        let mut chain = Chain {
            anchor: [0; 32],
            latest: None,
            before: BTreeMap::new(),
            after: BTreeMap::new(),
            aside: aside.iter().copied().collect(),
            checkpointed: BTreeMap::new(),
            frames: Vec::new(),
        };
        for hash in hashes {
            chain.add(*hash);
        }
        chain
    }

    /// The orderly index after the TPM extended `extended`, in order, from
    /// zeros.
    fn extended(extended: &[Hash]) -> [u8; 32] {
        extended.iter().fold([0; 32], protocol::history::extend)
    }

    fn hashes(count: u8) -> Vec<Hash> {
        (1..=count).map(|n| Hash([n; 32])).collect()
    }

    /// A frame of `kind` on `head`, extending `value` as the history would.
    fn framed(value: &mut [u8; 32], kind: Kind, head: Hash) -> Frame {
        let mut frame = Frame {
            before: (kind != Kind::Checkpointed).then_some(*value),
            kind,
            head,
            after: [0; 32],
        };
        frame.after = protocol::history::extend(*value, &frame.digest());
        *value = frame.after;
        frame
    }

    fn down(value: &mut [u8; 32], head: Hash, boot: &str) -> Frame {
        framed(
            value,
            Kind::Down {
                boot: boot.to_owned(),
            },
            head,
        )
    }

    fn booted(value: &mut [u8; 32], head: Hash, boot: &str, orderly: bool) -> Frame {
        framed(
            value,
            Kind::Booted {
                boot: boot.to_owned(),
                orderly,
            },
            head,
        )
    }

    fn checkpointed(value: &mut [u8; 32], head: Hash) -> Frame {
        framed(value, Kind::Checkpointed, head)
    }

    const RESULT: &str = "phase: running\nstep: rebooting\nslot: B\nboot: first\nrelease: base\nmeasurement: image\ntransfer: upload\n";

    fn snapshot(row: bool, schema: bool) -> Snapshot {
        let key = Key::of(config::handoff::RESULT, "request");
        let mut records = Snapshot::new();
        if row {
            records.insert(key.to_string(), RESULT.to_owned());
        }
        if schema {
            records.insert(
                declaration(&key).unwrap(),
                "class: state\npersist: yes\n".to_owned(),
            );
        }
        records
    }

    #[test]
    fn simultaneous_handoffs_are_checked_individually_after_eviction() {
        let mut records = snapshot(true, true);
        let trial = Key::of("boot.Try.v1.state", "B");
        let saved = declaration(&trial).unwrap();
        records.insert(
            trial.to_string(),
            "phase: went-back\nlast-seen: 42\n".to_owned(),
        );
        // Without the trial's own declaration the upgrade alone qualifies.
        assert_eq!(pending(&records, "first").count(), 1);
        records.insert(saved, "class: state\npersist: yes\n".to_owned());
        let both: Vec<_> = pending(&records, "first").map(|(_, h)| h.key()).collect();
        assert_eq!(both.len(), 2);
        assert_ne!(both[0], both[1]);
        records.remove(&trial.to_string());
        assert_eq!(pending(&records, "first").count(), 1);
    }

    #[test]
    fn only_an_empty_uncommitted_start_can_retry_the_installation() {
        let receipt = [7; 32];
        let mut advanced = receipt;
        let mut frame = booted(&mut advanced, Hash([0; 32]), "first", true);
        assert!(empty_at_start(0, &[], Some(receipt)));
        let frames = std::slice::from_ref(&frame);
        assert!(empty_at_start(1, frames, Some(receipt)));
        assert!(!empty_at_start(2, frames, Some(receipt)));
        assert!(!empty_at_start(1, frames, Some(advanced)));
        assert!(!accepts_installation(true, Some(receipt), Some(advanced)));
        assert_eq!(vouched(frames, &[], advanced), Some(0));
        frame.after = [9; 32];
        assert!(!empty_at_start(1, &[frame], Some(receipt)));
        let mut before = receipt;
        let occupied = booted(&mut before, Hash([1; 32]), "old", true);
        assert!(!empty_at_start(1, &[occupied], Some(receipt)));
        let mut before = receipt;
        let ended = down(&mut before, Hash([0; 32]), "old");
        assert!(!empty_at_start(1, &[ended], Some(receipt)));
    }

    #[test]
    fn neither_erasing_history_nor_losing_its_checkpoint_is_a_new_install() {
        for (kept, checkpoint) in [(vec![], Some([9; 32])), (hashes(2), None)] {
            let mut chain = chain_of(&kept, &[]);
            let mut region = Region {
                archive: None,
                device: PathBuf::new(),
                size: 1 << 16,
                current: None,
            };
            assert!(!accepts_installation(kept.is_empty(), None, checkpoint));
            assert!(
                prove(
                    &mut chain,
                    &mut region,
                    &History::new(),
                    &kept,
                    None,
                    checkpoint,
                    "next"
                )
                .is_err()
            );
            assert!(chain.aside.is_empty());
        }
    }

    #[test]
    fn installation_decisions() {
        let mut table = String::from("empty\treceipt\tindex\taccepted\n");
        let value = |n: u8| (n != 0).then_some([n; 32]);
        for empty in [false, true] {
            for receipt in 0..=2 {
                for index in 0..=2 {
                    let ok = accepts_installation(empty, value(receipt), value(index));
                    assert_eq!(ok, empty && receipt != 0 && receipt == index);
                    table.push_str(&format!("{empty}\t{receipt}\t{index}\t{ok}\n"));
                }
            }
        }
        if let Some(path) = std::env::var_os("INSTALLATION_OUT") {
            std::fs::write(path, table).unwrap();
        }
    }

    #[test]
    fn handoff_decisions() {
        let hash = Hash([3; 32]);
        let mut table = String::from("row\tdeclaration\tframe\tindex\taside\treceipt\n");
        for row in [false, true] {
            for schema in [false, true] {
                let records = snapshot(row, schema);
                for frame in [false, true] {
                    for index in 0..=2 {
                        for aside in [false, true] {
                            let mut chain = chain_of(&[hash], &[]);
                            if frame {
                                chain.checkpointed.insert(hash, [1; 32]);
                            }
                            if aside {
                                chain.aside.insert(hash);
                            }
                            let read = (index != 0).then_some([index; 32]);
                            let issue = pending(&records, "first").next().is_some()
                                && confirmed(&chain, hash, read);
                            assert_eq!(issue, row && schema && frame && index == 1 && !aside);
                            table.push_str(&format!(
                                "{row}\t{schema}\t{frame}\t{index}\t{aside}\t{issue}\n"
                            ));
                        }
                    }
                }
            }
        }
        if let Some(path) = std::env::var_os("HANDOFF_OUT") {
            std::fs::write(path, table).unwrap();
        }
    }

    #[test]
    fn only_the_confirmed_upgrade_survives_a_missing_shutdown_frame() {
        // The same snapshot made it to disk in both runs. Cut power once
        // before and once after extending the TPM. No orderly end in either.
        let mut history = History::new();
        let mut append = |time, records| {
            history
                .record(
                    &BTreeMap::new(),
                    protocol::history::Header {
                        time,
                        records,
                        intent: Some(format!("intent-{time}")),
                        ..Default::default()
                    },
                )
                .unwrap()
                .0
        };
        let first = append(1, None);
        let result = append(2, Some(snapshot(true, true)));
        let kept = [first, result];
        let device = std::env::temp_dir().join(format!("handoff-{}", std::process::id()));
        for written in [false, true] {
            let mut chain = chain_of(&kept, &[]);
            let mut index = [0; 32];
            chain.frames.push(booted(&mut index, first, "first", true));
            let old = index;
            chain.frames.push(checkpointed(&mut index, result));
            chain.checkpointed.insert(result, index);
            let tpm = Some(if written { index } else { old });
            assert_eq!(confirmed(&chain, result, tpm), written);
            let mut region = Region {
                archive: None,
                device: device.clone(),
                size: 1 << 16,
                current: None,
            };
            File::create_new(&device).unwrap();
            let anchor = prove(
                &mut chain,
                &mut region,
                &history,
                &kept,
                Some(extended(&kept)),
                tpm,
                "next",
            );
            std::fs::remove_file(&device).unwrap();
            let anchor = anchor.unwrap();
            assert!(!anchor.clean);
            assert_eq!(chain.aside.contains(&result), !written);
            let restored = history.records_at(&anchor.proven.unwrap());
            assert_eq!(pending(&restored, "first").next().is_some(), written);
            assert!(pending(&restored, "next").next().is_none());
        }
    }

    #[test]
    fn a_missing_checkpoint_cannot_be_replaced_by_a_trial() {
        let kept = hashes(2);
        let mut chain = chain_of(&kept, &[]);
        let mut index = [0; 32];
        let previous = down(&mut index, kept[1], "before");
        assert_eq!(vouched(&[previous], &kept[..1], index), None);
        let mut region = Region {
            archive: None,
            device: PathBuf::new(),
            size: 1 << 16,
            current: None,
        };
        assert!(
            prove(
                &mut chain,
                &mut region,
                &History::new(),
                &kept,
                None,
                Some(index),
                "next"
            )
            .is_err()
        );
        assert!(chain.aside.is_empty());
    }

    #[test]
    fn feature_tail_is_invisible_to_history_and_reclaimed_by_append() {
        let device = std::env::temp_dir().join(format!("encoder-tail-{}", std::process::id()));
        let size = 1 << 16;
        File::create_new(&device)
            .unwrap()
            .set_len(START + size)
            .unwrap();
        let mut region = Region {
            archive: None,
            device: device.clone(),
            size,
            current: None,
        };
        let history = History::new();
        let append = |region: &mut Region, bytes: Vec<u8>| {
            region.keep(&history, None, [0; 32], &[bytes]).unwrap()
        };
        append(&mut region, b"first".to_vec());
        let (tx, reply) = std::sync::mpsc::sync_channel(1);
        let (request, _) = std::sync::mpsc::sync_channel(1);
        let mut cache = FeatureCache {
            request,
            reply,
            saved: 0,
            last: None,
        };
        tx.send(store::api::store::CachePage {
            generation: 1,
            snapshot: vec![7; 8192],
        })
        .unwrap();
        cache.advance(&region);
        assert_eq!(cache.saved, 1);
        let check = |count, exists| {
            let bytes = std::fs::read(&device).unwrap()[START as usize..].to_vec();
            let ordered = segment::order(std::slice::from_ref(&bytes));
            assert_eq!(ordered.len(), 1);
            let s = &ordered[0];
            assert_eq!(s.objects.len(), count);
            assert_eq!(
                store::features::unpack(&bytes, s.sequence, s.end, segment::FRAME_HEADER).is_some(),
                exists
            );
        };
        check(1, true);
        append(&mut region, vec![9; 4096]);
        check(2, true);
        append(&mut region, vec![8; 55000]);
        check(3, false);
        std::fs::remove_file(&device).unwrap();
    }

    #[test]
    fn rollover_checks_the_carry_before_opening_the_disk() {
        let mut history = History::new();
        let (head, _) = history
            .record(
                &Snapshot::new(),
                protocol::history::Header {
                    records: Some(snapshot(true, true)),
                    ..Default::default()
                },
            )
            .unwrap();
        let mut region = Region {
            archive: None,
            device: PathBuf::new(),
            size: 128,
            current: Some((0, 1, 120)),
        };
        let err = region
            .keep(&history, Some(head), [0; 32], &[vec![1]])
            .unwrap_err();
        assert!(err.to_string().contains("previous checkpoint"));
        assert_eq!(region.current, Some((0, 1, 120)));
    }

    #[test]
    fn only_a_restart_on_the_same_boot_can_prove_changes_past_the_checkpoint() {
        let mut history = History::new();
        let kept: Vec<_> = (1..=5)
            .map(|time| {
                history
                    .record(
                        &BTreeMap::new(),
                        protocol::history::Header {
                            time,
                            intent: Some(format!("intent-{time}")),
                            ..Default::default()
                        },
                    )
                    .unwrap()
                    .0
            })
            .collect();
        let device = std::env::temp_dir().join(format!("history-{}", std::process::id()));
        for boot in ["first", "next", ""] {
            let mut region = Region {
                archive: None,
                device: device.clone(),
                size: 1 << 16,
                current: None,
            };
            let mut chain = chain_of(&kept, &[]);
            let mut checkpoint = [0; 32];
            chain
                .frames
                .push(booted(&mut checkpoint, kept[0], "first", false));
            chain.frames.push(checkpointed(&mut checkpoint, kept[2]));
            chain.checkpointed.insert(kept[2], checkpoint);
            // The same five extensions survived in the orderly index.
            // The checkpoint proves three of them across boots.
            File::create_new(&device).unwrap();
            let result = prove(
                &mut chain,
                &mut region,
                &history,
                &kept,
                Some(extended(&kept)),
                Some(checkpoint),
                boot,
            );
            std::fs::remove_file(&device).unwrap();
            let anchor = result.unwrap();
            assert!(!anchor.clean);
            if boot == "first" {
                assert!(anchor.again);
                assert_eq!(anchor.lost, 0);
                assert_eq!(anchor.proven, Some(kept[4]));
                assert!(chain.aside.is_empty());
            } else {
                assert!(!anchor.again);
                assert_eq!(anchor.lost, 2);
                assert_eq!(anchor.proven, Some(kept[2]));
                assert_eq!(chain.aside, BTreeSet::from([kept[3], kept[4]]));
            }
        }
    }

    #[test]
    fn a_boot_that_wrote_its_down_on_the_newest_change_ended_in_order() {
        let kept = hashes(5);
        let mut value = [0; 32];
        let frames = vec![
            booted(&mut value, kept[1], "boot-1", true),
            checkpointed(&mut value, kept[3]),
            down(&mut value, kept[4], "boot-1"),
        ];
        assert_eq!(
            ended(&frames, Some(value), Some(kept[4]), "boot-2"),
            Ended::Orderly
        );
        // And proven= is all of it: a clean reboot loses nothing.
        assert_eq!(vouched(&frames, &kept, value), Some(5));
    }

    #[test]
    fn a_power_loss_the_orderly_index_proves_everything_for_reads_unclean() {
        // Run 6's case: the boot before started, checkpointed, then lost
        // power; its later changes the orderly index still vouches for.
        let kept = hashes(5);
        let mut value = [0; 32];
        let frames = vec![
            booted(&mut value, kept[2], "boot-1", true),
            checkpointed(&mut value, kept[3]),
        ];
        assert_eq!(
            ended(&frames, Some(value), Some(kept[4]), "boot-2"),
            Ended::Unclean
        );
        // The same, its last frame its start.
        let mut value = [0; 32];
        let frames = vec![booted(&mut value, kept[4], "boot-1", true)];
        assert_eq!(
            ended(&frames, Some(value), Some(kept[4]), "boot-2"),
            Ended::Unclean
        );
    }

    #[test]
    fn a_down_of_an_older_boot_is_spent_by_the_boot_after_it() {
        let kept = hashes(3);
        let mut value = [0; 32];
        let frames = vec![
            down(&mut value, kept[2], "boot-1"),
            booted(&mut value, kept[2], "boot-2", true),
        ];
        // boot-2 then died before writing anything more.
        assert_eq!(
            ended(&frames, Some(value), Some(kept[2]), "boot-3"),
            Ended::Unclean
        );
    }

    #[test]
    fn a_change_recorded_after_down_reads_unclean_and_down_still_proves_its_head() {
        // A firing in the window after the boot wrote its end.
        let kept = hashes(6);
        let mut value = [0; 32];
        let frames = vec![
            booted(&mut value, kept[1], "boot-1", true),
            down(&mut value, kept[4], "boot-1"),
        ];
        assert_eq!(
            ended(&frames, Some(value), Some(kept[5]), "boot-2"),
            Ended::Unclean
        );
        assert_eq!(vouched(&frames, &kept, value), Some(5));
    }

    #[test]
    fn a_forged_or_unextended_down_reads_unclean() {
        let kept = hashes(4);
        let mut value = [0; 32];
        let start = booted(&mut value, kept[1], "boot-1", true);
        let at_start = value;
        let mut written = vec![start.clone()];
        // A down kept on the partition, but the TPM never extended: a stop
        // in the gap. The index is still at the start.
        let mut ahead = value;
        written.push(down(&mut ahead, kept[3], "boot-1"));
        assert_eq!(
            ended(&written, Some(at_start), Some(kept[3]), "boot-2"),
            Ended::Unclean
        );
        assert_eq!(vouched(&written, &kept, at_start), Some(2));
        // One whose value after it didn't make from its value before.
        let mut forged = down(&mut value.clone(), kept[3], "boot-1");
        forged.after = [9; 32];
        let frames = vec![start, forged];
        assert_eq!(
            ended(&frames, Some([9; 32]), Some(kept[3]), "boot-2"),
            Ended::Unclean
        );
        // And a value no frame made: unclean too.
        assert_eq!(
            ended(&frames, Some([7; 32]), Some(kept[3]), "boot-2"),
            Ended::Unclean
        );
    }

    #[test]
    fn started_again_on_the_same_boot_it_reads_that_boots_start() {
        let kept = hashes(5);
        for orderly in [true, false] {
            // Straight after its start.
            let mut value = [0; 32];
            let frames = vec![booted(&mut value, kept[1], "boot-1", orderly)];
            assert_eq!(
                ended(&frames, Some(value), Some(kept[4]), "boot-1"),
                Ended::Same(orderly)
            );
            // After hourly checkpoints since: back through them to its start.
            let mut value = [0; 32];
            let frames = vec![
                booted(&mut value, kept[1], "boot-1", orderly),
                checkpointed(&mut value, kept[2]),
                checkpointed(&mut value, kept[3]),
            ];
            assert_eq!(
                ended(&frames, Some(value), Some(kept[4]), "boot-1"),
                Ended::Same(orderly)
            );
            // The same frames on another boot: it lost power after them.
            assert_eq!(
                ended(&frames, Some(value), Some(kept[4]), "boot-2"),
                Ended::Unclean
            );
        }
    }

    #[test]
    fn checkpoint_says_what_the_boot_found_before_writing_its_own_start() {
        let kept = hashes(6);
        // After a down: its change and value.
        let mut value = [0; 32];
        let mut frames = vec![
            booted(&mut value, kept[1], "boot-1", true),
            down(&mut value, kept[3], "boot-1"),
        ];
        let at_start = value;
        assert_eq!(found(&frames, Some(at_start)), Some((kept[3], at_start)));
        // This boot's own start, written after, changes nothing found.
        frames.push(booted(&mut value, kept[3], "boot-2", true));
        assert_eq!(found(&frames, Some(at_start)), Some((kept[3], at_start)));
        // After an unclean stop: the boot before's own start, as it stood.
        let mut value = [0; 32];
        let frames = vec![booted(&mut value, kept[2], "boot-1", true)];
        assert_eq!(found(&frames, Some(value)), Some((kept[2], value)));
        // Started again on the same boot, after an hourly checkpoint: the
        // checkpoint.
        let mut value = [0; 32];
        let frames = vec![
            booted(&mut value, kept[1], "boot-1", true),
            checkpointed(&mut value, kept[4]),
        ];
        assert_eq!(found(&frames, Some(value)), Some((kept[4], value)));
        // A first boot finds none.
        assert_eq!(found(&frames, None), None);
    }

    #[test]
    fn a_first_boot_reads_as_before() {
        assert_eq!(ended(&[], None, None, "boot-1"), Ended::First);
        assert_eq!(
            ended(&[], None, Some(Hash([1; 32])), "boot-1"),
            Ended::First
        );
    }

    #[test]
    fn frames_read_back_as_written() {
        let mut value = [0; 32];
        for frame in [
            down(&mut value, Hash([3; 32]), "boot-1"),
            booted(&mut value, Hash([3; 32]), "boot-2", false),
            booted(&mut value, Hash([0; 32]), "", true),
        ] {
            assert_eq!(Frame::parse(&frame.text()), Some(frame.clone()));
        }
        // An image that doesn't know them reads each as no object at all.
        let text = down(&mut value, Hash([3; 32]), "boot-1").text();
        assert_eq!(History::new().insert(text.as_bytes()), None);
    }

    #[test]
    fn on_the_same_boot_the_orderly_index_proves_every_change_it_extended() {
        // The history extended all five this boot; the program started
        // again: all five are proven.
        let kept = hashes(5);
        let chain = chain_of(&kept, &[]);
        assert_eq!(
            orderly_proven(&chain, &kept, Some(extended(&kept))),
            Some(5)
        );
    }

    #[test]
    fn a_change_the_orderly_index_never_extended_stays_unproven() {
        // Four extended; a fifth on disk the TPM never saw, written there
        // or torn: only the four.
        let kept = hashes(5);
        let chain = chain_of(&kept, &[]);
        assert_eq!(
            orderly_proven(&chain, &kept, Some(extended(&kept[..4]))),
            Some(4)
        );
        // One altered in the middle: the value matches nothing after it.
        let mut altered = kept.clone();
        altered[2] = Hash([9; 32]);
        let chain = chain_of(&altered, &[]);
        assert_eq!(
            orderly_proven(&chain, &altered, Some(extended(&kept))),
            None
        );
        // A value the TPM was never made to hold: nothing.
        assert_eq!(orderly_proven(&chain, &kept, Some([7; 32])), None);
    }

    #[test]
    fn changes_set_aside_were_never_extended_and_prove_nothing() {
        // The third set aside at an earlier start: the index was rebuilt
        // without it, and still proves the rest.
        let kept = hashes(5);
        let aside = [kept[2]];
        let chain = chain_of(&kept, &aside);
        let rebuilt: Vec<Hash> = kept.iter().filter(|h| **h != kept[2]).copied().collect();
        assert_eq!(
            orderly_proven(&chain, &kept, Some(extended(&rebuilt))),
            Some(5)
        );
        // Folding it in, as if it had been extended, matches nothing.
        assert_eq!(orderly_proven(&chain, &kept, Some(extended(&kept))), None);
    }

    #[test]
    fn after_a_reboot_it_proves_no_more_than_was_saved() {
        // A power cut: the index unwritten since it was defined again, or
        // back at what the last orderly shutdown saved, three changes in,
        // which the checkpoint vouched for too. Never past it.
        let kept = hashes(5);
        let chain = chain_of(&kept, &[]);
        assert_eq!(orderly_proven(&chain, &kept, None), None);
        assert_eq!(
            orderly_proven(&chain, &kept, Some(extended(&kept[..3]))),
            Some(3)
        );
        // Zeros, a fresh index: no change is proven by it.
        assert_eq!(orderly_proven(&chain, &kept, Some([0; 32])), None);
    }

    /// A persisted type's published schema, as a writer gives it: a count
    /// that moves on its own, and what it counts, which doesn't.
    const SCHEMA: &str = "class: state\npersist: yes\ndescription: a part, and how often it was used\nfields:\n  - name: part\n    type: text\n    value: fact\n    description: which part\n  - name: uses\n    type: integer\n    min: 0\n    max: 9\n    value: measurement\n    description: how often\n";

    fn held(spec: &str, samples: &std::collections::BTreeSet<String>) -> super::Persisted {
        let mut held = super::Persisted::default();
        held.hold("part.Use.v1.state".to_owned(), spec.to_owned(), samples);
        held.changed = false;
        held
    }

    #[test]
    fn a_schema_says_which_fields_the_history_leaves_alone() {
        assert_eq!(
            config::schema::measurements(SCHEMA)
                .into_iter()
                .collect::<Vec<_>>(),
            ["uses"]
        );
        assert!(config::schema::measurements("").is_empty());
        assert!(config::schema::measurements("class: state\n").is_empty());
    }

    #[test]
    fn comparison_overrides_apply_in_both_directions() {
        let schema = SCHEMA
            .replace("value: fact", "value: fact\n    compare: sample")
            .replace(
                "value: measurement",
                "value: measurement\n    compare: change",
            );
        store::described::published(&schema).unwrap();
        let policy = super::Policy::read(&schema).unwrap();
        let first = Some("part: a\nuses: 5\n");
        assert_eq!(
            super::moved(first, "part: b\nuses: 5\n", &policy.samples),
            super::Moved::Samples
        );
        assert_eq!(
            super::moved(first, "part: a\nuses: 6\n", &policy.samples),
            super::Moved::Change
        );
    }

    #[test]
    fn only_a_measurement_moved_makes_no_change_until_the_node_goes_down() {
        let samples = config::schema::measurements(SCHEMA);
        let mut held = held("part: a\nuses: 6\nsource: kernel\n", &samples);
        held.hold(
            "part.Use.v1.state".to_owned(),
            "part: a\nuses: 7\nsource: kernel\n".to_owned(),
            &samples,
        );
        assert!(!held.changed && held.sampled);
        assert!(!held.due(false), "a reading alone is no change");
        // As the node goes down, the latest reading is recorded.
        assert!(held.due(true));
        assert_eq!(
            held.records["part.Use.v1.state"],
            "part: a\nuses: 7\nsource: kernel\n"
        );
    }

    #[test]
    fn going_down_holds_the_persisted_records_as_the_store_lists_them() {
        let samples = config::schema::measurements(SCHEMA);
        let policy = super::Policy::read(SCHEMA).expect("a persisted type");
        let (part, other, new) = (
            "part.Use.v1.state",
            "part.Use.v1.state/other",
            "part.Use.v1.state/new",
        );
        let mut held = held("part: a\nuses: 6\nsource: kernel\n", &samples);
        held.hold(
            other.to_owned(),
            "part: o\nuses: 1\nsource: kernel\n".to_owned(),
            &samples,
        );
        held.changed = false;

        // Only a reading moved: no change but going down.
        let asked = held.records.keys().cloned().collect();
        held.refresh(
            vec![
                (
                    part.to_owned(),
                    "part: a\nuses: 7\nsource: kernel\n".to_owned(),
                    Some(policy.clone()),
                ),
                (
                    other.to_owned(),
                    "part: o\nuses: 1\nsource: kernel\n".to_owned(),
                    Some(policy.clone()),
                ),
            ],
            &asked,
        );
        assert!(!held.due(false) && held.due(true));
        assert_eq!(held.records[part], "part: a\nuses: 7\nsource: kernel\n");

        // One the watch never saw is held; one the store no longer lists
        // goes: both facts.
        held.sampled = false;
        let asked = held.records.keys().cloned().collect();
        held.refresh(
            vec![
                (
                    part.to_owned(),
                    "part: a\nuses: 7\nsource: kernel\n".to_owned(),
                    Some(policy.clone()),
                ),
                (
                    new.to_owned(),
                    "part: n\nuses: 0\nsource: kernel\n".to_owned(),
                    Some(policy.clone()),
                ),
            ],
            &asked,
        );
        assert!(held.changed && held.due(false));
        assert_eq!(
            held.records.keys().map(String::as_str).collect::<Vec<_>>(),
            [part, new]
        );
        assert!(held.order.contains_key(new) && !held.order.contains_key(other));

        // Listed as held: nothing to record.
        held.changed = false;
        let asked = held.records.keys().cloned().collect();
        held.refresh(
            vec![
                (
                    part.to_owned(),
                    "part: a\nuses: 7\nsource: kernel\n".to_owned(),
                    Some(policy.clone()),
                ),
                (
                    new.to_owned(),
                    "part: n\nuses: 0\nsource: kernel\n".to_owned(),
                    Some(policy.clone()),
                ),
            ],
            &asked,
        );
        assert!(!held.due(true));

        // Put back at boot, before its writer claims its type: listed with
        // no policy, as the store has it with no schema, it stays, its
        // order with it, and a reading moved is recorded.
        let order = held.order[part];
        let asked = held.records.keys().cloned().collect();
        held.refresh(
            vec![
                (
                    part.to_owned(),
                    "part: a\nuses: 8\nsource: kernel\n".to_owned(),
                    None,
                ),
                (
                    new.to_owned(),
                    "part: n\nuses: 0\nsource: kernel\n".to_owned(),
                    None,
                ),
            ],
            &asked,
        );
        assert!(held.due(true));
        assert_eq!(held.records[part], "part: a\nuses: 8\nsource: kernel\n");
        assert_eq!(held.order[part], order);
        assert!(held.records.contains_key(new));

        // Held by the watch after the listing began: not the listing's to
        // take out. One held when it began and not listed goes.
        let asked = held.records.keys().cloned().collect();
        let since = "part.Use.v1.state/since";
        held.hold(
            since.to_owned(),
            "part: s\nuses: 0\nsource: kernel\n".to_owned(),
            &samples,
        );
        held.changed = false;
        held.refresh(
            vec![(
                part.to_owned(),
                "part: a\nuses: 8\nsource: kernel\n".to_owned(),
                Some(policy),
            )],
            &asked,
        );
        assert!(held.changed);
        assert_eq!(
            held.records.keys().map(String::as_str).collect::<Vec<_>>(),
            [part, since]
        );
    }

    /// Asked to stop, the history takes every apply already heard, in the
    /// order heard, and waits for none more.
    #[test]
    fn a_stop_takes_every_apply_already_heard() {
        let record = |id: &str| store::Record {
            key: Key::of(APPLIED, id),
            version: 1,
            spec: Vec::new(),
            phase: store::Phase::Active,
            finalizers: Vec::new(),
        };
        let (events, arriving) = std::sync::mpsc::channel();
        events
            .send(Event::Snapshot(vec![record("1"), record("2")]))
            .unwrap();
        events.send(Event::Updated(record("2"))).unwrap();
        events.send(Event::Created(record("3"))).unwrap();
        let ids: Vec<String> = queued(&arriving).into_iter().map(|r| r.key.id).collect();
        assert_eq!(ids, ["1", "2", "3"]);
        // Nothing more heard: none, at once, though the watch still runs.
        assert!(queued(&arriving).is_empty());
        drop(events);
    }

    #[test]
    fn a_fact_moved_is_recorded_with_the_latest_measurements() {
        let samples = config::schema::measurements(SCHEMA);
        let mut held = held("part: a\nuses: 6\nsource: kernel\n", &samples);
        for spec in [
            "part: a\nuses: 7\nsource: kernel\n",
            "part: b\nuses: 8\nsource: kernel\n",
        ] {
            held.hold("part.Use.v1.state".to_owned(), spec.to_owned(), &samples);
        }
        assert!(held.changed && held.due(false));
        assert_eq!(
            held.records["part.Use.v1.state"],
            "part: b\nuses: 8\nsource: kernel\n"
        );
    }

    #[test]
    fn anything_but_a_measurement_is_a_fact() {
        use super::{Moved, moved};
        let samples = config::schema::measurements(SCHEMA);
        let none = std::collections::BTreeSet::new();
        let old = "part: a\nuses: 6\n";
        assert_eq!(moved(Some(old), old, &samples), Moved::Nothing);
        assert_eq!(
            moved(Some(old), "part: a\nuses: 7\n", &samples),
            Moved::Samples
        );
        // A type whose schema marks no measurement, or has no schema, as
        // before: every change is recorded.
        assert_eq!(moved(Some(old), "part: a\nuses: 7\n", &none), Moved::Change);
        // A new record, a fact come or gone, or a spec that isn't a map;
        // a measurement gone is a measurement moved.
        assert_eq!(moved(None, old, &samples), Moved::Change);
        assert_eq!(moved(Some(old), "part: a\n", &samples), Moved::Samples);
        assert_eq!(
            moved(Some(old), "part: a\nuses: 6\nwhy: worn\n", &samples),
            Moved::Change
        );
        assert_eq!(moved(Some(old), "- part\n", &samples), Moved::Change);
        // A record gone is a fact.
        let mut held = held(old, &samples);
        held.remove("part.Use.v1.state");
        assert!(held.changed);
    }
}

#[cfg(test)]
mod linked {

    /// The mark leads from the field to the record it names.
    #[test]
    fn a_changes_based_on_leads_to_its_investigation() {
        // The store takes the claim with the mark.
        store::described::fields(&super::CHANGE_RECORD.published(&[], &[])).unwrap();
        let published = format!("class: state\n{}", super::CHANGE_RECORD.published(&[], &[]));
        let shape = store::described::shape(&published).unwrap();
        let read = store::Read::of(b"hash: ab\nbased-on: lab.Report.v1.state/abc123\n");
        let links: Vec<(String, String)> = store::links::links(&shape, &read.values)
            .into_iter()
            .map(|(field, address)| (field, address.to_string()))
            .collect();
        assert_eq!(
            links,
            [(
                "based-on".to_owned(),
                "lab.Report.v1.state/abc123".to_owned()
            )]
        );
    }
}

#[cfg(test)]
mod addresses {
    /// What an address in the history reads as, pinned.
    #[test]
    fn an_address_reads_as_it_did() {
        let read = |text: &str| super::key_of(text).map(|key| key.to_string());
        for text in [
            "network.Link.v1.state/eth0",
            "network.Address.v1.state/eth0:10.0.2.0/24",
            "config.Expanded.v1/network.Link.v1.configuration/eth0",
            "network.Link.v1.reflex.schema",
            "network.schema",
        ] {
            assert_eq!(read(text).as_deref(), Some(text));
        }
        for text in ["other/network.Link.v1.configuration/eth0", "kernel"] {
            assert_eq!(read(text), None, "{text}");
        }
        // Inputs no writer makes, which can't be addressed.
        for text in [
            "a/b.C.v1/c#d",
            "a/b.C.v1/*",
            "a.x/b.C.v1/c",
            "a/b-c/d",
            "//x",
        ] {
            assert_eq!(read(text), None, "{text}");
        }
    }
}
