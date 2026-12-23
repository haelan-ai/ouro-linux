// SPDX-License-Identifier: MPL-2.0

//! `cli node install`: turns a blank disk into a node, as the Key ceremony
//! lays it out, from an organization's stamped release and its ceremony.
//!
//! 1. The release, one OCI image in a tar file (`platform::release::layout`), must
//!    be the organization's: its stamp, which its db key signed,
//!    names its boot image by the hash the firmware will measure, and its
//!    manifest, which the release key signed, names the release behind it.
//! 2. The disk, for the board the image was built for, as the board's
//!    file in the image says (`board`): a GPT with the image as slot A and
//!    the fallback, blank `state` and `pki` partitions (`disk`), which the
//!    node encrypts at first boot and seals to its TPM, behind the lock,
//!    and each extension the image pins in `extensions-a`, once its whole
//!    hash tree comes to the root hash both the pin and the manifest give.
//! 3. The node's identity: a new key, and a server certificate the node CA
//!    signs, on the `pki` partition. No admin credentials are made per
//!    node: people reach every node with the access CA's certificates.
//! 4. The firmware: the organization's db, KEK and PK as signed `.auth`
//!    files (`secureboot`), beside the disk in `<disk>.enroll/`, numbered
//!    in the order to load them with the machine's firmware in setup mode:
//!    PK last, after which it enforces Secure Boot.

use std::{fs, path::Path};

use platform::release::layout::Release;

use layout::Extension;

use crate::{board::Board, ceremony::Ceremony};

/// How large a disk `install` makes unless told, or the least its board's
/// partitions take, if that's more: room for two slots, two extensions,
/// the models and the saved config.
pub const SIZE: u64 = 768 << 20;

/// dm-verity's block, for data and hashes alike, as extensions are built.
const VERITY_BLOCK: usize = 4096;

/// What a node got.
pub struct Installed {
    /// The release and image it runs.
    pub stamp: platform::release::Stamp,
    /// The extensions written to it, by name.
    pub extensions: Vec<String>,
    /// The disk it went to, as it was named in the end.
    pub disk: String,
    /// The serial of the certificate the node CA issued it, which names it
    /// in the organization's `nodes/` for good, whatever its address.
    pub serial: String,
}

/// The serial of a node's certificate, as revocations name it.
fn serial(node: &platform::pki::Node) -> Result<String, String> {
    platform::release::der(&node.server)
        .and_then(|der| platform::release::serial(&der))
        .ok_or_else(|| "the node's new certificate doesn't read".to_owned())
}

/// A node's first config: what it applies at first boot, as a person
/// would, signed by `signer`, whose certificate the ceremony's config CA
/// issued, so the node takes it and checks it at every boot.
pub struct First<'a> {
    pub documents: String,
    pub signer: &'a platform::pki::Credentials,
}

/// The first config when none is given: loopback up, and the first wired
/// link, `eth0`, up with DHCP, so the node can be reached to be told the
/// rest.
pub const DEFAULT_CONFIG: &str = "\
api:
  namespace: network
  kind: Link
  version: v1
  facet: configuration
spec:
  name: lo
  up: true
---
api:
  namespace: network
  kind: Link
  version: v1
  facet: configuration
spec:
  name: eth0
  up: true
  dhcp: true
";

/// A first config from the links an installing node says it sees
/// (`link=<name> carrier=<0|1> address=…` lines): loopback up, and up with
/// What each system needs of the machine, from the `prerequisite=` lines
/// of a node's answer to an install ask, as each system publishes its
/// `<namespace>.Prerequisite.v1.state` records
/// (`prerequisite=<namespace>/<name> holds=<true|false> needed=<yes|no>
/// why=<the rest of the line>`): a line to show for each, and the needed
/// ones that don't hold, which the node refuses an install without.
pub fn prerequisites(answer: &str) -> (Vec<String>, Vec<String>) {
    let mut said = Vec::new();
    let mut refused = Vec::new();
    // The install check's reply is text, not a record: a line each.
    for rest in answer
        .lines()
        .filter_map(|line| line.strip_prefix("prerequisite="))
    {
        let (head, why) = match rest.split_once(" why=") {
            Some((head, why)) => (head, why.trim()),
            None => (rest, ""),
        };
        let mut words = head.split_whitespace();
        let name = words.next().unwrap_or_default();
        let (mut holds, mut needed) = (false, true);
        for word in words {
            match word.split_once('=') {
                Some(("holds", value)) => holds = value == "true",
                Some(("needed", value)) => needed = value != "no",
                _ => {}
            }
        }
        let because = if why.is_empty() {
            String::new()
        } else {
            format!(": {why}")
        };
        said.push(match (holds, needed) {
            (true, _) => format!("✓ {name}"),
            (false, true) => {
                refused.push(name.to_owned());
                format!("✗ {name}{because} (needed)")
            }
            (false, false) => format!("! {name}{because}"),
        });
    }
    (said, refused)
}

