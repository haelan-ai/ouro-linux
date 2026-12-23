// SPDX-License-Identifier: MPL-2.0

//! A node has a working boot slot and a spare. An upgrade writes the
//! spare, tries it once and keeps the working slot as a fallback.
//!
//! Start with [`run`] to send a stamped release or [`run_staged`] to
//! select a completed delivery. A release contains the signed boot image,
//! the project manifest, the organization's stamp and the extensions
//! pinned by the image. The node checks them before trying the slot.
//!
//! The terminal and desktop display each [`Step`]. Progress and the final
//! result have to identify the same delivery and accepted request. A
//! [`Completed`] trial lets the caller ask for a fresh measurement. Only
//! [`Completed::pin`] can update trust automatically after this trial.

use std::{
    collections::BTreeMap,
    io::{self, Read},
    path::Path,
    thread,
    time::{Duration, Instant},
};

use platform::release::layout::Release;
use store::{Collection, Key, client::Client};

use crate::endpoint::Endpoint;

/// How long a call waits for an answer. A node that is rebooting behind
/// QEMU's forward accepts a connection and never answers.
const ANSWER: Duration = Duration::from_secs(2);
/// How long to wait for the node's records to change before giving up:
/// the node gives a new slot 120 s to commit, plus two boots.
const VERDICT: Duration = Duration::from_secs(240);
/// How often to look while waiting.
const POLL: Duration = Duration::from_secs(1);

/// Each slot's last try, by slot.
const TRY_STATE: &str = "boot.Try.v1.state";

/// One step of an upgrade, as it happens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// An extension goes with the boot image: its name, and its size in
    /// bytes.
    Extension { name: String, size: u64 },
    /// `sent` bytes of the boot image's `size` have gone; said at each
    /// new percent.
    Uploading { sent: u64, size: u64 },
    /// The node checked the release and wrote it to the slot it isn't
    /// running: its image hash, `sha256:<hex>`, as `boot.Staged.v1.state`
    /// says.
    Staged { image: String },
    /// The node accepted this request ID.
    Asked { id: String },
    /// The node's declared result changed.
    /// `phase` running, done or failed; while running, the `step` it's at;
    /// the `slot` it boots once set; why it failed.
    Upgrade {
        id: String,
        phase: String,
        step: Option<String>,
        slot: Option<String>,
        reason: Option<String>,
    },
    /// The try of the slot booted changed, as `boot.Try.v1.state/<slot>`
    /// says: `phase` trying, committed, went-back or failed, and each
    /// thing it waits on.
    Try {
        slot: String,
        phase: String,
        why: Vec<String>,
    },
}

/// Where a step's caller hears it.
pub type Say<'a> = &'a mut dyn FnMut(Step);

/// A slot's fields, such as `booted` and `committed`, by slot name.
pub type Slots = BTreeMap<String, BTreeMap<String, String>>;

/// The stamped release in the file at `path`, its boot image checked as
/// the node will check it.
pub fn read(path: &Path) -> Result<Release, String> {
    let release = crate::stamp::read_release(path)?;
    if release.stamp.is_none() {
        return Err(format!(
            concat!(
                "{}: release {} isn't stamped: ",
                env!("CLI"),
                " release stamp it first"
            ),
            path.display(),
            release.name
        ));
    }
    check(&release.boot).map_err(|why| format!("{}: {why}", path.display()))?;
    Ok(release)
}

mod pin;

use crate::stamp::CheckedRelease;
pub use pin::Completed;
use protocol::upgrade::{Admitted, Expected, Selection, Trial};
use store::client::{Staged, same_trial, trial_id};

type Installation = Option<[u8; 32]>;

/// Upload an independently checked composition, then follow the exact
/// trial it started. A successful trial still needs a fresh measurement.
pub fn run(endpoint: &Endpoint, release: Release, say: Say) -> Result<Completed, String> {
    let mut node = endpoint.connect_once(None).map_err(|err| err.to_string())?;
    let (release, target) = pin::checked(endpoint, release)?;
    let staged = transfer(&mut node, release, say)?;
    request(endpoint, &mut node, staged, target, say)
}

