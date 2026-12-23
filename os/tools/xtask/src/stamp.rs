// SPDX-License-Identifier: MPL-2.0

//! Releases and stamping, cli's (`cli release stamp`,
//! `src/host/client/src/stamp.rs`), with the development ceremony: every
//! generic image xtask builds is a release, one file with the extensions
//! it pins and its manifest signed with the release key, and is stamped
//! and signed as an organization would.

use release::layout::Release;

use crate::{Result, ceremony};

pub use host::stamp::placeholder;

/// The anchors the ceremony published.
pub fn anchors() -> Result<pki::Anchors> {
    ceremony::ready()?;
    Ok(host::stamp::anchors(&ceremony::ceremony())?)
}

/// SHA-256 of `bytes`.
pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    attest::sha256(bytes)
}

/// The release step. A project signs the generic image. Only a development
/// build also acts as an organization and stamps a copy.
pub fn release(
    generic: Vec<u8>,
    image: &str,
    name: &str,
    extensions: Vec<(String, Vec<u8>)>,
    extension_files: Vec<release::File>,
) -> Result<Release> {
    let project = match ceremony::project()? {
        Some(project) => project,
        None => {
            ceremony::ready()?;
            ceremony::development_project()
        }
    };
    Ok(host::stamp::release(
        &project,
        generic,
        image,
        name,
        extensions,
        extension_files,
    )?)
}

/// `manifest`, as text, and the release key's signature over it.
pub fn sign_manifest(manifest: &release::Manifest) -> Result<(Vec<u8>, Vec<u8>)> {
    crate::shipping::lab_keys()?;
    ceremony::ready()?;
    Ok(host::stamp::sign_manifest(
        &ceremony::development_project(),
        manifest,
    )?)
}

/// First make a stamp the way a person does, accepting the complete,
/// signed fixture. The lab then makes a stamp that omits one program
/// while keeping the same extension bytes. The node must refuse that
/// program. A missing declaration or an altered image invalidates the test.
pub fn with_stranger(
    generic: &std::path::Path,
    out: &std::path::Path,
    fixture: release::layout::Extension,
    extra: Option<release::layout::Extension>,
) -> Result<Release> {
    crate::shipping::lab_keys()?;
    let accepted = out.with_extension("accepted.tar");
    let mut images = vec![fixture];
    images.extend(extra);
    crate::bench::stamp(generic, &accepted, &images)?;
    let good = host::stamp::read_release(&accepted)?;
    let index = images[0]
        .declarations
        .iter()
        .position(|(name, _)| name == "stranger")
        .ok_or("the fixture has no stranger to refuse")?;
    images[0].declarations.remove(index);
    // Deliberately violate the project's program list here in the lab.
    // Only the development keys make this malformed specimen possible.
    let mut changed = host::stamp::read_release(generic)?;
    let added = host::extension::add(&changed.boot, &images)?;
    let ceremony = ceremony::ceremony();
    let db = ceremony.read("db")?;
    let key = ceremony.private("db")?;
    let stamped = host::stamp::stamp(&added.image, &anchors()?)?;
    changed.boot = host::sign::authenticode(&stamped, &db, &key)?;
    changed.extensions.extend(added.extensions);
    let signed = good.stamp.as_ref().ok_or("missing accepted stamp")?;
    let record = attest::verify_stamp(&signed.text, &signed.signature, &db)?;
    detached(&mut changed, record)?;
    if changed.extensions != good.extensions || changed.manifest != good.manifest {
        return Err("the stranger test changed the extension bytes or base manifest".into());
    }
    host::stamp::write_release(out, &changed)?;
    Ok(changed)
}

/// Sign only the lab's statement about the bytes it is about to send.
/// In the firmware test the EFI signature on those bytes must stay stale.
pub(super) fn detached(release: &mut Release, mut record: release::Stamp) -> Result {
    crate::shipping::lab_keys()?;
    record.authenticode = release::authenticode(&release.boot, sha256)
        .ok_or("the lab's changed image isn't a PE file")?;
    let text = record.encode().into_bytes();
    let signature = host::sign::rsa(&ceremony::ceremony().private("db")?, &text)?;
    release.stamp = Some(release::layout::Stamp { text, signature });
    Ok(())
}
