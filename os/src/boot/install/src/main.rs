// SPDX-License-Identifier: MPL-2.0

//! The install plugin: in install mode, it writes the node's disk from the
//! install the API took (the Claude Doc "Install mode").
//!
//! state stages an install in `/run/node/stage/install` as it stages an
//! upgrade: the release's manifest and the release key's signature over
//! it, each extension as `<name>.extension`, the node's `identity`, its
//! first `config` and the `disk` to write, then, last, the image as
//! `staged.efi`. Once it is there, and only while there is no applied config,
//! the plugin checks each part through trust before it reads anything
//! else of it: the release key signed a manifest naming the image
//! (`VerifyRelease`), the config CA issued the signer of each of the first
//! config's applies (`VerifyConfig`), and the node CA issued the
//! identity's certificate, whose key it holds (`VerifyIdentity`), each
//! against the anchors stamped into the image this node booted. Then it
//! writes the disk as `ouro node install` does (`layout::write_node`),
//! laid out for the board the image names, each extension the image pins
//! on `extensions-a`, whose dm-verity tree the volume plugin checks
//! against the pin before mounting it; and reboots into it.
//!
//! A disk that holds a node already, one whose keys didn't open, it
//! erases only if the person confirmed it (`erase` beside the rest, from
//! ouro's prompt); otherwise it refuses, saying `layout::HOLDS_NODE`.
//!
//! It writes only the disk named, which the volume plugin hands it once it
//! says which, in `install.Install.v1.state` (`phase=writing`,
//! `disk=`), and only while there is no applied config: until then, as every
//! program but volumes, it may read disks, never write them. It says how
//! it went in the same record: `phase` writing, done or failed with
//! `reason=`, and `disk`.

use std::{
    fs,
    io::{Seek, SeekFrom},
    path::{Path, PathBuf},
    process, thread,
    time::Duration,
};

use config::schema::{Described, Nature, Observed, Shape};
use platform::Volume;
use store::{Collection, Key, SOCKET, TRUST_SOCKET, client::Client};

/// Where state stages an install.
const STAGING: &str = "/run/node/stage/install";
/// Where udev's names for disks are, which storage/devices keeps.
const BY_ID: &str = "/dev/disk/by-id";
const STATE: &str = "install.Install.v1.state";
/// The install's state, and each field it may hold.
const INSTALLING: Described = Described::new(
    "install.Install.v1.state",
    "the install of a node from install mode: what it waits for, writes, or did",
    &[
        Observed {
            name: "phase",
            shape: Shape::Choice(&["waiting", "checking", "writing", "done", "failed"]),
            nature: Nature::Fact,
            description: "waiting for an install, checking what was staged through trust before reading it, writing the disk, then done, or failed",
        },
        Observed {
            name: "disk",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the disk it writes, or wrote, by its udev name",
        },
        Observed {
            name: "holds",
            shape: Shape::List(&Shape::Text),
            nature: Nature::Fact,
            description: "a disk that holds a node already, which it won't write without the person's say, one line each",
        },
        Observed {
            name: "reason",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "why it failed",
        },
    ],
);

/// How long a call to trust or the store may take.
const WAIT: Duration = Duration::from_secs(30);

/// The install namespace, as it says what it is.
const INSTALL: config::schema::Namespace = config::schema::Namespace::new(
    "install",
    "the install plugin's own records: the one disk it writes a node onto, and how far it has got",
);

fn main() {
    let mut store = match Client::connect_waiting(SOCKET, WAIT) {
        Ok(store) => store,
        Err(err) => fail(&format!("reaching the store: {err}")),
    };
    if let Err(err) =
        store.claim_described(&[Collection::of(STATE)], &INSTALLING.published(&[], &[]))
    {
        fail(&format!("claiming {STATE}: {err}"));
    }
    if let Err(err) = INSTALL.describe(&mut store, &[]) {
        fail(&format!("describing install: {err}"));
    }
    let staged = Path::new(STAGING).join("staged.efi");
    // state renames the image into place last, which wakes the watch.
    let mut watch = match syscall::inotify::Watch::new(
        c"/run/node/stage/install",
        syscall::inotify::MOVED_TO | syscall::inotify::CLOSE_WRITE,
    ) {
        Ok(watch) => watch,
        Err(err) => fail(&format!("watching {STAGING}: {err}")),
    };
    // Which disks hold a node whose keys didn't open here, said before any
    // install comes, so state refuses one for them unless erasing was
    // confirmed, before a byte of it is sent.
    let holds = holding(&mut store);
    let _ = publish(&mut store, "waiting", holds);
    loop {
        if staged.exists() {
            let _ = publish(&mut store, "checking", Vec::new());
            match install(&mut store) {
                Ok(disk) => {
                    println!("install: wrote the node to {disk}; rebooting into it");
                    let _ = publish(
                        &mut store,
                        "done",
                        vec![(config::field!(INSTALLING, "disk"), disk.clone())],
                    );
                    let _ = fs::remove_file(&staged);
                    // Time for the install's answer to reach ouro.
                    thread::sleep(Duration::from_secs(2));
                    if let Err(err) = store.reboot() {
                        println!("install: asking for a reboot failed: {err}");
                    }
                }
                Err(why) => {
                    println!("install: refused the install: {why}");
                    let holds = holding(&mut store);
                    let mut lines = vec![(config::field!(INSTALLING, "reason"), why)];
                    lines.extend(holds);
                    let _ = publish(&mut store, "failed", lines);
                    let _ = fs::remove_file(&staged);
                }
            }
        }
        if let Err(err) = watch.wait() {
            fail(&format!("watching {STAGING}: {err}"));
        }
    }
}

