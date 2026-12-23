// SPDX-License-Identifier: MPL-2.0

//! trust: the node's trust in one program. It alone opens the TPM, and
//! does the cryptography programs without privilege can't do through the
//! kernel (Linux 7.3 restricts its crypto sockets), with AWS-LC. Served as
//! `trust.v1.Trust` on `store::TRUST_SOCKET`, on the node only; each call
//! is open only to the programs [`allowed`] names, which it knows by the
//! caller's user, as the kernel gives it. See the trustd design.
//!
//! - `Seal`, `Unseal`: the disk keys, for the volume plugin.
//! - `SealWithPassword`, `UnsealWithPassword`, `Extend`: break-glass
//!   recovery's TPM object and its measurement, for stored.
//! - `Attest`: a quote over the PCRs with the firmware's and IMA's logs,
//!   for stored's `Node.Attest`.
//! - `Hash`, `VerifyRelease`: SHA-256, and whether an image is a release
//!   the release key stamped into this image signed, for anyone.

mod prerequisites;
mod recovery;
mod revocation;
mod secureboot;
mod wear;

use std::{
    os::unix::{fs::PermissionsExt, net::UnixListener},
    process,
    sync::{Arc, Mutex, OnceLock},
};

use aws_lc_rs::digest::{Context, SHA256};
use platform::history::Platform;
use store::{
    TRUST_SOCKET,
    api::trust as trust_api,
    server::{self, Answered, Hasher},
};
use syscall::identity::users;

/// Where the kernel shows the firmware's log, and IMA's.
const FIRMWARE_LOG: &str = "/sys/kernel/security/tpm0/binary_bios_measurements";
const IMA_LOG: &str = "/sys/kernel/security/ima/binary_runtime_measurements";

/// The calls, by what each is open to.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Call {
    Seal,
    History,
    ReadHistory,
    Installation,
    Config,
    Recovery,
    Recover,
    Attest,
    Vouch,
    Evidence,
    Identity,
    Variables,
    Anyone,
}

/// Whether `caller`, a user, may make `call`. init and anything else run as
/// root may make every call, as it could open the TPM anyway.
fn allowed(caller: u32, call: Call) -> Result<(), String> {
    let allowed = caller == 0
        || match call {
            Call::Seal => caller == users::VOLUMES,
            // The history's head and changes, from the config program.
            Call::History => caller == users::CONFIG,
            Call::ReadHistory => caller == users::CONFIG || caller == users::INSTALL,
            Call::Installation => caller == users::INSTALL,
            // Signed config: the intake, in state, and config's replay.
            // and the install plugin, checking a first config.
            Call::Config => {
                caller == users::STATE || caller == users::CONFIG || caller == users::INSTALL
            }
            // A node's identity, which an install brings.
            Call::Identity => caller == users::INSTALL,
            // UEFI variables written: boot entries alone, which
            // `set_variable` checks by name too, by the boot plugin, and by
            // the install plugin for slot A's before the first boot.
            Call::Variables => caller == users::BOOT || caller == users::INSTALL,
            // Recovery's TPM object and measurement are trust's own now.
            Call::Recovery => false,
            // The console's `Node.Recover`, which state passes on.
            Call::Recover | Call::Attest => caller == users::STATE,
            // Vouching for what an agent saw, such as an engram, or for a
            // member's result for an envelope: inference, and whoever's
            // declaration grants it, `x:trust.Vouch`.
            Call::Vouch => caller == users::INFERENCE || declared(caller, "x:trust.Vouch"),
            // Other nodes' attestations: whoever's declaration grants
            // checking them, `x:trust.Evidence`, as the cluster's members
            // program's does; no program by name.
            Call::Evidence => declared(caller, "x:trust.Evidence"),
            Call::Anyone => true,
        };
    if allowed {
        Ok(())
    } else {
        Err(format!("user {caller} may not make this call"))
    }
}

