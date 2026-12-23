// SPDX-License-Identifier: MPL-2.0

//! The boot plugin: the node's A/B slots, each a whole OS image on the EFI
//! partition, `\EFI\NODE\A.EFI` and `\EFI\NODE\B.EFI`, each with its own
//! UEFI boot entry. The committed slot is the first of them in `BootOrder`,
//! the one the firmware boots.
//!
//! It mounts the EFI partition (the GPT partition of the EFI system type,
//! from `storage.Partition.v1.state`) at `/run/node/efi`, makes a boot entry
//! for any slot that has none, puts the committed slot first in
//! `BootOrder` (slot A, until an upgrade commits another), and keeps the
//! fallback, `\EFI\BOOT\BOOTAA64.EFI`, a copy of the committed slot: the
//! firmware boots it when it has no boot entries, as on a new board or after
//! its variables are reset, and that must never be older than what the node
//! would boot otherwise.
//!
//! It publishes each slot as `boot.Slot.v1.state/<slot>`:
//!
//! ```text
//! file=\EFI\NODE\A.EFI
//! entry=Boot0002
//! committed=true
//! booted=true
//! measured=sha256:9f86d0…
//! ```
//!
//! `measured`, on the slot this boot came from, is the image's hash as the
//! firmware measured it into the TPM before starting it (its Authenticode
//! SHA-256, from the event log): what this boot runs, whatever the file
//! says. `booted` is whether this boot came from the slot: from its entry,
//! or, from an entry that is no slot's (the fallback, as a new disk's first
//! boot, or firmware that forgot its entries), the committed slot, whose
//! copy the fallback is. `trying` is a slot booted
//! once, on trial.
//!
//! An upgrade is two acts: staging the release, which can happen any
//! time, and asking for it, an intent, which can wait for a maintenance
//! window. A release arrives as an image state stages in
//! `/run/node/stage/boot/ready/staged.efi`, with its release's manifest and the
//! release key's signature beside it. The plugin checks it is an arm64 PE
//! file, and that it's a release: the manifest names its release hash
//! (`release::hash`) and is signed by the release key stamped into the
//! image this node booted (`pki::ANCHORS`). Trust also verifies the
//! organization's stamp against the image's Authenticode digest. The
//! firmware checks the image's db signature when it boots. The plugin
//! writes the idle slot, with `<slot>.release` beside it
//! identifying the release, base image, measurement and transfer. It
//! publishes these and the slot in `boot.Staged.v1.state`, or why
//! the transfer was refused (`image`, `transfer`, `error`). A complete
//! selection stays staged across reboots until it commits or is replaced.
//!
//! `boot.Upgrade.v1.action`, an intent with a lifetime that needs `upgrade`,
//! can name a release for a member to fetch, or one exact transfer
//! and measurement of that release. Before writing `BootNext`, boot
//! requires history to checkpoint `boot.Upgrade.v1.result/<id>` against
//! the TPM. It rechecks the bytes on disk under the slot lock, records
//! the trial, and asks the firmware to boot that slot once.
//! On that boot the firmware measurement must agree with the selection
//! and the persisted request. The store must confirm that every saved
//! collection passed recovery. The API must complete a store read after
//! binding its listener. Once every program init keeps running has
//! run for ten seconds (`node/running`), boot puts the verified slot first
//! in `BootOrder` and copies it to the fallback. If that doesn't happen within two minutes,
//! it reboots, and since `BootNext` lasted one boot, the firmware boots the
//! committed slot again. It doesn't wait on the whole node being ready:
//! that also needs the network and time servers, which an upgrade can't
//! fix, and a good version shouldn't be undone by a bad network.
//!
//! The extensions the new image pins come with it, each staged beside it
//! as `<name>.extension` before the image itself: what goes on an
//! extensions partition, its EROFS image and then its hash tree. Before
//! the image goes to its slot, each is written to the extensions
//! partition the running boot didn't mount (`storage.Extension.v1.state`),
//! so the one in use is never touched, and going back finds it as it was.
//! The new image's pin is what trusts the written one: a wrong or damaged
//! extension simply doesn't match it. So a slot being tried is committed
//! only once every extension its image pins (`/etc/extensions`) is
//! mounted, and every plugin its image declares in one (`/etc/plugins`,
//! with `extension=`) is running (`node.Program.v1.state`), as well as its
//! programs running; otherwise the node goes back. init starts only the
//! programs it can, so `node/running` alone can't say one is missing: a
//! plugin whose extension didn't mount was never started.

mod fetch;
mod held;
mod measured;
mod secureboot;
mod staging;
mod upgrade;

use std::{
    error::Error,
    fs,
    path::Path,
    thread,
    time::{Duration, Instant},
};

use controller::{Controller, Trigger};
use store::{Collection, Key, SOCKET, client::Client};
use syscall::{
    fs::{MountFlags, mount_device},
    inotify::{self, Watch},
    process::Pid,
    signal::{self, Signal},
};

const NAMESPACE: &str = "boot";
/// The boot namespace, as it says what it is.
const BOOT: config::schema::Namespace = config::schema::Namespace::new(
    NAMESPACE,
    "the boot slots, the release each holds, upgrades and their tries, and this disk's boot menu",
);
const SLOT_STATE: &str = "boot.Slot.v1.state";
const STAGED_STATE: &str = "boot.Staged.v1.state";
/// The release this boot runs, with the stamp its organization put beside
/// the image, as the slot it booted keeps it (`release::Shown`):
/// `booted`, which state shows peers when they ask it to attest.
const RELEASE_STATE: &str = "boot.Release.v1.state";
const PARTITION_STATE: (&str, &str) = ("storage", "storage.Partition.v1.state");
const EXTENSION_STATE: (&str, &str) = ("storage", "storage.Extension.v1.state");

/// The extensions partitions, by label, and the pins of the extensions
/// this image carries, one file each, named for the extension.
const EXTENSIONS: [&str; 2] = ["extensions-a", "extensions-b"];
const PINS: &str = "/etc/extensions";
const PROGRAM_STATE: (&str, &str) = ("node", "node.Program.v1.state");

/// The EFI system partition's GPT type.
const ESP: &str = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";

/// Where the EFI partition is mounted: `/efi`, in `/run/node`.
const MOUNT: &str = "/run/node/efi";

/// The slots, and the fallback.
const SLOTS: [&str; 2] = ["A", "B"];
const FALLBACK: &str = "EFI/BOOT/BOOTAA64.EFI";