/// Send a checked release without waiting through the reboot.
pub fn send(node: &mut Client, release: CheckedRelease, say: Say) -> Result<String, String> {
    let staged = transfer(node, release, say)?;
    let receipt = node.request_stage(&staged).map_err(|err| err.to_string())?;
    let id = receipt.request().id.clone();
    say(Step::Asked { id: id.clone() });
    Ok(id)
}

/// Stage a release for a later maintenance window. The displayed base
/// digest is useful for people, but cannot select an upload by itself.
pub fn stage(endpoint: &Endpoint, release: Release, say: Say) -> Result<String, String> {
    let mut node = endpoint.connect_once(None).map_err(|err| err.to_string())?;
    let (release, _) = pin::checked(endpoint, release)?;
    let image = transfer(&mut node, release, say)?.image().to_owned();
    say(Step::Staged {
        image: image.clone(),
    });
    Ok(image)
}

/// A person may choose what is currently staged. Freeze that observation
/// before asking. Even an identical upload during review has a different
/// transfer identity. Only independent local evidence permits pinning.
pub fn run_staged(endpoint: &Endpoint, say: Say) -> Result<Completed, String> {
    let mut node = endpoint
        .connect_once(Some(Duration::from_secs(60)))
        .map_err(|err| err.to_string())?;
    let staged = node.current_stage().map_err(|err| err.to_string())?;
    println!(
        "upgrading to the staged release {} ({}, measured {}, transfer {})",
        staged.release(),
        staged.image(),
        staged.measurement(),
        staged.transfer()
    );
    let target = pin::filed(endpoint, staged.selection());
    request(endpoint, &mut node, staged, target, say)
}

/// Across a reboot, the live receipt's session has ended. Its result
/// address includes the occurrence assigned at admission. The trial must
/// also answer for exactly what this client saw at staging.
struct Asked {
    key: Key,
    selection: Selection,
}

impl Asked {
    fn check(&self, key: &Key, spec: &[u8]) -> Result<config::yaml::Value, String> {
        store::Read::declaration(spec)
            .filter(|answer| {
                let field = |name: &str| answer.get(name).and_then(config::yaml::Value::as_str);
                key == &self.key
                    && field("release") == Some(self.selection.image())
                    && field("measurement") == Some(self.selection.measurement())
                    && field("transfer") == Some(self.selection.transfer())
                    && (field("slot") == Some(self.selection.slot())
                        || (answer.get("slot").is_none() && field("phase") != Some("done")))
            })
            .ok_or_else(|| {
                format!(
                    "the answer to {} does not identify the requested release {} and transfer {}",
                    self.key,
                    self.selection.image(),
                    self.selection.transfer()
                )
            })
    }

    /// Read the trial as one observation. A newer timestamp on a reused
    /// slot cannot identify the request or the bytes that it selected.
    fn progress(&self, boot: &str, key: &Key, spec: &[u8]) -> bool {
        !boot.is_empty()
            && key == &Key::of(TRY_STATE, self.selection.slot())
            && same_trial(spec, &trial_id(boot, &self.key.id), &self.selection)
    }

    fn finish(
        &self,
        admission: Admitted<Installation, Key>,
        installation: Installation,
        key: &Key,
        spec: &[u8],
        _restored: store::client::Restored,
    ) -> Result<protocol::upgrade::Committed<Installation, Key>, String> {
        // A final result must stand on its own. A slot mentioned in a
        // progress report can never fill a gap in this evidence.
        let record = self.check(key, spec)?;
        let read = |field: &str| {
            record
                .get(field)
                .and_then(config::yaml::Value::as_str)
                .unwrap_or_default()
        };
        let trial = match read("phase") {
            "done" => Trial::Committed,
            "failed" => Trial::RolledBack,
            _ => Trial::Incomplete,
        };
        let actual = Selection::new(
            read("release"),
            read("measurement"),
            read("transfer"),
            read("slot"),
        )
        .ok_or("the trial lacks a complete selection")?;
        admission
            .finish(&installation, key, &actual, trial)
            .ok_or_else(|| "the requested trial did not commit on this installation".into())
    }
}