/// Read once at startup, before accepting any caller.
fn permissions() -> &'static std::collections::BTreeMap<u32, Vec<String>> {
    static DECLARED: OnceLock<std::collections::BTreeMap<u32, Vec<String>>> = OnceLock::new();
    DECLARED.get_or_init(|| {
        plugin::Inventory::load()
            .unwrap_or_else(|why| fail(&format!("refusing the program inventory: {why}")))
            .permissions()
    })
}

/// Whether `caller`'s declaration, in the signed image, grants `wanted`.
fn declared(caller: u32, wanted: &str) -> bool {
    let (letters, reach) = pki::letters_and_reach(wanted).unwrap_or(("", None));
    permissions().get(&caller).is_some_and(|held| {
        letters
            .chars()
            .all(|letter| pki::may(held, letter, reach.unwrap_or_default(), pki::Class::Intent))
    })
}

struct Trustd {
    tpm: recovery::Tpm,
    /// Break-glass recovery, once the store can be reached.
    recovery: Arc<OnceLock<Arc<recovery::Recovery>>>,
}

impl Trustd {
    /// A quote of `pcrs` for `qualifying`, the history's index certified
    /// with it, and the logs.
    fn evidence(&self, qualifying: &[u8; 32], pcrs: &[u32]) -> Result<trust_api::Evidence, String> {
        let nonce = qualifying.as_slice();
        // The quote, then the logs: what's measured in between makes the
        // logs longer than the quote, and the verifier reads them as far
        // as the quote goes. The history's index is certified with the
        // quote, under one lock, so both are of one moment; none before
        // the first change.
        self.tpm(|tpm| {
            let quote = tpm.quote(nonce, pcrs)?;
            let history = tpm.certify_index(nonce, platform::history::INDEX).ok();
            let checkpoint = tpm.certify_index(nonce, platform::history::CHECKPOINT).ok();
            Ok((quote, history, checkpoint))
        })
        .and_then(|(quote, history, checkpoint)| {
            let read = |path| std::fs::read(path).map_err(|err| format!("reading {path}: {err}"));
            Ok(trust_api::Evidence {
                attest: quote.attest,
                r: quote.r,
                s: quote.s,
                key: quote.key,
                firmware_log: read(FIRMWARE_LOG)?,
                ima_log: read(IMA_LOG)?,
                history: history.map(|c| trust_api::Certificate {
                    attest: c.attest,
                    r: c.r,
                    s: c.s,
                }),
                checkpoint: checkpoint.map(|c| trust_api::Certificate {
                    attest: c.attest,
                    r: c.r,
                    s: c.s,
                }),
                // state adds the release the boot plugin says it booted.
                shown: None,
            })
        })
    }

    fn tpm<T>(
        &self,
        call: impl FnOnce(&mut tpm::Tpm<tpm::Device>) -> tpm::Result<T>,
    ) -> Result<T, String> {
        let mut tpm = self
            .tpm
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        call(&mut tpm).map_err(|err| err.to_string())
    }
}

/// The TPM, as the protocol's history uses it: the platform's
/// `history::INDEX` its register and `history::CHECKPOINT` its checkpoint.
/// trust's own, as the TPM's only user.
struct History<'a>(&'a mut tpm::Tpm<tpm::Device>);

impl Platform for History<'_> {
    type Error = tpm::Error;

    fn extend_history(&mut self, change: &[u8; 32]) -> tpm::Result<()> {
        self.0
            .extend_orderly_index(platform::history::INDEX, change)
    }

    fn extend_checkpoint(&mut self, change: &[u8; 32]) -> tpm::Result<()> {
        self.0.extend_index(platform::history::CHECKPOINT, change)
    }

    fn reset_history(&mut self) -> tpm::Result<()> {
        self.0.reset_index(platform::history::INDEX)
    }
}

fn expected(request: &trust_api::SealRequest) -> Result<Vec<(u32, [u8; 32])>, String> {
    request
        .expected
        .iter()
        .map(|pcr| {
            let value: [u8; 32] = pcr
                .value
                .clone()
                .try_into()
                .map_err(|_| "a PCR's value is 32 bytes".to_owned())?;
            Ok((pcr.index, value))
        })
        .collect()
}

