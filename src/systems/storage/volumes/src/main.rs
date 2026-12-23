// SPDX-License-Identifier: MPL-2.0

//! The volume plugin: keeps the node's own partitions encrypted.
//!
//! The partitions labeled `state` (the saved config) and `pki` (the API's
//! keys) are LUKS2, AES-256-XTS. Each one's passphrase is 64 random bytes
//! sealed by the TPM to PCR 7, which holds the Secure Boot state: on with
//! our keys enrolled; and to the lock, `platform::tpm::LOCK_PCR`, at zeros. The
//! sealed passphrase is kept in the partition's own LUKS2 header, as a
//! token of type `tpm2`. So a signed upgrade opens them as before, while
//! another image, Secure Boot turned off, or the disk in another machine
//! can't; and once init has turned the lock, nothing can until the next
//! boot.
//!
//! init starts this plugin before anything but the store and the storage
//! plugin. Once it has opened every one, or failed to, it writes [`DONE`],
//! and init turns the lock and starts the rest. A partition that appears after the
//! lock can't be opened until the next boot.
//!
//! When the storage plugin publishes such a partition, this plugin opens
//! it, unsealing its passphrase, and maps it through dm-crypt as a device
//! named for its label. A partition that isn't LUKS2 yet, as on a new
//! disk, it encrypts first, keeping the first 64 KiB that were on it, which
//! is where an installer puts what the node should start with, such as
//! the `pki` partition's keys. It publishes each opened one as
//! `storage.Volume.v1.state/<label>`:
//!
//! ```text
//! path=/dev/dm-0
//! partition=vda2
//! encryption=luks2
//! uuid=…
//! source=storage/storage.Partition.v1.state/vda2
//! ```
//!
//! Programs that use a partition, such as configd and apid, use its
//! volume's `path`. A machine without a TPM gets its partitions as they
//! are, unencrypted, and the volume says `encryption=none`.
//!
//! The `models` partition, last on the disk, it grows to the disk's end
//! before giving it to the inference plugin, on a disk larger than the image
//! written to it, as on a first boot, or one that grew since (see
//! `grow_models`).
//!
//! Before it writes [`DONE`], it opens the extensions the boot image pins
//! (see [`volumes::extension`]): for each, the extensions partition whose
//! tree, where the pin places it, matches the pinned root hash; the image
//! from its offset as a read-only device named `extension-<name>-image`,
//! and that through dm-verity as a read-only device named
//! `extension-<name>`, its EROFS mounted read-only, without
//! devices or set-user-ID, at `/extensions/<name>`. It publishes each as
//! `storage.Extension.v1.state/<name>`, and one that can't be opened with
//! `error=` in place of `mount=`, which stops nothing else (see below).
//!
//! In install mode, with no applied config (`config.Saved.v1.state`'s
//! `why=`), it hands the install plugin the one disk it says it writes
//! (`install.Install.v1.state/default`, `phase=writing`, `disk=` a name
//! under `/dev/disk/by-id`): a whole disk, never a partition or a mapping,
//! its owner the install user, 0600, as init hands the boot plugin only
//! its own partitions. Nothing else may write a disk.
//!
//! The extensions' records:
//!
//! ```text
//! partition=extensions-a
//! hash=…
//! mount=/extensions/cuda
//! source=storage/storage.Partition.v1.state/vda5
//! ```

use std::{
    collections::{BTreeMap, BTreeSet},
    error::Error,
    ffi::CString,
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    time::{Duration, Instant},
};

use controller::{Controller, Trigger};
use platform::syscall::{
    crypto::Hash,
    fs::{MountFlags, mount_device},
    identity::users,
};
use store::{Collection, Key, SOCKET, TRUST_SOCKET, client::Client};
use volumes::extension::{self, Pin, Region};

mod map;

const NAMESPACE: &str = "storage";
const DISK_STATE: &str = "storage.Disk.v1.state";
const PARTITION_STATE: &str = "storage.Partition.v1.state";
const VOLUME_STATE: &str = platform::Volume::TYPE.1;
const EXTENSION_STATE: &str = "storage.Extension.v1.state";

/// An extension, described.
/// A volume, described.
const VOLUMES: config::schema::Described = config::schema::Described::new(
    VOLUME_STATE,
    "a partition the node opened, through dm-crypt where it's encrypted, and the device it's mapped to",
    VOLUME_FIELDS,
)
// The partition by the kernel's name, its state's ID.
.linked(&[("partition", "storage.Partition.v1.state")]);

const EXTENSIONS: config::schema::Described = config::schema::Described::new(
    EXTENSION_STATE,
    "an extension the image pins, mounted read-only through dm-verity from the partition that holds it, or why not",
    EXTENSION_FIELDS,
);

