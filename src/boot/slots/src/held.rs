// SPDX-License-Identifier: MPL-2.0

//! The releases this node keeps on its slots, served to the cluster's
//! members, so a member upgrading to one fetches it from a node that has
//! it rather than having it sent from a client.
//!
//! `boot.File.v1.state` is published `holding: yes`: each record is a part
//! of a release a slot keeps, named by its SHA-256, with `release=` the
//! release's image hash (as its manifest names it), `part=` which part it
//! is (`image`, `shown`, the stamp and manifest beside it, or `extension
//! <name>`), `slot=` and `length=`. Only a slot that keeps its release
//! beside it (`<slot>.STM`, `release::Shown`) is served, since a member
//! stages nothing without its manifest. An extension is the bytes its pin
//! takes on the extensions partition whose tree's top block hashes to the
//! pinned root, so nothing is served for a pin no partition matches. The
//! parts are served as `holder.v1.Holder` on `store::holder_socket("boot")`,
//! to api alone, which passes the calls of members whose Member document
//! grants `r:boot.File`. A member checks every chunk and the whole part,
//! and stages the release as an upgrade is staged, so what it boots is
//! checked as any upgrade is.

use std::{
    collections::BTreeMap,
    error::Error,
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard},
    thread,
    time::Duration,
};

use chunks::{CHUNK, Chunks};
use store::{
    Collection, Key, SOCKET, TRUST_SOCKET,
    api::holder::{self, ChunkList},
    client::Client,
    server,
};

use crate::{EXTENSIONS, MOUNT, NAMESPACE, PARTITION_STATE, SLOTS};

pub const FILE_STATE: &str = "boot.File.v1.state";

/// How often the slots are looked at again.
const EVERY: Duration = Duration::from_secs(15);

/// How many bytes each piece of a read holds.
const PIECE: usize = 1 << 20;

/// What its records say, each a fact.
const FIELDS: &[config::schema::Observed] = {
    use config::schema::{Nature::Fact, Observed, Shape};
    const fn field(name: &'static str, shape: Shape, description: &'static str) -> Observed {
        Observed {
            name,
            shape,
            nature: Fact,
            description,
        }
    }
    &[
        field(
            "release",
            Shape::List(&Shape::Text),
            "a release it is a part of, a line each: its image hash as its manifest names it, sha256:<hex>",
        ),
        field(
            "part",
            Shape::Text,
            "which part: image, shown (the stamp and manifest kept beside the image) or extension <name>",
        ),
        field(
            "slot",
            Shape::List(&Shape::Text),
            "a slot that keeps it, a line each",
        ),
        field(
            "length",
            Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            "its length in bytes",
        ),
    ]
};

/// Where a part's bytes are: a file, or a range of a partition.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Part {
    pub release: String,
    // Restamping one base can change a file without changing its length.
    // A fresh delivery can also replace the extensions on disk.
    measurement: [u8; 32],
    transfer: Option<String>,
    pub name: String,
    pub slot: String,
    pub path: PathBuf,
    pub offset: u64,
    pub length: u64,
}