fn request(
    endpoint: &Endpoint,
    node: &mut Client,
    staged: Staged,
    target: Result<pin::Target, String>,
    say: Say,
) -> Result<Completed, String> {
    // The transport has already compared the upload acknowledgment to
    // the report. A deferred request takes the current report as its choice.
    let installation = endpoint.certificate();
    let expected = match &target {
        Ok(trust) => trust.expect(installation),
        // Without an independent local pin, follow the selected upload
        // for progress only. Completed::pin will report the missing evidence.
        Err(_) => Expected::new(installation, staged.image(), staged.measurement()),
    };
    let choice = expected
        .staged(staged.transfer(), staged.selection().clone())
        .ok_or("the stage differs from the selected composition")?;
    let receipt = node
        .request_stage(&staged)
        .map_err(|err| format!("asking for {} failed: {err}", staged.image()))?;
    let asked = Asked {
        key: receipt.result().clone(),
        selection: staged.selection().clone(),
    };
    say(Step::Asked {
        id: receipt.request().id.clone(),
    });
    let admission = choice.admit(asked.key.clone());
    let committed = follow(endpoint, &asked, admission, say)?;
    Ok(Completed::new(endpoint.clone(), committed, target))
}

fn identity(release: &CheckedRelease) -> (String, String) {
    let stamp = release.stamp();
    (
        format!("sha256:{}", crate::trust::hex(&stamp.image.hash)),
        format!("sha256:{}", crate::trust::hex(&stamp.authenticode)),
    )
}

/// Upload the signed release and wait for the node to confirm the staged
/// image hash. Both the immediate and staged paths ask for that exact image.
fn transfer(node: &mut Client, release: CheckedRelease, say: Say) -> Result<Staged, String> {
    let (image, measurement) = identity(&release);
    let release = release.into_release();
    let size = release.boot.len() as u64;
    let extensions = release
        .extensions
        .into_iter()
        .map(|(name, bytes)| {
            say(Step::Extension {
                name: name.clone(),
                size: bytes.len() as u64,
            });
            store::client::Extension {
                name,
                size: bytes.len() as u64,
                bytes: Box::new(io::Cursor::new(bytes)),
            }
        })
        .collect();
    let progress = Progress {
        inner: &release.boot[..],
        sent: 0,
        size,
        shown: None,
        say,
    };
    let sent = node.stage_selection(
        progress,
        size,
        &release.manifest,
        &release.signature,
        release.certificate.as_deref(),
        release
            .stamp
            .as_ref()
            .map(|stamp| (&stamp.text[..], &stamp.signature[..])),
        extensions,
    );
    let staged = sent.map_err(|err| format!("uploading failed: {err}"))?;
    if staged.image() != image || staged.measurement() != measurement {
        return Err("the staged image differs from the verified release".into());
    }
    Ok(staged)
}