/// The partitions kept encrypted, by label.
const ENCRYPTED: [&str; 2] = ["state", "pki"];
/// The PCR the passphrase is sealed to as it is: the Secure Boot state.
const PCRS: [u32; 1] = [7];
/// What this plugin writes once it has tried every partition in
/// [`ENCRYPTED`], opened or not, for init, which waits for it to lock the
/// TPM.
const DONE: &str = "/run/node/run/volumes/done";
/// How long to wait for the extensions partitions, when the boot image
/// pins extensions and the storage plugin hasn't published both yet, before
/// trying with what there is: well inside init's own wait for [`DONE`].
const EXTENSIONS_WAIT: Duration = Duration::from_secs(30);
/// The token type the sealed passphrase is kept as.
const TOKEN: &str = "tpm2";
/// What encrypting keeps of a partition's plaintext.
const KEEP: usize = 64 << 10;

struct Volume {
    /// The volumes opened, by label: their published spec.
    opened: BTreeMap<String, store::Written>,
    /// Each LUKS volume opened this boot, until every one is tried: its
    /// partition, passphrase and the token that opened it, to seal ahead
    /// for a staged Secure Boot update (`trust::secureboot`). Gone before
    /// the lock.
    keys: BTreeMap<String, (String, Opened)>,
    /// The ones that couldn't be: until the next boot, since the lock
    /// will turn.
    failed: BTreeSet<String>,
    /// Whether init has been told every one was tried.
    told: bool,
    /// The devices given to their programs already.
    given: BTreeSet<String>,
    /// What was last said about growing the models partition, so it's
    /// said once.
    grown: Option<String>,
    /// The extensions, by name: their published spec, once tried.
    extensions: BTreeMap<String, store::Written>,
    /// When this plugin started, which the wait for the extensions
    /// partitions counts from.
    started: Instant,
    /// The disk the node booted from, once known, as the firmware and the
    /// kernel say (the `disk` library).
    boot: Option<String>,
    /// What was said about the boot disk and partitions not on it, so each
    /// is said once.
    said: BTreeSet<String>,
    /// The disk handed to the install plugin, once it is.
    handed: Option<String>,
    /// The partitions given to a program whole and in the clear, which a
    /// region of may be read through dm-verity (`map`).
    views: map::Given,
}

impl Volume {
    /// The partition a published spec names, if it's on the boot disk: its
    /// device and its GPT name, as the kernel read them, never as published.
    /// Any other is said once and left alone.
    fn ours(&mut self, spec: &str) -> Option<(String, String)> {
        let path = field(spec, "path")?;
        let name = path.strip_prefix("/dev/")?.to_owned();
        let block = Path::new(platform::disk::BLOCK);
        if self.boot.is_none() {
            // As init found it, before any program started: the EFI
            // variables are read by no program before the lock.
            self.boot = platform::disk::resolved().flatten();
            match self.boot.clone() {
                Some(boot) => self.say(format!("volumes: the node booted from {boot}")),
                None => self.say(
                    "volumes: the firmware and the kernel don't say which disk this booted from; opening nothing"
                        .to_owned(),
                ),
            }
        }
        let boot = self.boot.clone()?;
        let label = platform::disk::name(block, &name)?;
        if platform::disk::disk_of(block, &name).as_deref() != Some(boot.as_str()) {
            let watched = ENCRYPTED.contains(&label.as_str())
                || label == "models"
                || extension::LABELS.contains(&label.as_str());
            if watched {
                self.say(format!(
                    "volumes: {name}, labeled {label}, isn't on the boot disk, {boot}; leaving it alone"
                ));
            }
            return None;
        }
        Some((path, label))
    }

    fn say(&mut self, said: String) {
        if self.said.insert(said.clone()) {
            println!("{said}");
        }
    }
}

impl Controller for Volume {
    fn name(&self) -> &str {
        "volumes"
    }

    fn inputs(&self) -> Vec<Collection> {
        // The disks too: one that grows, its partitions unchanged, is
        // room for the models partition.
        vec![
            Collection::new(NAMESPACE, PARTITION_STATE),
            Collection::new(NAMESPACE, DISK_STATE),
            // Install mode: whether config is applied, and the disk the
            // install plugin says it writes.
            Collection::new("config", "config.Saved.v1.state"),
            Collection::new("install", INSTALL_STATE),
        ]
    }