fn sealed(bytes: &[u8]) -> Result<tpm::Sealed, String> {
    tpm::Sealed::decode(bytes).ok_or_else(|| "it isn't a sealed secret".to_owned())
}

impl server::Trust for Trustd {
    fn seal(&self, caller: u32, request: trust_api::SealRequest) -> Answered<Vec<u8>> {
        allowed(caller, Call::Seal)?;
        Ok(expected(&request).and_then(|expected| {
            self.tpm(|tpm| tpm.seal_expecting(&request.secret, &request.pcrs, &expected))
                .map(|sealed| sealed.encode())
        }))
    }

    fn unseal(&self, caller: u32, request: trust_api::UnsealRequest) -> Answered<Vec<u8>> {
        allowed(caller, Call::Seal)?;
        Ok(sealed(&request.sealed)
            .and_then(|sealed| self.tpm(|tpm| tpm.unseal(&sealed, &request.pcrs))))
    }

    fn seal_with_password(
        &self,
        caller: u32,
        request: trust_api::SealRequest,
    ) -> Answered<Vec<u8>> {
        allowed(caller, Call::Recovery)?;
        Ok(self
            .tpm(|tpm| tpm.seal_with_password(&request.secret, &request.pcrs, &request.password))
            .map(|sealed| sealed.encode()))
    }

    fn unseal_with_password(
        &self,
        caller: u32,
        request: trust_api::UnsealRequest,
    ) -> Answered<Vec<u8>> {
        allowed(caller, Call::Recovery)?;
        Ok(sealed(&request.sealed).and_then(|sealed| {
            self.tpm(|tpm| tpm.unseal_with_password(&sealed, &request.pcrs, &request.password))
        }))
    }

    fn recover(&self, caller: u32, phrase: &str) -> Answered<()> {
        allowed(caller, Call::Recover)?;
        Ok(match self.recovery.get() {
            Some(recovery) => recovery.recover(phrase),
            None => Err("break-glass recovery isn't ready yet".to_owned()),
        })
    }

    fn extend_history(&self, caller: u32, change: [u8; 32]) -> Answered<()> {
        allowed(caller, Call::History)?;
        Ok(self.tpm(|tpm| History(tpm).extend_history(&change)))
    }

    fn reset_history(&self, caller: u32) -> Answered<()> {
        allowed(caller, Call::History)?;
        Ok(self.tpm(|tpm| History(tpm).reset_history()))
    }

    fn extend_checkpoint(&self, caller: u32, change: [u8; 32]) -> Answered<()> {
        allowed(caller, Call::History)?;
        wear::flash();
        Ok(self.tpm(|tpm| History(tpm).extend_checkpoint(&change)))
    }

    fn commit_installation(&self, caller: u32, before: [u8; 32], slot: [u8; 32]) -> Answered<()> {
        allowed(caller, Call::Installation)?;
        let (digest, expected) = config::saved::installation::commitment(before, slot);
        // One lock covers the predecessor check, extend and readback.
        Ok(self
            .tpm(|tpm| {
                let index = platform::history::CHECKPOINT;
                if tpm.read_index(index)? != before {
                    return Ok(false);
                }
                wear::flash();
                History(tpm).extend_checkpoint(&digest)?;
                Ok(tpm.read_index(index)? == expected)
            })
            .and_then(|confirmed| {
                confirmed
                    .then_some(())
                    .ok_or_else(|| "the TPM checkpoint changed during installation".to_owned())
            }))
    }

    fn history(&self, caller: u32) -> Answered<store::Indexes> {
        allowed(caller, Call::ReadHistory)?;
        Ok(self.tpm(|tpm| {
            Ok((
                tpm.optional_index(platform::history::INDEX)?,
                tpm.optional_index(platform::history::CHECKPOINT)?,
            ))
        }))
    }

