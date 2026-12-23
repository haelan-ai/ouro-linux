// SPDX-License-Identifier: MPL-2.0

//! Verifies what a node attests, on the verifier's own machine.
//!
//! The node sends its evidence: a TPM quote over its PCRs and a nonce the
//! verifier chose, hashed with the exporter value of the TLS session it
//! was asked over ([`qualifying`]), so it can't be relayed into another
//! session; the PCRs' values, the attestation key's public area, and
//! the two logs of what was measured into them: the firmware's (PCRs 0–7,
//! the UKI among them in PCR 4) and IMA's (PCR 10, every program run since).
//! [`verify`] checks the quote's signature with that key, that it's for this
//! nonce, that it covers these values, and that replaying each log gives
//! exactly them. What's left is what the node ran, which no log can lie
//! about without the TPM's signature failing: [`Verified`].
//!
//! Trusting the key itself is the verifier's business: pin it the first
//! time, as SSH pins a host key, or check it against the TPM maker's
//! endorsement certificate, later.

use aws_lc_rs::{
    digest::{SHA256, digest},
    signature::{
        ECDSA_P256_SHA256_ASN1, ECDSA_P256_SHA256_FIXED, RSA_PKCS1_2048_8192_SHA256,
        UnparsedPublicKey,
    },
};

/// The PCRs a node quotes: the firmware's, and IMA's.
pub const PCRS: [u32; 11] = [0, 1, 2, 3, 4, 5, 6, 7, 10, 11, tpm::LOCK_PCR];

/// The PCRs a node quotes to vouch for something it saw ([`vouching`]):
/// [`PCRS`], and PCR 23, which nothing extends, so the selection itself
/// tells a vouch from an attestation, and neither passes for the other.
pub const VOUCH_PCRS: [u32; 12] = [0, 1, 2, 3, 4, 5, 6, 7, 10, 11, tpm::LOCK_PCR, 23];

/// What the TPM quotes when a node vouches for `digest`, such as an
/// engram's SHA-256: SHA-256 of a label, then the digest, so it means
/// nothing as an attestation's nonce.
pub fn vouching(digest: &[u8; 32]) -> [u8; 32] {
    let mut input = b"node vouches for ".to_vec();
    input.extend_from_slice(digest);
    sha256(&input)
}

/// Checks `evidence` is this node's vouch for `digest` ([`vouching`],
/// [`VOUCH_PCRS`]): which node saw it, and in what state, as
/// [`verify`] gives for an attestation.
pub fn verify_vouch(evidence: &Evidence, digest: &[u8; 32]) -> Result<Verified, String> {
    verify_quoted(evidence, &vouching(digest), &VOUCH_PCRS)
}

/// Checks `quote` alone is a vouch for `digest` ([`vouching`],
/// [`VOUCH_PCRS`]), without the logs that say what state the PCRs were in:
/// that the TPM whose key `quote` carries signed it. Gives that key, as an
/// uncompressed P-256 point, for the caller to compare with the one it
/// pins. Enough to know which node said something, such as a member's
/// result for an envelope, however many hands it passed through.
pub fn verify_vouched(quote: &tpm::Quote, digest: &[u8; 32]) -> Result<Vec<u8>, String> {
    let key = point(&quote.key).ok_or("the vouching key isn't an ECC P-256 key")?;
    let mut signature = pad(&quote.r);
    signature.extend_from_slice(&pad(&quote.s));
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &key)
        .verify(&quote.attest, &signature)
        .map_err(|_| "the vouch's signature doesn't verify with its key")?;
    let (extra, selected, _) = quoted(&quote.attest).ok_or("the vouch is malformed")?;
    if extra != vouching(digest) {
        return Err("the vouch is for something else".to_owned());
    }
    if selected != VOUCH_PCRS {
        return Err("the vouch quotes other PCRs than a vouch does".to_owned());
    }
    Ok(key)
}

/// The PCR break-glass recovery is measured into: zeros, or extended once
/// with [`recovery`], on a boot where recovery was used or hasn't been
/// acknowledged since. Nothing else extends it, so it needs no log.
pub const RECOVERY_PCR: u32 = 11;