    /// Its observed state's fields, all facts.
    fn described(&self) -> Vec<(Collection, String)> {
        vec![
            (
                Collection::new(NAMESPACE, VOLUME_STATE),
                VOLUMES.published(&[], VOLUME_MARKS),
            ),
            (
                Collection::new(NAMESPACE, EXTENSION_STATE),
                EXTENSIONS.published(
                    &[(config::schema::About::Line, "Extensions")],
                    EXTENSION_MARKS,
                ),
            ),
        ]
    }

    /// Runs again the moment storage/devices has read every block device,
    /// when a partition still missing isn't coming.
    fn conditions(&self) -> Vec<(String, String)> {
        vec![(NAMESPACE.to_owned(), "scanned".to_owned())]
    }

    /// Runs again once the wait for the extensions partitions is up, in
    /// case no change to the partitions comes before it: a backstop to
    /// `storage/scanned`.
    fn start(&mut self, trigger: Trigger) {
        std::thread::spawn(move || {
            std::thread::sleep(EXTENSIONS_WAIT);
            trigger.pull();
        });
        let views = std::sync::Arc::clone(&self.views);
        std::thread::spawn(move || map::run(Path::new(SOCKET), &views));
    }

    fn reconcile(&mut self, store: &mut Client) -> Result<(), Box<dyn Error>> {
        self.hand_over(store)?;
        for partition in store.list(&Collection::new(NAMESPACE, PARTITION_STATE))? {
            let spec = String::from_utf8_lossy(&partition.spec).into_owned();
            // Only the boot disk's, by the kernel's names.
            let Some((path, label)) = self.ours(&spec) else {
                continue;
            };
            let field = |name: &str| match name {
                "path" => Some(path.clone()),
                "partlabel" => Some(label.clone()),
                _ => field(&spec, name),
            };
            // The models partition isn't encrypted: it's given to the
            // inference plugin, which alone writes it; the GPU helper, in
            // its group, reads models from it. It's grown to the disk's
            // end first, so the inference plugin's first look finds all the
            // room there is.
            if field("partlabel").as_deref() == Some("models")
                && let Some(path) = field("path")
            {
                let said = match grow_models(self.boot.as_deref().unwrap_or_default(), &path) {
                    Ok(None) => None,
                    Ok(Some(grown)) => Some(format!(
                        "volumes: models grew to the disk's end, {} MiB",
                        grown.length >> 20
                    )),
                    Err(err) => Some(format!(
                        "volumes: growing models to the disk's end failed: {err}"
                    )),
                };
                if let Some(said) = said
                    && self.grown.as_ref() != Some(&said)
                {
                    println!("{said}");
                    self.grown = Some(said);
                }
                if !self.given.contains(&path) {
                    give(&path, users::INFERENCE, users::CUDA, 0o640)?;
                    lock(&self.views).insert(
                        "models".to_owned(),
                        (path.clone(), users::INFERENCE, users::CUDA),
                    );
                    self.given.insert(path);
                }
            }
            let Some(label) = field("partlabel").filter(|l| ENCRYPTED.contains(&l.as_str())) else {
                continue;
            };
            if self.opened.contains_key(&label) || self.failed.contains(&label) {
                continue;
            }
            let (Some(path), Some(size)) = (field("path"), field("size")) else {
                continue;
            };
            let size: u64 = size.parse()?;
            let source = format!("{NAMESPACE}/{PARTITION_STATE}/{}", partition.key.id);
            match open(&label, &path, size) {
                Ok((device, encryption, uuid, key)) => {
                    println!("volumes: {label} is open as {device} ({encryption})");
                    if let Some(key) = key {
                        self.keys.insert(label.clone(), (path.clone(), key));
                    }
                    let volume = platform::Volume {
                        path: device,
                        partition: partition.key.id.clone(),
                        encrypted: encryption == "luks2",
                        ahead: false,
                    };
                    let mut lines: Vec<(config::schema::Name, String)> = volume
                        .fields()
                        .into_iter()
                        .filter_map(|(name, value)| Some((VOLUMES.named(name)?, value)))
                        .collect();
                    lines.push((config::field!(VOLUMES, "uuid"), uuid));
                    self.opened.insert(label, VOLUMES.write(&lines, &source));
                }
                Err(err) => {
                    println!("volumes: opening {label} on {path} failed: {err}");
                    self.failed.insert(label);
                }
            }
        }

        // With no boot disk, nothing is ever opened, so it's done at once,
        // not at init's backstop: init says which disk it booted from
        // before any program starts, `none` when there's none.
        if self.boot.is_none() && !self.told && platform::disk::resolved() == Some(None) {
            for label in ENCRYPTED {
                if self.failed.insert(label.to_string()) {
                    println!("volumes: no boot disk, so no {label} to open");
                }
            }
        }
        let tried = |label: &&str| self.opened.contains_key(*label) || self.failed.contains(*label);
        if !self.told && ENCRYPTED.iter().all(tried) {
            self.seal_ahead(store)?;
            // The extensions, before init's lock, so the programs it starts
            // after find them mounted; dm-verity needs no key. The
            // partitions are listed again, and if the boot image pins
            // extensions and both extensions partitions aren't there yet,
            // this waits for them, up to `EXTENSIONS_WAIT`: a change to the
            // partitions, or the wait's end, runs it again.
            let mut halves = Vec::new();
            for partition in store.list(&Collection::new(NAMESPACE, PARTITION_STATE))? {
                let spec = String::from_utf8_lossy(&partition.spec).into_owned();
                if let Some((path, label)) = self.ours(&spec)
                    && extension::LABELS.contains(&label.as_str())
                {
                    let source = format!("{NAMESPACE}/{PARTITION_STATE}/{}", partition.key.id);
                    halves.push(Half {
                        label,
                        path,
                        source,
                    });
                }
            }
            let pinned =
                std::fs::read_dir(extension::PINS).is_ok_and(|mut pins| pins.next().is_some());
            // Once storage/devices has read every block device, a half not
            // there isn't coming.
            let scanned = store
                .conditions(Some(NAMESPACE))?
                .iter()
                .any(|condition| condition.name == "scanned" && condition.status);
            if !pinned
                || halves.len() >= extension::LABELS.len()
                || scanned
                || self.started.elapsed() >= EXTENSIONS_WAIT
            {
                self.extensions = extensions(&halves);
                let path = Path::new(DONE);
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                std::fs::write(path, "")?;
                self.told = true;
            }
        }

        let published = self
            .opened
            .iter()
            .map(|(label, spec)| (VOLUME_STATE, label, spec))
            .chain(
                self.extensions
                    .iter()
                    .map(|(name, spec)| (EXTENSION_STATE, name, spec)),
            );
        for (kind, id, spec) in published {
            let key = Key::new(NAMESPACE, kind, id);
            match store.get(&key)? {
                None => drop(store.create(key, spec.clone())?),
                Some(published) if published.spec != spec.to_bytes() => {
                    drop(store.update(&key, published.version, spec.clone())?);
                }
                Some(_) => {}
            }
        }
        // And to the store, once what it opened is published: config and
        // api wait on it, not a timer.
        if self.told {
            STORAGE.describe(store, &OPENED)?;
            // What it opened and mounted, as published.
            let opened: Vec<String> = self
                .opened
                .keys()
                .map(|label| format!("{NAMESPACE}/{VOLUME_STATE}/{label}"))
                .chain(
                    self.extensions
                        .keys()
                        .map(|name| format!("{NAMESPACE}/{EXTENSION_STATE}/{name}")),
                )
                .collect();
            for (namespace, name) in <platform::Storage as platform::Want>::MET {
                store.set_condition_from(namespace, name, true, "", &opened)?;
            }
        }
        Ok(())
    }
}