/// DHCP each link that has a carrier and an address already, else each
/// that has a carrier. None with a carrier is refused, since the node
/// couldn't be reached.
pub fn from_links(answer: &str) -> Result<String, String> {
    let links: Vec<(&str, bool, bool)> = answer
        .lines()
        .filter_map(|line| {
            let mut name = None;
            let (mut carrier, mut address) = (false, false);
            for word in line.split_whitespace() {
                match word.split_once('=') {
                    Some(("link", value)) => name = Some(value),
                    Some(("carrier", value)) => carrier = value == "1",
                    Some(("address", _)) => address = true,
                    _ => {}
                }
            }
            Some((name?, carrier, address))
        })
        .collect();
    let with = |address: bool| -> Vec<&str> {
        links
            .iter()
            .filter(|(_, carrier, addressed)| *carrier && (*addressed || !address))
            .map(|(name, ..)| *name)
            .collect()
    };
    let chosen = match with(true) {
        addressed if !addressed.is_empty() => addressed,
        _ => with(false),
    };
    if chosen.is_empty() {
        let seen: Vec<&str> = links.iter().map(|(name, ..)| *name).collect();
        return Err(format!(
            "none of the node's links has a carrier ({}): plug a cable in, or give the first config with --config",
            if seen.is_empty() {
                "it has none".to_owned()
            } else {
                seen.join(", ")
            }
        ));
    }
    let link = |name: &str, dhcp: bool| {
        format!(
            "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\nspec:\n  name: {name}\n  up: true\n{}",
            if dhcp { "  dhcp: true\n" } else { "" }
        )
    };
    let documents: Vec<String> = std::iter::once(link("lo", false))
        .chain(chosen.iter().map(|name| link(name, true)))
        .collect();
    Ok(documents.join("---\n"))
}

impl First<'_> {
    /// As config keeps it in a saved slot: one apply, its documents with
    /// the signer's signature over them and its certificate.
    fn saved(&self, ceremony: &Ceremony) -> Result<String, String> {
        config::parse(&self.documents).map_err(|err| format!("the first config: {err}"))?;
        // A signer another ceremony's config CA issued would sign a config
        // the node refuses at its first boot, and it couldn't be reached:
        // refuse it here instead.
        if let Ok(ca) = ceremony.read("config-ca") {
            platform::attest::verify_issued(&self.signer.certificate, &ca).map_err(|_| {
                concat!("the signer isn't this ceremony's config CA's, so the node would refuse its first config: make one with ", env!("CLI"), " organization signer NAME").to_owned()
            })?;
        }
        let signature = crate::sign::ecdsa(&self.signer.key, self.documents.as_bytes())?;
        Ok(config::saved::encode_applies(&[config::saved::Apply {
            documents: self.documents.clone(),
            namespace: None,
            parent: None,
            signature: Some(signature),
            certificate: Some(self.signer.certificate.clone()),
            // The first config is one apply, never an envelope.
            envelope: None,
        }]))
    }
}

/// Installs the stamped release in the tar file at `path` on a new disk at
/// `disk`, `size` bytes or, without, `SIZE` or the least its board takes,
/// with `ceremony`'s keys, and `first`, the node's first config.
pub fn install(
    ceremony: &Ceremony,
    path: &Path,
    disk: &Path,
    size: Option<u64>,
    first: &First,
) -> Result<Installed, String> {
    install_with(ceremony, path, disk, size, None, first)
}

