// SPDX-License-Identifier: MPL-2.0

//! The project signs a base release. The organization signs its final
//! composition. One delivery of those bytes has a third identity, its
//! transfer. Keep all three together until a particular trial has ended.
//!
//! Publication makes an upload complete. The upload guard protects its
//! files, while the slot guard serializes writes to the disk with selection
//! for boot. BootNext protects the selection after the guard is released.

use std::{
    error::Error,
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::{Duration, Instant},
};

use store::{
    client::{Client, Selection, VerifiedStamp},
    upload::Consumer,
};

use super::{
    CERTIFICATE, MANIFEST, MOUNT, ROOT, SIGNATURE, SLOTS, STAGED, STAGED_DESCRIBED, STAMP,
    STAMP_SIGNATURE, check_image, entry_for, marker, new_entry, upgrade, write_extensions,
};

static SLOTS_LOCK: Mutex<()> = Mutex::new(());

pub(super) struct Slots {
    _guard: MutexGuard<'static, ()>,
}

pub(super) fn slots() -> Result<Slots, String> {
    let guard = SLOTS_LOCK
        .lock()
        .map_err(|_| "slot management was interrupted")?;
    Ok(Slots { _guard: guard })
}

fn image_path(slot: &str) -> PathBuf {
    Path::new(MOUNT).join(format!("EFI/NODE/{slot}.EFI"))
}

fn shown_path(slot: &str) -> PathBuf {
    Path::new(MOUNT).join(release::Shown::file(slot))
}

fn read_marker(slot: &str) -> Result<release::Marker, String> {
    let text = fs::read_to_string(marker(slot)).map_err(|e| format!("slot {slot}: {e}"))?;
    release::Marker::decode(&text)
}

/// Publish only the complete marker, after the files it describes. Read
/// it back before reporting success or asking firmware to start the slot.
fn publish(slot: &str, staged: &release::Marker) -> Result<(), Box<dyn Error>> {
    let path = marker(slot);
    let temporary = path.with_extension("partial");
    let mut file = fs::File::create(&temporary)?;
    io::Write::write_all(&mut file, staged.encode().as_bytes())?;
    file.sync_all()?;
    drop(file);
    fs::rename(temporary, &path)?;
    syscall::fs::sync();
    if &read_marker(slot)? != staged {
        return Err(format!("slot {slot} did not keep its marker").into());
    }
    Ok(())
}

pub(super) fn selection(slot: &str, staged: &release::Marker) -> Option<Selection> {
    SLOTS.contains(&slot).then_some(())?;
    Selection::new(&staged.image, &staged.measurement, &staged.transfer, slot)
}

pub(super) fn verify(image: &[u8], shown: &release::Shown) -> Result<VerifiedStamp, String> {
    check_image(image)?;
    Client::connect_waiting(store::TRUST_SOCKET, Duration::from_secs(5))
        .map_err(|err| format!("reaching trust: {err}"))?
        .verify_stamped(
            &shown.manifest,
            &shown.signature,
            shown.certificate.as_deref().map(str::as_bytes),
            (&shown.stamp, &shown.stamp_signature),
            image,
        )
        .map_err(|err| err.to_string())
}

/// Only the verified upload can write the inactive slot. Even the marker's
/// release name comes from trust, never from the sender's unchecked claim.
struct Checked {
    image: Vec<u8>,
    shown: release::Shown,
    stamp: VerifiedStamp,
}

impl Checked {
    fn read(manifest: Vec<u8>) -> Result<Self, Box<dyn Error>> {
        let image = fs::read(STAGED)?;
        let shown = release::Shown {
            manifest,
            signature: fs::read(SIGNATURE)?,
            certificate: Some(fs::read_to_string(CERTIFICATE)?),
            stamp: fs::read(STAMP)?,
            stamp_signature: fs::read(STAMP_SIGNATURE)?,
        };
        let stamp = verify(&image, &shown)?;
        println!(
            "boot: the upgrade is release {}, which the release key signed",
            stamp.release()
        );
        Ok(Self {
            image,
            shown,
            stamp,
        })
    }

