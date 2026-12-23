// SPDX-License-Identifier: MPL-2.0

//! Follow an upgrade from the upload acknowledgment to the boot report.
//! A manifest names the base image. A stamp identifies the composition
//! the firmware will measure. Neither distinguishes two uploads of the
//! same bytes, so wait for the transfer ID the receiver actually issued.

use super::connection::Peer;
use super::{
    Client, Collection, Decision, Error, Extension, Key, PENDING, Receipt, Result, STAGE_WAIT,
    Selection,
};
use std::{
    io::{self, Read},
    time::{Duration, Instant},
};

fn invalid(why: impl Into<String>) -> Error {
    Error::Io(io::Error::new(io::ErrorKind::InvalidData, why.into()))
}

/// Evidence from a single reading of this boot's judgments. A running
/// process or a quiet history says nothing about a missing collection.
/// Boot and the management client require the same positive report.
#[derive(Debug)]
pub struct Restored(());

impl Restored {
    pub fn check(conditions: &[crate::Condition]) -> std::result::Result<Self, String> {
        let mut reports = conditions
            .iter()
            .filter(|c| c.namespace == "node" && c.name == crate::RESTORED);
        let report = reports
            .next()
            .ok_or("waiting for node/restored to confirm recovery")?;
        if reports.next().is_some() {
            return Err("conflicting node/restored reports".into());
        }
        if !report.status {
            return Err(format!("node/restored: {}", report.reason));
        }
        Ok(Self(()))
    }
}

fn digest(value: &str) -> bool {
    value.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    })
}

/// A slot is reusable. Identify the boot that requested this trial and
/// the occurrence of the request within that boot.
pub fn trial_id(boot: &str, request: &str) -> String {
    format!("{boot}/{request}")
}

/// Both the controller and its observers must associate a slot report
/// with the same work. The caller looks up the selected slot's key.
pub fn same_trial(spec: &[u8], trial: &str, selected: &Selection) -> bool {
    let Some(fields) = crate::Read::declaration(spec) else {
        return false;
    };
    let field = |name: &str| fields.get(name)?.as_str();
    field("trial") == Some(trial)
        && field("image") == Some(selected.image())
        && field("measurement") == Some(selected.measurement())
        && field("transfer") == Some(selected.transfer())
}

/// One complete, successful report from boot. A stage identifies the
/// material on a slot. Only admission can authorize a trial.
pub struct Staged {
    peer: Peer,
    release: String,
    selection: Selection,
}

impl std::fmt::Debug for Staged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Staged")
            .field("release", &self.release)
            .field("selection", &self.selection)
            .finish_non_exhaustive()
    }
}

impl Staged {
    pub fn release(&self) -> &str {
        &self.release
    }

    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    pub fn image(&self) -> &str {
        self.selection.image()
    }

    pub fn measurement(&self) -> &str {
        self.selection.measurement()
    }

    pub fn transfer(&self) -> &str {
        self.selection.transfer()
    }

    pub fn slot(&self) -> &str {
        self.selection.slot()
    }

    /// Pin the trial to this upload. The destination obtains the slot
    /// from its own inventory and checks it again before rebooting.
    fn document(&self) -> String {
        format!(
            "api:\n  namespace: boot\n  kind: Upgrade\n  version: v1\n  facet: action\nspec:\n  release: {}\n  measurement: {}\n  transfer: {}\n",
            self.image(),
            self.measurement(),
            self.transfer()
        )
    }

    /// A delayed report of an older failure is as unrelated to this
    /// upload as an older success. Match the transfer before reading it.
    fn report(peer: &Peer, spec: &[u8], expected: Option<&str>) -> Result<Option<Self>> {
        let malformed = || invalid("boot returned an invalid staging report");
        let record = crate::Read::declaration(spec).ok_or_else(malformed)?;
        let field = |name| record.get(name).and_then(yaml::Value::as_str);
        let transfer = field("transfer");
        if expected.is_some() && transfer != expected {
            return Ok(None);
        }
        let transfer = transfer
            .filter(|id| crate::upload::valid(id))
            .ok_or_else(malformed)?;
        if let Some(error) = record.get("error") {
            let why = error.as_str().ok_or_else(malformed)?;
            return Err(Error::Store(crate::Error::Denied(format!(
                "the node refused the release: {why}"
            ))));
        }
        let release = field("release")
            .filter(|name| !name.trim().is_empty())
            .ok_or_else(malformed)?;
        let image = field("image")
            .filter(|value| digest(value))
            .ok_or_else(malformed)?;
        let measurement = field("measurement")
            .filter(|value| digest(value))
            .ok_or_else(malformed)?;
        let slot = field("slot")
            .filter(|name| matches!(*name, "A" | "B"))
            .ok_or_else(malformed)?;
        let selection = Selection::new(image, measurement, transfer, slot).ok_or_else(malformed)?;
        Ok(Some(Self {
            peer: peer.clone(),
            release: release.to_owned(),
            selection,
        }))
    }
}

/// Read the sender's expectation before sending the first byte. Signature
/// verification and the physical readback remain the destination's job.
struct Shipment {
    release: String,
    image: String,
    measurement: String,
}