/// What one boot of the plugin remembers.
struct Boot {
    /// All expected extension programs, even before their mounts appear.
    inventory: plugin::Inventory,
    /// When the plugin started, for how long a new slot has had to show
    /// it works.
    started: Instant,
    /// Whether this boot looked at the last try's record.
    tries_seen: bool,
    /// Whether this boot said it waits for the history's anchor before
    /// looking.
    tries_waited: bool,
    /// Healthy observations count only toward the trial they identify.
    window: staging::TrialWindow,
    /// Whether the fallback has been checked against the committed slot on
    /// this boot.
    fallback_checked: bool,
    /// This boot's image as the firmware measured it into the TPM, in hex.
    measured: Option<String>,
    /// Whether the firmware checked this boot's image's signature, if
    /// UEFI's SecureBoot variable could be read.
    secure_boot: Option<bool>,
    /// Whether it has said the firmware gives no `BootCurrent`.
    said_no_current: bool,
    /// The last refusal takes precedence over any earlier successful upload.
    refused: Option<store::Written>,
    /// Firmware accepted the trial. Retry publishing that outcome before
    /// handling another slot or treating an unfinished try as a crash.
    pending_commit: Option<(&'static str, release::Marker)>,
    /// Whether this boot has looked at the boot menu, which it does once a
    /// boot and after a commit.
    menu_checked: bool,
}

/// Where stored hands over an upgrade's image, and its release.
const ROOT: &str = "/run/node/stage/boot";
const STAGED: &str = "/run/node/stage/boot/ready/staged.efi";
const MANIFEST: &str = "/run/node/stage/boot/ready/staged.manifest";
const SIGNATURE: &str = "/run/node/stage/boot/ready/staged.sig";
/// The release key's certificate, when the release carries it.
const CERTIFICATE: &str = "/run/node/stage/boot/ready/staged.pem";
/// A stamped release's stamp and db's signature over it.
const STAMP: &str = "/run/node/stage/boot/ready/staged.stamp";
const STAMP_SIGNATURE: &str = "/run/node/stage/boot/ready/staged.stamp.sig";
const STAGING: &std::ffi::CStr = c"/run/node/stage/boot";

/// How long the node's programs must all run on a new slot before it is
/// committed, and how long a new slot gets to get there before the plugin
/// goes back to the committed one.
const SETTLE: Duration = Duration::from_secs(10);
const TRY_TIMEOUT: Duration = Duration::from_secs(120);

impl Controller for Boot {
    fn name(&self) -> &str {
        "boot"
    }

    /// The partitions, to find the EFI partition and the extensions
    /// partitions, the extensions, to know which are mounted, the
    /// programs, to know which plugins run, and the history's anchor, to
    /// know the last try's record is back.
    fn inputs(&self) -> Vec<Collection> {
        vec![
            Collection::new(PARTITION_STATE.0, PARTITION_STATE.1),
            Collection::new(EXTENSION_STATE.0, EXTENSION_STATE.1),
            Collection::new(PROGRAM_STATE.0, PROGRAM_STATE.1),
            Collection::of("history.Anchor.v1.state"),
        ]
    }