/// Follows the node's answer `id` and the try of the slot it boots,
/// saying each change, until the answer says done (the slot that
/// committed) or failed (why). The node keeps both records across the
/// reboot; while it reboots it can't be read, and nothing is said.
fn follow(
    endpoint: &Endpoint,
    asked: &Asked,
    admission: Admitted<Installation, Key>,
    say: Say,
) -> Result<protocol::upgrade::Committed<Installation, Key>, String> {
    let answer = &asked.key;
    let id = &answer.id;
    let (mut said, mut tried) = (String::new(), String::new());
    // Only a complete rebooting result identifies the trial to display.
    let mut trial = None;
    let mut heard = Instant::now();
    let mut verifying = false;
    loop {
        // Poll the same selection. A reboot can interrupt the route,
        // but another certificate cannot answer for the accepted work.
        let connected = endpoint.connect(Some(ANSWER));
        if let Err(error) = &connected
            && error.kind() == io::ErrorKind::PermissionDenied
        {
            return Err(format!("cannot follow upgrade {id}: {error}"));
        }
        if let Ok(mut node) = connected {
            if let Ok(Some(record)) = node.get(answer) {
                let checked = asked.check(&record.key, &record.spec)?;
                let spec = String::from_utf8_lossy(&record.spec).into_owned();
                let one = |name: &str| checked.get(name)?.as_str().map(str::to_owned);
                let slot = one("slot");
                trial = match (one("step").as_deref(), &slot) {
                    (Some("rebooting"), Some(_)) => one("boot"),
                    _ => None,
                };
                if spec != said {
                    if !verifying {
                        heard = Instant::now();
                    }
                    let phase = one("phase").unwrap_or_default();
                    let reason = one("reason");
                    let update = Step::Upgrade {
                        id: id.to_owned(),
                        phase: phase.clone(),
                        step: one("step"),
                        slot: slot.clone(),
                        reason: reason.clone(),
                    };
                    if phase == "done" {
                        // A client may be following a node that committed
                        // on program health alone. Never announce success
                        // or advance a pin on that weaker evidence.
                        let unverified = |why: String| {
                            format!(
                                "the node reports a committed slot, but recovery is unverified: {why}"
                            )
                        };
                        verifying = true;
                        let conditions = match node.conditions(Some("node")) {
                            Ok(conditions) => conditions,
                            Err(store::client::Error::Io(error))
                                if error.kind() == io::ErrorKind::TimedOut
                                    && heard.elapsed() < VERDICT =>
                            {
                                // Re-read the same admission and selection. Repeated
                                // reports of done cannot renew the verification budget.
                                thread::sleep(POLL);
                                continue;
                            }
                            Err(error) => return Err(unverified(error.to_string())),
                        };
                        let recovered =
                            store::client::Restored::check(&conditions).map_err(unverified)?;
                        let committed = asked.finish(
                            admission,
                            endpoint.certificate(),
                            &record.key,
                            &record.spec,
                            recovered,
                        )?;
                        say(update);
                        return Ok(committed);
                    }
                    say(update);
                    said = spec;
                    if phase == "failed" {
                        return Err(reason.unwrap_or_else(|| "the upgrade failed".to_owned()));
                    }
                }
            }
            // The try of the slot booted, once written since the reboot.
            let slot = asked.selection.slot();
            if let Some(boot) = &trial
                && let Ok(Some(record)) = node.get(&Key::of(TRY_STATE, slot))
                && asked.progress(boot, &record.key, &record.spec)
            {
                let spec = String::from_utf8_lossy(&record.spec).into_owned();
                // The exact boot, request, transfer and measurement identify
                // this report even when the clock changed across the reboot.
                let says: String = store::Read::of(spec.as_bytes())
                    .fields()
                    .into_iter()
                    .filter(|(name, _)| name != "last-seen")
                    .map(|(name, value)| format!("{name}={value}\n"))
                    .collect();
                if says != tried {
                    heard = Instant::now();
                    say(Step::Try {
                        slot: slot.to_owned(),
                        phase: fields(&spec, "phase")
                            .into_iter()
                            .next()
                            .unwrap_or_default(),
                        why: fields(&spec, "why"),
                    });
                    tried = says;
                }
            }
        }
        if heard.elapsed() > VERDICT {
            return Err(format!(
                "upgrade outcome unconfirmed for {answer} after {} s without new evidence. Check this request before retrying.",
                VERDICT.as_secs()
            ));
        }
        thread::sleep(POLL);
    }
}

/// Every value of `name` in `spec`, as the store reads its fields.
fn fields(spec: &str, name: &str) -> Vec<String> {
    store::Read::of(spec.as_bytes())
        .all(name)
        .map(str::to_owned)
        .collect()
}

/// The node's boot slots.
pub fn slots(node: &mut Client) -> io::Result<Slots> {
    let slots = node
        .list(&Collection::of("boot.Slot.v1.state"))
        .map_err(io::Error::other)?;
    Ok(slots
        .into_iter()
        .map(|slot| {
            let read = store::Read::of(&slot.spec);
            let mut fields: Vec<(String, String)> = read.fields();
            fields.extend(
                read.source()
                    .map(|source| ("source".to_owned(), source.to_owned())),
            );
            let fields = fields.into_iter().collect();
            (slot.key.id, fields)
        })
        .collect())
}

/// The slot the node booted from.
pub fn booted(slots: &Slots) -> Option<String> {
    let with = |field: &str| {
        slots
            .iter()
            .find(|(_, fields)| fields.get(field).map(String::as_str) == Some("true"))
            .map(|(name, _)| name.clone())
    };
    // A fresh disk boots from the fallback, `\EFI\BOOT\BOOTAA64.EFI`,
    // no slot's entry, which is always the committed slot's copy.
    with("booted").or_else(|| with("committed"))
}

#[cfg(test)]
fn field<'a>(slots: &'a Slots, slot: &str, key: &str) -> Option<&'a str> {
    slots.get(slot)?.get(key).map(String::as_str)
}