/// Checks the staged install and writes it; the disk it wrote.
fn install(store: &mut Client) -> Result<String, String> {
    let dir = Path::new(STAGING);
    let read = |name: &str| fs::read(dir.join(name)).map_err(|err| format!("{name}: {err}"));

    // Only a node with no applied config takes one.
    let saved = store
        .get(&Key::only("config.Saved.v1.state"))
        .map_err(|err| err.to_string())?
        .ok_or("the config program hasn't said whether there's applied config")?;
    if store::Read::of(&saved.spec).get("why").is_none() {
        return Err("this node has applied config: it isn't in install mode".to_owned());
    }
    // And the machine has what every system needs (`config::prerequisite`):
    // state refuses before anything is sent; this, the program that writes
    // the disk, holds to it again, trusting no one's word.
    if let Some(why) = unmet() {
        return Err(format!("this machine can't take a node yet: {why}"));
    }

    // Each part the organization's, through trust, before anything else
    // reads it.
    let (image, manifest, signature) = (
        read("staged.efi")?,
        read("staged.manifest")?,
        read("staged.sig")?,
    );
    let certificate = read("staged.pem").ok();
    let (identity, config, disk) = (read("identity")?, read("config")?, read("disk")?);
    let mut trust = Client::connect_waiting(TRUST_SOCKET, WAIT)
        .map_err(|err| format!("reaching trust: {err}"))?;
    let named = trust
        .verify_release(&manifest, &signature, certificate.as_deref(), &image)
        .map_err(|err| format!("the release: {err}"))?;
    let text = String::from_utf8(config).map_err(|_| "the first config isn't text")?;
    let (approval, text) = config::saved::installation::unpack(&text)?;
    let applies =
        config::saved::decode_applies(text).map_err(|why| format!("the first config: {why}"))?;
    if applies.is_empty() {
        return Err("the first config holds no apply".to_owned());
    }
    for apply in &applies {
        let (Some(signature), Some(signer)) = (&apply.signature, &apply.certificate) else {
            return Err("the first config has an apply no one signed".to_owned());
        };
        trust
            .verify_config(
                store::signed(
                    apply.parent.as_deref(),
                    apply.namespace.as_deref(),
                    &apply.documents,
                )
                .as_bytes(),
                signature,
                signer,
            )
            .map_err(|err| format!("the first config: {err}"))?;
    }
    trust
        .verify_identity(&identity)
        .map_err(|err| format!("the identity: {err}"))?;
    let node = pki::Node::decode(&identity).ok_or("the identity doesn't read")?;
    println!("install: release {named}, its first config and its identity are the organization's");

    // The board its image was built for, and the extensions it pins.
    let mut board = release::file(&image, layout::board::FILE)
        .and_then(|data| std::str::from_utf8(&image[data]).ok())
        .ok_or("the image holds no board file")
        .and_then(|text| {
            layout::board::Board::parse(text).map_err(|_| "the image's board file doesn't read")
        })?;
    // The state partition's size, when the install chose one.
    let mut requested_state = None;
    if let Ok(text) = fs::read_to_string(dir.join("state-size")) {
        let state: u64 = text
            .trim()
            .parse()
            .map_err(|_| "the state size isn't a number")?;
        if state < layout::STATE_LEAST {
            return Err(format!(
                "the state partition needs at least {} MiB",
                layout::STATE_LEAST >> 20
            ));
        }
        board.layout.state = state;
        requested_state = Some(state);
    }
    let mut carried = Vec::new();
    for pin in release::pins(&image)? {
        let bytes = read(&format!("{}.extension", pin.name))?;
        carried.push((pin, bytes));
    }
    let mut extensions = Vec::new();
    for (pin, bytes) in &carried {
        let size = usize::try_from(pin.size).map_err(|_| "an extension is too large")?;
        let at = size.next_multiple_of(4096);
        let tree = bytes
            .get(at..)
            .ok_or_else(|| format!("the extension {} is shorter than its pin says", pin.name))?;
        extensions.push(layout::Extension {
            name: pin.name.clone(),
            offset: pin.offset,
            image: &bytes[..size],
            tree,
        });
    }

    // The disk, by the name the console showed.
    let disk = String::from_utf8(disk).map_err(|_| "the disk's name isn't text")?;
    if disk.is_empty() || disk.contains('/') || disk.starts_with('.') {
        return Err(format!("{disk:?} doesn't name a disk"));
    }
    let path = fs::canonicalize(PathBuf::from(BY_ID).join(&disk))
        .map_err(|err| format!("{disk}: {err}"))?;
    let size = fs::File::open(&path)
        .and_then(|mut device| device.seek(SeekFrom::End(0)))
        .map_err(|err| format!("{}: {err}", path.display()))?;
    let erase = dir.join("erase").exists();
    if layout::holds_node(&path) && !opened_here(store, &path) && !erase {
        return Err(layout::HOLDS_NODE.to_owned());
    }

    // Only an admitted install may start a new history on a used TPM.
    // Bind the previous checkpoint to this exact first slot and identity.
    let (_, before) = trust.history_indexes().map_err(|err| err.to_string())?;
    if before.is_some() || approval.is_some() {
        let approval = approval.ok_or(
            "replacing a TPM history requires a fresh install approval from an updated client",
        )?;
        let session = store
            .get(&Key::only("api.Install.v1.state"))
            .map_err(|err| err.to_string())?
            .ok_or("missing install session")?;
        let fields = store::Read::of(&session.spec);
        let request = config::saved::installation::Request {
            code: fields.get("code").ok_or("missing install code")?,
            disk: &disk,
            state: requested_state,
            erase,
            manifest: &manifest,
            identity: &identity,
            config: text,
        };
        let signer = applies[0]
            .certificate
            .as_deref()
            .ok_or("missing install signer")?;
        trust
            .verify_config(&request.message(), &approval, signer)
            .map_err(|err| format!("the install approval: {err}"))?;
    }
    let (text, renewal) = if let Some(before) = before {
        let (text, slot) = config::saved::installation::prepare(&applies, &node.server, before)?;
        (text, Some((before, slot)))
    } else {
        (config::saved::encode_applies(&applies), None)
    };
    if config::saved::HEADER + text.len() > layout::FIRST_CONFIG {
        return Err("the first config is too large for the installation slot".to_owned());
    }

    // The volume plugin hands this program the disk, and only it.
    publish(
        store,
        "writing",
        vec![(config::field!(INSTALLING, "disk"), disk.clone())],
    )?;
    let deadline = std::time::Instant::now() + WAIT;
    while fs::OpenOptions::new().write(true).open(&path).is_err() {
        if std::time::Instant::now() >= deadline {
            return Err(format!("{disk} was never handed over to be written"));
        }
        thread::sleep(Duration::from_millis(200));
    }
    println!(
        "install: writing the node to {disk} ({}), {size} bytes",
        path.display()
    );
    // Its release beside slot A, its stamp included when the install
    // carried one, so the node's peers vouch for its image.
    let shown = match (read("staged.stamp"), read("staged.stamp.sig")) {
        (Ok(stamp), Ok(stamp_signature)) => Some(
            release::Shown {
                stamp,
                stamp_signature,
                manifest: manifest.clone(),
                signature: signature.clone(),
                certificate: certificate
                    .as_ref()
                    .map(|pem| String::from_utf8_lossy(pem).into_owned()),
            }
            .encode(),
        ),
        _ => None,
    };
    layout::write_node(
        &path,
        size,
        &board.layout,
        layout::Image {
            efi: &image,
            shown: shown.as_deref(),
        },
        &node,
        &text,
        &extensions,
    )?;
    fs::File::open(&path)
        .and_then(|device| device.sync_all())
        .map_err(|err| format!("{}: {err}", path.display()))?;
    if let Some((before, slot)) = renewal {
        trust
            .commit_installation(before, slot)
            .map_err(|err| format!("committing the installation: {err}"))?;
        println!("install: the TPM confirmed the new installation from the previous checkpoint");
    }
    // The first boot through slot A, as every later one: its entry, first
    // in BootOrder, and BootNext. If the firmware won't take them, the
    // fallback on the disk boots it as before.
    match first_boot(&path) {
        Ok(entry) => println!(
            "install: Boot{entry:04X} boots slot A on {disk}; it is first in BootOrder and BootNext"
        ),
        Err(err) => println!(
            "install: slot A's boot entry wasn't set ({err}); the firmware's fallback boots {disk}"
        ),
    }
    Ok(disk)
}