/// What a node installed from `release`, a stamped one, shows of it, so
/// its peers vouch for its image (`platform::attest::vouch`).
pub fn shown(release: &Release) -> platform::release::Shown {
    let (stamp, stamp_signature) = release
        .stamp
        .as_ref()
        .map(|stamp| (stamp.text.clone(), stamp.signature.clone()))
        .unwrap_or_default();
    platform::release::Shown {
        stamp,
        stamp_signature,
        manifest: release.manifest.clone(),
        signature: release.signature.clone(),
        certificate: release
            .certificate
            .as_ref()
            .map(|pem| String::from_utf8_lossy(pem).into_owned()),
    }
}

/// As [`install`], with the `state` partition `state` bytes, when given,
/// in place of the size its board's file gives.
pub fn install_with(
    ceremony: &Ceremony,
    path: &Path,
    disk: &Path,
    size: Option<u64>,
    state: Option<u64>,
    first: &First,
) -> Result<Installed, String> {
    let tar = fs::read(path).map_err(|err| format!("{}: {err}", path.display()))?;
    let release = Release::read(&tar, platform::attest::sha256)
        .map_err(|err| format!("{}: {err}", path.display()))?;
    let efi = &release.boot;
    let Checked {
        stamp,
        mut board,
        pinned,
        ..
    } = checked(ceremony, &release, path)?;
    if let Some(state) = state {
        board.layout.state = state_size(state)?;
    }
    let size = size.unwrap_or(SIZE.max(board.layout.least()));

    // The disk, and the node's identity on it.
    let node = ceremony.node()?;
    let serial = serial(&node)?;
    layout::write_node(
        disk,
        size,
        &board.layout,
        layout::Image {
            efi,
            shown: Some(&shown(&release).encode()),
        },
        &node,
        &first.saved(ceremony)?,
        &pinned,
    )?;

    // The firmware's keys, as files it enrolls in setup mode: the ones the
    // ceremony signed, copied, so installing needs no Secure Boot private key.
    let dir = disk.with_extension("enroll");
    fs::create_dir_all(&dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    for (name, file) in ceremony.enrollment()? {
        let path = dir.join(&name);
        fs::write(&path, file).map_err(|err| format!("{}: {err}", path.display()))?;
    }
    Ok(Installed {
        stamp,
        extensions: pinned.into_iter().map(|extension| extension.name).collect(),
        disk: disk.display().to_string(),
        serial,
    })
}

/// `state` as the `state` partition's size, if it may be.
fn state_size(state: u64) -> Result<u64, String> {
    if state < layout::STATE_LEAST {
        return Err(format!(
            "the state partition needs at least {} MiB",
            layout::STATE_LEAST >> 20
        ));
    }
    Ok(state)
}

/// How long to wait for a node in install mode to answer.
const ANSWER: std::time::Duration = std::time::Duration::from_secs(60);

/// Installs the stamped release in the tar file at `path` on the node in
/// install mode at `address`, onto its disk `disk`, named any way a person
/// would (`nvme0n1`, `/dev/nvme0n1` or its by-id name), with `ceremony`'s
/// keys and `first`, the node's first
/// config. `approve` is shown the code of the certificate the node
/// presents, and says whether a person found it the one the node's
/// console shows; nothing is sent until then, and nothing at all if not.
/// Before any of the release is sent, it asks the node about the disk: if
/// the disk holds a node already, one whose keys didn't open there, `erase`
/// says whether the person confirms erasing it, and if not, nothing is
/// sent; if it has no disk by that name (or none was given), `pick` is
/// shown its refusal, which lists the node's disks, and gives another name,
/// or none to stop. Then the node says what each of its systems needs of
/// the machine: one it needs and lacks stops the install, and one it
/// warns of (such as Secure Boot off, which an install can't undo) is
/// shown to `proceed`, which says whether the person installs anyway.
/// The node checks each part again, against its own image's anchors,
/// and writes its disk. Returns once the node has written its disk;
/// it then reboots into it. `state` sizes its `state` partition, when given,
/// in place of its board's file.
#[allow(clippy::too_many_arguments)]
pub fn install_over(
    ceremony: &Ceremony,
    path: &Path,
    address: &str,
    disk: &str,
    state: Option<u64>,
    first: &First,
    approve: &dyn Fn(&str) -> bool,
    erase: &dyn Fn(&str) -> bool,
    pick: &dyn Fn(&str) -> Option<String>,
    proceed: &dyn Fn(&[String]) -> bool,
) -> Result<Installed, String> {
    let state = state.map(state_size).transpose()?;
    let tar = fs::read(path).map_err(|err| format!("{}: {err}", path.display()))?;
    let release = Release::read(&tar, platform::attest::sha256)
        .map_err(|err| format!("{}: {err}", path.display()))?;
    let Checked { stamp, pinned, .. } = checked(ceremony, &release, path)?;
    let extensions: Vec<String> = pinned.into_iter().map(|extension| extension.name).collect();
    let node = ceremony.node()?;
    let serial = serial(&node)?;
    let identity = node.encode();

    let certificate = store::client::Client::install_certificate(address, ANSWER)
        .map_err(|err| format!("reaching the node at {address}: {err}"))?;
    let code = platform::pki::code(&certificate, platform::attest::sha256);
    if !approve(&code) {
        return Err("the code wasn't approved: nothing was sent".to_owned());
    }
    let mut node = store::client::Client::connect_install(address, &certificate, Some(ANSWER))
        .map_err(|err| format!("reaching the node at {address}: {err}"))?;
    // The disk asked about first, so the release goes only to a node
    // that will take it.
    let mut erasing = false;
    let mut disk = disk.to_owned();
    let answer;
    loop {
        match node
            .ask_install(&disk, false)
            .map_err(|err| err.to_string())
        {
            Ok(said) => {
                answer = said;
                break;
            }
            Err(why) if why.contains(layout::HOLDS_NODE) => {
                if !erase(&disk) {
                    return Err(format!(
                        "{disk} holds a node, which wasn't erased: nothing was sent"
                    ));
                }
                erasing = true;
                // Asked again, erasing, for what the node has.
                answer = node
                    .ask_install(&disk, true)
                    .map_err(|err| format!("installing: {err}"))?;
                break;
            }
            // No such disk: the node lists its own, to pick from.
            Err(why) if why.contains(layout::NO_DISK) => {
                let listed = &why[why.find(layout::NO_DISK).unwrap_or(0)..];
                // None named is no mistake: just the list to pick from.
                let listed = match disk.is_empty() {
                    true => listed.find("Its disks:").map_or(listed, |at| &listed[at..]),
                    false => listed,
                };
                match pick(listed) {
                    Some(name) if !name.trim().is_empty() => disk = name.trim().to_owned(),
                    _ => return Err(format!("{listed}\nnothing was sent")),
                }
            }
            Err(why) => return Err(format!("installing: {why}")),
        }
    }
    let disk = disk.as_str();
    // What each of the node's systems needs of the machine, as it says,
    // before any of the release goes: one it would refuse without stops
    // it here.
    let (said, refused) = prerequisites(&answer);
    if !said.is_empty() {
        eprintln!("What the node's systems need of the machine:");
        for line in &said {
            eprintln!("  {line}");
        }
    }
    if !refused.is_empty() {
        return Err(format!(
            "the node needs {} first, and would refuse the install without: nothing was sent",
            refused.join(" and ")
        ));
    }
    let warned: Vec<String> = said
        .iter()
        .filter(|line| line.starts_with('!'))
        .cloned()
        .collect();
    if !warned.is_empty() && !proceed(&warned) {
        return Err("not installed past the warnings: nothing was sent".to_owned());
    }
    // With no first config given, it's made from the links the node sees
    // working, not a guess at their names.
    let config = match first.documents.trim().is_empty() {
        true => First {
            documents: from_links(&answer)?,
            signer: first.signer,
        }
        .saved(ceremony)?,
        false => first.saved(ceremony)?,
    };
    // A new installer names the resolved disk so the signature covers
    // exactly what it will write, even when the person chose an alias.
    let config = if let Some(target) = answer
        .lines()
        .find_map(|line| line.strip_prefix("install-target="))
    {
        let request = config::saved::installation::Request {
            code: &code,
            disk: target,
            state,
            erase: erasing,
            manifest: &release.manifest,
            identity: identity.as_bytes(),
            config: &config,
        };
        let approval = crate::sign::ecdsa(&first.signer.key, &request.message())?;
        config::saved::installation::approved(&config, &approval)
    } else {
        config
    };
    node.set_timeout(None);
    let total = release.boot.len() as u64
        + release
            .extensions
            .iter()
            .map(|(_, bytes)| bytes.len() as u64)
            .sum::<u64>();
    let mut send = |erasing: bool| {
        let sent = std::sync::Arc::new(Sent::default());
        let counted = |bytes: Vec<u8>| Counted {
            inner: std::io::Cursor::new(bytes),
            sent: std::sync::Arc::clone(&sent),
            total,
        };
        let carried = release
            .extensions
            .iter()
            .map(|(name, bytes)| store::client::Extension {
                name: name.clone(),
                size: bytes.len() as u64,
                bytes: Box::new(counted(bytes.clone())),
            })
            .collect();
        let installed = node.install(
            counted(release.boot.clone()),
            release.boot.len() as u64,
            &release.manifest,
            &release.signature,
            release.certificate.as_deref(),
            release
                .stamp
                .as_ref()
                .map(|stamp| (&stamp.text[..], &stamp.signature[..])),
            carried,
            identity.as_bytes(),
            config.as_bytes(),
            disk,
            state,
            erasing,
        );
        eprintln!();
        installed.map_err(|err| err.to_string())
    };
    send(erasing).map_err(|err| format!("installing: {err}"))?;
    Ok(Installed {
        stamp,
        extensions,
        disk: disk.to_owned(),
        serial,
    })
}

/// How much of an install has gone, and the last percentage shown.
#[derive(Default)]
struct Sent {
    bytes: std::sync::atomic::AtomicU64,
    shown: std::sync::atomic::AtomicU64,
}

/// Part of an install, read as it's sent, saying how much of `total` has
/// gone; the node then checks it and writes its disk, which the last
/// percentage waits on.
struct Counted {
    inner: std::io::Cursor<Vec<u8>>,
    sent: std::sync::Arc<Sent>,
    total: u64,
}

impl std::io::Read for Counted {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use std::sync::atomic::Ordering::Relaxed;
        let n = self.inner.read(buf)?;
        let sent = self.sent.bytes.fetch_add(n as u64, Relaxed) + n as u64;
        let percent = sent * 100 / self.total.max(1);
        if percent > self.sent.shown.swap(percent, Relaxed) || sent == n as u64 {
            let mib = |bytes: u64| bytes as f64 / f64::from(1 << 20);
            let then = if sent == self.total {
                "; the node checks it and writes its disk"
            } else {
                ""
            };
            eprint!(
                "\rsending {:.1} of {:.1} MiB ({percent} %){then}",
                mib(sent),
                mib(self.total)
            );
            let _ = std::io::Write::flush(&mut std::io::stderr());
        }
        Ok(n)
    }
}