/// What break-glass recovery extends PCR 11 with.
pub fn recovery() -> [u8; 32] {
    digest(&SHA256, b"break glass used")
        .as_ref()
        .try_into()
        .expect("32 bytes")
}

/// The PCR IMA measures into.
pub const IMA_PCR: u32 = 10;

/// What a node sends.
#[derive(Clone, Debug)]
pub struct Evidence {
    pub quote: tpm::Quote,
    /// The firmware's log, in the TCG's crypto-agile format.
    pub firmware_log: Vec<u8>,
    /// IMA's binary measurement list.
    pub ima_log: Vec<u8>,
    /// The TPM's certificate of the history's NV index (`platform::history::INDEX`),
    /// by the same attestation key, for the same nonce: absent before the
    /// node's first change.
    pub history: Option<tpm::Quote>,
    /// The TPM's certificate of the history's checkpoint index
    /// (`platform::history::CHECKPOINT`), the same way.
    pub checkpoint: Option<tpm::Quote>,
    /// The release the node says it booted, with its stamp, for a peer to
    /// vouch for its image by ([`vouch`]); nothing the quote covers.
    pub shown: Option<release::Shown>,
}

/// What a verified quote says the node ran.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Verified {
    /// The attestation key, as an uncompressed P-256 point: what to pin.
    pub key: Vec<u8>,
    /// The last application the firmware started, the UKI: its
    /// Authenticode SHA-256.
    pub image: Option<[u8; 32]>,
    /// Whether break-glass recovery was used, and not yet acknowledged.
    pub recovered: bool,
    /// Whether init had locked the disk keys (`tpm::LOCK_PCR`) when the
    /// quote was made, as it does once the disks are open.
    pub locked: bool,
    /// Each file IMA measured, in order: its path and SHA-256.
    pub programs: Vec<(String, [u8; 32])>,
    /// The history's NV index as the TPM certified it: every change's hash
    /// since the node's first, extended in order, which [`replay`] gives
    /// from the node's `history.Change.v1.state`.
    pub history: Option<[u8; 32]>,
    /// The history's checkpoint index as the TPM certified it: the
    /// checkpointed changes, extended in order.
    pub checkpoint: Option<[u8; 32]>,
    /// Whether the verifier vouches for the release the node showed
    /// ([`vouch`]): its name, or why not; `None` when it showed none, or
    /// nothing judged it, as [`verify`] doesn't.
    pub release: Option<Result<String, String>>,
}

/// The names of IMA's first entry, the firmware's PCRs, which is no file:
/// `boot_aggregate`, or `boot_aggregate_late` from a kernel that starts IMA
/// after the drivers whose probe waited (`IMA_INIT_LATE_SYNC`), as a TPM
/// behind the firmware's FF-A interface does.
pub const AGGREGATES: [&str; 2] = ["boot_aggregate", "boot_aggregate_late"];

/// Each program IMA measured that `manifest`, the release's, doesn't name
/// with that SHA-256: by its path, with what it measured as. IMA's first
/// entry (`AGGREGATES`) is no file. Empty when every program the node ran
/// is one its release holds.
pub fn unexpected(
    programs: &[(String, [u8; 32])],
    manifest: &release::Manifest,
) -> Vec<(String, [u8; 32])> {
    programs
        .iter()
        .filter(|(path, hash)| {
            !AGGREGATES.contains(&path.as_str())
                && manifest.file(path).is_none_or(|file| file.hash != *hash)
        })
        .cloned()
        .collect()
}

/// What the TPM quotes as its qualifying data: SHA-256 of the verifier's
/// `nonce`, then the exporter value of the TLS session it was asked over
/// (`store::tls::EXPORTER`), empty when there was none, as on the node's
/// own socket. Both ends of one session compute the same; a node in the
/// middle has a session with each, and two exporters.
pub fn qualifying(nonce: &[u8], exporter: &[u8]) -> [u8; 32] {
    let mut input = nonce.to_vec();
    input.extend_from_slice(exporter);
    sha256(&input)
}