/// Checks `image` is an arm64 PE image, as the node will. The node only
/// logs a refusal once the upload has ended, so saying it here is the only
/// way the person hears it.
fn check(image: &[u8]) -> Result<(), String> {
    pe_machine(&image[..image.len().min(4096)])
        .filter(|&machine| machine == ARM64)
        .map(|_| ())
        .ok_or_else(|| "its boot image isn't an arm64 PE image, such as BOOTAA64.EFI".to_owned())
}

/// The PE machine type for arm64.
const ARM64: u16 = 0xaa64;

/// A PE image's machine type: after `MZ`, the PE header's offset is at
/// 0x3c, and the machine follows its `PE\0\0`.
fn pe_machine(head: &[u8]) -> Option<u16> {
    if !head.starts_with(b"MZ") {
        return None;
    }
    let at = u32::from_le_bytes(head.get(0x3c..0x40)?.try_into().ok()?) as usize;
    if head.get(at..at + 4)? != b"PE\0\0" {
        return None;
    }
    Some(u16::from_le_bytes(
        head.get(at + 4..at + 6)?.try_into().ok()?,
    ))
}

/// Reads the image, saying how much has been sent at each new percent.
struct Progress<'a, 'b> {
    inner: &'a [u8],
    sent: u64,
    size: u64,
    /// The last percentage said.
    shown: Option<u64>,
    say: &'b mut dyn FnMut(Step),
}