    fn write(
        self,
        store: &mut Client,
        partition: &efi::Partition,
        slot: &str,
        upload: &Consumer,
    ) -> Result<(), Box<dyn Error>> {
        let path = image_path(slot);
        fs::create_dir_all(path.parent().expect("a directory"))?;
        // Invalidate the old selection before changing even one extension.
        for old in [marker(slot), shown_path(slot)] {
            if let Err(err) = fs::remove_file(old)
                && err.kind() != io::ErrorKind::NotFound
            {
                return Err(err.into());
            }
        }
        syscall::fs::sync();
        write_extensions(store, &self.image)?;
        let shown = self.shown.encode();
        write_checked(&path, &self.image)?;
        write_checked(&shown_path(slot), shown.as_bytes())?;
        let file = format!("\\EFI\\NODE\\{slot}.EFI");
        if entry_for(&file)?.is_none() {
            new_entry(slot, partition, &file)?;
        }
        let staged = release::Marker {
            release: self.stamp.release().to_owned(),
            image: self.stamp.image().to_owned(),
            measurement: self.stamp.measurement().to_owned(),
            transfer: upload.transfer().to_owned(),
            trial: None,
        };
        publish(slot, &staged)?;
        println!(
            "boot: staged release {}, {}, on slot {slot}; apply boot.Upgrade.v1.action to boot it",
            staged.release, staged.image,
        );
        Ok(())
    }
}

fn write_checked(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = fs::File::create(path)?;
    io::Write::write_all(&mut file, bytes)?;
    file.sync_all()?;
    drop(file);
    compare(fs::File::open(path)?, bytes)
}

/// Check the entire file including its length without holding a second
/// boot image in memory.
pub(super) fn compare(mut file: impl Read, bytes: &[u8]) -> io::Result<()> {
    let mut block = vec![0; 64 * 1024];
    for expected in bytes.chunks(block.len()) {
        let actual = &mut block[..expected.len()];
        file.read_exact(actual)?;
        if actual != expected {
            return Err(io::Error::other("the slot did not keep the bytes written"));
        }
    }
    if file.read(&mut block[..1])? != 0 {
        return Err(io::Error::other("the slot file has trailing bytes"));
    }
    Ok(())
}

/// Read the image again at selection time. Trust may have revoked the
/// signing key during the wait for the maintenance window.
fn recheck(slot: &str, staged: &release::Marker) -> Result<(), Box<dyn Error>> {
    let image = fs::read(image_path(slot))?;
    let shown = release::Shown::decode(&fs::read_to_string(shown_path(slot))?)?;
    let checked = verify(&image, &shown)?;
    if checked.release() != staged.release
        || checked.image() != staged.image
        || checked.measurement() != staged.measurement
    {
        return Err(format!("slot {slot} no longer contains the staged image").into());
    }
    Ok(())
}

fn available() -> Result<(), Box<dyn Error>> {
    if efi::read("BootNext")?.is_some() {
        return Err("a boot is already scheduled".into());
    }
    Ok(())
}

/// Time belongs to a particular trial, including its request and upload.
/// Only this module can start the clock or turn an observation into a
/// value capable of changing the boot order.
#[derive(Default)]
pub(super) struct TrialWindow {
    since: Option<(release::Marker, Instant)>,
}

impl TrialWindow {
    fn settled(&self, marker: &release::Marker, now: Instant) -> bool {
        self.since.as_ref().is_some_and(|(checked, start)| {
            checked == marker && now.duration_since(*start) >= super::SETTLE
        })
    }