/// Checks `evidence` against `nonce`, the one the verifier sent, and
/// `exporter`, its session's exporter value (empty for none).
pub fn verify(evidence: &Evidence, nonce: &[u8], exporter: &[u8]) -> Result<Verified, String> {
    verify_quoted(evidence, &qualifying(nonce, exporter), &PCRS)
}

/// Checks `evidence` is a quote of `selection` for `nonce`, its qualifying
/// data, whose logs replay to what it quoted.
fn verify_quoted(
    evidence: &Evidence,
    nonce: &[u8; 32],
    selection: &[u32],
) -> Result<Verified, String> {
    let nonce = nonce.as_slice();
    let key = point(&evidence.quote.key).ok_or("the attestation key isn't an ECC P-256 key")?;

    // The signature, over the attestation structure.
    let mut signature = pad(&evidence.quote.r);
    signature.extend_from_slice(&pad(&evidence.quote.s));
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &key)
        .verify(&evidence.quote.attest, &signature)
        .map_err(|_| "the quote's signature doesn't verify with its key")?;

    // What was signed: a quote, for this nonce, of these PCRs.
    let (extra, selected, pcr_digest) =
        quoted(&evidence.quote.attest).ok_or("the quote is malformed")?;
    if extra != nonce {
        return Err(
            "the quote is for another nonce or session: an old one replayed, or relayed".to_owned(),
        );
    }
    if selected != selection {
        return Err(format!(
            "the quote covers PCRs {selected:?}, not {selection:?}"
        ));
    }

    // The logs, replayed, give exactly the PCRs the TPM quoted. IMA's is
    // read after the quote, so it may go on past it: the quote covers the
    // start of it after which the PCRs' digest is the quoted one.
    let mut pcrs = [[0u8; 32]; 24];
    let image = replay_firmware(&evidence.firmware_log, &mut pcrs)
        .ok_or("the firmware's log is malformed")?;
    // PCR 11: zeros, or recovery's measurement once. The lock: zeros, or
    // init's measurement once.
    let once = |digest: &[u8; 32]| {
        let mut value = [0u8; 32];
        extend(&mut value, digest);
        value
    };
    let mut found = None;
    'states: for (recovered, recovery) in [(false, [0u8; 32]), (true, once(&recovery()))] {
        for (locked, lock) in [(true, once(&tpm::LOCKED)), (false, [0u8; 32])] {
            let mut replayed = pcrs;
            replayed[RECOVERY_PCR as usize] = recovery;
            replayed[tpm::LOCK_PCR as usize] = lock;
            let programs = replay_ima(&evidence.ima_log, &mut replayed, pcr_digest, selection)
                .ok_or("IMA's log is malformed")?;
            if let Some(programs) = programs {
                found = Some((recovered, locked, programs));
                break 'states;
            }
        }
    }
    let (recovered, locked, programs) = found
        .ok_or("replaying the logs doesn't give the PCRs the TPM quoted: a log was changed")?;
    let history = match &evidence.history {
        None => None,
        Some(certificate) => Some(certified_history(certificate, &key, nonce)?),
    };
    let checkpoint = match &evidence.checkpoint {
        None => None,
        Some(certificate) => Some(certified_history(certificate, &key, nonce)?),
    };
    Ok(Verified {
        key,
        image,
        recovered,
        locked,
        programs,
        history,
        checkpoint,
        release: None,
    })
}

/// The history's index, from `certificate`, if the TPM signed it with
/// `key`, the quote's, for `nonce`.
fn certified_history(
    certificate: &tpm::Quote,
    key: &[u8],
    nonce: &[u8],
) -> Result<[u8; 32], String> {
    if point(&certificate.key).as_deref() != Some(key) {
        return Err("the history's certificate is by another key than the quote".to_owned());
    }
    let mut signature = pad(&certificate.r);
    signature.extend_from_slice(&pad(&certificate.s));
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, key)
        .verify(&certificate.attest, &signature)
        .map_err(|_| "the history's certificate doesn't verify with the attestation key")?;
    let mut input = Input(&certificate.attest);
    if input.u32() != Some(0xff54_4347) || input.u16() != Some(0x8014) {
        return Err("the history's certificate isn't an NV index's".to_owned());
    }
    let malformed = || "the history's certificate is malformed".to_owned();
    input.sized().ok_or_else(malformed)?; // the signer's name
    if input.sized().ok_or_else(malformed)? != nonce {
        return Err("the history's certificate is for another nonce".to_owned());
    }
    input.take(17 + 8).ok_or_else(malformed)?; // clock and firmware version
    let name = input.sized().ok_or_else(malformed)?; // the index's name
    let _ = name;
    input.u16().ok_or_else(malformed)?; // offset
    input
        .sized()
        .and_then(|contents| contents.try_into().ok())
        .ok_or_else(malformed)
}