/// Slot A's boot entry on the disk at `path`, made or reused, first in
/// `BootOrder` and `BootNext`, so the first boot comes through slot A and
/// the boot plugin finds it booted. Other devices' entries stay as they are.
fn first_boot(path: &Path) -> std::io::Result<u16> {
    let (number, start, blocks, guid) = layout::boot_partition(path)?;
    let partition = efi::Partition {
        number,
        start,
        blocks,
        uuid: efi::uuid(&guid),
    };
    let (entry, _) = efi::slot_entry("Slot A", &partition, "\\EFI\\NODE\\A.EFI")?;
    efi::first(entry)?;
    efi::write("BootNext", &entry.to_le_bytes())?;
    Ok(entry)
}

/// A `holds=` line for each disk, by its name under `/dev/disk/by-id`, that
/// holds a node whose keys didn't open here.
fn holding(store: &mut Client) -> Vec<(config::schema::Name, String)> {
    let Ok(names) = fs::read_dir(BY_ID) else {
        return Vec::new();
    };
    let mut seen = Vec::new();
    let mut lines = Vec::new();
    let mut names: Vec<String> = names
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    for name in names {
        let Ok(device) = fs::canonicalize(PathBuf::from(BY_ID).join(&name)) else {
            continue;
        };
        // Each disk once, by its first name; never a partition.
        let whole = device
            .file_name()
            .map(|file| {
                !Path::new("/sys/class/block")
                    .join(file)
                    .join("partition")
                    .exists()
            })
            .unwrap_or(false);
        if !whole || seen.contains(&device) {
            continue;
        }
        seen.push(device.clone());
        if layout::holds_node(&device) && !opened_here(store, &device) {
            lines.push((config::field!(INSTALLING, "holds"), name));
        }
    }
    lines
}