    /// A failed observation, including a failure to record the trial,
    /// interrupts the interval. A different trial starts at zero.
    pub(super) fn observe<'a>(
        &mut self,
        trial: Option<Observation<'a>>,
        restored: Option<store::client::Restored>,
        healthy: bool,
    ) -> Option<VerifiedTrial<'a>> {
        let Some((trial, restored)) = trial.zip(restored).filter(|_| healthy) else {
            self.since = None;
            return None;
        };
        if trial.rechecked_after_settling {
            // An observation checked against another interval cannot
            // complete this one, even if both concern the same slot.
            let settled = self.settled(&trial.identity, Instant::now());
            self.since = None;
            if !settled {
                return None;
            }
            return Some(VerifiedTrial {
                _slots: trial.slots,
                _restored: restored,
                entry: trial.entry,
                identity: trial.identity,
            });
        }
        if self
            .since
            .as_ref()
            .is_none_or(|(previous, _)| *previous != trial.identity)
        {
            self.since = Some((trial.identity, Instant::now()));
        }
        None
    }
}

pub(super) struct Observation<'a> {
    slots: &'a Slots,
    entry: u16,
    identity: release::Marker,
    rechecked_after_settling: bool,
}

impl Observation<'_> {
    pub(super) fn identity(&self) -> &release::Marker {
        &self.identity
    }
}

fn restored_configuration(spec: &[u8]) -> bool {
    store::Read::declaration(spec).is_some_and(|fields| {
        ["loaded", "complete"]
            .iter()
            .all(|name| fields.get(name).and_then(|v| v.as_str()) == Some("true"))
    })
}

/// The durable request, measured running image and disk all agree.
/// The slot guard stays borrowed until the commit or refusal.
pub(super) struct VerifiedTrial<'a> {
    _slots: &'a Slots,
    _restored: store::client::Restored,
    entry: u16,
    identity: release::Marker,
}

impl VerifiedTrial<'_> {
    /// The existing first entry remains in the order as the fallback.
    pub(super) fn commit(self, order: &mut Vec<u16>) -> io::Result<release::Marker> {
        order.retain(|number| *number != self.entry);
        order.insert(0, self.entry);
        let data: Vec<u8> = order.iter().flat_map(|n| n.to_le_bytes()).collect();
        // efi::write reads the variable back and requires byte-for-byte agreement.
        efi::write("BootOrder", &data)?;
        Ok(self.identity)
    }
}

impl Slots {
    /// A slot number can be reused. Rejoin the disk marker to the
    /// persisted answer for this exact request before counting uptime.
    /// The firmware measurement must identify what ran.
    pub(super) fn trial(
        &self,
        store: &mut Client,
        running: &(&str, String, u16),
        measured: Option<&str>,
        window: &TrialWindow,
    ) -> Result<Observation<'_>, Box<dyn Error>> {
        let slot = running.0;
        let staged = read_marker(slot)?;
        let trial = staged
            .trial
            .as_deref()
            .ok_or("the staged slot has no trial")?;
        let (boot, request) = trial.split_once('/').ok_or("invalid trial identity")?;
        let key = store::Key::of(upgrade::UPGRADING.r#type(), request);
        let result = store
            .get(&key)?
            .ok_or("waiting for the persisted upgrade request")?;
        let selected = selection(slot, &staged).ok_or("invalid slot selection")?;
        if !upgrade::matches_request(&result.spec, boot, &selected) {
            return Err("this trial does not match the persisted upgrade".into());
        }
        let digest = measured.ok_or("the TPM's boot measurement is unavailable")?;
        if staged.measurement.strip_prefix("sha256:") != Some(digest) {
            return Err("the firmware measured a different boot image".into());
        }
        // The record inventory and the signed configuration have different
        // recovery paths. An accepted subset must not commit a trial.
        let saved = store.get(&store::Key::only(config::SAVED))?;
        if !saved.is_some_and(|row| {
            row.phase == store::Phase::Active && restored_configuration(&row.spec)
        }) {
            return Err("waiting for complete restoration of the saved configuration".into());
        }
        // Verify once to start the interval and again at commitment. A
        // revocation or change to the disk during the wait must count.
        let settled = window.settled(&staged, Instant::now());
        if settled
            || window
                .since
                .as_ref()
                .is_none_or(|(previous, _)| *previous != staged)
        {
            recheck(slot, &staged)?;
        }
        Ok(Observation {
            slots: self,
            rechecked_after_settling: settled,
            entry: running.2,
            identity: staged,
        })
    }