/// What the history's index holds after `changes`, each change's hash in
/// order, extended onto `anchor`: zeros before the node's first change, or
/// what the history says it held before the oldest change it still keeps.
pub fn replay(anchor: [u8; 32], changes: &[[u8; 32]]) -> [u8; 32] {
    let mut value = anchor;
    for change in changes {
        extend(&mut value, change);
    }
    value
}

/// What a manifest the release key signs is read as: a release's, or an
/// extension's, which a project packs and signs the same way. The checks
/// below are one for both; only this last step knows which it is.
pub trait Signed: Sized {
    /// The manifest `text` says, or why it says none.
    fn read(text: &str) -> Result<Self, String>;
}

impl Signed for release::Manifest {
    fn read(text: &str) -> Result<Self, String> {
        release::Manifest::read(text)
    }
}

impl Signed for release::extension::Manifest {
    fn read(text: &str) -> Result<Self, String> {
        Self::decode(text).ok_or_else(|| "the manifest is malformed".to_owned())
    }
}

/// The manifest `manifest` says, a release's or an extension's (`M`), if
/// `signature`, ECDSA P-256 over SHA-256 in DER as openssl makes it, is the
/// release key's, whose certificate is `release`, in PEM. Trusting that
/// certificate, as the one stamped into a node's image or pinned, is the
/// verifier's business.
pub fn verify_signed<M: Signed>(
    manifest: &[u8],
    signature: &[u8],
    release: &str,
) -> Result<M, String> {
    verify_ecdsa(manifest, signature, release)
        .map_err(|_| "the release key didn't sign this manifest")?;
    std::str::from_utf8(manifest)
        .map_err(|_| "the manifest is malformed: it isn't text".to_owned())
        .and_then(M::read)
}

/// `manifest` (`M`, as [`verify_signed`]) and the release key that signed
/// it, pinning the project's release `root`: `certificate`, the release
/// key's, carried beside the manifest, checked as the root's, then the
/// manifest's signature with that key. The certificate is returned for the
/// caller to check against revocations.
pub fn verify_signed_rooted<M: Signed>(
    manifest: &[u8],
    signature: &[u8],
    certificate: &str,
    root: &str,
) -> Result<M, String> {
    verify_issued(certificate, root)
        .map_err(|_| "the release root didn't certify the release key that signed it")?;
    verify_signed(manifest, signature, certificate)
}

/// A release's manifest, as [`verify_signed`] checks it.
pub fn verify_release(
    manifest: &[u8],
    signature: &[u8],
    release: &str,
) -> Result<release::Manifest, String> {
    verify_signed(manifest, signature, release)
}

/// A release's manifest on a node pinning the project's release `root`, as
/// [`verify_signed_rooted`] checks it.
pub fn verify_release_rooted(
    manifest: &[u8],
    signature: &[u8],
    certificate: &str,
    root: &str,
) -> Result<release::Manifest, String> {
    verify_signed_rooted(manifest, signature, certificate, root)
}