    /// Its observed state's fields, each a fact or a measurement.
    fn described(&self) -> Vec<(Collection, String)> {
        vec![
            (
                Collection::of(SLOT_STATE),
                SLOTS_DESCRIBED.published(&[(config::schema::About::Line, "Boot")], SLOT_MARKS),
            ),
            (
                Collection::of(STAGED_STATE),
                STAGED_DESCRIBED.published(&[], &[]),
            ),
            (
                Collection::of(RELEASE_STATE),
                RELEASED.published(
                    &[(config::schema::About::Line, "Release")],
                    &[
                        ("release", config::schema::Mark::Shown, "yes"),
                        ("image", config::schema::Mark::Shown, "yes"),
                    ],
                ),
            ),
            (
                Collection::new(NAMESPACE, &config::prerequisite::r#type(NAMESPACE)),
                config::prerequisite::DESCRIBED.published(&[], config::prerequisite::MARKS),
            ),
        ]
    }

    // A clean menu can mean that a previous boot removed an entry.
    // Recovery must have a writer even when this boot removes nothing
    // and no slot is on trial. Both histories follow the controller's
    // connection, including when it reconnects after an error.
    fn persisted(&self) -> Vec<(Collection, String)> {
        vec![
            (Collection::of(REMOVED), REMOVALS.published(&[], &[])),
            (
                Collection::of(TRY),
                TRIED.published(
                    &[(config::schema::About::Line, "Upgrade")],
                    &[
                        ("phase", config::schema::Mark::Shown, "yes"),
                        ("phase", config::schema::Mark::Good, "committed"),
                        ("phase", config::schema::Mark::Bad, "went-back,failed"),
                        ("why", config::schema::Mark::Shown, "yes"),
                        ("last-seen", config::schema::Mark::Shown, "yes"),
                        (
                            "last-seen",
                            config::schema::Mark::Unit,
                            config::schema::UNIX_SECONDS,
                        ),
                    ],
                ),
            ),
        ]
    }

    fn unmarked(&self) -> Vec<Collection> {
        [REMOVED, TRY]
            .map(|name| Collection::new(NAMESPACE, name))
            .to_vec()
    }

    /// Runs again when stored stages an image, and every two seconds, to
    /// see how a slot being tried is doing.
    fn start(&mut self, trigger: Trigger) {
        let staged = trigger.clone();
        thread::spawn(move || {
            let events = inotify::CLOSE_WRITE | inotify::MOVED_TO;
            let watch = fs::create_dir_all(ROOT)
                .map_err(|err| err.to_string())
                .and_then(|()| Watch::new(STAGING, events).map_err(|err| err.to_string()));
            match watch {
                Ok(mut watch) => while watch.wait().is_ok() && staged.pull() {},
                Err(err) => println!("boot: watching for upgrades failed: {err}"),
            }
        });
        thread::spawn(move || {
            while trigger.pull() {
                thread::sleep(Duration::from_secs(2));
            }
        });
    }

    fn reconcile(&mut self, store: &mut Client) -> Result<(), Box<dyn Error>> {
        // Take the previous interval out before the first fallible read.
        // If we lose contact with the store or cannot identify this boot,
        // an early return must leave the next observation starting at zero.
        let mut window = std::mem::take(&mut self.window);
        BOOT.describe(store, &[])?;
        self.prerequisites(store)?;
        let Some(partition) = esp(store)? else {
            return Ok(());
        };
        let guard = staging::slots()?;
        mount(&partition.0)?;
        let _ = ESP_GUID.set(efi::guid(&partition.1.uuid));

        let current =
            efi::read("BootCurrent")?.and_then(|data| efi::numbers(&data).first().copied());
        if current.is_none() && !self.said_no_current {
            self.said_no_current = true;
            println!(
                "boot: THE FIRMWARE GIVES NO BootCurrent: which slot booted can't be known, so none commits"
            );
        }
        // Every slot with an image gets an entry.
        let mut slots = Vec::new();
        for slot in SLOTS {
            let file = format!("\\EFI\\NODE\\{slot}.EFI");
            if !Path::new(MOUNT)
                .join(format!("EFI/NODE/{slot}.EFI"))
                .exists()
            {
                continue;
            }
            let entry = match entry_for(&file)? {
                Some(entry) => entry,
                None => {
                    let entry = new_entry(slot, &partition.1, &file)?;
                    println!("boot: made Boot{entry:04X} for slot {slot}");
                    entry
                }
            };
            slots.push((slot, file, entry));
        }
        if slots.is_empty() {
            return Ok(());
        }
        let mut order = efi::read("BootOrder")?
            .map(|data| efi::numbers(&data))
            .unwrap_or_default();

        // Only a first installation can identify its sole slot without
        // an order. Guessing A with two images could commit a failed trial.
        let committed = order
            .iter()
            .find_map(|number| slots.iter().find(|(_, _, entry)| entry == number))
            .or_else(|| (slots.len() == 1).then_some(&slots[0]))
            .ok_or("firmware identifies no committed slot among the installed images")?
            .clone();
        if !self.fallback_checked
            && slots.len() > 1
            && current.is_some_and(|n| !slots.iter().any(|(_, _, e)| *e == n))
        {
            // An unrelated BootCurrent alone cannot identify the fallback.
            let image = fs::read(Path::new(MOUNT).join(format!("EFI/NODE/{}.EFI", committed.0)))?;
            let shown = release::Shown::decode(&fs::read_to_string(
                Path::new(MOUNT).join(release::Shown::file(committed.0)),
            )?)?;
            let expected = staging::verify(&image, &shown)?;
            if self.measured.is_none()
                || expected.measurement().strip_prefix("sha256:") != self.measured.as_deref()
            {
                return Err("the measured fallback does not identify the committed slot".into());
            }
        }
        if order.first() != Some(&committed.2) {
            order.retain(|number| *number != committed.2);
            order.insert(0, committed.2);
            let data: Vec<u8> = order.iter().flat_map(|n| n.to_le_bytes()).collect();
            efi::write("BootOrder", &data)?;
            println!("boot: slot {} is first in BootOrder", committed.0);
        }

        self.finish_commit(store)?;

        // A release: stage it on the slot that isn't committed, unless a
        // slot is being tried, whose slot that is.
        if Path::new(ROOT).join("ready").exists() {
            let trying = current.is_some_and(|entry| entry != committed.2)
                && slots.iter().any(|(_, _, e)| current == Some(*e));
            self.refused = guard.stage(store, &partition.1, committed.0, trying)?;
        }

        // A trial needs both a recovered snapshot and a stable run of
        // the measured selection. Losing either restarts the interval.
        let mut committed = committed;
        if let Some(trying) = slots
            .iter()
            .find(|(_, _, entry)| current == Some(*entry) && *entry != committed.2)
        {
            let conditions = store.conditions(Some("node"))?;
            let programs = conditions
                .iter()
                .any(|condition| condition.name == "running" && condition.status);
            let mounted = mounted_partitions(store)?.is_some();
            let stopped = plugins_stopped(store, &self.inventory)?;
            let trial = guard.trial(store, trying, self.measured.as_deref(), &window);
            let restored = store::client::Restored::check(&conditions);
            let management = store
                .conditions(Some("api"))?
                .iter()
                .any(|condition| condition.name == "connected" && condition.status);
            let running = programs && management && mounted && stopped.is_empty();
            // Why it hasn't committed yet, kept as it goes, so the boot
            // after shows it if it goes back.
            let mut why = Vec::new();
            if let Err(error) = &trial {
                why.push(error.to_string());
            }
            if let Err(error) = &restored {
                why.push(error.clone());
            }
            if !management {
                why.push("api/connected: waiting for the API to complete a store read".to_owned());
            }
            if !programs {
                why.push(
                    conditions
                        .iter()
                        .find(|condition| condition.name == "running")
                        .map_or_else(
                            || "node/running isn't set".to_owned(),
                            |condition| format!("node/running: {}", condition.reason),
                        ),
                );
            }
            if !mounted {
                why.push("the extensions its image pins aren't all mounted".to_owned());
            }
            for plugin in &stopped {
                why.push(format!("its plugin {plugin} isn't running"));
            }
            let identity = trial
                .as_ref()
                .ok()
                .map(|verified| verified.identity().clone())
                .or_else(|| guard.attempted(trying.0));
            let recorded = Self::tried(store, trying.0, "trying", &why, identity.as_ref());
            if let Err(err) = &recorded {
                why.push(format!("the trial could not be recorded: {err}"));
            }
            let verified = window.observe(trial.ok(), restored.ok(), running && recorded.is_ok());
            self.window = window;
            if let Some(verified) = verified {
                let identity = verified.commit(&mut order)?;
                self.pending_commit = Some((trying.0, identity));
                committed = trying.clone();
                self.fallback_checked = false;
                self.menu_checked = false;
                self.finish_commit(store)?;
            } else if self.started.elapsed() >= TRY_TIMEOUT {
                let missing = if why.is_empty() {
                    "a stable trial".to_owned()
                } else {
                    why.join(", ")
                };
                println!(
                    "boot: slot {} did not pass its trial ({missing}); going back to slot {}",
                    trying.0, committed.0
                );
                // An unhealthy trial may have lost history itself. Try to
                // save its diagnosis, but never trap the node in the trial.
                let recorded = Self::tried(store, trying.0, "went-back", &why, identity.as_ref())
                    .and_then(|()| {
                        let row = store
                            .get(&Key::of(TRY, trying.0))?
                            .ok_or("the rollback record disappeared")?;
                        config::handoff::rollback(store, &row)
                    });
                if let Err(err) = recorded {
                    println!(
                        "boot: rollback history unconfirmed, returning to the committed slot for safety: {err}"
                    );
                }
                signal::send(Pid::INIT, Signal::INT)?;
                return Ok(());
            }
        }

        // Not trying a slot: a try left saying it was trying never got as
        // far as going back on its own, as after a crash or a power cut.
        // The try is a persisted record, which the history puts back before
        // it puts its anchor: only then is a missing try really missing.
        let on_trial = slots
            .iter()
            .any(|(_, _, entry)| current == Some(*entry) && *entry != committed.2);
        if !self.tries_seen && !on_trial {
            if store.get(&Key::only("history.Anchor.v1.state"))?.is_some() {
                println!("boot: the history's anchor is back, and with it any try it keeps");
                Self::after_try(store)?;
                self.tries_seen = true;
            } else if !self.tries_waited {
                println!("boot: the last try's record waits for the history's anchor");
                self.tries_waited = true;
            }
        }

        // Only prune a committed menu, after the store has recovered the
        // entries we removed before. A lookup before that point could
        // mistake an entry recreated by the firmware for a new stray.
        if !self.menu_checked
            && current.is_some()
            && !on_trial
            && store::client::Restored::check(&store.conditions(Some("node"))?).is_ok()
        {
            let keep: Vec<u16> = slots.iter().map(|(_, _, entry)| *entry).collect();
            Self::menu(store, &partition.1, &keep);
            self.menu_checked = true;
        }

        // The fallback is always the committed slot's copy. Reading both
        // takes a while, so once a boot, and after a commit.
        if !self.fallback_checked {
            let image = Path::new(MOUNT).join(format!("EFI/NODE/{}.EFI", committed.0));
            let fallback = Path::new(MOUNT).join(FALLBACK);
            if fs::read(&fallback).ok() != Some(fs::read(&image)?) {
                fs::copy(&image, &fallback)?;
                syscall::fs::sync();
                println!("boot: the fallback is slot {} again", committed.0);
            }
            self.fallback_checked = true;
        }

        let observed: Vec<(String, store::Written)> = slots
            .iter()
            .map(|(slot, file, entry)| {
                // Booted: from its own entry; or, from an entry that is no
                // slot's (the firmware's for the fallback, as a disk's first
                // boot or firmware that forgot its entries does), the
                // committed slot, whose copy the fallback is. With no
                // `BootCurrent`, none.
                let booted = current == Some(*entry)
                    || current.is_some_and(|current| {
                        *entry == committed.2 && !slots.iter().any(|(_, _, e)| *e == current)
                    });
                let mut lines = vec![
                    (config::field!(SLOTS_DESCRIBED, "file"), file.to_string()),
                    (
                        config::field!(SLOTS_DESCRIBED, "entry"),
                        format!("Boot{entry:04X}"),
                    ),
                    (
                        config::field!(SLOTS_DESCRIBED, "committed"),
                        (*entry == committed.2).to_string(),
                    ),
                    (
                        config::field!(SLOTS_DESCRIBED, "booted"),
                        booted.to_string(),
                    ),
                ];
                if let (Some(measured), true) = (&self.measured, booted) {
                    lines.push((
                        config::field!(SLOTS_DESCRIBED, "measured"),
                        format!("sha256:{measured}"),
                    ));
                }
                if let (Some(on), true) = (self.secure_boot, booted) {
                    lines.push((
                        config::field!(SLOTS_DESCRIBED, "secure-boot"),
                        on.to_string(),
                    ));
                }
                lines.push((
                    config::field!(SLOTS_DESCRIBED, "trying"),
                    (booted && *entry != committed.2).to_string(),
                ));
                let spec = SLOTS_DESCRIBED.write(&lines, "kernel");
                ((*slot).to_owned(), spec)
            })
            .collect();
        publish(store, &observed)?;

        // The release this boot runs: its slot's, or on a boot from the
        // fallback, the committed slot's, whose copy it is.
        let booted = slots
            .iter()
            .find(|(_, _, entry)| current == Some(*entry))
            .unwrap_or(&committed);
        let file = Path::new(MOUNT).join(release::Shown::file(booted.0));
        let shown = fs::read_to_string(&file)
            .ok()
            .and_then(|text| {
                release::Shown::decode(&text)
                    .inspect_err(|why| println!("boot: {} isn't a release: {why}", file.display()))
                    .ok()
            })
            .and_then(|shown| {
                let stamp = release::Stamp::decode(&String::from_utf8_lossy(&shown.stamp));
                let mut lines = Vec::new();
                if let Some(stamp) = &stamp {
                    lines.push((config::field!(RELEASED, "release"), stamp.release.clone()));
                    lines.push((config::field!(RELEASED, "image"), stamp.image.name.clone()));
                }
                for (name, value) in shown.fields() {
                    lines.push((RELEASED.named(name)?, value));
                }
                Some(RELEASED.write(&lines, &::store::Key::of(SLOT_STATE, booted.0).to_string()))
            });
        let key = Key::of(RELEASE_STATE, "booted");
        match (store.get(&key)?, shown) {
            (None, Some(spec)) => drop(store.create(key, spec)?),
            (Some(old), Some(spec)) if old.spec != spec.to_bytes() => {
                drop(store.update(&key, old.version, spec)?);
            }
            (Some(old), None) => store.delete(&key, old.version)?,
            _ => {}
        }

        // What's staged: the release on the slot that isn't committed, or
        // the last one refused.
        let staged = self.refused.clone().or_else(|| {
            SLOTS
                .iter()
                .filter(|slot| **slot != committed.0)
                .find_map(|slot| {
                    let path = marker(slot);
                    let text = fs::read_to_string(&path).ok()?;
                    let staged = release::Marker::decode(&text)
                        .inspect_err(|why| {
                            println!("boot: {} isn't a marker: {why}", path.display())
                        })
                        .ok()?;
                    let mut lines = vec![
                        (config::field!(STAGED_DESCRIBED, "image"), staged.image),
                        (
                            config::field!(STAGED_DESCRIBED, "measurement"),
                            staged.measurement,
                        ),
                        (
                            config::field!(STAGED_DESCRIBED, "transfer"),
                            staged.transfer,
                        ),
                        (config::field!(STAGED_DESCRIBED, "slot"), (*slot).to_owned()),
                    ];
                    if !staged.release.is_empty() {
                        lines.insert(
                            0,
                            (config::field!(STAGED_DESCRIBED, "release"), staged.release),
                        );
                    }
                    Some(STAGED_DESCRIBED.write(&lines, "kernel"))
                })
        });
        let key = Key::only(STAGED_STATE);
        match (store.get(&key)?, staged) {
            (None, Some(spec)) => drop(store.create(key, spec)?),
            (Some(old), Some(spec)) if old.spec != spec.to_bytes() => {
                drop(store.update(&key, old.version, spec)?);
            }
            (Some(old), None) => store.delete(&key, old.version)?,
            _ => {}
        }
        Ok(())
    }
}

/// Boot's state types, described.
const SLOTS_DESCRIBED: config::schema::Described = config::schema::Described::new(
    SLOT_STATE,
    "one of the node's two boot slots, an image on the EFI partition, and how it stands",
    SLOT_FIELDS,
);

const STAGED_DESCRIBED: config::schema::Described = config::schema::Described::new(
    STAGED_STATE,
    "a release sent to the node and written to the slot not committed, waiting to be booted",
    STAGED_FIELDS,
);

const RELEASED: config::schema::Described = config::schema::Described::new(
    RELEASE_STATE,
    "the release the booted slot keeps, as the node shows it to its peers",
    RELEASE_FIELDS,
);

const TRIED: config::schema::Described = config::schema::Described::new(
    TRY,
    "a slot being tried after an upgrade, what it waits on, and whether it committed or went back",
    TRY_FIELDS,
);

/// Each entry the boot menu lost, by its `Boot####` name, a persisted
/// record: `label`, `target` (the partition's GUID and file it booted),
/// `phase` (removed; left, when the firmware added it again after its
/// removal, so it isn't fought; or failed, with `why`).
const REMOVED: &str = "boot.Removed.v1.state";

const REMOVALS: config::schema::Described = {
    use config::schema::{Described, Nature, Observed, Shape};
    Described::new(
        REMOVED,
        "an entry the boot menu lost because it booted this disk but no slot of it: the menu is the slots alone",
        &[
            Observed {
                name: "label",
                shape: Shape::Text,
                nature: Nature::Fact,
                description: "the entry's label, as the firmware showed it",
            },
            Observed {
                name: "target",
                shape: Shape::Text,
                nature: Nature::Fact,
                description: "what it booted: the partition's GUID, then its file if it named one",
            },
            Observed {
                name: "phase",
                shape: Shape::Choice(&["removed", "left", "failed"]),
                nature: Nature::Fact,
                description: "removed; left, once the firmware added it again after its removal; or failed",
            },
            Observed {
                name: "why",
                shape: Shape::Text,
                nature: Nature::Fact,
                description: "why the removal failed",
            },
        ],
    )
};

/// Where a slot's staged release is said: `\EFI\NODE\<slot>.release`.
fn marker(slot: &str) -> std::path::PathBuf {
    Path::new(MOUNT).join(format!("EFI/NODE/{slot}.release"))
}

impl Boot {
    /// What boot needs from the machine before an install
    /// (`config::prerequisite`): Secure Boot on, a warning, since an image
    /// runs without it, but the disk keys are sealed to its state.
    fn prerequisites(&self, store: &mut Client) -> Result<(), Box<dyn Error>> {
        let why = match self.secure_boot {
            Some(true) => None,
            Some(false) => Some(
                "Secure Boot is off: the disk keys are sealed to that, so turning it on later means installing again",
            ),
            None => Some("UEFI's SecureBoot variable couldn't be read"),
        };
        let spec = config::prerequisite::spec(
            self.secure_boot == Some(true),
            false,
            "Secure Boot on, with the organization's keys enrolled",
            why,
            "kernel",
        );
        let key = Key::new(
            NAMESPACE,
            &config::prerequisite::r#type(NAMESPACE),
            "secure-boot",
        );
        match store.get(&key)? {
            None => drop(store.create(key, spec)?),
            Some(old) if old.spec != spec.to_bytes() => {
                drop(store.update(&key, old.version, spec)?);
            }
            Some(_) => {}
        }
        Ok(())
    }
}

/// Whether `image` is something UEFI on this machine can start: a PE file
/// for arm64. Its signature is checked by the firmware, once Secure Boot
/// is on.
fn check_image(image: &[u8]) -> Result<(), String> {
    if image.get(..2) != Some(b"MZ") {
        return Err("it is not a PE file".to_owned());
    }
    let at = image
        .get(0x3c..0x40)
        .map(|bytes| u32::from_le_bytes(bytes.try_into().expect("4 bytes")) as usize)
        .ok_or("it is cut short")?;
    if image.get(at..at + 4) != Some(b"PE\0\0") {
        return Err("it is not a PE file".to_owned());
    }
    match image.get(at + 4..at + 6) {
        Some([0x64, 0xaa]) => Ok(()),
        _ => Err("it is not for arm64".to_owned()),
    }
}

/// Each slot's last try, a persisted record: `phase` (trying, committed,
/// went-back, or failed: a try that never said it went back), a `why=`
/// line for each thing it was waiting on, and `last-seen=`, when it last
/// wrote.
const TRY: &str = "boot.Try.v1.state";

/// A try's fields.
const TRY_FIELDS: &[config::schema::Observed] = {
    use config::schema::{Nature::Fact, Observed, Shape};
    const fn field(name: &'static str, description: &'static str) -> Observed {
        Observed {
            name,
            shape: Shape::Text,
            nature: Fact,
            description,
        }
    }
    &[
        field(
            "phase",
            "trying, committed, went-back, or failed: a try that never said it went back",
        ),
        Observed {
            name: "why",
            shape: Shape::List(&Shape::Text),
            nature: Fact,
            description: "each thing it was waiting on",
        },
        field("last-seen", "when it last wrote"),
        field("trial", "the originating boot and upgrade request"),
        field("image", "the selected project's image hash"),
        field("measurement", "the selected stamp's Authenticode digest"),
        field("transfer", "the delivery selected by this request"),
    ]
};

impl Boot {
    /// Leaves this disk's boot menu with its slots' entries alone, `keep`:
    /// removes each other entry booting from its EFI partition, or from
    /// where it is if that partition no longer exists, such as a stale
    /// slot's or an earlier install's (`efi::strays`). The firmware's own
    /// entry for the default file stays, after the committed slot in
    /// `BootOrder`, and so does that file, the committed slot's copy, so
    /// firmware that forgets every entry still boots it. Another device's
    /// entries stay. Each removal is recorded; one the firmware adds again
    /// after it is left, and said so, once. A variable that won't write is
    /// recorded and passed over. Nothing is written when nothing changes.
    fn menu(store: &mut Client, esp: &efi::Partition, keep: &[u16]) {
        let entries = match efi::listed() {
            Ok(entries) => entries,
            Err(err) => {
                println!("boot: reading the boot entries failed: {err}");
                return;
            }
        };
        let partitions = match store.list(&Collection::of("storage.Partition.v1.state")) {
            Ok(partitions) => partitions,
            Err(err) => {
                println!(
                    "boot: cannot check which partitions exist, leaving the menu alone: {err}"
                );
                return;
            }
        };
        let present: Vec<[u8; 16]> = partitions
            .iter()
            .filter_map(|record| store::Read::of(&record.spec).get("partuuid").map(efi::guid))
            .collect();
        let ours = (efi::guid(&esp.uuid), esp.number, esp.start, esp.blocks);
        let strays: Vec<efi::Entry> = efi::strays(&entries, &ours, &present, keep)
            .into_iter()
            .cloned()
            .collect();
        if strays.is_empty() {
            return;
        }
        let mut gone = Vec::new();
        for stray in strays {
            let name = format!("Boot{:04X}", stray.number);
            let target = format!(
                "{}{}",
                stray
                    .partition
                    .map(|(guid, ..)| efi::uuid(&guid))
                    .unwrap_or_default(),
                stray
                    .file
                    .as_deref()
                    .map(|file| format!(" {file}"))
                    .unwrap_or_default()
            );
            let key = Key::of(REMOVED, &name);
            let before = match store.get(&key) {
                Ok(before) => before,
                Err(err) => {
                    println!("boot: cannot check earlier removals of {name}, leaving it: {err}");
                    continue;
                }
            };
            let was = before.as_ref().map(|record| store::Read::of(&record.spec));
            let same = was.as_ref().is_some_and(|read| {
                read.get("label") == Some(stray.label.as_str())
                    && read.get("target") == Some(target.as_str())
            });
            let (phase, why) = match was.as_ref().and_then(|read| read.get("phase")) {
                // Removed once and back: the firmware's to keep.
                Some("removed") if same => {
                    println!(
                        "boot: the firmware added {name} ({}) again after its removal; leaving it",
                        stray.label
                    );
                    ("left", String::new())
                }
                Some("left") if same => continue,
                _ => match efi::remove(&name) {
                    Ok(()) => {
                        println!(
                            "boot: removed {name} ({}, {target}): it boots this disk but no slot",
                            stray.label
                        );
                        gone.push(stray.number);
                        ("removed", String::new())
                    }
                    Err(err) => {
                        println!("boot: removing {name} ({}) failed: {err}", stray.label);
                        ("failed", err.to_string())
                    }
                },
            };
            let mut lines = vec![
                (config::field!(REMOVALS, "label"), stray.label.clone()),
                (config::field!(REMOVALS, "target"), target),
                (config::field!(REMOVALS, "phase"), phase.to_owned()),
            ];
            if !why.is_empty() {
                lines.push((config::field!(REMOVALS, "why"), why));
            }
            let spec = REMOVALS.write(&lines, "kernel");
            let written = match before {
                Some(record) => store.update(&key, record.version, spec).map(drop),
                None => store.create(key, spec).map(drop),
            };
            if let Err(err) = written {
                println!("boot: recording {name}'s removal failed: {err}");
            }
        }
        if let Err(err) = efi::unorder(&gone) {
            println!("boot: taking the removed entries out of BootOrder failed: {err}");
        }
    }