impl Shipment {
    fn read(manifest: &[u8], stamp: Option<(&[u8], &[u8])>) -> Result<Self> {
        let manifest = std::str::from_utf8(manifest)
            .ok()
            .and_then(release::Manifest::decode)
            .ok_or_else(|| invalid("the manifest is malformed"))?;
        let (bytes, _) = stamp.ok_or_else(|| invalid("the upgrade has no stamp"))?;
        let stamp = std::str::from_utf8(bytes)
            .ok()
            .and_then(release::Stamp::decode)
            .ok_or_else(|| invalid("the stamp is malformed"))?;
        if stamp.release != manifest.release || !manifest.images.contains(&stamp.image) {
            return Err(invalid("the stamp belongs to another image or release"));
        }
        Ok(Self {
            release: manifest.release,
            image: format!("sha256:{}", release::hex(&stamp.image.hash)),
            measurement: format!("sha256:{}", release::hex(&stamp.authenticode)),
        })
    }

    fn check(&self, transfer: &str, staged: Staged) -> Result<Staged> {
        if staged.release() != self.release
            || !staged
                .selection
                .matches(&self.image, &self.measurement, transfer)
        {
            return Err(invalid("the staged release differs from the upload"));
        }
        Ok(staged)
    }
}

impl Client {
    fn stage_peer(&self, expected: Option<&Peer>) -> Result<Peer> {
        self.transport
            .checked(expected)
            .map(|connection| connection.peer().clone())
            .ok_or_else(|| {
                Error::Io(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "the connection does not identify the staging destination",
                ))
            })
    }

    fn stage_report(&mut self, peer: &Peer, transfer: Option<&str>) -> Result<Option<Staged>> {
        let key = Key::only("boot.Staged.v1.state");
        match self.get(&key)? {
            Some(record) => Staged::report(peer, &record.spec, transfer),
            None => Ok(None),
        }
    }

    /// Select the current stage explicitly, independently of any upload.
    pub fn current_stage(&mut self) -> Result<Staged> {
        let peer = self.stage_peer(None)?;
        self.stage_report(&peer, None)?
            .ok_or_else(|| invalid("nothing is staged"))
    }

    /// Select the current stage only if it has the requested base.
    pub fn staged(&mut self, image: &str) -> Result<Staged> {
        let stage = self.current_stage()?;
        if stage.image() != image {
            return Err(invalid("the node has a different release staged"));
        }
        Ok(stage)
    }

    /// Send a release and wait for boot to verify and write this exact
    /// transfer. No trial is requested at this step.
    #[allow(clippy::too_many_arguments)]
    pub fn stage_selection(
        &mut self,
        image: impl Read,
        size: u64,
        manifest: &[u8],
        signature: &[u8],
        certificate: Option<&[u8]>,
        stamp: Option<(&[u8], &[u8])>,
        extensions: Vec<Extension>,
    ) -> Result<Staged> {
        let peer = self.stage_peer(None)?;
        let expected = Shipment::read(manifest, stamp)?;
        let done = self.send_release(
            image,
            size,
            manifest,
            signature,
            certificate,
            stamp,
            extensions,
            None,
        )?;
        let transfer = done
            .transfer
            .as_deref()
            .filter(|id| crate::upload::valid(id))
            .ok_or_else(|| invalid("the receiver did not identify this upload"))?;
        let deadline = Instant::now() + STAGE_WAIT;
        loop {
            if let Some(staged) = self.stage_report(&peer, Some(transfer))? {
                return expected.check(transfer, staged);
            }
            if Instant::now() >= deadline {
                return Err(Error::Io(io::Error::other(format!(
                    "the node didn't stage {} for transfer {transfer} within {} s",
                    expected.image,
                    STAGE_WAIT.as_secs()
                ))));
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    pub(super) fn ask_staged(&mut self, staged: &Staged) -> Result<String> {
        Ok(self.request_stage(staged)?.request().id.clone())
    }

    /// Ask to try exactly this stage and retain the acceptance from
    /// the same submission so a caller can follow its outcome.
    pub fn request_stage(&mut self, staged: &Staged) -> Result<Receipt> {
        // Check the recipient before disclosing any part of the staged
        // selection, even if this client has grants on both systems.
        self.stage_peer(Some(&staged.peer))?;
        let binding = self.request_binding(&Collection::of("boot.Upgrade.v1.action"))?;
        let accepted = match self.submit_request(&staged.document(), &binding, None)? {
            Decision::Accepted(accepted) => accepted,
            Decision::AwaitingPublication(accepted) => {
                eprintln!("{PENDING}");
                accepted
            }
            Decision::Refused(rows) => {
                let why = rows
                    .into_iter()
                    .find_map(|row| row.rejection)
                    .unwrap_or_else(|| "boot.Upgrade.v1.action wasn't taken".to_owned());
                return Err(Error::Store(crate::Error::Denied(why)));
            }
        };
        Ok(accepted.receipt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::node::{Chunk, Done};

    // Send a deliberately incomplete stream through the ordinary RPC.
    // A normal client always sends the terminal chunk.
    impl Client {
        pub(crate) fn upgrade_chunks(&self, chunks: Vec<Chunk>) -> Result<Done> {
            let mut node = self.node.clone();
            self.call(async move { node.upgrade(tokio_stream::iter(chunks)).await })
        }
    }

    fn peer() -> Peer {
        Peer::Socket("greenhouse.sock".into())
    }

    const OLD: &str = "0123456789abcdef0123456789abcdef";
    const NEW: &str = "123456789abcdef0123456789abcdef0";

    fn report(transfer: &str) -> String {
        format!(
            "release: spring\nimage: sha256:{}\nmeasurement: sha256:{}\ntransfer: {transfer}\nslot: B\n",
            "11".repeat(32),
            "22".repeat(32)
        )
    }

    #[test]
    fn a_connection_to_a_different_peer_cannot_request_this_stage() {
        use std::{os::unix::net::UnixListener, sync::Arc};

        let path = std::env::temp_dir().join(format!("peer-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        std::thread::spawn(move || crate::server::serve(Arc::new(crate::Store::new()), listener));
        let mut client = Client::connect_once(&path).unwrap();
        let empty = client.current_stage().unwrap_err();
        assert!(empty.to_string().contains("nothing is staged"), "{empty}");
        let other = Staged::report(&peer(), report(NEW).as_bytes(), None)
            .unwrap()
            .unwrap();
        let why = client.request_stage(&other).unwrap_err();
        assert!(matches!(why, Error::Io(ref err) if err.kind() == io::ErrorKind::PermissionDenied));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn neither_an_old_success_nor_an_old_refusal_answers_a_new_upload() {
        let success = report(OLD);
        let refused = format!("transfer: {OLD}\nerror: failed verification\n");
        for record in [&success, &refused] {
            assert!(
                Staged::report(&peer(), record.as_bytes(), Some(NEW))
                    .unwrap()
                    .is_none()
            );
        }
        let why = Staged::report(&peer(), refused.as_bytes(), Some(OLD)).unwrap_err();
        assert!(why.to_string().contains("failed verification"));
        let staged = Staged::report(&peer(), success.as_bytes(), Some(OLD))
            .unwrap()
            .unwrap();
        assert_eq!(staged.release(), "spring");
        assert_eq!(staged.slot(), "B");
        let action = crate::Read::declaration(staged.document().as_bytes()).unwrap();
        let spec = action.get("spec").unwrap();
        for (name, value) in [
            ("release", staged.image()),
            ("measurement", staged.measurement()),
            ("transfer", OLD),
        ] {
            assert_eq!(spec.get(name).and_then(yaml::Value::as_str), Some(value));
        }
    }

    #[test]
    fn a_matching_transfer_still_requires_the_senders_composition() {
        let manifest = release::Manifest {
            release: "spring".into(),
            images: vec![
                release::Image {
                    name: "a".into(),
                    hash: [0x44; 32],
                },
                release::Image {
                    name: "b".into(),
                    hash: [0x11; 32],
                },
            ],
            ..Default::default()
        };
        let mut stamp = release::Stamp {
            release: manifest.release.clone(),
            image: manifest.images[1].clone(),
            authenticode: [0x22; 32],
            extensions: Vec::new(),
            files: Vec::new(),
        };
        let expected = |stamp: &release::Stamp| {
            Shipment::read(
                manifest.encode().as_bytes(),
                Some((stamp.encode().as_bytes(), b"signature")),
            )
        };
        assert!(Shipment::read(manifest.encode().as_bytes(), None).is_err());
        let shipment = expected(&stamp).unwrap();
        let stage = |spec: &str| {
            Staged::report(&peer(), spec.as_bytes(), Some(NEW))
                .unwrap()
                .unwrap()
        };
        let correct = report(NEW);
        shipment.check(NEW, stage(&correct)).unwrap();
        assert!(shipment.check(OLD, stage(&correct)).is_err());
        for altered in [
            correct.replace("spring", "fall"),
            correct.replace(&"11".repeat(32), &"44".repeat(32)),
            correct.replace(&"22".repeat(32), &"33".repeat(32)),
        ] {
            assert!(shipment.check(NEW, stage(&altered)).is_err());
        }
        stamp.image.name = "a".into();
        assert!(expected(&stamp).is_err());
        stamp.image = manifest.images[1].clone();
        stamp.release = "other".into();
        assert!(expected(&stamp).is_err());
    }

    #[test]
    fn a_stage_cannot_be_selected_from_an_incomplete_or_ambiguous_record() {
        let valid = report(NEW);
        for invalid in [
            valid.replace("slot: B", "slot: unknown"),
            valid.replace("measurement:", "different:"),
            valid.replace("sha256:", "other:"),
            valid.replace(NEW, &NEW.to_uppercase()),
            valid.replace(NEW, &"0".repeat(32)),
            format!("{valid}transfer: {OLD}\n"),
            format!("{valid}---\n{valid}"),
        ] {
            assert!(Staged::report(&peer(), invalid.as_bytes(), None).is_err());
        }
    }
}