/// A release checked as the organization's, as installing needs it.
/// What goes on an install stick for a stamped release: the image, which
/// firmware boots from the stick, the steps its board's firmware setup
/// takes, and the ceremony's Secure Boot keys, public halves only, with
/// their fingerprints, for enrolling later.
pub struct Stick {
    /// The release's name.
    pub release: String,
    /// The signed boot image, as `EFI/BOOT/BOOTAA64.EFI`.
    pub image: Vec<u8>,
    /// Its board's `setup=` steps.
    pub setup: Vec<String>,
    /// Files under `keys/`, by name: the signed `.auth` variables and the
    /// certificates.
    pub keys: Vec<(String, Vec<u8>)>,
    /// The ceremony's list of every certificate's fingerprint.
    pub fingerprints: String,
}

/// The stick for the stamped release at `path`, once it's checked to be
/// `ceremony`'s organization's, as an install checks it.
pub fn stick(ceremony: &Ceremony, path: &Path) -> Result<Stick, String> {
    let tar = fs::read(path).map_err(|err| format!("{}: {err}", path.display()))?;
    let release = Release::read(&tar, platform::attest::sha256)
        .map_err(|err| format!("{}: {err}", path.display()))?;
    let Checked { stamp, board, .. } = checked(ceremony, &release, path)?;
    let mut keys = ceremony.enrollment()?;
    for name in ["PK", "KEK", "db"] {
        keys.push((format!("{name}.crt"), ceremony.read(name)?.into_bytes()));
    }
    // Public material only: the stick leaves this computer.
    if keys
        .iter()
        .any(|(_, bytes)| String::from_utf8_lossy(bytes).contains("PRIVATE KEY"))
    {
        return Err("a key file holds a private key; refusing to put it on a stick".to_owned());
    }
    let record = ceremony.fingerprints();
    let fingerprints =
        fs::read_to_string(&record).map_err(|err| format!("{}: {err}", record.display()))?;
    Ok(Stick {
        release: stamp.release,
        image: release.boot.clone(),
        setup: board.setup,
        keys,
        fingerprints,
    })
}