/// What opening a partition gives: its device, how it's encrypted, its
/// LUKS UUID, and, for a LUKS volume already made, its key, to seal ahead.
type Mapped = (String, String, String, Option<Opened>);

/// A LUKS volume this boot opened: its passphrase, the sealed token that
/// opened it, and how many tokens its header holds.
struct Opened {
    passphrase: Vec<u8>,
    token: Vec<u8>,
    tokens: usize,
}

impl Volume {
    /// With every volume tried and pki handed to trust: each passphrase
    /// sealed ahead too, when a Secure Boot update is staged, beside the
    /// token that opened it (`ahead=yes` in its state, which the boot
    /// plugin waits on before the update is written); or, with none
    /// staged, the token that opened it alone, the one sealed to a state
    /// that's gone dropped. Then the passphrases go.
    fn seal_ahead(&mut self, store: &mut Client) -> Result<(), Box<dyn Error>> {
        if self.keys.is_empty() {
            return Ok(());
        }
        self.hand_over(store)?;
        // What's open, published first: trust finds the pki volume, where
        // a staged update is kept, by its record.
        for (label, spec) in &self.opened {
            let key = Key::new(NAMESPACE, VOLUME_STATE, label);
            match store.get(&key)? {
                None => drop(store.create(key, spec.clone())?),
                Some(published) if published.spec != spec.to_bytes() => {
                    drop(store.update(&key, published.version, spec.clone())?);
                }
                Some(_) => {}
            }
        }
        let mut trust = Client::connect_waiting(TRUST_SOCKET, std::time::Duration::from_secs(30))?;
        for (label, (path, key)) in std::mem::take(&mut self.keys) {
            let ahead = trust.seal_ahead(&key.passphrase);
            let tokens: Vec<&[u8]> = match &ahead {
                Ok(Some(ahead)) => vec![&key.token, ahead],
                Ok(None) if key.tokens > 1 => vec![&key.token],
                Ok(None) => continue,
                Err(err) => {
                    println!("volumes: sealing {label} ahead failed: {err}");
                    continue;
                }
            };
            let mut partition = OpenOptions::new().read(true).write(true).open(&path)?;
            luks::set_tokens(&mut partition, TOKEN, &tokens)?;
            partition.sync_all()?;
            if ahead.is_ok_and(|ahead| ahead.is_some()) {
                println!("volumes: sealed {label} ahead, for the staged Secure Boot update");
                if let Some(spec) = self.opened.get_mut(&label) {
                    let mut read = VOLUMES.read_record(&spec.to_bytes());
                    read.push(config::field!(VOLUMES, "ahead"), "yes".to_owned());
                    *spec = read.into_written();
                }
            } else {
                println!("volumes: {label} keeps only the token that opened it");
            }
        }
        Ok(())
    }
}