    fn finish_commit(&mut self, store: &mut Client) -> Result<(), Box<dyn Error>> {
        if let Some((slot, identity)) = self.pending_commit.clone() {
            Self::tried(store, slot, "committed", &[], Some(&identity))?;
            println!("boot: slot {slot} works; committed it");
            self.pending_commit = None;
            // The committed slot is no longer a staged candidate.
            fs::remove_file(marker(slot))?;
            syscall::fs::sync();
        }
        Ok(())
    }

    /// Records slot `slot`'s try as `phase`, waiting on `why`, when it
    /// changed.
    fn tried(
        store: &mut Client,
        slot: &str,
        phase: &str,
        why: &[String],
        identity: Option<&release::Marker>,
    ) -> Result<(), Box<dyn Error>> {
        let seen = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let mut lines = vec![(config::field!(TRIED, "phase"), phase.to_owned())];
        lines.extend(
            why.iter()
                .map(|line| (config::field!(TRIED, "why"), line.clone())),
        );
        let key = Key::of(TRY, slot);
        let old = store.get(&key)?;
        if let Some(staged) = identity
            && let Some(trial) = &staged.trial
        {
            lines.extend([
                (config::field!(TRIED, "trial"), trial.clone()),
                (config::field!(TRIED, "image"), staged.image.clone()),
                (
                    config::field!(TRIED, "measurement"),
                    staged.measurement.clone(),
                ),
                (config::field!(TRIED, "transfer"), staged.transfer.clone()),
            ]);
        } else if phase == "failed"
            && let Some(old) = &old
        {
            // A crash is attributed to the trial that was in progress,
            // even if the slot has already received another transfer.
            lines.extend(TRIED.fields_in(&old.spec).into_iter().filter(|(field, _)| {
                matches!(
                    TRIED.name(*field),
                    "trial" | "image" | "measurement" | "transfer"
                )
            }));
        }
        let spec = TRIED.write(&lines, "kernel");
        // Rewritten when what it says changes, not every look.
        let same = old.as_ref().is_some_and(|old| {
            let mut was = store::Read::of(&old.spec);
            was.values.retain(|(name, _)| name != "last-seen");
            was.fields() == spec.fields()
        });
        if same {
            return Ok(());
        }
        lines.push((config::field!(TRIED, "last-seen"), seen.to_string()));
        let spec = TRIED.write(&lines, "kernel");
        match old {
            None => store.create(key, spec)?,
            Some(old) => store.update(&key, old.version, spec)?,
        };
        Ok(())
    }