pub(crate) struct Checked<'a> {
    pub(crate) stamp: platform::release::Stamp,
    pub(crate) anchors: platform::pki::Anchors,
    /// The board its image was built for.
    board: Board,
    /// The extensions its image pins, as they go on the disk.
    pinned: Vec<Extension<'a>>,
}

/// Checks `release`, read from `path`, is the organization's: its stamp,
/// which `ceremony`'s db signed, names its boot image, its manifest, which
/// the release key signed, names that, and each extension its image pins
/// comes to the root hash both the pin and the manifest give.
fn checked<'a>(
    ceremony: &Ceremony,
    release: &'a Release,
    path: &Path,
) -> Result<Checked<'a>, String> {
    verified(ceremony, release).map_err(|why| format!("{}: {why}", path.display()))
}

/// Installation and upgrade use the same evidence. Keep the checked
/// extension slices tied to the release that supplied their bytes.
pub(crate) fn verified<'a>(
    ceremony: &Ceremony,
    release: &'a Release,
) -> Result<Checked<'a>, String> {
    let efi = &release.boot;
    let (stamp, mut listed, anchors) = crate::stamp::verified(ceremony, release)?;

    // Its board, and what goes on the disk for it.
    let board = platform::release::file(efi, crate::board::FILE)
        .ok_or_else(|| {
            format!(
                "the boot image holds no board file, /{}",
                crate::board::FILE
            )
        })
        .and_then(|data| {
            let text = std::str::from_utf8(&efi[data])
                .map_err(|_| "the boot image's board file isn't text".to_owned())?;
            Board::parse(text).map_err(|err| format!("the boot image's board file: {err}"))
        })?;
    // The extensions the release key listed, and the plugins' the
    // organization accepted, which its stamp lists.
    listed.extensions.extend(stamp.extensions.iter().cloned());
    let pinned = pinned(efi, release, &listed)?;
    Ok(Checked {
        stamp,
        anchors,
        board,
        pinned,
    })
}

