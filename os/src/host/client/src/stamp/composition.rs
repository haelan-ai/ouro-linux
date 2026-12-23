// SPDX-License-Identifier: MPL-2.0

//! The project signs a base image. An organization chooses which programs
//! to add and which keys the node will trust. Approval covers that choice,
//! including the exact bytes the firmware will measure.
//!
//! Follow [`Prepared::prepare`], [`Prepared::review`] and [`Approved::sign`].
//! A file read from disk starts over at [`CheckedRelease::verify`].

use aws_lc_rs::signature::{KeyPair, RsaKeyPair};
use platform::{
    attest,
    pki::Anchors,
    plugin::Declaration,
    release::{self, Manifest, Stamp, layout, layout::Release},
};

use super::{anchors, release_hash, stamp};
use crate::{ceremony::Ceremony, extension, install, sign};
use protocol::client::review;

/// Reviewers can inspect a candidate. They cannot edit it or ask the
/// signer to substitute another image, ceremony or set of declarations.
///
/// ```compile_fail,E0599
/// fn skip_review(candidate: host::stamp::Prepared) {
///     candidate.sign();
/// }
/// ```
pub struct Prepared(review::Review<Ceremony, Anchors, Composition, Preview>);

struct Composition {
    release: Release,
    record: Stamp,
}

struct Preview {
    record: Stamp,
    declarations: Vec<Declaration>,
}

/// Interactive and automated review make the same decision.
pub enum Decision {
    Accept,
    Decline,
}

/// Approval carries the reviewed composition and can be used only once.
///
/// ```compile_fail,E0423
/// fn forge(candidate: host::stamp::Prepared) -> host::stamp::Approved {
///     host::stamp::Approved(candidate)
/// }
/// ```
///
/// ```compile_fail,E0382
/// fn reuse(approved: host::stamp::Approved) {
///     let _ = approved.sign();
///     let _ = approved.sign();
/// }
/// ```
pub struct Approved(review::Approved<Ceremony, Anchors, Composition>);

impl Prepared {
    /// Verify the project and the complete contents of every archive
    /// before asking anyone to accept its programs.
    pub fn prepare(
        ceremony: &Ceremony,
        mut release: Release,
        extensions: Vec<layout::Extension>,
    ) -> Result<Self, String> {
        let trust = organization(ceremony)?;
        let manifest = generic(
            trust
                .release_root
                .as_deref()
                .ok_or("missing project root")?,
            &trust.release,
            &release,
        )?;
        for extension in &extensions {
            extension::check_for(extension, &trust)
                .map_err(|why| format!("the image {} was refused: {why}", extension.name))?;
        }
        let added = extension::add(&release.boot, &extensions)?;
        release.boot = stamp(&added.image, &trust)?;
        release.extensions.extend(added.extensions);

        // The certificate starts on an eight-byte boundary. Padding
        // before it participates in the firmware measurement.
        release
            .boot
            .resize(release.boot.len().next_multiple_of(8), 0);
        let hash = release_hash(&release.boot)?;
        let image = manifest
            .images
            .into_iter()
            .find(|image| image.hash == hash)
            .ok_or("composition changed the project image")?;
        let mut record = Stamp {
            release: manifest.release,
            image,
            authenticode: measurement(&release.boot)?,
            extensions: added.pins,
            files: added.files,
        };
        // The signed document lists files in canonical order. Show that
        // order even when the caller supplied several extensions.
        record.files.sort();
        // Use the same review as a change to a setting. The organization
        // is the destination, its anchors are the state a reviewer saw,
        // and the owned bytes are the only input the signer can receive.
        review::Review::new(
            ceremony.clone(),
            trust,
            Composition { release, record },
            |_, _, held| {
                // Render the declarations from the finished image. Compare
                // canonical encodings because equivalent fields can reorder.
                let declarations = programs(&held.release.boot)?;
                if !declarations
                    .iter()
                    .map(Declaration::encode)
                    .eq(added.declarations.iter().map(Declaration::encode))
                {
                    return Err(
                        "the composed program list differs from the selected programs".into(),
                    );
                }
                Ok(Preview {
                    record: held.record.clone(),
                    declarations,
                })
            },
        )
        .map(Self)
    }