    /// On a boot that tries no slot: a try still saying `trying` never got
    /// to go back itself; it's said to have failed, with what it was last
    /// waiting on, or that it never got far enough to say.
    fn after_try(store: &mut Client) -> Result<(), Box<dyn Error>> {
        let tries = store.list(&Collection::of(TRY))?;
        for record in tries {
            let read = store::Read::of(&record.spec);
            if read.get("phase") != Some("trying") {
                continue;
            }
            let mut why: Vec<String> = read.all("why").map(str::to_owned).collect();
            if why.is_empty() {
                why.push("the try never got far enough to say what it was waiting on, as when its kernel or init fails".to_owned());
            }
            println!(
                "boot: slot {}'s try failed: {}",
                record.key.id,
                why.join("; ")
            );
            let id = record.key.id.clone();
            Self::tried(store, &id, "failed", &why, None)?;
        }
        Ok(())
    }
}

/// The extensions staged with an upgrade: each one's name and file.
fn staged_extensions() -> std::io::Result<Vec<(String, std::path::PathBuf)>> {
    let dir = Path::new(STAGED).parent().expect("a directory");
    let mut staged = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| std::io::Error::other("a staged file name isn't text"))?;
        if let Some(name) = name.strip_suffix(".extension") {
            staged.push((name.to_owned(), entry.path()));
        }
    }
    staged.sort();
    Ok(staged)
}