    fn verify_config(
        &self,
        caller: u32,
        documents: &[u8],
        signature: &[u8],
        signer: &str,
    ) -> Answered<String> {
        allowed(caller, Call::Config)?;
        Ok((|| {
            let anchors = std::fs::read(pki::ANCHORS)
                .ok()
                .and_then(|bytes| pki::Anchors::decode(&bytes))
                .ok_or("this node's image holds no anchors")?;
            let config = anchors
                .config
                .ok_or("this node's anchors name no config CA")?;
            let name = attest::verify_config(documents, signature, signer, &config)?;
            // And its certificate isn't one the organization revoked.
            let mut store = store::client::Client::connect(store::SOCKET)
                .map_err(|err| format!("reaching the store for revocations: {err}"))?;
            if revocation::revoked(&mut store, signer)? {
                return Err(format!("{name}'s certificate is revoked"));
            }
            Ok(name)
        })())
    }

    fn verify_identity(&self, caller: u32, node: &[u8]) -> Answered<String> {
        allowed(caller, Call::Identity)?;
        Ok((|| {
            let anchors = std::fs::read(pki::ANCHORS)
                .ok()
                .and_then(|bytes| pki::Anchors::decode(&bytes))
                .ok_or("this node's image holds no anchors")?;
            let node_ca = anchors.node.ok_or("this node's anchors name no node CA")?;
            let node = pki::Node::decode(node).ok_or("that isn't a node's identity")?;
            attest::verify_identity(&node.server, &node.server_key, &node_ca)
        })())
    }

    fn extend(&self, caller: u32, pcr: u32, digest: [u8; 32]) -> Answered<()> {
        allowed(caller, Call::Recovery)?;
        Ok(self.tpm(|tpm| tpm.extend(pcr, &digest)))
    }

    fn verify_evidence(
        &self,
        caller: u32,
        evidence: trust_api::Evidence,
        nonce: &[u8],
        exporter: &[u8],
    ) -> Answered<Result<trust_api::Verified, String>> {
        allowed(caller, Call::Evidence)?;
        let evidence = attest::Evidence::from(evidence);
        let mut verified = attest::verify(&evidence, nonce, exporter);
        // The release it showed, vouched for by this image's anchors.
        if let (Ok(verified), Some(shown)) = (&mut verified, &evidence.shown) {
            let anchors = std::fs::read(pki::ANCHORS)
                .ok()
                .and_then(|bytes| pki::Anchors::decode(&bytes));
            verified.release = Some(match anchors {
                Some(anchors) => attest::vouch(verified, shown, &anchors).and_then(|name| {
                    // Nor is its release key one the organization revoked.
                    let Some(pem) = &shown.certificate else {
                        return Ok(name);
                    };
                    let mut store = store::client::Client::connect(store::SOCKET)
                        .map_err(|err| format!("reaching the store for revocations: {err}"))?;
                    match revocation::revoked(&mut store, pem)? {
                        true => Err("its release key's certificate is revoked".to_owned()),
                        false => Ok(name),
                    }
                }),
                None => Err("this node's image is stamped with no anchors".to_owned()),
            });
        }
        Ok(Ok(verified.map(Into::into)))
    }

    fn get_variable(
        &self,
        caller: u32,
        name: &str,
        vendor: &str,
    ) -> Answered<Option<(u32, Vec<u8>)>> {
        allowed(caller, Call::Anyone)?;
        let path = variable_path(name, vendor)?;
        // Under the TPM's lock: never at the same time as a TPM command.
        let _held = self
            .tpm
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(match std::fs::read(&path) {
            Ok(bytes) if bytes.len() >= 4 => {
                let attributes = u32::from_le_bytes(bytes[..4].try_into().expect("four bytes"));
                Ok(Some((attributes, bytes[4..].to_vec())))
            }
            Ok(_) => Ok(None),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(format!("reading {}: {err}", path.display())),
        })
    }

    fn set_variable(
        &self,
        caller: u32,
        name: &str,
        vendor: &str,
        attributes: u32,
        data: &[u8],
    ) -> Answered<()> {
        may_set(caller, name, vendor)?;
        let path = variable_path(name, vendor)?;
        let mut bytes = attributes.to_le_bytes().to_vec();
        bytes.extend_from_slice(data);
        let _held = self
            .tpm
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(
            std::fs::write(&path, bytes)
                .map_err(|err| format!("writing {}: {err}", path.display())),
        )
    }