impl Read for Progress<'_, '_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.sent += n as u64;
        let percent = self.sent * 100 / self.size.max(1);
        if self.shown.is_none_or(|shown| shown < percent) {
            self.shown = Some(percent);
            (self.say)(Step::Uploading {
                sent: self.sent,
                size: self.size,
            });
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pe(machine: u16) -> Vec<u8> {
        let mut image = vec![0; 0x100];
        image[..2].copy_from_slice(b"MZ");
        image[0x3c..0x40].copy_from_slice(&0x80u32.to_le_bytes());
        image[0x80..0x84].copy_from_slice(b"PE\0\0");
        image[0x84..0x86].copy_from_slice(&machine.to_le_bytes());
        image
    }

    #[test]
    fn an_arm64_pe_image_is_told_from_anything_else() {
        assert_eq!(pe_machine(&pe(ARM64)), Some(ARM64));
        assert_eq!(pe_machine(&pe(0x8664)), Some(0x8664));
        assert_eq!(pe_machine(b"#!/bin/sh\n"), None);
        assert_eq!(pe_machine(b"MZ"), None);
    }

    #[test]
    fn a_newer_slot_report_must_still_describe_this_trial() {
        let asked = Asked {
            key: Key::of("boot.Upgrade.v1.result", "request"),
            selection: Selection::new("base", "stamp", "first", "B").unwrap(),
        };
        let slot = Key::of(TRY_STATE, "B");
        let report = b"last-seen: 99\ntrial: origin/request\nimage: base\nmeasurement: stamp\ntransfer: first\n";
        assert!(asked.progress("origin", &slot, report));
        assert!(!asked.progress("other", &slot, report));
        assert!(!asked.progress("origin", &Key::of(TRY_STATE, "A"), report));
        let stale = std::str::from_utf8(report)
            .unwrap()
            .replace("first", "prior");
        assert!(!asked.progress("origin", &slot, stale.as_bytes()));
    }

    #[test]
    fn every_upgrade_step_has_to_answer_for_the_same_request_and_image() {
        let asked = Asked {
            key: Key::of(
                "boot.Upgrade.v1.result",
                "17.9.00000000000000000000000000000001",
            ),
            selection: Selection::new("sha256:aa", "sha256:cc", "first", "B").unwrap(),
        };
        let another = Key::of("boot.Upgrade.v1.result", "18");
        let reissued = Key::of(
            "boot.Upgrade.v1.result",
            "17.9.00000000000000000000000000000002",
        );
        for phase in ["running", "done", "failed"] {
            let answer = format!(
                "phase: {phase}\nrelease: sha256:aa\nmeasurement: sha256:cc\ntransfer: first\nslot: B\n"
            );
            let checked = asked.check(&asked.key, answer.as_bytes()).unwrap();
            assert_eq!(checked.get("phase").unwrap().as_str(), Some(phase));
            for changed in [
                answer.replace("first", "second"),
                answer.replace("cc", "dd"),
                answer.replace("slot: B", "slot: A"),
                format!("{answer}release: sha256:aa\n"),
                format!("{answer}---\n{answer}"),
            ] {
                assert!(asked.check(&asked.key, changed.as_bytes()).is_err());
            }
            if phase == "done" {
                assert!(
                    asked
                        .check(&asked.key, answer.replace("slot: B", "").as_bytes())
                        .is_err()
                );
            }
            assert!(asked.check(&another, answer.as_bytes()).is_err());
            assert!(asked.check(&reissued, answer.as_bytes()).is_err());
            assert!(
                asked
                    .check(&asked.key, answer.replace("aa", "bb").as_bytes())
                    .is_err()
            );
        }
        for answer in [
            "phase: done\n",
            "phase: done\nrelease: sha256:aa\nrelease: sha256:bb\n",
            "phase: done\nrelease: sha256:aa\n---\nphase: done\nrelease: sha256:aa\n",
            "phase: done\nrelease:\n  - sha256:aa\n",
        ] {
            assert!(asked.check(&asked.key, answer.as_bytes()).is_err());
        }
    }

    // Independently parse the wire result in each case. Include a second
    // observation of the same base, the wrong work on the original peer,
    // a rollback, an unavailable quote and a later boot.
    #[test]
    fn upgrade_cases() {
        use std::fmt::Write;
        let mut table = String::from("case\tstaged\tcommitted\tpinned\n");
        let mut counts = [0; 3];
        for i in 0u16..4096 {
            let bit = |n: u32| i & (1 << n) != 0;
            let digest = |n| if bit(n) { "sha256:bb" } else { "sha256:aa" };
            let transfer = |n| if bit(n) { "second" } else { "first" };
            let result = |id: &str| Key::of("boot.Upgrade.v1.result", id);
            let peer = Some([1; 32]);
            let asked = Asked {
                key: result("work"),
                selection: Selection::new(digest(0), digest(1), transfer(2), "B").unwrap(),
            };
            let choice = Expected::new(peer, "sha256:aa", "sha256:aa")
                .staged("first", asked.selection.clone());
            let staged = choice.is_some();
            let key = result(if bit(4) { "other" } else { "work" });
            let phase = if bit(9) { "failed" } else { "done" };
            let slot = if bit(8) { "A" } else { "B" };
            let spec = format!(
                "release: {}\nmeasurement: {}\ntransfer: {}\nphase: {phase}\nslot: {slot}\n",
                digest(5),
                digest(6),
                transfer(7)
            );
            let seen = if bit(3) { Some([2; 32]) } else { peer };
            let done = choice.and_then(|stage| {
                // This table varies release identity. The recovery table
                // separately exercises missing, pending and refused data.
                let recovered = store::client::Restored::check(&[store::Condition {
                    namespace: "node".into(),
                    name: store::RESTORED.into(),
                    status: true,
                    reason: String::new(),
                    since: String::new(),
                    source: Vec::new(),
                }])
                .unwrap();
                asked
                    .finish(
                        stage.admit(asked.key.clone()),
                        seen,
                        &key,
                        spec.as_bytes(),
                        recovered,
                    )
                    .ok()
            });
            let committed = done.is_some();
            let pinned = !bit(10)
                && done
                    .and_then(|trial| trial.confirm(&peer, digest(11)))
                    .is_some();
            for (count, yes) in counts.iter_mut().zip([staged, committed, pinned]) {
                *count += i32::from(yes);
            }
            writeln!(table, "{i}\t{staged}\t{committed}\t{pinned}").unwrap();
        }
        assert_eq!(counts, [512, 4, 1]);
        if let Some(path) = std::env::var_os("UPGRADE_OUT") {
            std::fs::write(path, table).unwrap();
        }
    }

    #[test]
    fn the_booted_slot_is_found() {
        let slot = |booted: &str| {
            BTreeMap::from([
                ("booted".to_owned(), booted.to_owned()),
                ("committed".to_owned(), "true".to_owned()),
            ])
        };
        let slots = Slots::from([
            ("A".to_owned(), slot("false")),
            ("B".to_owned(), slot("true")),
        ]);
        assert_eq!(booted(&slots).as_deref(), Some("B"));
        assert_eq!(field(&slots, "A", "committed"), Some("true"));
    }
}