/// The parts served now, by their SHA-256, and their chunk lists once a
/// member asked.
#[derive(Default)]
struct Shared {
    parts: Mutex<BTreeMap<[u8; 32], Part>>,
    chunks: Mutex<BTreeMap<[u8; 32], Chunks>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Publishes the slots' releases and serves them, forever.
pub fn run() -> ! {
    let shared = Arc::new(Shared::default());
    let serving = Arc::clone(&shared);
    thread::spawn(move || serve(serving));
    // Each part's SHA-256, by where it is, so a part is hashed once.
    let mut hashed: BTreeMap<Part, [u8; 32]> = BTreeMap::new();
    let mut pinned = Pinned::new();
    loop {
        if let Err(err) = publish(&shared, &mut hashed, &mut pinned) {
            println!("boot: publishing the releases kept failed: {err}; again soon");
        }
        thread::sleep(EVERY);
    }
}

/// The extension pins belong to one stamped image on one slot.
type Pinned = BTreeMap<(String, [u8; 32]), Vec<release::Pin>>;

fn publish(
    shared: &Shared,
    hashed: &mut BTreeMap<Part, [u8; 32]>,
    pinned: &mut Pinned,
) -> Result<(), Box<dyn Error>> {
    let mut writer = Client::connect(Path::new(SOCKET))?;
    let files = Collection::new(NAMESPACE, FILE_STATE);
    writer.claim_holdings(
        std::slice::from_ref(&files),
        true,
        &HELD.published(&[], &[]),
    )?;
    loop {
        let parts = kept(&mut writer, pinned)?;
        let mut trust = Client::connect_waiting(TRUST_SOCKET, Duration::from_secs(5))?;
        hashed.retain(|part, _| parts.contains(part));
        for part in &parts {
            if hashed.contains_key(part) {
                continue;
            }
            let mut file = File::open(&part.path)?;
            file.seek(SeekFrom::Start(part.offset))?;
            let digest = trust.sha256(&mut file.take(part.length))?;
            hashed.insert(part.clone(), digest);
        }
        // One record a part's bytes: both slots may keep the same part,
        // such as an extension two releases pin alike, so a record names
        // every release and slot that keeps it.
        let mut now: BTreeMap<[u8; 32], Kept> = BTreeMap::new();
        for (part, digest) in hashed.iter() {
            now.entry(*digest)
                .or_insert_with(|| (part.clone(), Vec::new()))
                .1
                .push((part.release.clone(), part.slot.clone()));
        }
        lock(&shared.chunks).retain(|digest, _| now.contains_key(digest));
        // The records, as the parts are.
        let mut old: BTreeMap<String, _> = writer
            .list(&files)?
            .into_iter()
            .map(|record| (record.key.id.clone(), record))
            .collect();
        for (digest, (part, kept)) in &now {
            let id = chunks::hex(digest);
            let spec = record(part, kept);
            match old.remove(&id) {
                Some(record) if record.spec == spec.to_bytes() => {}
                Some(record) => {
                    writer.update(&record.key, record.version, spec)?;
                }
                None => {
                    writer.create(Key::new(NAMESPACE, FILE_STATE, &id), spec)?;
                }
            }
        }
        for (_, record) in old {
            writer.delete(&record.key, record.version)?;
        }
        *lock(&shared.parts) = now
            .into_iter()
            .map(|(digest, (part, _))| (digest, part))
            .collect();
        thread::sleep(EVERY);
    }
}

/// A part, where it is read from, and each release and slot that keeps
/// those bytes.
type Kept = (Part, Vec<(String, String)>);

/// A part's record: which part it is and its length, then a `release=`
/// and a `slot=` line for each release and slot that keeps those bytes.
fn record(part: &Part, kept: &[(String, String)]) -> store::Written {
    let mut lines = vec![
        (config::field!(HELD, "part"), part.name.clone()),
        (config::field!(HELD, "length"), part.length.to_string()),
    ];
    lines.extend(
        kept.iter()
            .map(|(release, _)| (config::field!(HELD, "release"), release.clone())),
    );
    lines.extend(
        kept.iter()
            .map(|(_, slot)| (config::field!(HELD, "slot"), slot.clone())),
    );
    let source = format!("{NAMESPACE}/boot.Slot.v1.state/{}", part.slot);
    // Its last line ends, as the parts were first recorded.
    HELD.write(&lines, &source).ended()
}

/// A held part, described.
const HELD: config::schema::Described = config::schema::Described::new(
    FILE_STATE,
    "a part of a release a slot keeps, held for members to fetch: the image, the stamp shown with it, or an extension",
    FIELDS,
);

/// The parts of each release a slot keeps with its stamp and manifest.
fn kept(store: &mut Client, pinned: &mut Pinned) -> Result<Vec<Part>, Box<dyn Error>> {
    let partitions = extensions_partitions(store)?;
    let mut parts = Vec::new();
    for slot in SLOTS {
        let image = Path::new(MOUNT).join(format!("EFI/NODE/{slot}.EFI"));
        let shown = Path::new(MOUNT).join(release::Shown::file(slot));
        let Some(kept) = std::fs::read_to_string(&shown).ok().and_then(|text| {
            release::Shown::decode(&text)
                .inspect_err(|why| println!("boot: {} isn't a release: {why}", shown.display()))
                .ok()
        }) else {
            continue;
        };
        let Some(stamp) = release::Stamp::decode(&String::from_utf8_lossy(&kept.stamp)) else {
            continue;
        };
        let release = format!("sha256:{}", release::hex(&stamp.image.hash));
        let measurement = stamp.authenticode;
        let transfer = std::fs::read_to_string(crate::marker(slot))
            .ok()
            .and_then(|text| release::Marker::decode(&text).ok())
            .map(|m| m.transfer);
        let key = (slot.to_owned(), measurement);
        if !pinned.contains_key(&key) {
            let Ok(bytes) = std::fs::read(&image) else {
                continue;
            };
            pinned.retain(|(kept, _), _| kept != slot);
            pinned.insert(key.clone(), release::pins(&bytes).unwrap_or_default());
        }
        let whole = |name: String, path: &Path| -> Option<Part> {
            Some(Part {
                release: release.clone(),
                measurement,
                transfer: transfer.clone(),
                name,
                slot: slot.to_owned(),
                path: path.to_owned(),
                offset: 0,
                length: std::fs::metadata(path).ok()?.len(),
            })
        };
        let mut these: Vec<Part> = [
            whole("image".to_owned(), &image),
            whole("shown".to_owned(), &shown),
        ]
        .into_iter()
        .flatten()
        .collect();
        // Each extension the image pins, where its tree's top says it is.
        let mut whole_release = true;
        for pin in pinned[&key].iter() {
            let found = partitions
                .iter()
                .find(|partition| top_matches(partition, pin).unwrap_or(false));
            match found {
                Some(partition) => these.push(Part {
                    release: release.clone(),
                    measurement,
                    transfer: transfer.clone(),
                    name: format!("extension {}", pin.name),
                    slot: slot.to_owned(),
                    path: partition.clone(),
                    offset: pin.offset,
                    length: pin.length(),
                }),
                None => whole_release = false,
            }
        }
        // Only a whole release: a member can stage nothing less.
        if whole_release {
            parts.extend(these);
        }
    }
    Ok(parts)
}

/// The extensions partitions' devices, as staging finds them.
fn extensions_partitions(store: &mut Client) -> Result<Vec<PathBuf>, Box<dyn Error>> {
    let field = |spec: &[u8], key: &str| store::Read::of(spec).get(key).map(str::to_owned);
    let records = store.list(&Collection::new(PARTITION_STATE.0, PARTITION_STATE.1))?;
    Ok(EXTENSIONS
        .iter()
        .filter_map(|label| {
            records
                .iter()
                .find(|record| field(&record.spec, "partlabel").as_deref() == Some(label))
                .and_then(|record| field(&record.spec, "path"))
                .map(PathBuf::from)
        })
        .collect())
}

/// Whether the dm-verity tree on `partition` where `pin` puts it has the
/// top block whose digest is the pinned root: no salt, so the root hash is
/// that block's SHA-256.
pub fn top_matches(partition: &Path, pin: &release::Pin) -> io::Result<bool> {
    let mut device = File::open(partition)?;
    device.seek(SeekFrom::Start(pin.offset + top(pin)))?;
    let mut block = vec![0; VERITY_BLOCK as usize];
    device.read_exact(&mut block)?;
    top_hashes(&block, pin)
}

/// dm-verity's block, as extensions are built.
pub const VERITY_BLOCK: u64 = 4096;

/// Where an extension's tree's top block is, from its offset: after its
/// image, padded to a block, and the tree's superblock.
pub fn top(pin: &release::Pin) -> u64 {
    pin.size.div_ceil(VERITY_BLOCK) * VERITY_BLOCK + VERITY_BLOCK
}

/// Whether `block` hashes to the pin's root, through trust.
pub fn top_hashes(block: &[u8], pin: &release::Pin) -> io::Result<bool> {
    let mut trust =
        Client::connect_waiting(TRUST_SOCKET, Duration::from_secs(5)).map_err(io::Error::other)?;
    let digest = trust.sha256(&mut &block[..]).map_err(io::Error::other)?;
    Ok(digest == pin.hash)
}

/// Serves the parts on the holder socket, to api alone.
fn serve(shared: Arc<Shared>) {
    let socket = store::holder_socket(NAMESPACE);
    let _ = std::fs::create_dir_all(std::path::Path::new(&socket).parent().expect("a folder"));
    let _ = std::fs::remove_file(&socket);
    let served = std::os::unix::net::UnixListener::bind(&socket)
        // api asks, as its own user; the server checks it is api.
        .and_then(|listener| {
            std::fs::set_permissions(&socket, std::os::unix::fs::PermissionsExt::from_mode(0o666))?;
            Ok(listener)
        })
        .and_then(|listener| {
            server::serve_holder(
                Holding { shared },
                listener,
                vec![syscall::identity::users::API],
            )
        });
    if let Err(err) = served {
        println!("boot: serving {socket} failed: {err}");
    }
}

struct Holding {
    shared: Arc<Shared>,
}

impl Holding {
    fn find(&self, sha256: &[u8; 32]) -> Result<Part, String> {
        lock(&self.shared.parts)
            .get(sha256)
            .cloned()
            .ok_or_else(|| "this node keeps no such part of a release".to_owned())
    }
}

impl server::Holder for Holding {
    /// Every member api passes: its Member document granted it
    /// `r:boot.File`, and a release is no secret, only checked.
    fn may(&self, _: &holder::File, _: u32) -> Result<(), String> {
        Ok(())
    }