    fn attest(&self, caller: u32, nonce: &[u8], exporter: &[u8]) -> Answered<trust_api::Evidence> {
        allowed(caller, Call::Attest)?;
        // What the TPM quotes: the nonce, bound to the session it came over.
        Ok(self.evidence(&attest::qualifying(nonce, exporter), &attest::PCRS))
    }

    fn stage_secure_boot(&self, caller: u32, variable: &str, update: &[u8]) -> Answered<()> {
        allowed(caller, Call::Variables)?;
        Ok(secureboot::stage(variable, update))
    }

    fn seal_ahead(&self, caller: u32, secret: &[u8]) -> Answered<Option<Vec<u8>>> {
        allowed(caller, Call::Seal)?;
        let mut tpm = self
            .tpm
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        Ok(secureboot::seal_ahead(&mut tpm, secret))
    }

    fn write_secure_boot(&self, caller: u32, write: bool) -> Answered<trust_api::SecureBootState> {
        allowed(caller, Call::Variables)?;
        // Under the TPM's lock: never at the same time as a TPM command.
        let _held = self
            .tpm
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (variable, phase, reason) = secureboot::write_staged(write);
        Ok(Ok(trust_api::SecureBootState {
            variable,
            phase,
            reason,
        }))
    }

    fn vouch(&self, caller: u32, digest: &[u8; 32]) -> Answered<trust_api::Evidence> {
        allowed(caller, Call::Vouch)?;
        // Its own label and PCRs, so it never passes for an attestation.
        Ok(self.evidence(&attest::vouching(digest), &attest::VOUCH_PCRS))
    }
    fn hasher(&self, caller: u32) -> Result<Box<dyn Hasher>, String> {
        allowed(caller, Call::Anyone)?;
        Ok(Box::new(Sha256 {
            context: Context::new(&SHA256),
            started: std::time::Instant::now(),
            hashing: std::time::Duration::ZERO,
            bytes: 0,
        }))
    }

    fn verify_release(
        &self,
        caller: u32,
        candidate: server::Release<'_>,
        image: &[u8],
    ) -> Answered<store::api::trust::Release> {
        allowed(caller, Call::Anyone)?;
        Ok((|| {
            let anchors = std::fs::read(pki::ANCHORS)
                .ok()
                .and_then(|bytes| pki::Anchors::decode(&bytes))
                .ok_or("this node's image holds no release key")?;
            // By the release root the image pins: any release key it
            // certified that config hasn't revoked.
            let root = anchors
                .release_root
                .as_deref()
                .ok_or("this node's image pins no release root")?;
            let certificate = candidate
                .certificate
                .ok_or("the release carries no release key certificate")
                .and_then(|pem| {
                    std::str::from_utf8(pem).map_err(|_| "the release key's certificate isn't PEM")
                })?;
            let manifest = attest::verify_release_rooted(
                candidate.manifest,
                candidate.signature,
                certificate,
                root,
            )?;
            let mut store = store::client::Client::connect(store::SOCKET)
                .map_err(|err| format!("reaching the store for revocations: {err}"))?;
            if revocation::revoked(&mut store, certificate)? {
                return Err("the release key that signed it is revoked".to_owned());
            }
            let hash = release::hash(image, attest::sha256).ok_or("it is not a PE file")?;
            if !manifest.names(&hash) {
                return Err(format!("release {} doesn't name it", manifest.release));
            }
            // A release can have several valid stamps. Verify the one
            // supplied against exactly what the firmware would measure.
            let measurement = if let Some((text, signature)) = candidate.stamp {
                let db = secureboot::stamp_key(&anchors, image)?;
                let stamp = attest::verify_stamp(text, signature, &db)?;
                let measured = release::authenticode(image, attest::sha256)
                    .ok_or("the boot image cannot be measured")?;
                Some(verified_measurement(&manifest, &stamp, hash, measured)?)
            } else {
                None
            };
            Ok(store::api::trust::Release {
                release: manifest.release,
                image: format!("sha256:{}", release::hex(&hash)),
                measurement,
            })
        })())
    }
}