/// Copy each extension to its pinned offset on an unused partition. The
/// readback checks the transfer to disk. At boot dm-verity checks what
/// those bytes mean against the root in the measured image.
fn write_extensions(store: &mut Client, image: &[u8]) -> Result<(), String> {
    let staged = staged_extensions().map_err(|err| format!("listing staged extensions: {err}"))?;
    if staged.is_empty() {
        return Ok(());
    }
    let pins = release::pins(image).map_err(|err| format!("the image's pins: {err}"))?;
    let field = |spec: &[u8], key: &str| store::Read::of(spec).get(key).map(str::to_owned);
    let err = |err: store::client::Error| format!("reading the store: {err}");
    let in_use = mounted_partitions(store)
        .map_err(|e| e.to_string())?
        .ok_or("cannot identify the partitions holding the running extensions")?;
    let Some(label) = EXTENSIONS
        .into_iter()
        .find(|label| !in_use.iter().any(|used| used == label))
    else {
        return Err("both extensions partitions are in use".to_owned());
    };
    let path = store
        .list(&Collection::new(PARTITION_STATE.0, PARTITION_STATE.1))
        .map_err(err)?
        .iter()
        .find(|partition| field(&partition.spec, "partlabel").as_deref() == Some(label))
        .and_then(|partition| field(&partition.spec, "path"))
        .ok_or_else(|| format!("this disk has no {label} partition"))?;
    for (name, file) in staged {
        let pin = pins.iter().find(|pin| pin.name == name).ok_or_else(|| {
            format!("it brings the extension {name}, which its image doesn't pin")
        })?;
        let bytes = fs::read(&file).map_err(|err| format!("reading extension {name}: {err}"))?;
        if (bytes.len() as u64) < pin.length() {
            return Err(format!("the extension {name} is shorter than its pin says"));
        }
        if bytes.len() as u64 > pin.length() {
            return Err(format!(
                "the extension {name} is longer than its pin says, {} bytes",
                pin.length()
            ));
        }
        let write = || -> std::io::Result<()> {
            use std::io::{Read, Seek, SeekFrom, Write};
            let mut device = fs::OpenOptions::new().read(true).write(true).open(&path)?;
            let room = device.seek(SeekFrom::End(0))?;
            if pin
                .offset
                .checked_add(bytes.len() as u64)
                .is_none_or(|end| end > room)
            {
                return Err(std::io::Error::other(format!(
                    "it is {} bytes from {}, and {label} holds {room}",
                    bytes.len(),
                    pin.offset
                )));
            }
            device.seek(SeekFrom::Start(pin.offset))?;
            device.write_all(&bytes)?;
            device.sync_all()?;
            device.seek(SeekFrom::Start(pin.offset))?;
            staging::compare(device.take(bytes.len() as u64), &bytes)
        };
        write().map_err(|err| format!("writing extension {name} to {label}: {err}"))?;
        println!(
            "boot: wrote extension {name} to {label}, from {}",
            pin.offset
        );
    }
    Ok(())
}