/// Each extension `efi` pins, from `release`, once its whole hash tree
/// comes to the root hash both its pin and `manifest` give. The release
/// may carry no extension the image doesn't pin.
pub(crate) fn pinned<'a>(
    efi: &[u8],
    release: &'a Release,
    manifest: &platform::release::Manifest,
) -> Result<Vec<Extension<'a>>, String> {
    let pins =
        platform::release::pins(efi).map_err(|err| format!("the boot image's pins: {err}"))?;
    // The pin reader omits ambiguous paths. Count the raw entries too,
    // so a pair of identical names cannot disappear from the inventory.
    if pins.len() != platform::release::entries(efi, "etc/extensions/").len()
        || pins.len() != release.extensions.len()
        || pins.len() != manifest.extensions.len()
    {
        return Err("the image, release and manifest list different extension counts".into());
    }
    let mut found = Vec::new();
    for ((pin, listed), (name, bytes)) in pins
        .into_iter()
        .zip(&manifest.extensions)
        .zip(&release.extensions)
    {
        if &pin.name != name || pin.name != listed.name || pin.hash != listed.hash {
            return Err(format!(
                "release {} lists another image {name} than its boot image pins",
                manifest.release
            ));
        }
        // Its image, padded to a block, then its tree.
        let at = usize::try_from(pin.size)
            .ok()
            .and_then(|size| size.checked_next_multiple_of(VERITY_BLOCK))
            .filter(|&at| at <= bytes.len())
            .ok_or_else(|| format!("the image {name} is shorter than its pin says"))?;
        let size = pin.size as usize;
        if bytes[size..at].iter().any(|&byte| byte != 0)
            || root(&bytes[..at], &bytes[at..]) != Some(pin.hash)
        {
            return Err(format!(
                "the image {name} isn't the one the boot image pins: its hash tree doesn't come to the pinned root hash"
            ));
        }
        found.push(Extension {
            name: name.to_owned(),
            offset: pin.offset,
            image: &bytes[..size],
            tree: &bytes[at..],
        });
    }
    Ok(found)
}