    /// Render the decision from this composition. Approval moves the
    /// complete value into the signer. Declining or failing drops it.
    pub fn review(
        self,
        decide: impl FnOnce(&Stamp, &[Declaration]) -> Result<Decision, String>,
    ) -> Result<Approved, String> {
        let preview = self.0.preview();
        match decide(&preview.record, &preview.declarations)? {
            Decision::Accept => Ok(Approved(self.0.approve())),
            Decision::Decline => {
                Err("nothing stamped: its programs weren't accepted (--yes accepts them)".into())
            }
        }
    }
}

impl Approved {
    /// Read the private key only after approval. A rotation during review
    /// requires a fresh composition because the key is part of the image.
    pub fn sign(self) -> Result<(Release, Stamp), String> {
        self.0.submit(sign_reviewed)
    }
}

fn sign_reviewed(
    ceremony: Ceremony,
    trust: Anchors,
    composition: Composition,
) -> Result<(Release, Stamp), String> {
    let Composition {
        mut release,
        record,
    } = composition;
    if organization(&ceremony)? != trust {
        return Err("the trust anchors changed during review, prepare the release again".into());
    }
    let db = trust.db.as_deref().ok_or("missing db certificate")?;
    let key = ceremony.private("db")?;
    let held = release::der(&key)
        .and_then(|key| RsaKeyPair::from_pkcs8(&key).ok())
        .ok_or("the db key isn't RSA")?;
    let expected = release::der(db).and_then(|der| release::public_key(&der));
    if expected.as_deref() != Some(held.public_key().as_ref()) {
        return Err("the db key doesn't match the certificate in the reviewed image".into());
    }
    release.boot = sign::authenticode(&release.boot, db, &key)?;
    if measurement(&release.boot)? != record.authenticode {
        return Err("signing changed the reviewed boot measurement".into());
    }
    let text = record.encode().into_bytes();
    let signature = sign::rsa(&key, &text)?;
    let signed = attest::verify_stamp(&text, &signature, db)?;
    if signed != record {
        return Err("the signed stamp differs from the one reviewed".into());
    }
    release.stamp = Some(layout::Stamp { text, signature });
    Ok((release, signed))
}

/// A checked release owns all the bytes it verified. Consumers can borrow
/// them or take them once. Editing the bytes requires giving up the proof.
///
/// ```compile_fail,E0596
/// fn replace_image(release: host::stamp::CheckedRelease) {
///     release.release().boot.clear();
/// }
/// ```
pub struct CheckedRelease {
    release: Release,
    stamp: Stamp,
    anchors: Anchors,
}

impl CheckedRelease {
    /// Run the installer's checks, including every pinned extension.
    pub fn verify(ceremony: &Ceremony, release: Release) -> Result<Self, String> {
        let install::Checked { stamp, anchors, .. } = install::verified(ceremony, &release)?;
        Ok(Self {
            release,
            stamp,
            anchors,
        })
    }

    pub fn release(&self) -> &Release {
        &self.release
    }

    pub fn stamp(&self) -> &Stamp {
        &self.stamp
    }

    /// The exact trust context used to validate this stamp and image.
    pub fn anchors(&self) -> &Anchors {
        &self.anchors
    }

    pub fn into_release(self) -> Release {
        self.release
    }
}

/// The organization chooses its active db certificate. A pending or
/// retired certificate can also be signed by this root, so checking its
/// issuer alone would be insufficient.
fn organization(ceremony: &Ceremony) -> Result<Anchors, String> {
    let trust = anchors(ceremony)?;
    let root = ceremony.read("organization-root")?;
    // One root can certify multiple keys, including both halves of a db
    // rotation. Its signed list tells us which key belongs in each role.
    let public = ceremony.dir.join("public");
    let text = std::fs::read_to_string(ceremony.fingerprints())
        .map_err(|err| format!("reading the organization's fingerprints: {err}"))?;
    let signature = std::fs::read(public.join("fingerprints.organization.sig"))
        .map_err(|err| format!("reading the organization's fingerprint signature: {err}"))?;
    attest::verify_ecdsa(text.as_bytes(), &signature, &root)
        .map_err(|why| format!("the organization's fingerprints: {why}"))?;
    let mut roles = std::collections::BTreeMap::new();
    for (name, hash) in crate::project::fingerprints(&text) {
        if roles.insert(name, hash).is_some() {
            return Err(format!("repeated fingerprint for {name}"));
        }
    }
    for (name, certificate) in [
        ("organization-root", Some(root.as_str())),
        ("project-root", trust.release_root.as_deref()),
        ("release", Some(trust.release.as_str())),
        ("db", trust.db.as_deref()),
        ("access-ca", Some(trust.access.as_str())),
        ("node-ca", trust.node.as_deref()),
        ("config-ca", trust.config.as_deref()),
    ] {
        let certificate = certificate.ok_or_else(|| format!("missing {name} certificate"))?;
        let der = release::der(certificate).ok_or_else(|| format!("invalid {name} certificate"))?;
        if roles.get(name) != Some(&attest::sha256(&der)) {
            return Err(format!(
                "the organization's fingerprints don't name this {name} certificate"
            ));
        }
        if matches!(name, "db" | "access-ca" | "node-ca" | "config-ca") {
            attest::verify_issued(certificate, &root)
                .map_err(|why| format!("the organization's {name} certificate: {why}"))?;
        }
    }
    Ok(trust)
}