/// A missing report cannot make a running partition safe to overwrite.
/// Use the same test before staging and before committing a trial.
fn mounted_partitions(store: &mut Client) -> Result<Option<Vec<String>>, Box<dyn Error>> {
    let mut pinned = Vec::new();
    match fs::read_dir(PINS) {
        Ok(entries) => {
            for entry in entries {
                pinned.push(
                    entry?
                        .file_name()
                        .into_string()
                        .map_err(|_| "invalid extension pin name")?,
                );
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(err.into()),
    }
    let extensions = store.list(&Collection::new(EXTENSION_STATE.0, EXTENSION_STATE.1))?;
    Ok(protected_partitions(&pinned, &extensions))
}

fn protected_partitions(pinned: &[String], extensions: &[store::Record]) -> Option<Vec<String>> {
    let mut in_use = Vec::new();
    let mut mounted = Vec::new();
    for extension in extensions {
        let read = store::Read::of(&extension.spec);
        if read.get("mount").is_some() {
            let label = read.get("partition")?;
            if !EXTENSIONS.contains(&label) {
                return None;
            }
            in_use.push(label.to_owned());
            mounted.push(extension.key.id.clone());
        }
    }
    pinned
        .iter()
        .all(|name| mounted.contains(name))
        .then_some(in_use)
}

/// The plugins this image declares in an extension that aren't running,
/// by name: a slot is committed only once there are none.
fn plugins_stopped(
    store: &mut Client,
    inventory: &plugin::Inventory,
) -> Result<Vec<String>, Box<dyn Error>> {
    let mut declared: Vec<_> = inventory
        .programs()
        .iter()
        .filter(|program| program.extension.is_some())
        .map(|program| program.name.clone())
        .collect();
    let running: Vec<String> = store
        .list(&Collection::new(PROGRAM_STATE.0, PROGRAM_STATE.1))?
        .into_iter()
        .filter(|program| store::Read::of(&program.spec).get("state") == Some("running"))
        .map(|program| program.key.id)
        .collect();
    declared.retain(|name| !running.contains(name));
    Ok(declared)
}

fn esp(store: &mut Client) -> Result<Option<(String, efi::Partition)>, Box<dyn Error>> {
    // Only the boot disk's, which init found by the UEFI stub's record and
    // the kernel's own /sys before any program started, never what was
    // published: another disk's EFI partition, such as a USB stick's or an
    // NVMe's on a network boot, is left alone, and with no boot disk known,
    // none is mounted.
    let block = Path::new(disk::BLOCK);
    let Some(boot) = disk::resolved().flatten() else {
        return Ok(None);
    };
    for partition in store.list(&Collection::new(PARTITION_STATE.0, PARTITION_STATE.1))? {
        let spec = String::from_utf8_lossy(&partition.spec).into_owned();
        let read = store::Read::of(spec.as_bytes());
        let field = |key: &str| read.get(key).map(str::to_owned);
        if field("parttype").as_deref() != Some(ESP) {
            continue;
        }
        let on_boot_disk = field("path")
            .and_then(|path| path.strip_prefix("/dev/").map(str::to_owned))
            .and_then(|name| disk::disk_of(block, &name));
        if on_boot_disk.as_deref() != Some(boot.as_str()) {
            continue;
        }
        let number = |key: &str| field(key).and_then(|value| value.parse::<u64>().ok());
        let (Some(device), Some(uuid), Some(n), Some(start), Some(size)) = (
            field("path"),
            field("partuuid"),
            number("number"),
            number("start"),
            number("size"),
        ) else {
            continue;
        };
        return Ok(Some((
            device,
            efi::Partition {
                number: n as u32,
                start: start / 512,
                blocks: size / 512,
                uuid,
            },
        )));
    }
    Ok(None)
}

/// Mounts the EFI partition at `MOUNT`, unless it is already.
fn mount(device: &str) -> Result<(), Box<dyn Error>> {
    let mounts = fs::read_to_string("/proc/mounts")?;
    if mounts
        .lines()
        .any(|line| line.split(' ').nth(1) == Some(MOUNT))
    {
        return Ok(());
    }
    fs::create_dir_all(MOUNT)?;
    let source = std::ffi::CString::new(device)?;
    let target = std::ffi::CString::new(MOUNT)?;
    let flags = MountFlags::NOSUID
        .union(MountFlags::NODEV)
        .union(MountFlags::NOEXEC);
    mount_device(&source, c"vfat", &target, flags, None)?;
    Ok(())
}

/// The boot disk's EFI partition's unique GUID, as a boot entry holds it,
/// once found: it doesn't change while the node runs.
static ESP_GUID: std::sync::OnceLock<[u8; 16]> = std::sync::OnceLock::new();

/// The entry that boots `file` from this boot disk's EFI partition.
fn entry_for(file: &str) -> Result<Option<u16>, Box<dyn Error>> {
    match ESP_GUID.get() {
        Some(esp) => Ok(efi::entry_for(file, esp)?),
        None => Ok(None),
    }
}

/// An entry for `slot`, booting `file` from `partition`: a stale one's
/// number if there is one, else a free one.
fn new_entry(slot: &str, partition: &efi::Partition, file: &str) -> Result<u16, Box<dyn Error>> {
    let esp = efi::guid(&partition.uuid);
    if let Some(stale) = efi::stale_entry_for(file, &esp)? {
        println!(
            "boot: Boot{stale:04X} names slot {slot} on another partition, which the firmware can't find; pointing it at this disk's"
        );
    }
    let (entry, _) = efi::slot_entry(&format!("Slot {slot}"), partition, file)?;
    Ok(entry)
}

/// Makes the published slots exactly `observed`.
fn publish(
    store: &mut Client,
    observed: &[(String, store::Written)],
) -> Result<(), Box<dyn Error>> {
    for (slot, spec) in observed {
        let key = Key::of(SLOT_STATE, slot);
        match store.get(&key)? {
            None => drop(store.create(key, spec.clone())?),
            Some(old) if old.spec != spec.to_bytes() => {
                drop(store.update(&key, old.version, spec.clone())?);
            }
            Some(_) => {}
        }
    }
    for old in store.list(&Collection::of(SLOT_STATE))? {
        if !observed.iter().any(|(slot, _)| *slot == old.key.id) {
            store.delete(&old.key, old.version)?;
        }
    }
    Ok(())
}

fn main() {
    let inventory = plugin::Inventory::load().unwrap_or_else(|why| {
        println!("boot: refusing the program inventory: {why}");
        std::process::exit(1)
    });
    // Whether the firmware checked this image's signature before starting
    // it: UEFI's SecureBoot variable, one byte.
    // Read once, through trust, and published on the slot booted, so
    // nothing else reads the variable.
    let secure_boot = match efi::read("SecureBoot") {
        Ok(Some(on)) if on == [1] => {
            println!("boot: Secure Boot is on");
            Some(true)
        }
        Ok(_) => {
            println!("boot: Secure Boot is off");
            Some(false)
        }
        Err(err) => {
            println!("boot: reading SecureBoot failed: {err}");
            None
        }
    };
    // What the firmware measured this boot's image as, which doesn't
    // change until the next boot.
    let measured = measured::image().map(|digest| measured::hex(&digest));
    match &measured {
        Some(digest) => println!("boot: the firmware measured this image as sha256:{digest}"),
        None => println!("boot: no TPM measured this image"),
    }
    thread::spawn(|| upgrade::run(Path::new(SOCKET)));
    thread::spawn(|| held::run());
    thread::spawn(|| secureboot::run(Path::new(SOCKET)));
    controller::run(
        Boot {
            inventory,
            started: Instant::now(),
            tries_seen: false,
            tries_waited: false,
            window: staging::TrialWindow::default(),
            fallback_checked: false,
            menu_checked: false,
            measured,
            secure_boot,
            said_no_current: false,
            refused: None,
            pending_commit: None,
        },
        Path::new(SOCKET),
    )
}

/// A slot's fields: all facts, which change only when the slot does.
const SLOT_FIELDS: &[config::schema::Observed] = {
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
    const fn flag(name: &'static str, description: &'static str) -> Observed {
        Observed {
            name,
            shape: Shape::Bool,
            nature: Fact,
            description,
        }
    }
    &[
        field("file", Fact, "the slot's image on the EFI partition"),
        field("entry", Fact, "its UEFI boot entry, such as Boot0001"),
        flag("committed", "whether it's the committed slot"),
        flag("booted", "whether this boot came from it"),
        flag(
            "secure-boot",
            "whether the firmware checked the image's signature (Secure Boot), for the slot booted",
        ),
        field(
            "measured",
            Fact,
            "the image's measurement the firmware logged, for the slot booted",
        ),
        flag(
            "trying",
            "whether this boot came from it on trial, before it's committed",
        ),
    ]
};

/// What of a slot's state an anonymized export may carry.
const SLOT_MARKS: &[(&str, config::schema::Mark, &str)] = {
    use config::schema::Mark;
    &[
        ("file", Mark::Shareable, "stand-in path"),
        ("committed", Mark::Shareable, "yes"),
        ("booted", Mark::Shareable, "yes"),
        ("secure-boot", Mark::Shareable, "yes"),
        // How the console shows a slot, on its line.
        ("committed", Mark::Shown, "yes"),
        ("committed", Mark::Good, "true"),
        ("booted", Mark::Shown, "yes"),
        ("booted", Mark::Good, "true"),
        ("secure-boot", Mark::Shown, "yes"),
        ("secure-boot", Mark::Good, "true"),
        ("secure-boot", Mark::Bad, "false"),
        ("measured", Mark::Shown, "yes"),
    ]
};

/// The staged release's fields.
/// The booted release's fields: its names, then what a peer checks it by.
const RELEASE_FIELDS: &[config::schema::Observed] = {
    use config::schema::{Nature::Fact, Observed, Shape};
    const fn field(name: &'static str, description: &'static str) -> Observed {
        Observed {
            name,
            shape: Shape::Text,
            nature: Fact,
            description,
        }
    }
    &[
        field(
            "release",
            "the release this boot runs, as its stamp names it",
        ),
        field("image", "its image's name in the release"),
        field(
            "stamp",
            "the stamp its organization put beside the image, in hex",
        ),
        field("stamp-signature", "db's signature over the stamp, in hex"),
        field("manifest", "the release's manifest, in hex"),
        field(
            "signature",
            "the release key's signature over the manifest, in hex",
        ),
        field(
            "certificate",
            "the release key's certificate, in hex, when the release carries it",
        ),
    ]
};

const STAGED_FIELDS: &[config::schema::Observed] = {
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
        field("release", Fact, "the release staged"),
        field("image", Fact, "its image's release hash"),
        field(
            "measurement",
            Fact,
            "the verified stamp's Authenticode digest",
        ),
        field("transfer", Fact, "which completed transfer boot considered"),
        field("slot", Fact, "the slot it was written to"),
        field("error", Fact, "why staging failed, if it did"),
    ]
};