/// Both signatures have already been checked under the running node's
/// anchors. Their claims must describe the same file, including which
/// image in a multi-image release this stamp names.
fn verified_measurement(
    manifest: &release::Manifest,
    stamp: &release::Stamp,
    hash: [u8; 32],
    measured: [u8; 32],
) -> Result<String, String> {
    if stamp.release != manifest.release
        || !manifest.images.contains(&stamp.image)
        || stamp.image.hash != hash
        || stamp.authenticode != measured
    {
        return Err(
            "the organization's stamp does not name this release and measured boot image"
                .to_owned(),
        );
    }
    Ok(format!("sha256:{}", release::hex(&measured)))
}

/// A SHA-256 being worked out, and how long it has spent hashing and
/// in all, which it says for a large one.
struct Sha256 {
    context: Context,
    started: std::time::Instant,
    hashing: std::time::Duration,
    bytes: u64,
}

impl Hasher for Sha256 {
    fn update(&mut self, bytes: &[u8]) {
        let started = std::time::Instant::now();
        self.context.update(bytes);
        self.hashing += started.elapsed();
        self.bytes += bytes.len() as u64;
    }

    fn finish(self: Box<Self>) -> [u8; 32] {
        if self.bytes >= 1 << 30 {
            let gib = self.bytes as f64 / f64::from(1 << 30);
            println!(
                "trust: hashed {gib:.1} GiB in {:.1} s, {:.1} s of it hashing",
                self.started.elapsed().as_secs_f64(),
                self.hashing.as_secs_f64()
            );
        }
        self.context.finish().as_ref().try_into().expect("32 bytes")
    }
}

/// On a board whose TPM is firmware in a trusted execution environment
/// (`/etc/board` names one, `tee`), the TPM appears once OP-TEE and its
/// supplicant are up: waits up to 10 s for it, and says which happened.
fn wait_for_tpm() {
    let board = std::fs::read("/etc/board").unwrap_or_default();
    if store::Read::of(&board).get("tee").is_none() {
        return;
    }
    // Woken as the kernel makes the TPM's node, not on a timer.
    let found = syscall::inotify::until(c"/dev", std::time::Duration::from_secs(10), || {
        std::path::Path::new(tpm::DEVICE).exists().then_some(())
    });
    if found.is_none() {
        println!("trust: no TPM after 10 s");
    }
}

/// Where efivarfs keeps UEFI's variables.
const EFIVARS: &str = "/sys/firmware/efi/efivars";

/// The UEFI spec's vendor GUID, for its global variables.
const GLOBAL: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";

/// A variable's file, from a name and a vendor GUID that are what they
/// say: no path in either.
fn variable_path(name: &str, vendor: &str) -> Result<std::path::PathBuf, String> {
    let named = !name.is_empty()
        && name.len() <= 64
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
    let guid = vendor.len() == 36
        && vendor.bytes().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        });
    if !named || !guid {
        return Err(format!(
            "{name}-{vendor} isn't a variable's name and vendor"
        ));
    }
    Ok(std::path::Path::new(EFIVARS).join(format!("{name}-{vendor}")))
}

/// Whether `caller` may set variable `name` of `vendor`: root any, the
/// boot and install plugins boot entries alone, no one else any.
fn may_set(caller: u32, name: &str, vendor: &str) -> Result<(), String> {
    allowed(caller, Call::Variables)?;
    if caller != 0 && !(vendor == GLOBAL && boot_variable(name)) {
        return Err(format!("{name} isn't a boot entry, BootOrder or BootNext"));
    }
    Ok(())
}