/// The root hash of `image`'s dm-verity tree, if `tree`, as `veritysetup
/// format` writes it (a superblock, then the levels, highest first), is
/// exactly the tree of `image`: SHA-256, 4096-byte blocks, no salt, each
/// level the hashes of the blocks below, zero-filled to a whole block, up
/// to a level of one block, whose hash is the root.
fn root(image: &[u8], tree: &[u8]) -> Option<[u8; 32]> {
    if !tree.starts_with(b"verity\0\0") {
        return None;
    }
    // The kernel uses the signed pin for the layout. Compare every hash
    // block after the tool's superblock with the tree the packer computes.
    let expected = controllers::verity::tree(image, platform::attest::sha256).ok()?;
    (tree.get(VERITY_BLOCK..)? == &expected.bytes[VERITY_BLOCK..]).then_some(expected.root)
}

#[cfg(test)]
mod tests {
    use platform::release::layout::Release;

    use super::{pinned, prerequisites, root};

    #[test]
    fn the_nodes_prerequisites_read_as_said_and_refused() {
        let answer = "link=eth0 carrier=1 address=10.0.0.2/24\n\
            prerequisite=trust/tpm holds=true needed=yes\n\
            prerequisite=boot/secure-boot holds=false needed=no why=the firmware has it off\n\
            prerequisite=storage/install-disk holds=false needed=yes why=only the stick it booted from\n";
        let (said, refused) = prerequisites(answer);
        assert_eq!(
            said,
            [
                "✓ trust/tpm",
                "! boot/secure-boot: the firmware has it off",
                "✗ storage/install-disk: only the stick it booted from (needed)",
            ]
        );
        assert_eq!(refused, ["storage/install-disk"]);
        assert_eq!(prerequisites("link=eth0 carrier=1\n"), (vec![], vec![]));
    }

    #[test]
    fn the_first_config_uses_the_links_that_work() {
        // The Spark: eth0 an unplugged ConnectX-7 port, eth4 the onboard one.
        let spark = "link=eth0 carrier=0\nlink=eth4 carrier=1 address=192.168.1.75/24";
        let documents = super::from_links(spark).unwrap();
        let names: Vec<String> = config::parse(&documents)
            .unwrap()
            .iter()
            .map(config::Document::id)
            .collect();
        assert_eq!(
            names,
            [
                "network.Link.v1.configuration/lo",
                "network.Link.v1.configuration/eth4"
            ]
        );
        // A carrier but no address yet: still the one.
        let count =
            config::parse(&super::from_links("link=eth1 carrier=1\nlink=eth2 carrier=0").unwrap())
                .unwrap()
                .len();
        assert_eq!(count, 2);
        // None with a carrier: refused, naming them.
        assert!(
            super::from_links("link=eth0 carrier=0")
                .unwrap_err()
                .contains("(eth0)")
        );
    }

    /// A cpio `newc` entry, as xtask writes them.
    fn entry(name: &str, data: &[u8]) -> Vec<u8> {
        let fields = [
            1,
            0o100444,
            0,
            0,
            1,
            0,
            data.len(),
            0,
            0,
            0,
            0,
            name.len() + 1,
            0,
        ];
        let mut out = b"070701".to_vec();
        for field in fields {
            out.extend(format!("{field:08x}").bytes());
        }
        out.extend(name.bytes());
        out.push(0);
        out.resize(out.len().next_multiple_of(4), 0);
        out.extend(data);
        out.resize(out.len().next_multiple_of(4), 0);
        out
    }