    /// Even on a rejected boot the marker can identify which trial
    /// failed. This value grants no authority to commit a slot.
    pub(super) fn attempted(&self, slot: &str) -> Option<release::Marker> {
        read_marker(slot).ok()
    }

    /// A refusal identifies this upload even when a previous release was
    /// staged successfully and its marker is still intact.
    pub(super) fn stage(
        &self,
        store: &mut Client,
        partition: &efi::Partition,
        committed: &str,
        trying: bool,
    ) -> Result<Option<store::Written>, String> {
        let upload = Consumer::open(Path::new(ROOT))?;
        let manifest = fs::read(MANIFEST).unwrap_or_default();
        // For an error report only. The authenticated identity comes from
        // the checked image and the two signatures.
        let claimed = release::Manifest::decode(&String::from_utf8_lossy(&manifest))
            .and_then(|m| {
                m.images
                    .first()
                    .map(|i| format!("sha256:{}", release::hex(&i.hash)))
            })
            .unwrap_or_default();
        let write = || -> Result<(), Box<dyn Error>> {
            if trying {
                return Err(
                    "a slot is being tried; stage again once it commits or goes back".into(),
                );
            }
            available()?;
            let slot = SLOTS
                .into_iter()
                .find(|s| *s != committed)
                .ok_or("no inactive slot")?;
            Checked::read(manifest)?.write(store, partition, slot, &upload)
        };
        match write() {
            Ok(()) => Ok(None),
            Err(why) => {
                println!("boot: refused the upgrade: {why}");
                Ok(Some(STAGED_DESCRIBED.write(
                    &[
                        (config::field!(STAGED_DESCRIBED, "image"), claimed),
                        (
                            config::field!(STAGED_DESCRIBED, "transfer"),
                            upload.transfer().to_owned(),
                        ),
                        (config::field!(STAGED_DESCRIBED, "error"), why.to_string()),
                    ],
                    "kernel",
                )))
            }
        }
    }

    pub(super) fn find(&self, image: &str, transfer: Option<&str>) -> Option<Selection> {
        SLOTS.into_iter().find_map(|slot| {
            let staged = read_marker(slot).ok()?;
            if staged.image != image || transfer.is_some_and(|t| t != staged.transfer) {
                return None;
            }
            selection(slot, &staged)
        })
    }