/// Whether `name` is one the boot plugin keeps: `Boot####`, `BootOrder`
/// or `BootNext`.
fn boot_variable(name: &str) -> bool {
    matches!(name, "BootOrder" | "BootNext")
        || name
            .strip_prefix("Boot")
            .is_some_and(|n| n.len() == 4 && n.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn fail(why: &str) -> ! {
    println!("trust: {why}");
    process::exit(1)
}

fn main() {
    permissions();
    // How fast this machine's SHA-256 is, one core, from memory: what
    // checking a model's bytes can go at, at best.
    std::thread::spawn(|| {
        const SIZE: usize = 256 << 20;
        let block = vec![0x5a_u8; 1 << 20];
        let started = std::time::Instant::now();
        let mut context = Context::new(&SHA256);
        for _ in 0..SIZE / block.len() {
            context.update(&block);
        }
        let _digest = context.finish();
        let seconds = started.elapsed().as_secs_f64();
        // Which core it ran on, of which kind, and whether the kernel says
        // that core has the SHA-256 instructions: a big core without them
        // used, and a small core, look alike from the speed alone.
        let cpu = std::fs::read_to_string("/proc/self/stat")
            .ok()
            .and_then(|stat| {
                let after = stat.rsplit_once(')')?.1;
                after.split_whitespace().nth(36)?.parse::<usize>().ok()
            });
        let cpuinfo = std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        let core = cpu.and_then(|cpu| {
            cpuinfo.split("\n\n").find(|block| {
                block.lines().any(|l| {
                    l.split(':')
                        .map(str::trim)
                        .eq(["processor", cpu.to_string().as_str()])
                })
            })
        });
        let field = |name: &str| {
            core.and_then(|block| {
                block
                    .lines()
                    .find(|l| l.split(':').next().map(str::trim) == Some(name))
                    .and_then(|l| l.split_once(':'))
                    .map(|(_, value)| value.trim().to_owned())
            })
        };
        let sha2 = field("Features").map(|f| f.split_whitespace().any(|w| w == "sha2"));
        println!(
            "trust: SHA-256 runs at {:.2} GiB/s on one core, from memory ({} MiB in {seconds:.2} s), on CPU {} (part {}), sha2 {}",
            (SIZE as f64 / f64::from(1 << 30)) / seconds,
            SIZE >> 20,
            cpu.map_or("unknown".to_owned(), |c| c.to_string()),
            field("CPU part").unwrap_or_else(|| "unknown".to_owned()),
            match sha2 {
                Some(true) => "listed",
                Some(false) => "not listed",
                None => "unknown",
            }
        );
    });
    wait_for_tpm();
    let mut tpm = match tpm::Tpm::open() {
        Ok(tpm) => tpm,
        Err(err) => {
            // Say so, as a prerequisite, and wait: without a TPM there's
            // nothing to serve, and starting again wouldn't find one.
            println!("trust: opening the TPM failed: {err}");
            prerequisites::publish(Err(err.to_string()), None);
            loop {
                std::thread::park();
            }
        }
    };
    let pcr10 = tpm
        .pcrs(&[10])
        .ok()
        .and_then(|values| values.first().copied());
    prerequisites::publish(Ok(()), pcr10);
    // The TPM's wear, from what it says it is.
    let identity = tpm.identity().unwrap_or_else(|err| {
        println!("trust: the TPM didn't say who made it: {err}");
        Default::default()
    });
    wear::publish(identity);
    let _ = std::fs::remove_file(TRUST_SOCKET);
    let listener = UnixListener::bind(TRUST_SOCKET)
        .unwrap_or_else(|err| fail(&format!("listening on {TRUST_SOCKET} failed: {err}")));
    // Open to every program: each call checks its caller.
    if let Err(err) = std::fs::set_permissions(TRUST_SOCKET, std::fs::Permissions::from_mode(0o666))
    {
        fail(&format!(
            "opening {TRUST_SOCKET} to every program failed: {err}"
        ));
    }
    println!("trust: serving the TPM and the node's cryptography on {TRUST_SOCKET}");
    let trustd = Trustd {
        tpm: Arc::new(Mutex::new(tpm)),
        recovery: Arc::new(OnceLock::new()),
    };
    // Recovery is a client of the store, which starts beside trust.
    let (tpm, ready) = (Arc::clone(&trustd.tpm), Arc::clone(&trustd.recovery));
    std::thread::spawn(move || match recovery::Recovery::start(tpm) {
        Ok(recovery) => drop(ready.set(recovery)),
        Err(err) => println!("trust: break-glass recovery isn't available: {err}"),
    });
    // Revocations are config trust owns: a client of the store too.
    std::thread::spawn(|| revocation::run());
    if let Err(err) = server::serve_trust(trustd, listener) {
        fail(&format!("serving failed: {err}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_installer_cannot_reset_or_extend_normal_history() {
        assert!(allowed(users::INSTALL, Call::ReadHistory).is_ok());
        assert!(allowed(users::INSTALL, Call::Installation).is_ok());
        assert!(allowed(users::INSTALL, Call::History).is_err());
        assert!(allowed(users::CONFIG, Call::Installation).is_err());
        assert!(allowed(users::STATE, Call::Installation).is_err());
    }

    #[test]
    fn the_stamp_must_name_the_verified_release_image_and_actual_measurement() {
        let image = release::Image {
            name: "second".into(),
            hash: [2; 32],
        };
        let manifest = release::Manifest {
            release: "release".into(),
            images: vec![
                release::Image {
                    name: "first".into(),
                    hash: [1; 32],
                },
                image.clone(),
            ],
            ..Default::default()
        };
        let mut stamp = release::Stamp {
            release: manifest.release.clone(),
            image,
            authenticode: [3; 32],
            extensions: vec![],
            files: vec![],
        };
        assert_eq!(
            verified_measurement(&manifest, &stamp, [2; 32], [3; 32]),
            Ok(format!("sha256:{}", "03".repeat(32)))
        );
        assert!(verified_measurement(&manifest, &stamp, [1; 32], [3; 32]).is_err());
        assert!(verified_measurement(&manifest, &stamp, [2; 32], [4; 32]).is_err());
        stamp.image.name = "unlisted".into();
        assert!(verified_measurement(&manifest, &stamp, [2; 32], [3; 32]).is_err());
        stamp.image.name = "second".into();
        stamp.release = "other".into();
        assert!(verified_measurement(&manifest, &stamp, [2; 32], [3; 32]).is_err());
    }

    const VENDOR: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";

    #[test]
    fn only_the_boot_and_install_plugins_set_only_boot_entries() {
        for name in ["Boot0001", "BootOrder", "BootNext", "Boot00A2"] {
            assert!(may_set(users::BOOT, name, VENDOR).is_ok(), "{name}");
            assert!(may_set(users::INSTALL, name, VENDOR).is_ok(), "{name}");
        }
        assert!(may_set(users::INSTALL, "SecureBoot", VENDOR).is_err());
        // Not Secure Boot's variables, nor another vendor's, nor a name
        // that only looks like an entry.
        for (name, vendor) in [
            ("SecureBoot", VENDOR),
            ("PK", VENDOR),
            ("BootCurrent", VENDOR),
            ("Boot001", VENDOR),
            ("Boot0001", "4a67b082-0a4c-41cf-b6c7-440b29bb8c4f"),
        ] {
            assert!(
                may_set(users::BOOT, name, vendor).is_err(),
                "{name}-{vendor}"
            );
        }
        // Anyone else, none.
        for caller in [users::CONSOLE, users::CONFIG, users::VOLUMES] {
            assert!(may_set(caller, "BootNext", VENDOR).is_err());
        }
        assert!(may_set(0, "SecureBoot", VENDOR).is_ok());
    }

    #[test]
    fn a_variable_is_named_and_vendored_with_no_path() {
        assert!(variable_path("SecureBoot", VENDOR).is_ok());
        for (name, vendor) in [
            ("../x", VENDOR),
            ("Boot/0001", VENDOR),
            ("", VENDOR),
            ("SecureBoot", "8be4df61-93ca-11d2-aa0d-00e098032b8"),
            ("SecureBoot", "8be4df61/93ca-11d2-aa0d-00e098032b8c"),
        ] {
            assert!(variable_path(name, vendor).is_err(), "{name}-{vendor}");
        }
    }
}