/// The release a node runs, by the anchors of the node judging it: the
/// stamp `shown` gives must be db's and name the image the node booted
/// (`verified.image`), its manifest the release key's (or one the release
/// root certified) and name the stamp's image, and every program IMA
/// measured must be one that release, with what the stamp adds, holds.
/// Gives the release's name and the image's, as `release/image`.
pub fn vouch(
    verified: &Verified,
    shown: &release::Shown,
    anchors: &pki::Anchors,
) -> Result<String, String> {
    let db = anchors
        .db
        .as_deref()
        .ok_or("this node's image pins no db certificate, so it vouches for no stamp")?;
    let stamp = verify_stamp(&shown.stamp, &shown.stamp_signature, db)?;
    if verified.image != Some(stamp.authenticode) {
        return Err("its stamp names another image than the one it booted".to_owned());
    }
    let mut manifest = match (&shown.certificate, &anchors.release_root) {
        (Some(certificate), Some(root)) => {
            verify_release_rooted(&shown.manifest, &shown.signature, certificate, root)?
        }
        _ => verify_release(&shown.manifest, &shown.signature, &anchors.release)?,
    };
    if !manifest.names(&stamp.image.hash) {
        return Err("its release's manifest doesn't name the image its stamp does".to_owned());
    }
    manifest.extensions.extend(stamp.extensions.iter().cloned());
    manifest.files.extend(stamp.files.iter().cloned());
    let strangers = unexpected(&verified.programs, &manifest);
    if !strangers.is_empty() {
        let paths: Vec<&str> = strangers.iter().map(|(path, _)| path.as_str()).collect();
        return Err(format!(
            "it ran what its release doesn't hold: {}",
            paths.join(", ")
        ));
    }
    Ok(format!("{}/{}", stamp.release, stamp.image.name))
}

/// Whether `signature`, ECDSA P-256 over SHA-256 in DER, is over
/// `message` by the key of `certificate`, in PEM.
pub fn verify_ecdsa(message: &[u8], signature: &[u8], certificate: &str) -> Result<(), String> {
    let key = release::der(certificate)
        .and_then(|der| release::public_key(&der))
        .ok_or("the certificate is malformed")?;
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, &key)
        .verify(message, signature)
        .map_err(|_| "the signature doesn't verify".to_owned())
}

/// Whether the key of `issuer`, an ECDSA P-256 certificate in PEM, as the
/// ceremony's roots are, signed `certificate`, in PEM.
/// Who signed `documents`, an apply, if `signature` (ECDSA P-256 over
/// them, DER) is by the key of `signer`, a certificate in PEM that the
/// config CA, `config` in PEM, issued: the signer's common name.
pub fn verify_config(
    documents: &[u8],
    signature: &[u8],
    signer: &str,
    config: &str,
) -> Result<String, String> {
    verify_issued(signer, config)
        .map_err(|why| format!("the signer isn't the config CA's: {why}"))?;
    verify_ecdsa(documents, signature, signer)
        .map_err(|_| "the signature over the config isn't the signer's".to_owned())?;
    release::der(signer)
        .and_then(|der| pki::name(&der))
        .ok_or_else(|| "the signer's certificate names no one".to_owned())
}

pub fn verify_issued(certificate: &str, issuer: &str) -> Result<(), String> {
    let der = release::der(certificate).ok_or("the certificate is malformed")?;
    let parts = release::certificate(&der).ok_or("the certificate is malformed")?;
    let key = release::der(issuer)
        .and_then(|der| release::public_key(&der))
        .ok_or("the issuer's certificate is malformed")?;
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, &key)
        .verify(parts.signed, parts.signature)
        .map_err(|_| "the issuer didn't sign this certificate".to_owned())
}

/// Whom a node's identity names: its server certificate, PEM, which the
/// node CA, `node_ca`, issued, and its key, PKCS #8 PEM, which must be the
/// certificate's.
pub fn verify_identity(certificate: &str, key: &str, node_ca: &str) -> Result<String, String> {
    verify_issued(certificate, node_ca)
        .map_err(|why| format!("the node's certificate isn't the node CA's: {why}"))?;
    let der = release::der(certificate).ok_or("the certificate is malformed")?;
    let held = release::der(key)
        .and_then(|key| {
            aws_lc_rs::signature::EcdsaKeyPair::from_pkcs8(
                &aws_lc_rs::signature::ECDSA_P256_SHA256_ASN1_SIGNING,
                &key,
            )
            .ok()
        })
        .ok_or("the node's key isn't ECDSA P-256")?;
    let named = release::public_key(&der).ok_or("the certificate is malformed")?;
    if aws_lc_rs::signature::KeyPair::public_key(&held).as_ref() != named.as_slice() {
        return Err("the node's key isn't its certificate's".to_owned());
    }
    Ok(pki::name(&der).unwrap_or_default())
}