fn measurement(boot: &[u8]) -> Result<[u8; 32], String> {
    release::authenticode(boot, attest::sha256)
        .ok_or_else(|| "the boot image isn't a PE file".into())
}

/// Both inventories must agree with the files on the image. Review
/// covers just the declarations added by the organization.
fn programs(boot: &[u8]) -> Result<Vec<Declaration>, String> {
    let place = release::stamp_place(boot).ok_or("the boot image has no stamp place")?;
    Ok(extension::programs(boot, &place, true)?
        .into_iter()
        .filter_map(|(program, added)| added.then_some(program))
        .collect())
}

fn project(root: &str, key: &str, release: &Release) -> Result<Manifest, String> {
    attest::verify_issued(key, root)?;
    // The organization's choice of release key still governs the base
    // image. A carried certificate is also evidence the node will use.
    let manifest = attest::verify_release(&release.manifest, &release.signature, key)?;
    if let Some(certificate) = release.certificate.as_deref() {
        let certificate = std::str::from_utf8(certificate)
            .map_err(|_| "the release key's certificate isn't text")?;
        attest::verify_release_rooted(&release.manifest, &release.signature, certificate, root)?;
    }
    if manifest.release != release.name {
        return Err("the release name differs from its signed manifest".into());
    }
    Ok(manifest)
}

pub(super) fn generic(root: &str, key: &str, release: &Release) -> Result<Manifest, String> {
    if release.stamp.is_some() {
        return Err("the release is stamped already".into());
    }
    let manifest = project(root, key, release)?;
    if !manifest.names(&release_hash(&release.boot)?) {
        return Err(format!(
            "release {} doesn't name its boot image",
            manifest.release
        ));
    }
    install::pinned(&release.boot, release, &manifest)?;
    Ok(manifest)
}

/// Verify the detached stamp and both image identities. The project hash
/// intentionally ignores the organization's additions. The firmware
/// measurement covers them, including the trust anchors.
pub(crate) fn verified(
    ceremony: &Ceremony,
    release: &Release,
) -> Result<(Stamp, Manifest, Anchors), String> {
    let stamped =
        release
            .stamp
            .as_ref()
            .ok_or(concat!("isn't stamped: ", env!("CLI"), " release stamp"))?;
    let trust = organization(ceremony)?;
    let db = trust.db.as_deref().ok_or("missing db certificate")?;
    let stamp = attest::verify_stamp(&stamped.text, &stamped.signature, db)?;
    if measurement(&release.boot)? != stamp.authenticode {
        return Err("the stamp doesn't name its boot image".into());
    }
    let manifest = project(
        trust
            .release_root
            .as_deref()
            .ok_or("missing project root")?,
        &trust.release,
        release,
    )?;
    if stamp.release != manifest.release
        || !manifest.images.contains(&stamp.image)
        || release_hash(&release.boot)? != stamp.image.hash
    {
        return Err(format!(
            "release {} doesn't name the stamped boot image",
            manifest.release
        ));
    }
    let at = release::anchors(&release.boot).ok_or("the boot image has no unique anchors")?;
    let encoded = trust.encode();
    if !release.boot[at]
        .strip_prefix(encoded.as_bytes())
        .is_some_and(|padding| padding.iter().all(|byte| *byte == 0))
    {
        return Err("the stamped image holds different trust anchors".into());
    }
    programs(&release.boot)?;
    Ok((stamp, manifest, trust))
}