/// The value of `name` in `spec`, a record's YAML.
fn field(spec: &str, name: &str) -> Option<String> {
    store::Read::of(spec.as_bytes())
        .get(name)
        .map(str::to_owned)
}

/// An extensions partition, as the storage plugin publishes it.
struct Half {
    /// `extensions-a` or `extensions-b`.
    label: String,
    /// Its device, such as `/dev/vda5`.
    path: String,
    /// Its `storage.Partition.v1.state`, as a `source=` line names it.
    source: String,
}

/// Opens and mounts each extension the boot image pins, from `halves`, and
/// returns each one's spec to publish, by name. Each names its source: the
/// partition it was opened from; or, where none held it, the first one
/// looked at, or the kernel if there are none. A half that holds every one
/// is looked at first, so they all come from it: an extension a release
/// left unchanged is in both halves, and taken from the other it would
/// leave neither free for the next release's.
fn extensions(halves: &[Half]) -> BTreeMap<String, store::Written> {
    let mut specs = BTreeMap::new();
    let looked_at = halves.first().map_or("kernel", |half| half.source.as_str());
    let Ok(entries) = std::fs::read_dir(extension::PINS) else {
        return specs;
    };
    let pins: Vec<(String, Result<Pin, String>)> = entries
        .flatten()
        .map(|pin| {
            let name = pin.file_name().to_string_lossy().into_owned();
            let pin = std::fs::read_to_string(pin.path())
                .map_err(|err| err.to_string())
                .and_then(|text| Pin::parse(&text));
            (name, pin)
        })
        .collect();
    let holds_all = |half: &Half| {
        pins.iter().all(|(_, pin)| {
            pin.as_ref().is_ok_and(|pin| {
                top_digest(&half.path, pin).ok().flatten().as_deref() == Some(pin.hash.as_str())
            })
        })
    };
    let mut halves: Vec<&Half> = halves.iter().collect();
    if let Some(at) = halves.iter().position(|half| holds_all(half)) {
        let whole = halves.remove(at);
        halves.insert(0, whole);
    }
    for (name, pin) in pins {
        let spec = match pin {
            Ok(pin) => match open_extension(&name, &pin, &halves) {
                Ok((half, mount)) => {
                    println!(
                        "volumes: extension {name} is mounted at {mount}, from {}",
                        half.label
                    );
                    EXTENSIONS.write(
                        &[
                            (config::field!(EXTENSIONS, "partition"), half.label.clone()),
                            (config::field!(EXTENSIONS, "hash"), pin.hash.clone()),
                            (config::field!(EXTENSIONS, "mount"), mount),
                        ],
                        &half.source,
                    )
                }
                Err(err) => {
                    println!("volumes: opening extension {name} failed: {err}");
                    EXTENSIONS.write(
                        &[
                            (config::field!(EXTENSIONS, "hash"), pin.hash.clone()),
                            (config::field!(EXTENSIONS, "error"), err.to_string()),
                        ],
                        looked_at,
                    )
                }
            },
            Err(err) => {
                println!("volumes: extension {name}'s pin can't be read: {err}");
                EXTENSIONS.write(
                    &[(
                        config::field!(EXTENSIONS, "error"),
                        format!("its pin can't be read: {err}"),
                    )],
                    looked_at,
                )
            }
        };
        specs.insert(name, spec);
    }
    specs
}