/// SHA-256 of `bytes`.
pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    digest(&SHA256, bytes)
        .as_ref()
        .try_into()
        .expect("32 bytes")
}

/// The stamp `text` says it is, if `signature`, RSA PKCS #1 v1.5
/// over SHA-256 as openssl makes it, is the organization's db key's, whose
/// certificate is `db`, in PEM. With [`verify_release`], it ties an
/// attested image (`Verified::image`, the stamp's `authenticode`) to the
/// release a manifest names (the stamp's `image.hash`).
pub fn verify_stamp(text: &[u8], signature: &[u8], db: &str) -> Result<release::Stamp, String> {
    let key = release::der(db)
        .and_then(|der| release::public_key(&der))
        .ok_or("the db certificate is malformed")?;
    UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, &key)
        .verify(text, signature)
        .map_err(|_| "the db key didn't sign this stamp")?;
    std::str::from_utf8(text)
        .ok()
        .and_then(release::Stamp::decode)
        .ok_or_else(|| "the stamp is malformed".to_owned())
}

/// A big-endian integer as 32 bytes, as a fixed-size signature half.
fn pad(half: &[u8]) -> Vec<u8> {
    let half = &half[half.len().saturating_sub(32)..];
    let mut out = vec![0; 32 - half.len()];
    out.extend_from_slice(half);
    out
}

/// The uncompressed point of an ECC public area (`TPMT_PUBLIC`).
fn point(public: &[u8]) -> Option<Vec<u8>> {
    let mut input = Input(public);
    if input.u16()? != 0x0023 {
        return None; // not ECC
    }
    input.take(2 + 4)?; // name algorithm, attributes
    input.sized()?; // policy
    if input.u16()? != 0x0010 {
        input.take(4)?; // a symmetric cipher's key bits and mode
    }
    if input.u16()? != 0x0010 {
        input.u16()?; // the scheme's hash
    }
    if input.u16()? != 0x0003 {
        return None; // not P-256
    }
    if input.u16()? != 0x0010 {
        input.u16()?; // the KDF's hash
    }
    let x = input.sized()?;
    let y = input.sized()?;
    let mut point = vec![4];
    point.extend_from_slice(&pad(x));
    point.extend_from_slice(&pad(y));
    Some(point)
}

/// A quote's `TPMS_ATTEST`: its extra data, the nonce; the PCRs it covers;
/// and their digest.
fn quoted(attest: &[u8]) -> Option<(&[u8], Vec<u32>, &[u8])> {
    let mut input = Input(attest);
    if input.u32()? != 0xff54_4347 || input.u16()? != 0x8018 {
        return None;
    }
    input.sized()?; // the signer's name
    let extra = input.sized()?;
    input.take(17 + 8)?; // clock and firmware version
    let mut pcrs = Vec::new();
    let selections = input.u32()?;
    for _ in 0..selections {
        let hash = input.u16()?;
        let size = input.take(1)?[0] as usize;
        let bitmap = input.take(size)?;
        if hash != 0x000b {
            continue;
        }
        for (byte, bits) in bitmap.iter().enumerate() {
            for bit in 0..8 {
                if bits & (1 << bit) != 0 {
                    pcrs.push((byte * 8 + bit) as u32);
                }
            }
        }
    }
    let pcr_digest = input.sized()?;
    Some((extra, pcrs, pcr_digest))
}

fn extend(pcr: &mut [u8; 32], measurement: &[u8]) {
    let mut both = pcr.to_vec();
    both.extend_from_slice(measurement);
    pcr.copy_from_slice(digest(&SHA256, &both).as_ref());
}