/// Whether this node opened the `state` partition of the disk at `path`
/// this boot: a node it booted from, whose keys opened, holding no config,
/// which is no node to keep. Any other disk that holds a node is one whose
/// keys didn't open here.
/// The first needed prerequisite that doesn't hold, of every system's, as
/// the store holds them now.
fn unmet() -> Option<String> {
    // Unread is unmet: an install never goes ahead on what wasn't seen.
    let Ok(mut watch) = Client::connect(SOCKET).and_then(Client::watch_all) else {
        return Some("the store's records couldn't be read".to_owned());
    };
    let Ok(store::Event::Snapshot(records)) = watch.next_event() else {
        return Some("the store's records couldn't be read".to_owned());
    };
    let prerequisites = config::prerequisite::collections(&records);
    records
        .iter()
        .filter(|record| prerequisites.contains(&record.key.collection()))
        .find_map(|record| {
            let spec = String::from_utf8_lossy(&record.spec);
            config::prerequisite::refuses(&spec).then(|| {
                let read = store::Read::of(spec.as_bytes());
                let why = read.get("why").unwrap_or("it doesn't hold");
                format!(
                    "{}/{} doesn't hold: {why}",
                    record.key.namespace(),
                    record.key.id
                )
            })
        })
}

fn opened_here(store: &mut Client, path: &Path) -> bool {
    let Ok(Some(record)) = store.get(&Key::new(Volume::TYPE.0, Volume::TYPE.1, "state")) else {
        return false;
    };
    let Some(Volume { partition, .. }) = Volume::read(&record.spec) else {
        return false;
    };
    // The kernel's partition sits under its disk in /sys.
    let disk = fs::canonicalize(format!("/sys/class/block/{partition}"))
        .ok()
        .and_then(|sys| Some(sys.parent()?.file_name()?.to_owned()));
    disk.is_some() && disk.as_deref() == path.file_name()
}

/// Says how the install goes.
fn publish(
    store: &mut Client,
    phase: &str,
    lines: Vec<(config::schema::Name, String)>,
) -> Result<(), String> {
    let key = Key::only(STATE);
    let mut all = vec![(config::field!(INSTALLING, "phase"), phase.to_owned())];
    all.extend(lines);
    let spec = INSTALLING.write(&all, "config.Saved.v1.state");
    match store.get(&key).map_err(|err| err.to_string())? {
        Some(old) => store.update(&key, old.version, spec).map(drop),
        None => store.create(key, spec).map(drop),
    }
    .map_err(|err| err.to_string())
}

fn fail(why: &str) -> ! {
    println!("install: {why}");
    process::exit(1)
}