/// Opens the extension `name`, as `pin` says, from whichever of `halves`
/// holds it, through dm-verity, and mounts it. Returns the partition it's
/// on and where it's mounted.
fn open_extension<'a>(
    name: &str,
    pin: &Pin,
    halves: &[&'a Half],
) -> Result<(&'a Half, String), Box<dyn Error>> {
    let digests: Vec<(String, Option<String>)> = halves
        .iter()
        .map(|half| {
            let digest = top_digest(&half.path, pin).ok().flatten();
            (half.label.clone(), digest)
        })
        .collect();
    let label = extension::choose(pin, &digests)
        .ok_or("no extensions partition holds the image the boot image pins")?;
    let half = *halves
        .iter()
        .find(|half| half.label == label)
        .expect("chosen from the halves");

    let device = verified(&format!("extension-{name}"), &pin.region(), &half.path)?;
    // Programs run from it (exec stays allowed); nothing else does.
    let mount = format!("{}/{name}", extension::MOUNTS);
    mount_device(
        &CString::new(device)?,
        c"erofs",
        &CString::new(mount.as_str())?,
        MountFlags::RDONLY | MountFlags::NODEV | MountFlags::NOSUID,
        None,
    )?;
    Ok((half, mount))
}

/// Maps `region` of the partition at `partition` through dm-verity, as
/// `name`, read-only: the region's own device, from its offset, which
/// dm-verity reads as its data from the start, and the hashes it reads
/// from the partition. Returns the device.
fn verified(name: &str, region: &Region, partition: &str) -> Result<String, Box<dyn Error>> {
    let (length, parameters) = region.image(partition);
    let image = format!("{name}-image");
    let (major, minor) = platform::syscall::dm::create_read_only(
        &image,
        &[platform::syscall::dm::Target {
            start: 0,
            length,
            kind: "linear",
            parameters: &parameters,
        }],
    )?;
    let (length, parameters) = region.table(&format!("{major}:{minor}"), partition);
    let verity = platform::syscall::dm::create_read_only(
        name,
        &[platform::syscall::dm::Target {
            start: 0,
            length,
            kind: "verity",
            parameters: &parameters,
        }],
    );
    let (_, minor) = match verity {
        Ok(device) => device,
        Err(err) => {
            let _ = platform::syscall::dm::remove(&image);
            return Err(err.into());
        }
    };
    let device = format!("/dev/dm-{minor}");
    // devtmpfs makes the node as the kernel adds the device.
    for _ in 0..50 {
        if Path::new(&device).exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    Ok(device)
}

/// The value behind `mutex`, whether or not a holder panicked.
fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// The SHA-256, in hex, of the top block of the tree that `pin` puts on
/// the partition at `path`, if a verity superblock is where it says.
fn top_digest(path: &str, pin: &Pin) -> Result<Option<String>, Box<dyn Error>> {
    let mut partition = File::open(path)?;
    let mut block = vec![0; extension::BLOCK as usize];
    partition.seek(SeekFrom::Start(pin.tree()))?;
    partition.read_exact(&mut block)?;
    if !block.starts_with(extension::MAGIC) {
        return Ok(None);
    }
    partition.read_exact(&mut block)?;
    let digest = Hash::new("sha256", None)?.digest(&block)?;
    Ok(Some(extension::hex(&digest)))
}

/// Opens the partition at `path`, `size` bytes, labeled `label`,
/// encrypting it first if it isn't yet. Returns the device to use, how
/// it's encrypted, and its LUKS UUID.
fn open(label: &str, path: &str, size: u64) -> Result<Mapped, Box<dyn Error>> {
    let mut partition = OpenOptions::new().read(true).write(true).open(path)?;
    if !Path::new(platform::tpm::DEVICE).exists() {
        println!("volumes: there's no TPM, so {label} stays unencrypted");
        return Ok((path.to_owned(), "none".to_owned(), String::new(), None));
    }
    // trustd holds the TPM: it starts beside this plugin, before the lock.
    let mut trust = Client::connect_waiting(TRUST_SOCKET, std::time::Duration::from_secs(30))?;

    let formatted = luks::is_formatted(&mut partition);
    partition.seek(SeekFrom::Start(0))?;
    let (volume, kept, key) = if formatted {
        // Each token, in turn: across a Secure Boot update, one sealed to
        // the state before and one sealed ahead, to the state after.
        let tokens = luks::tokens(&mut partition, TOKEN)?;
        if tokens.is_empty() {
            return Err("its header holds no sealed passphrase".into());
        }
        let mut refused = None;
        let mut opened = None;
        for sealed in &tokens {
            match trust.unseal(sealed, &[PCRS[0], platform::tpm::LOCK_PCR], None) {
                Ok(passphrase) => {
                    opened = Some((passphrase, sealed.clone()));
                    break;
                }
                Err(err) => refused = Some(err),
            }
        }
        let Some((passphrase, token)) = opened else {
            return Err(format!(
                "{}: on a running node the lock is turned; or it was sealed before the lock \
                 was, and the disk needs making again",
                refused.map(|err| err.to_string()).unwrap_or_default()
            )
            .into());
        };
        let volume = luks::open(&mut partition, &passphrase)?;
        let key = Opened {
            passphrase,
            token,
            tokens: tokens.len(),
        };
        (volume, None, Some(key))
    } else {
        let mut kept = vec![0; KEEP];
        partition.read_exact(&mut kept)?;
        let mut passphrase = [0u8; 64];
        File::open("/dev/urandom")?.read_exact(&mut passphrase)?;
        let sealed = trust.seal(
            &passphrase,
            &PCRS,
            &[(platform::tpm::LOCK_PCR, [0; 32])],
            None,
        )?;
        let token = luks::Token {
            kind: TOKEN,
            value: &sealed,
        };
        let volume = luks::format(&mut partition, &passphrase, Some(&token))?;
        partition.sync_all()?;
        println!("volumes: encrypted {label} with a key the TPM sealed to Secure Boot's state");
        // The partition is something else now: say so, as a new disk
        // would, so the storage plugin looks again.
        if let Some(name) = Path::new(path).file_name() {
            let event = Path::new("/sys/class/block").join(name).join("uevent");
            let _ = std::fs::write(event, "change");
        }
        // A new disk: a fresh passphrase, sealed now; nothing staged is
        // ahead of it.
        (volume, Some(kept), None)
    };
    drop(partition);

    let (length, parameters) = volume.target(path, size);
    let (_, minor) = platform::syscall::dm::create(
        label,
        &[platform::syscall::dm::Target {
            start: 0,
            length,
            kind: "crypt",
            parameters: &parameters,
        }],
    )?;
    let device = format!("/dev/dm-{minor}");
    // devtmpfs makes the node as the kernel adds the device.
    for _ in 0..50 {
        if Path::new(&device).exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    // Each volume to the program that uses it: `state` to config; `pki` to
    // trust, which writes break-glass recovery's region there, and to api's
    // group to read the node's TLS key (cluster is in that group too).
    match label {
        "state" => give(&device, users::CONFIG, users::CONFIG, 0o600)?,
        "pki" => give(&device, users::TRUST, users::API, 0o640)?,
        _ => {}
    }
    if let Some(kept) = kept {
        // devtmpfs makes the node as the kernel adds the device.
        for _ in 0..50 {
            if Path::new(&device).exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let mut opened = OpenOptions::new().write(true).open(&device)?;
        opened.write_all(&kept)?;
        opened.sync_all()?;
    }
    Ok((device, "luks2".to_owned(), volume.uuid, key))
}

/// Grows the models partition, at `path` on `disk`, the boot disk, to its disk's end, when
/// the disk is larger than the image written to it, as on a first boot, or
/// has grown since (see `gpt::grow`). Then tells the kernel its new size,
/// in use or not, and asks the kernel to announce it again, as `udevadm
/// trigger` does, so the storage plugin publishes the new size.
fn grow_models(disk: &str, path: &str) -> Result<Option<gpt::Grown>, Box<dyn Error>> {
    let block: u64 =
        std::fs::read_to_string(format!("/sys/block/{disk}/queue/logical_block_size"))?
            .trim()
            .parse()?;
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(format!("/dev/{disk}"))?;
    let size = file.seek(SeekFrom::End(0))?;
    let Some(grown) = gpt::grow(&mut file, block, size, "models")? else {
        return Ok(None);
    };
    platform::syscall::block::resize_partition(&file, grown.number, grown.start, grown.length)?;
    let name = path.trim_start_matches("/dev/");
    std::fs::write(format!("/sys/class/block/{name}/uevent"), "change")?;
    Ok(Some(grown))
}

/// Gives the device at `path` to `user` and `group`, with `mode`.
/// What the install plugin says of the install it writes.
const INSTALL_STATE: &str = "install.Install.v1.state";

impl Volume {
    /// In install mode, hands the install plugin the disk it says it
    /// writes, a whole disk by its name under `/dev/disk/by-id`, and no
    /// other.
    fn hand_over(&mut self, store: &mut Client) -> Result<(), Box<dyn Error>> {
        if self.handed.is_some() {
            return Ok(());
        }
        let mut spec = |r#type: &str, namespace: &str| -> Result<String, Box<dyn Error>> {
            Ok(store
                .get(&Key::new(namespace, r#type, "default"))?
                .map(|record| String::from_utf8_lossy(&record.spec).into_owned())
                .unwrap_or_default())
        };
        let saved = spec("config.Saved.v1.state", "config")?;
        if field(&saved, "why").is_none() {
            return Ok(());
        }
        let install = spec(INSTALL_STATE, "install")?;
        if field(&install, "phase").as_deref() != Some("writing") {
            return Ok(());
        }
        let Some(disk) = field(&install, "disk") else {
            return Ok(());
        };
        if disk.is_empty() || disk.contains('/') || disk.starts_with('.') {
            return Ok(());
        }
        let device = std::fs::canonicalize(format!("/dev/disk/by-id/{disk}"))?;
        let name = device
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        // A whole disk the kernel has, not a partition or a mapping.
        let sys = Path::new(::platform::disk::BLOCK).join(&name);
        if name.starts_with("dm-")
            || name.starts_with("loop")
            || !sys.exists()
            || sys.join("partition").exists()
        {
            println!("volumes: {disk} isn't a whole disk; not handing it to the install plugin");
            return Ok(());
        }
        let path = device.display().to_string();
        give(&path, users::INSTALL, users::DISK, 0o600)?;
        println!("volumes: handed {path} ({disk}) to the install plugin");
        self.handed = Some(path);
        Ok(())
    }
}

fn give(path: &str, user: u32, group: u32, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::os::unix::fs::chown(path, Some(user), Some(group))?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

fn main() {
    controller::run(
        Volume {
            opened: BTreeMap::new(),
            keys: BTreeMap::new(),
            failed: BTreeSet::new(),
            told: false,
            given: BTreeSet::new(),
            grown: None,
            boot: None,
            said: BTreeSet::new(),
            handed: None,
            views: map::Given::default(),
            extensions: BTreeMap::new(),
            started: Instant::now(),
        },
        Path::new(SOCKET),
    )
}

/// An opened volume's fields.
/// What of a volume an anonymized export may carry.
const VOLUME_MARKS: &[(&str, config::schema::Mark, &str)] = {
    use config::schema::Mark;
    &[
        ("path", Mark::Shareable, "stand-in path"),
        ("partition", Mark::Shareable, "stand-in path"),
        ("uuid", Mark::Shareable, "stand-in id"),
    ]
};

/// What of an extension an anonymized export may carry.
const EXTENSION_MARKS: &[(&str, config::schema::Mark, &str)] = {
    use config::schema::Mark;
    &[
        ("partition", Mark::Shareable, "stand-in path"),
        ("mount", Mark::Shareable, "stand-in path"),
        // How a console shows an extension, on its line.
        ("partition", Mark::Shown, "yes"),
        ("hash", Mark::Shown, "yes"),
        ("mount", Mark::Shown, "yes"),
        ("error", Mark::Shown, "yes"),
        ("error", Mark::Bad, "*"),
    ]
};

const VOLUME_FIELDS: &[config::schema::Observed] = {
    use config::schema::{Nature::Fact, Observed, Shape};
    const fn field(
        name: &'static str,
        nature: config::schema::Nature,
        description: &'static str,
    ) -> Observed {
        Observed {
            name,
            shape: Shape::Text,
            nature,
            description,
        }
    }
    &[
        field(
            "path",
            Fact,
            "the opened volume's device, such as /dev/dm-0",
        ),
        field("partition", Fact, "the partition under it"),
        field("encryption", Fact, "luks2, or none"),
        field("uuid", Fact, "its LUKS2 UUID"),
        field(
            "ahead",
            Fact,
            "yes once its key is sealed ahead for a staged Secure Boot update",
        ),
    ]
};

/// A mounted extension's fields.
const EXTENSION_FIELDS: &[config::schema::Observed] = {
    use config::schema::{Nature::Fact, Observed, Shape};
    const fn field(
        name: &'static str,
        nature: config::schema::Nature,
        description: &'static str,
    ) -> Observed {
        Observed {
            name,
            shape: Shape::Text,
            nature,
            description,
        }
    }
    &[
        field("partition", Fact, "the extensions partition it came from"),
        field(
            "hash",
            Fact,
            "its dm-verity root hash, as the image pins it",
        ),
        field("mount", Fact, "where it's mounted"),
        field("error", Fact, "why it isn't mounted, where none matched"),
    ]
};

/// The storage namespace, described as the platform wants it: every
/// writer in it names the same.
const STORAGE: config::schema::Namespace = config::schema::Namespace::new(
    NAMESPACE,
    <platform::Storage as platform::Want>::DESCRIPTION,
);

/// The conditions storage's want names, each as the platform says it.
const OPENED: [config::schema::Condition; 1] = [config::schema::Condition::new(
    <platform::Storage as platform::Want>::MET[0].1,
    <platform::Storage as platform::Want>::SAYS[0],
)];