/// Replays the firmware's log into `pcrs`, and returns the last
/// application it started in PCR 4.
fn replay_firmware(log: &[u8], pcrs: &mut [[u8; 32]; 24]) -> Option<Option<[u8; 32]>> {
    let mut input = LittleEndian(log);
    // The header, in TPM 1.2's format, lists each algorithm's digest size.
    input.take(4 + 4 + 20)?;
    let length = input.u32()? as usize;
    let header = input.take(length)?;
    let mut spec = LittleEndian(header);
    spec.take(16 + 4 + 4)?;
    let mut sizes = Vec::new();
    let algorithms = spec.u32()?;
    for _ in 0..algorithms {
        let (alg, size) = (spec.u16()?, spec.u16()? as usize);
        sizes.push((alg, size));
    }

    let mut image = None;
    while !input.0.is_empty() {
        let pcr = input.u32()? as usize;
        let kind = input.u32()?;
        let mut sha256 = None;
        let digests = input.u32()?;
        for _ in 0..digests {
            let alg = input.u16()?;
            let size = sizes.iter().find(|(id, _)| *id == alg)?.1;
            let measured = input.take(size)?;
            if alg == 0x000b {
                sha256 = Some(<[u8; 32]>::try_from(measured).ok()?);
            }
        }
        let length = input.u32()? as usize;
        input.take(length)?;
        // EV_NO_ACTION records something without extending a PCR.
        if kind == 0x3 {
            continue;
        }
        let measured = sha256?;
        extend(pcrs.get_mut(pcr)?, &measured);
        if pcr == 4 && kind == 0x8000_0003 {
            image = Some(measured);
        }
    }
    Some(image)
}

/// The firmware's event type for a Secure Boot variable it measures into
/// PCR 7 (PK, KEK, db, dbx, SecureBoot): `EV_EFI_VARIABLE_DRIVER_CONFIG`.
const DRIVER_CONFIG: u32 = 0x8000_0001;

/// What PCR 7 will be once the firmware's Secure Boot variable `name`
/// (`db`, `dbx`, `KEK` or `PK`) holds `contents`, from `log`, the
/// firmware's event log of this boot: every PCR 7 event replayed, the one
/// measuring `name` with its `UEFI_VARIABLE_DATA` holding `contents` in
/// place of what it held. `None` if the log is malformed or measures no
/// such variable. Images the firmware checks against a key still in `db`
/// measure the same authority as before, so the rest replays as it is.
pub fn predict_pcr7(log: &[u8], name: &str, contents: &[u8]) -> Option<[u8; 32]> {
    let mut input = LittleEndian(log);
    input.take(4 + 4 + 20)?;
    let length = input.u32()? as usize;
    let header = input.take(length)?;
    let mut spec = LittleEndian(header);
    spec.take(16 + 4 + 4)?;
    let mut sizes = Vec::new();
    for _ in 0..spec.u32()? {
        let (alg, size) = (spec.u16()?, spec.u16()? as usize);
        sizes.push((alg, size));
    }
    let wanted: Vec<u8> = name.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let (mut pcr7, mut found) = ([0u8; 32], false);
    while !input.0.is_empty() {
        let pcr = input.u32()?;
        let kind = input.u32()?;
        let mut digest = None;
        for _ in 0..input.u32()? {
            let alg = input.u16()?;
            let size = sizes.iter().find(|(id, _)| *id == alg)?.1;
            let measured = input.take(size)?;
            if alg == 0x000b {
                digest = Some(<[u8; 32]>::try_from(measured).ok()?);
            }
        }
        let length = input.u32()? as usize;
        let data = input.take(length)?;
        if pcr != 7 || kind == 0x3 {
            continue;
        }
        let mut measured = digest?;
        // UEFI_VARIABLE_DATA: the vendor's GUID, the name's length in
        // characters and the data's in bytes, the name in UTF-16, the data.
        if kind == DRIVER_CONFIG && data.len() >= 32 {
            let chars = u64::from_le_bytes(data[16..24].try_into().ok()?) as usize;
            let name = data.get(32..32 + chars * 2)?;
            if name == wanted.as_slice() {
                let mut changed = data[..16].to_vec();
                changed.extend_from_slice(&(chars as u64).to_le_bytes());
                changed.extend_from_slice(&(contents.len() as u64).to_le_bytes());
                changed.extend_from_slice(name);
                changed.extend_from_slice(contents);
                measured = sha256(&changed);
                found = true;
            }
        }
        extend(&mut pcr7, &measured);
    }
    found.then_some(pcr7)
}