    #[test]
    fn an_extension_must_match_its_pin_and_the_manifest() {
        // An image of 2.5 blocks, padded, then its tree.
        let image: Vec<u8> = (0..10240).map(|n| (n % 7) as u8 + 1).collect();
        let mut padded = image.clone();
        padded.resize(3 * 4096, 0);
        let tree = tree(&padded);
        let hash = platform::attest::sha256(&tree[4096..8192]);
        let hex: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
        let efi = entry(
            "etc/extensions/fixture",
            format!("hash: {hex}\nsize: 10240\n").as_bytes(),
        );
        let mut bytes = padded.clone();
        bytes.extend(&tree);
        let release = |bytes: &[u8], names: &[&str]| Release {
            name: "r".to_owned(),
            boot: Vec::new(),
            extensions: names
                .iter()
                .map(|name| ((*name).to_owned(), bytes.to_vec()))
                .collect(),
            manifest: Vec::new(),
            signature: Vec::new(),
            certificate: None,
            stamp: None,
        };
        let manifest = |hash: [u8; 32]| platform::release::Manifest {
            release: "r".to_owned(),
            extensions: vec![platform::release::Extension {
                name: "fixture".to_owned(),
                hash,
            }],
            ..Default::default()
        };

        let carried = release(&bytes, &["fixture"]);
        let found = pinned(&efi, &carried, &manifest(hash)).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].image, found[0].tree), (&image[..], &tree[..]));

        // Looking up each pin by name alone would miss extra entries
        // with the same name. Repeating a pin can also make it invisible
        // to a reader that returns only unambiguous paths.
        let duplicate = release(&bytes, &["fixture", "fixture"]);
        assert!(pinned(&efi, &duplicate, &manifest(hash)).is_err());
        let mut listed = manifest(hash);
        listed.extensions.extend(manifest(hash).extensions);
        assert!(pinned(&efi, &carried, &listed).is_err());
        assert!(
            pinned(
                &[efi.as_slice(), efi.as_slice()].concat(),
                &release(&[], &[]),
                &platform::release::Manifest::default(),
            )
            .is_err()
        );

        // The manifest lists another, or none.
        assert!(pinned(&efi, &carried, &manifest([0; 32])).is_err());
        assert!(pinned(&efi, &carried, &platform::release::Manifest::default()).is_err());
        // The release doesn't carry it, or carries one the image doesn't pin.
        assert!(pinned(&efi, &release(&bytes, &[]), &manifest(hash)).is_err());
        assert!(
            pinned(
                &efi,
                &release(&bytes, &["fixture", "other"]),
                &manifest(hash)
            )
            .is_err()
        );
        // A byte of padding or data changed.
        let mut changed = bytes.clone();
        changed[10240] = 1;
        assert!(pinned(&efi, &release(&changed, &["fixture"]), &manifest(hash)).is_err());
        let mut changed = bytes.clone();
        changed[0] ^= 1;
        assert!(pinned(&efi, &release(&changed, &["fixture"]), &manifest(hash)).is_err());
    }

    /// A tree as `veritysetup format` writes it for `image`: a superblock
    /// block, then its levels, highest first.
    fn tree(image: &[u8]) -> Vec<u8> {
        let hash = |block: &[u8]| platform::attest::sha256(block);
        let mut level0: Vec<u8> = image.chunks(4096).flat_map(hash).collect();
        level0.resize(4096, 0);
        let mut tree = b"verity\0\0".to_vec();
        tree.resize(4096, 0);
        tree.extend(level0);
        tree
    }

    #[test]
    fn an_extension_is_checked_against_its_pin() {
        let image: Vec<u8> = (0..3 * 4096).map(|n| (n / 4096) as u8).collect();
        let tree = tree(&image);
        let top = platform::attest::sha256(&tree[4096..8192]);
        assert_eq!(root(&image, &tree), Some(top));

        // A changed block, a tree for other data, and no superblock.
        let mut changed = image.clone();
        changed[5000] ^= 1;
        assert_eq!(root(&changed, &tree), None);
        let mut other = tree.clone();
        other[4096] ^= 1;
        assert_eq!(root(&image, &other), None);
        assert_eq!(root(&image, &tree[4096..]), None);
    }

    #[test]
    fn a_tree_of_more_than_one_level_comes_to_its_top_block() {
        // 129 blocks: two blocks of hashes, then one above them.
        let image: Vec<u8> = (0..129 * 4096).map(|n| (n % 251) as u8).collect();
        let hash = |block: &[u8]| platform::attest::sha256(block);
        let mut level0: Vec<u8> = image.chunks(4096).flat_map(hash).collect();
        level0.resize(2 * 4096, 0);
        let mut level1: Vec<u8> = level0.chunks(4096).flat_map(hash).collect();
        level1.resize(4096, 0);
        let mut tree = b"verity\0\0".to_vec();
        tree.resize(4096, 0);
        tree.extend(&level1);
        tree.extend(&level0);
        assert_eq!(root(&image, &tree), Some(platform::attest::sha256(&level1)));
    }
}
