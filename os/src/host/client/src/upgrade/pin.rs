// SPDX-License-Identifier: MPL-2.0

//! A pin is the local expectation used to recognize a later boot.
//! Committing a slot and changing that expectation are separate decisions.
//! Hold the old trust evidence through the trial, then compare it under
//! the file writer's lock before replacing anything.

use super::{CheckedRelease, Installation, identity};
use crate::{ceremony::Ceremony, endpoint::Endpoint, fleet::Node, stamp, trust};
use platform::{pki::Anchors, release::layout::Release};
use protocol::upgrade::{Committed, Selection};
use std::{fs, path::PathBuf};
use store::Key;

/// Captured before asking for a reboot. Only a verified local release
/// can supply an expected composition for automatic trust.
pub(super) struct Target {
    organization: PathBuf,
    node: Node,
    anchors: Anchors,
    image: String,
    measurement: String,
}

impl Target {
    pub(super) fn expect(
        &self,
        installation: Installation,
    ) -> protocol::upgrade::Expected<Installation> {
        protocol::upgrade::Expected::new(installation, &self.image, &self.measurement)
    }
}

pub(super) fn checked(
    endpoint: &Endpoint,
    release: Release,
) -> Result<(CheckedRelease, Result<Target, String>), String> {
    let filed = endpoint.filed_node();
    let organization = filed
        .as_ref()
        .map(|(dir, _)| dir.clone())
        .or_else(crate::home::organization)
        .ok_or("select an organization to verify the stamped release")?;
    let ceremony = Ceremony::new(&organization);
    let release = CheckedRelease::verify(&ceremony, release)
        .map_err(|err| format!("local release verification failed: {err}"))?;
    let anchors = release.anchors().clone();
    if stamp::anchors(&ceremony)? != anchors {
        return Err("the organization changed during verification".into());
    }
    let (image, measurement) = identity(&release);
    let target = filed
        .filter(|(_, node)| node.get("key").is_some_and(|key| !key.is_empty()))
        .map(|(_, node)| Target {
            organization,
            node,
            anchors,
            image,
            measurement,
        })
        .ok_or_else(|| {
            "this installation had no unique attestation key on file before the trial".to_owned()
        });
    Ok((release, target))
}

/// The operator may stage from a different computer. A report from the
/// machine asking to be trusted cannot supply our independent expectation.
pub(super) fn filed(endpoint: &Endpoint, selection: &Selection) -> Result<Target, String> {
    let (directory, _) = endpoint
        .filed_node()
        .ok_or("no unique installation on file")?;
    let files = fs::read_dir(directory.join("releases"))
        .map_err(|err| format!("reading filed releases: {err}"))?;
    for entry in files.flatten() {
        let path = entry.path();
        if path.extension() != Some("tar".as_ref()) {
            continue;
        }
        if let Ok(release) = super::read(&path)
            && let Ok((release, target)) = checked(endpoint, release)
            && identity(&release)
                == (
                    selection.image().to_owned(),
                    selection.measurement().to_owned(),
                )
        {
            return target;
        }
    }
    Err("no locally verified release matches the staged composition".into())
}

/// Evidence of one committed trial. The installation and choice travel
/// with it so a caller cannot redirect the pin to a different node.
///
/// ```compile_fail,E0425
/// fn trust_by_address(endpoint: &host::endpoint::Endpoint) {
///     host::upgrade::pin(endpoint);
/// }
/// ```
#[must_use]
pub struct Completed {
    endpoint: Endpoint,
    trial: Committed<Installation, Key>,
    target: Result<Target, String>,
}

impl Completed {
    pub(super) fn new(
        endpoint: Endpoint,
        trial: Committed<Installation, Key>,
        target: Result<Target, String>,
    ) -> Self {
        Self {
            endpoint,
            trial,
            target,
        }
    }

    /// The node committed this slot, even when the later quote is absent.
    pub fn slot(&self) -> &str {
        self.trial.selection().slot()
    }

    /// Consume one trial. Verify a fresh nonce and session exporter, then
    /// compare both the key and the firmware measurement before writing.
    pub fn pin(self) -> Result<String, String> {
        let target = self.target?;
        let verified =
            trust::attest(&self.endpoint).map_err(|why| format!("attesting failed: {why}"))?;
        let pin = observed(target.node.get("key"), &verified)?;
        let chosen = self
            .trial
            .confirm(&self.endpoint.certificate(), &pin.image)
            .ok_or("the quote does not match the committed installation and measurement")?;
        if target.image != chosen.image() || target.measurement != chosen.measurement() {
            return Err("the trial differs from the independently checked release".into());
        }
        if stamp::anchors(&Ceremony::new(&target.organization))? != target.anchors {
            return Err("the organization's trust anchors changed during the upgrade".into());
        }
        trust::pin_if_unchanged(&self.endpoint, &pin, &target.organization, &target.node)
            .map_err(|err| err.to_string())?;
        Ok(pin.image)
    }
}

/// Only called on the nonce-bound response to this trial's attestation.
/// The caller still compares the measurement with the requested image.
fn observed(
    original: Option<&str>,
    quote: &platform::attest::Verified,
) -> Result<trust::Pin, String> {
    if quote.recovered {
        return Err("recovery was used on this boot. Review recovery before trusting it".into());
    }
    if !quote.locked {
        return Err("the node has yet to lock its disk keys".into());
    }
    let image = quote.image.ok_or("the node named no boot image")?;
    let key = trust::hex(&quote.key);
    if key.is_empty() || original != Some(&key) {
        return Err("the node's attestation key changed".into());
    }
    Ok(trust::Pin {
        key,
        image: format!("sha256:{}", trust::hex(&image)),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_upgrade_cannot_establish_first_trust_or_clear_a_recovery_warning() {
        let mut quote = platform::attest::Verified {
            key: vec![3],
            image: Some([7; 32]),
            recovered: false,
            locked: true,
            programs: vec![],
            history: None,
            checkpoint: None,
            release: None,
        };
        assert!(observed(None, &quote).is_err());
        assert!(observed(Some("04"), &quote).is_err());
        assert_eq!(
            observed(Some("03"), &quote).unwrap().image,
            format!("sha256:{}", "07".repeat(32))
        );
        quote.recovered = true;
        assert!(observed(Some("03"), &quote).is_err());
        quote.recovered = false;
        quote.locked = false;
        assert!(observed(Some("03"), &quote).is_err());
        quote.locked = true;
        quote.image = None;
        assert!(observed(Some("03"), &quote).is_err());
    }
}