/// The variable's contents an authenticated write (`.auth`, an
/// `EFI_VARIABLE_AUTHENTICATION_2`) sets, as it replaces it: what follows
/// its time and its `WIN_CERTIFICATE_UEFI_GUID`, whose length is its first
/// field.
pub fn authenticated_contents(auth: &[u8]) -> Option<&[u8]> {
    let length = u32::from_le_bytes(auth.get(16..20)?.try_into().ok()?) as usize;
    // WIN_CERT_TYPE_EFI_GUID, revision 2.0.
    if auth.get(20..24)? != [0x00, 0x02, 0xf1, 0x0e] || length < 24 {
        return None;
    }
    auth.get(16 + length..)
}

/// A file IMA measured: its path and SHA-256.
type File = (String, [u8; 32]);

/// The digest a quote holds of the quoted PCRs' values, in order.
fn pcr_digest(pcrs: &[[u8; 32]; 24], selection: &[u32]) -> Vec<u8> {
    let values: Vec<u8> = selection
        .iter()
        .flat_map(|pcr| pcrs[*pcr as usize])
        .collect();
    digest(&SHA256, &values).as_ref().to_vec()
}

/// Replays IMA's binary list into PCR 10 until the quoted PCRs' digest is
/// `quoted`, and returns each file it lists up to there; `None` inside if
/// it never is. An `ima-ng` entry's data is its fields, each with its
/// length: the file's digest, as `sha256:` and the digest, then its path.
/// The SHA-256 bank is extended with the data's SHA-256; a violation,
/// which IMA logs with a digest of zeros, extends it with ones.
fn replay_ima(
    log: &[u8],
    pcrs: &mut [[u8; 32]; 24],
    quoted: &[u8],
    selection: &[u32],
) -> Option<Option<Vec<File>>> {
    let mut input = LittleEndian(log);
    let mut files = Vec::new();
    let mut covered = (pcr_digest(pcrs, selection) == quoted).then_some(0);
    while !input.0.is_empty() {
        let pcr = input.u32()? as usize;
        let sha1 = input.take(20)?;
        let length = input.u32()? as usize;
        let name = input.take(length)?;
        let length = input.u32()? as usize;
        let data = input.take(length)?;
        let measured = if sha1.iter().all(|&b| b == 0) {
            [0xff; 32]
        } else {
            <[u8; 32]>::try_from(digest(&SHA256, data).as_ref()).ok()?
        };
        extend(pcrs.get_mut(pcr)?, &measured);
        if name == b"ima-ng" {
            let mut fields = LittleEndian(data);
            let length = fields.u32()? as usize;
            let hash = fields.take(length)?;
            let length = fields.u32()? as usize;
            let path = fields.take(length)?;
            if let Some(file) = hash.strip_prefix(b"sha256:\0") {
                let path = String::from_utf8_lossy(path.strip_suffix(b"\0").unwrap_or(path));
                files.push((path.into_owned(), file.try_into().ok()?));
            }
        }
        if pcr_digest(pcrs, selection) == quoted {
            covered = Some(files.len());
        }
    }
    Some(covered.map(|count| {
        files.truncate(count);
        files
    }))
}

/// The TPM's structures: big-endian.
struct Input<'a>(&'a [u8]);

impl<'a> Input<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (taken, rest) = (self.0.get(..n)?, self.0.get(n..)?);
        self.0 = rest;
        Some(taken)
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_be_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }
    fn sized(&mut self) -> Option<&'a [u8]> {
        let n = self.u16()? as usize;
        self.take(n)
    }
}

/// The logs: little-endian, as the machine wrote them.
struct LittleEndian<'a>(&'a [u8]);

impl<'a> LittleEndian<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (taken, rest) = (self.0.get(..n)?, self.0.get(n..)?);
        self.0 = rest;
        Some(taken)
    }
    fn u16(&mut self) -> Option<u16> {
        Some(u16::from_le_bytes(self.take(2)?.try_into().ok()?))
    }
    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
}

mod wire;

#[cfg(test)]
mod tests;