    fn chunks(&self, _: &Collection, sha256: [u8; 32], _: u64) -> Result<ChunkList, String> {
        if let Some(listed) = lock(&self.shared.chunks).get(&sha256) {
            return Ok(list(listed));
        }
        let part = self.find(&sha256)?;
        let at = |err: io::Error| format!("{}: {err}", part.path.display());
        let mut file = File::open(&part.path).map_err(at)?;
        file.seek(SeekFrom::Start(part.offset)).map_err(at)?;
        let mut trust = Client::connect_waiting(TRUST_SOCKET, Duration::from_secs(5))
            .map_err(|err| format!("reaching trust: {err}"))?;
        let listed = Chunks::of(&mut file.take(part.length), CHUNK, |bytes| {
            trust.sha256(&mut &bytes[..]).map_err(io::Error::other)
        })
        .map_err(at)?;
        let answer = list(&listed);
        lock(&self.shared.chunks).insert(sha256, listed);
        Ok(answer)
    }

    fn length(&self, _: &Collection, sha256: [u8; 32]) -> Result<u64, String> {
        Ok(self.find(&sha256)?.length)
    }

    fn read(
        &self,
        _: &Collection,
        sha256: [u8; 32],
        offset: u64,
        length: u64,
        emit: &mut dyn FnMut(Vec<u8>) -> bool,
    ) -> Result<(), String> {
        let part = self.find(&sha256)?;
        if offset
            .checked_add(length)
            .is_none_or(|end| end > part.length)
        {
            return Err(format!(
                "{length} bytes from {offset} run past the part's {} bytes",
                part.length
            ));
        }
        let at = |err: io::Error| format!("{}: {err}", part.path.display());
        let mut file = File::open(&part.path).map_err(at)?;
        file.seek(SeekFrom::Start(part.offset + offset))
            .map_err(at)?;
        let mut left = length;
        while left > 0 {
            let mut piece = vec![0; left.min(PIECE as u64) as usize];
            file.read_exact(&mut piece).map_err(at)?;
            left -= piece.len() as u64;
            if !emit(piece) {
                break;
            }
        }
        Ok(())
    }
}

/// `chunks` as the holder protocol has it.
fn list(chunks: &Chunks) -> ChunkList {
    ChunkList {
        length: chunks.length,
        size: chunks.size,
        digests: chunks
            .digests
            .iter()
            .map(|digest| digest.to_vec())
            .collect(),
        ..ChunkList::default()
    }
}