    /// A receipt binds the request to a durable result. The slot guard
    /// prevents a second upload from replacing the selection during recheck.
    pub(super) fn boot_once(&self, proof: upgrade::Checkpointed) -> Result<(), Box<dyn Error>> {
        let (trial, selected) = proof.into_parts();
        available()?;
        if trial
            .split_once('/')
            .is_none_or(|(boot, request)| boot.is_empty() || request.is_empty())
        {
            return Err("cannot identify this boot and request".into());
        }
        let slot = selected.slot();
        if !SLOTS.contains(&slot) {
            return Err("unknown boot slot".into());
        }
        let order = efi::read("BootOrder")?.ok_or("there is no boot order")?;
        let committed = efi::numbers(&order)
            .first()
            .copied()
            .ok_or("the boot order is empty")?;
        let entry = entry_for(&format!("\\EFI\\NODE\\{slot}.EFI"))?
            .ok_or("the staged slot has no boot entry")?;
        let previous = SLOTS
            .into_iter()
            .find(|s| *s != slot)
            .ok_or("no previous slot")?;
        if entry_for(&format!("\\EFI\\NODE\\{previous}.EFI"))? != Some(committed)
            || entry == committed
        {
            return Err("the previous slot isn't first in the boot order".into());
        }
        if efi::read("BootCurrent")?.is_some_and(|v| efi::numbers(&v).first() == Some(&entry)) {
            return Err("this slot is already running".into());
        }
        let mut staged = read_marker(slot)?;
        if selection(slot, &staged).as_ref() != Some(&selected) {
            return Err("the staged selection changed before boot".into());
        }
        recheck(slot, &staged)?;
        staged.trial = Some(trial);
        publish(slot, &staged)?;
        efi::write("BootNext", &entry.to_le_bytes())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restoring_a_subset_does_not_clear_the_trial() {
        for partial in [
            "",
            "loaded: true\n",
            "loaded: false\ncomplete: true\n",
            "loaded: true\ncomplete: false\n",
            "loaded: true\ncomplete: false\ncomplete: true\n",
        ] {
            assert!(!restored_configuration(partial.as_bytes()));
        }
        assert!(restored_configuration(b"loaded: true\ncomplete: true\n"));
    }

    #[test]
    fn a_silent_extension_does_not_release_its_partition() {
        let pins = vec!["garden".to_owned()];
        let report = |spec: &str| store::Record {
            key: store::Key::of("storage.Extension.v1.state", "garden"),
            version: 1,
            phase: store::Phase::Active,
            finalizers: vec![],
            spec: spec.as_bytes().to_vec(),
        };
        assert_eq!(crate::protected_partitions(&pins, &[]), None);
        for partial in [
            "mount: /garden\n",
            "partition: extensions-a\n",
            "mount: /garden\npartition: unknown\n",
        ] {
            assert_eq!(crate::protected_partitions(&pins, &[report(partial)]), None);
        }
        let mounted = report("mount: /garden\npartition: extensions-a\n");
        assert_eq!(
            crate::protected_partitions(&pins, &[mounted]),
            Some(vec!["extensions-a".to_owned()])
        );
    }

    #[test]
    fn the_next_trial_cannot_inherit_time_or_a_failed_observation() {
        let slots = slots().unwrap();
        let mut window = TrialWindow::default();
        let attempt = |id: &str| release::Marker {
            image: "base".into(),
            measurement: "plan".into(),
            transfer: "upload".into(),
            release: "label".into(),
            trial: Some(id.into()),
        };
        let report = |id: &str| {
            Some(Observation {
                slots: &slots,
                entry: 1,
                identity: attempt(id),
                rechecked_after_settling: false,
            })
        };
        let restored = || {
            store::client::Restored::check(&[store::Condition {
                namespace: "node".into(),
                name: store::RESTORED.into(),
                status: true,
                reason: String::new(),
                source: Vec::new(),
                since: String::new(),
            }])
            .ok()
        };
        assert!(window.observe(report("first"), restored(), true).is_none());
        let start = window.since.as_ref().unwrap().1;
        let later = start + super::super::SETTLE;
        assert!(!window.settled(&attempt("first"), start));
        assert!(window.settled(&attempt("first"), later));
        assert!(!window.settled(&attempt("second"), later));
        assert!(window.observe(report("first"), None, true).is_none());
        assert!(!window.settled(&attempt("first"), later));
        assert!(window.observe(report("second"), restored(), true).is_none());
        assert!(!window.settled(&attempt("first"), later));
        assert!(
            window
                .observe(report("second"), restored(), false)
                .is_none()
        );
        assert!(!window.settled(&attempt("second"), later));
        assert!(window.observe(report("first"), restored(), true).is_none());
        assert!(window.observe(None, restored(), true).is_none());
        assert!(!window.settled(&attempt("first"), later));
        let mut previous = report("first").unwrap();
        previous.rechecked_after_settling = true;
        assert!(window.observe(Some(previous), restored(), true).is_none());
    }

    #[test]
    fn readback_checks_every_byte_and_the_length() {
        let bytes = vec![9; 65_537];
        compare(&bytes[..], &bytes).unwrap();
        assert!(compare(&bytes[..65_536], &bytes).is_err());
        assert!(compare(&bytes[..], &bytes[..65_536]).is_err());
        let mut changed = bytes.clone();
        changed[65_536] ^= 1;
        assert!(compare(&changed[..], &bytes).is_err());
    }
}
