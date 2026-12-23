// SPDX-License-Identifier: MPL-2.0

//! Whether to trust what a node says it runs. On connect, cli asks the
//! node to attest: its TPM signs the boot measurements over a fresh nonce,
//! and `platform::attest::verify` checks the signature and replays the logs. What it
//! verifies is then judged against the builds this computer knows, and
//! against what was pinned for the node before, in its file in the
//! organization (`key=` and `image=`, `host::nodes`), the way SSH keeps known
//! hosts, but by the node and not by its address.
//!
//! A build is known when its stamp, signed with the organization's
//! db key, gives the image hash the node attested, and a release manifest
//! signed with the release key names the generic image the stamp came
//! from. Each build is a stamped release, one file, holding both: those
//! the organization keeps, `releases/<name>.tar` in its folder in
//! cli's home (`home`), where `cli release stamp` writes them; and
//! the certificates are the organization's public ones, `public/`, pinned
//! until chains are checked.

use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    path::Path,
};

use platform::attest::Verified;

use crate::endpoint::Endpoint;

/// A node's pin: its attestation key and the image it last ran.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pin {
    pub key: String,
    pub image: String,
}

/// What cli makes of a node's attestation, in a line for the top of
/// the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Badge {
    /// Asked, with no answer yet.
    Asking,
    /// Verified, a known build, and as pinned (or pinned now, the first
    /// time): the build's name and the image's hash.
    Trusted { build: String, image: String },
    /// Verified, but the image isn't a build this computer knows.
    Unknown { image: String },
    /// Verified, a build this computer knows, but not the image pinned:
    /// what a rebuild and reboot gives. `p` pins it.
    Rebuilt { build: String, image: String },
    /// Verified, but not what was pinned: what changed.
    Changed(String),
    /// The attestation didn't verify: why.
    Failed(String),
}

impl Badge {
    pub fn line(&self) -> String {
        let short = |image: &str| image.chars().take(19).collect::<String>() + "…";
        match self {
            Self::Asking => "verifying…".to_owned(),
            Self::Trusted { build, image } => format!("✓ verified {build} {}", short(image)),
            Self::Unknown { image } => format!("✗ unknown image {}", short(image)),
            Self::Rebuilt { build, image } => {
                format!("↻ new {build} build {} · p pins it", short(image))
            }
            Self::Changed(what) => format!("✗ {what}"),
            Self::Failed(why) => format!("✗ not verified: {why}"),
        }
    }

    /// Whether the badge is a warning, to light it.
    pub fn warns(&self) -> bool {
        matches!(
            self,
            Self::Unknown { .. } | Self::Changed(_) | Self::Failed(_)
        )
    }
}

/// Asks the node at `endpoint` to attest, and verifies what it sends.
pub fn attest(endpoint: &Endpoint) -> Result<Verified, String> {
    let nonce = nonce().map_err(|err| format!("making a nonce: {err}"))?;
    let mut node = endpoint
        .connect(Some(std::time::Duration::from_secs(10)))
        .map_err(|err| err.to_string())?;
    let evidence =
        platform::attest::Evidence::from(node.attest(&nonce).map_err(|err| err.to_string())?);
    platform::attest::verify(&evidence, &nonce, &node.exporter())
}

/// 32 random bytes, from the kernel.
fn nonce() -> io::Result<[u8; 32]> {
    let mut nonce = [0; 32];
    fs::File::open("/dev/urandom")?.read_exact(&mut nonce)?;
    Ok(nonce)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The releases this computer knows: the image hash a node attests, as
/// `sha256:<hex>`, to the image's name, such as `boot`, and its release's
/// manifest, which names every file the release holds.
pub fn releases() -> BTreeMap<String, (String, platform::release::Manifest)> {
    crate::home::organization()
        .map(|organization| builds_in(&organization))
        .unwrap_or_default()
}

/// What a node ran that its release doesn't hold: every program IMA
/// measured that the release's manifest doesn't name with that digest.
/// `None` when the release isn't one this computer knows.
pub fn unexpected(
    verified: &Verified,
    releases: &BTreeMap<String, (String, platform::release::Manifest)>,
) -> Option<Vec<String>> {
    let image = format!("sha256:{}", hex(&verified.image?));
    let (_, manifest) = releases.get(&image)?;
    Some(
        platform::attest::unexpected(&verified.programs, manifest)
            .into_iter()
            .map(|(path, _)| path)
            .collect(),
    )
}

pub fn releases_for(
    endpoint: &Endpoint,
) -> BTreeMap<String, (String, platform::release::Manifest)> {
    endpoint
        .filed_node()
        .map_or_else(releases, |(organization, _)| builds_in(&organization))
}

fn builds_in(organization: &Path) -> BTreeMap<String, (String, platform::release::Manifest)> {
    let certificate = |name: &str| {
        fs::read_to_string(organization.join(format!("public/{name}.crt"))).unwrap_or_default()
    };
    let (db, release) = (certificate("db"), certificate("release"));
    // Each stamped release the organization keeps, `releases/<name>.tar`.
    fs::read_dir(organization.join("releases"))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|file| file.extension() == Some("tar".as_ref()))
        .filter_map(|file| known(&file, &db, &release))
        .collect()
}

/// The image hash and name of the stamped release in `file`, if its stamp
/// verifies against `db` and leads to a release manifest that
/// verifies against `release` and names it, and that manifest with the
/// extensions and files the stamp adds.
fn known(
    file: &Path,
    db: &str,
    release: &str,
) -> Option<(String, (String, platform::release::Manifest))> {
    let tar = fs::read(file).ok()?;
    let found =
        platform::release::layout::Release::read_signed(&tar, platform::attest::sha256).ok()?;
    let stamped = found.stamp?;
    let stamp = platform::attest::verify_stamp(&stamped.text, &stamped.signature, db).ok()?;
    let mut manifest =
        platform::attest::verify_release(&found.manifest, &found.signature, release).ok()?;
    // The extensions the organization added, and their files, which its
    // stamp names: the node runs them as it runs the release's.
    manifest.extensions.extend(stamp.extensions.iter().cloned());
    manifest.files.extend(stamp.files.iter().cloned());
    manifest.names(&stamp.image.hash).then(|| {
        (
            format!("sha256:{}", hex(&stamp.authenticode)),
            (stamp.image.name, manifest),
        )
    })
}

/// Find the attestation pin by the authenticated installation. A route
/// may be reused by a different organization or a fresh installation.
pub fn pinned(endpoint: &Endpoint) -> Option<Pin> {
    let (_, node) = endpoint.filed_node()?;
    Some(Pin {
        key: node.get("key")?.to_owned(),
        image: node.get("image").unwrap_or_default().to_owned(),
    })
}

/// Pin the installation that supplied the quote. The file must still
/// describe that installation when we write it.
pub fn pin(endpoint: &Endpoint, pin: &Pin) -> io::Result<()> {
    let Some((organization, node)) = endpoint.filed_node() else {
        return Err(io::Error::other(format!(
            "{endpoint} has no unique file for this certificate: {} node add {endpoint} files it",
            crate::NAME
        )));
    };
    pin_if_unchanged(endpoint, pin, &organization, &node)
}

/// A stale quote cannot undo a newer trust decision or recreate a
/// forgotten installation. The writer repeats the field check under lock.
pub(crate) fn pin_if_unchanged(
    endpoint: &Endpoint,
    pin: &Pin,
    organization: &Path,
    node: &crate::fleet::Node,
) -> io::Result<()> {
    if !endpoint
        .filed_node()
        .is_some_and(|(dir, current)| dir == organization && current.serial == node.serial)
    {
        return Err(io::Error::other("the filed installation changed"));
    }
    if node.get("key").is_some_and(|key| key != pin.key) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the node's attestation key isn't the one pinned",
        ));
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_secs().to_string())
        .unwrap_or_default();
    let mut fields = vec![
        ("key", pin.key.as_str()),
        ("image", pin.image.as_str()),
        ("verified", now.as_str()),
    ];
    // The release it runs, by the name the organization filed it under.
    let release = builds_in(organization)
        .get(&pin.image)
        .map(|(name, _)| name.clone());
    if let Some(release) = &release {
        fields.push(("release", release));
    }
    crate::fleet::record_pin(organization, node, &fields).map_err(io::Error::other)
}

/// Judges what a node verifiably runs: against the known builds, and
/// against its pin. A node seen for the first time is pinned as it is.
/// Returns the badge and the pin to keep, if it changes.
pub fn judge(
    verified: &Verified,
    builds: &BTreeMap<String, String>,
    pinned: Option<&Pin>,
) -> (Badge, Option<Pin>) {
    let key = hex(&verified.key);
    let Some(image) = verified
        .image
        .map(|image| format!("sha256:{}", hex(&image)))
    else {
        return (
            Badge::Failed("the firmware's log names no boot image".to_owned()),
            None,
        );
    };
    let now = Pin {
        key: key.clone(),
        image: image.clone(),
    };
    // Break-glass recovery is a warning whatever else holds, until an
    // admin fetches the new phrase (`cli fetch trust.Recovery.v1.secret`) and the node boots
    // again.
    if verified.recovered {
        return (
            Badge::Changed(
                concat!(
                    "break-glass recovery was used; ",
                    env!("CLI"),
                    " fetch trust.Recovery.v1.secret acknowledges it"
                )
                .to_owned(),
            ),
            None,
        );
    }
    match pinned {
        Some(pin) if pin.key != key => (
            Badge::Changed("attestation key changed since pinned".to_owned()),
            None,
        ),
        // A build of this computer's is a rebuild: worth knowing, not a
        // warning. Anything else that isn't the pinned image is.
        Some(pin) if pin.image != image => match builds.get(&image) {
            Some(build) => (
                Badge::Rebuilt {
                    build: build.clone(),
                    image,
                },
                None,
            ),
            None => (
                Badge::Changed(format!(
                    "unknown image {}…, not the one pinned",
                    image.chars().take(19).collect::<String>()
                )),
                None,
            ),
        },
        _ => {
            let keep = (pinned.is_none()).then_some(now);
            match builds.get(&image) {
                Some(build) => (
                    Badge::Trusted {
                        build: build.clone(),
                        image,
                    },
                    keep,
                ),
                None => (Badge::Unknown { image }, keep),
            }
        }
    }
}

/// How far the node's published history is proven: what attestation's
/// certificate of the TPM's history index says, against the changes the
/// node publishes, each hash extended in turn onto what the oldest kept
/// says the index held before it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Proof {
    /// Every change up to this number is proven; any after it came since.
    To(u64),
    /// No run of the published changes comes to what the TPM certified:
    /// the history was changed, or isn't the one the TPM extended.
    Broken,
}

/// The proof of `changes`, each its number and spec as the node publishes
/// `history.Change.v1.state` (`hash=`, and `anchor=` on the oldest kept), by
/// `certified`, the index's value attestation gave. A change set aside
/// after an unclean shutdown (`set-aside=yes`) was never extended, so the
/// replay passes over it.
pub fn prove(certified: [u8; 32], changes: &[(u64, String)]) -> Proof {
    let mut changes: Vec<&(u64, String)> = changes.iter().collect();
    changes.sort_by_key(|(number, _)| *number);
    let field = |spec: &str, key: &str| store::Read::of(spec.as_bytes()).get(key).and_then(unhex);
    let anchor = changes
        .first()
        .and_then(|(_, spec)| field(spec, "anchor"))
        .unwrap_or([0; 32]);
    let mut value = anchor;
    // Nothing extended yet: an empty history proves itself.
    let mut proven = (value == certified).then_some(0);
    for (number, spec) in changes {
        if store::Read::of(spec.as_bytes())
            .all("set-aside")
            .any(|aside| aside == "yes")
        {
            continue;
        }
        let Some(hash) = field(spec, "hash") else {
            break;
        };
        value = platform::attest::replay(value, &[hash]);
        if value == certified {
            proven = Some(*number);
        }
    }
    proven.map_or(Proof::Broken, Proof::To)
}

/// The change the history's checkpoint index certifies, by `certified`,
/// its value attestation gave: everything that extended the index, as each
/// change lists it in the order written (`checkpointed=`, the change
/// itself; `frame=`, a frame of a boot's orderly end, `down`, or of its
/// start, `boot`, as the node keeps it, with the value before and after
/// it, whose digest is `history::frame`'s), replayed in order from zeros,
/// or from the first's own value before it: a frame says it, and a
/// checkpoint on the oldest kept change stands for what was forgotten.
/// Each must come to its value after, and the last to `certified`. A frame
/// must name the change it's on (none, only on the first change), and a
/// start that says the boot before ended in order must follow that boot's
/// orderly end on the same change, unless it's the first input shown.
/// `None` when any of this fails, or a line can't be read.
pub fn prove_checkpoint(certified: [u8; 32], changes: &[(u64, String)]) -> Option<u64> {
    let oldest = changes.iter().map(|(number, _)| *number).min()?;
    let mut sorted: Vec<&(u64, String)> = changes.iter().collect();
    sorted.sort_by_key(|(number, _)| *number);
    // Each extend: its change, what it extended with, the value before it
    // where it says, the value after, and for a frame, which it is: a
    // start or not, its change and its boot.
    let mut extends = Vec::new();
    for (number, spec) in sorted {
        let read = store::Read::of(spec.as_bytes());
        let Some(hash) = read.get("hash").and_then(unhex) else {
            continue;
        };
        // Its `frame` list, in the order written, each item's first word
        // saying what it is: the checkpoint of this change, or a frame.
        for frame in read.all("frame") {
            if let Some(rest) = frame.strip_prefix("checkpointed ") {
                // `checkpointed <change> <index after>`, on its own change.
                let (change, after) = rest.split_once(' ')?;
                if unhex(change)? != hash {
                    return None;
                }
                extends.push((*number, hash, None, unhex(after)?, None));
                continue;
            }
            let fields: Vec<&str> = frame.split(' ').collect();
            let (head, boot, orderly, before, after) = match fields.as_slice() {
                ["down", head, boot, before, after] => (*head, *boot, None, *before, *after),
                ["boot", head, boot, word, before, after] => (
                    *head,
                    *boot,
                    Some(match *word {
                        "orderly" => true,
                        "unclean" => false,
                        _ => return None,
                    }),
                    *before,
                    *after,
                ),
                _ => return None,
            };
            // On the change it names, or, naming none, on the first.
            let head = unhex(head)?;
            if head != hash && !(head == [0; 32] && *number == 1) {
                return None;
            }
            let digest = protocol::history::frame(&protocol::history::Hash(head), boot, orderly);
            extends.push((
                *number,
                digest.0,
                Some(unhex(before)?),
                unhex(after)?,
                Some((orderly, head, boot.to_owned())),
            ));
        }
    }
    let mut value = [0; 32];
    let mut newest = None;
    let mut previous = None;
    for (at, (number, digest, before, after, frame)) in extends.into_iter().enumerate() {
        // A start that says the boot before ended in order: right after
        // that boot's orderly end on the same change, or the first input
        // from zeros. One that says otherwise is the node's own caution.
        if let (Some((Some(true), head, boot)), Some(previous)) = (&frame, &previous) {
            match previous {
                Some((None, down, by)) if down == head && by != boot => {}
                _ => return None,
            }
        }
        value = match (at, before) {
            (0, Some(before)) => platform::attest::replay(before, &[digest]),
            (0, None) if number == oldest => after,
            _ => platform::attest::replay(value, &[digest]),
        };
        if value != after {
            return None;
        }
        newest = Some(number);
        previous = Some(frame);
    }
    (value == certified).then_some(newest).flatten()
}

fn unhex(text: &str) -> Option<[u8; 32]> {
    let mut out = [0; 32];
    if text.len() != 64 {
        return None;
    }
    for (at, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(at * 2..at * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

/// Every check `verify` makes, in order, and what each stands for: the
/// one place a check is described, for every client that shows it.
pub const CHECKS: &[(&str, &str)] = &[
    (
        "quote",
        "the node's TPM signed its boot measurements over a nonce this computer chose, for this connection",
    ),
    (
        "logs",
        "the firmware's and IMA's event logs replay to the PCRs the TPM quoted",
    ),
    (
        "release",
        "the image the firmware measured is a release this organization stamped with its db key, from a manifest the project's release key signed",
    ),
    (
        "key",
        "the node's attestation key is the one pinned for it when it was first seen",
    ),
    (
        "lock",
        "the node locked its disk keys before anything but its core started",
    ),
    (
        "recovery",
        "break-glass recovery hasn't been used since it was last acknowledged",
    ),
    (
        "history",
        "the changes the node publishes replay to the history its TPM certifies",
    ),
    (
        "programs",
        "every program IMA measured is named, with that hash, in its release",
    ),
];

/// One thing the trust badge's ✓ stands for, and whether it holds: `None`
/// when it couldn't be judged, such as a history the node doesn't certify.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    /// Its name, such as `release`.
    pub what: &'static str,
    /// What it stands for, from [`CHECKS`].
    pub description: &'static str,
    pub holds: Option<bool>,
    /// What was found.
    pub detail: String,
}

impl Check {
    fn new(what: &'static str, holds: Option<bool>, detail: impl Into<String>) -> Self {
        Self {
            what,
            description: CHECKS
                .iter()
                .find(|(name, _)| *name == what)
                .map_or("", |(_, description)| description),
            holds,
            detail: detail.into(),
        }
    }

    /// As a line: its mark, what it checks, and what was found.
    pub fn line(&self, width: usize) -> String {
        let mark = match self.holds {
            Some(true) => "✓",
            Some(false) => "✗",
            None => "–",
        };
        format!("{mark} {:width$}  {}", self.what, self.detail)
    }
}

/// Everything the trust badge's ✓ stands for, a check each: what
/// `verified`, an attestation that verified (the quote's signature, its
/// nonce and session, and the logs replayed to it), says, against the
/// release this computer knows it as (`build`, its name), the node's
/// `pin`, its history's `proof`, and what it ran that its release doesn't
/// hold (`unexpected`, `None` when the release isn't known).
pub fn checks(
    verified: &Verified,
    build: Option<&str>,
    pin: Option<&Pin>,
    proof: Option<&Proof>,
    unexpected: Option<&[String]>,
) -> Vec<Check> {
    let image = verified
        .image
        .map(|image| format!("sha256:{}", hex(&image)));
    let key = hex(&verified.key);
    vec![
        Check::new(
            "quote",
            Some(true),
            "the TPM signed it, for this nonce, over this session",
        ),
        Check::new(
            "logs",
            Some(true),
            "the firmware's and IMA's replay to the quoted PCRs",
        ),
        match (&image, build) {
            (None, _) => Check::new("release", Some(false), "the firmware's log names no image"),
            (Some(image), Some(build)) => Check::new(
                "release",
                Some(true),
                format!(
                    "the {build} release, signed by db and the release key: {}…",
                    &image[..19]
                ),
            ),
            (Some(image), None) => Check::new(
                "release",
                Some(false),
                format!("{}… is no release this computer knows", &image[..19]),
            ),
        },
        match pin {
            Some(pin) if pin.key == key => Check::new(
                "key",
                Some(true),
                "the attestation key pinned for this node",
            ),
            Some(_) => Check::new(
                "key",
                Some(false),
                "another attestation key than the one pinned",
            ),
            None => Check::new(
                "key",
                None,
                "not pinned yet: the console pins it on first sight",
            ),
        },
        Check::new(
            "lock",
            Some(verified.locked),
            if verified.locked {
                "the disk keys were locked before the rest started"
            } else {
                "the disk keys weren't locked"
            },
        ),
        Check::new(
            "recovery",
            Some(!verified.recovered),
            if verified.recovered {
                concat!(
                    "break-glass recovery was used; ",
                    env!("CLI"),
                    " fetch trust.Recovery.v1.secret acknowledges it"
                )
            } else {
                "break-glass recovery hasn't been used"
            },
        ),
        match proof {
            None => Check::new("history", None, "not certified by this node"),
            Some(Proof::To(0)) => Check::new("history", Some(true), "no changes yet"),
            Some(Proof::To(number)) => Check::new(
                "history",
                Some(true),
                format!("every change to #{number}, by the TPM's history index"),
            ),
            Some(Proof::Broken) => Check::new(
                "history",
                Some(false),
                "the published changes don't replay to what the TPM certified",
            ),
        },
        match unexpected {
            None => Check::new(
                "programs",
                None,
                "its release isn't known, so they aren't checked",
            ),
            Some([]) => Check::new(
                "programs",
                Some(true),
                format!("all {} it ran are in its release", verified.programs.len()),
            ),
            Some(paths) => Check::new(
                "programs",
                Some(false),
                format!("not in its release: {}", paths.join(", ")),
            ),
        },
    ]
}

/// `cli verify`: attests the node and prints every check, a line
/// each; fails if any doesn't hold.
pub fn verify(endpoint: &Endpoint) -> Result<(), String> {
    let (verified, lines) = verified_checks(endpoint)?;
    print_checks(&lines)?;
    // Every check held: a filed node's file says so, and what it runs.
    if let Some(verified) = verified
        && let Some((organization, node)) = endpoint.filed_node()
    {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since| since.as_secs().to_string())
            .unwrap_or_default();
        let mut fields = vec![("verified", now)];
        if let Some((name, _)) = verified
            .image
            .and_then(|image| builds_in(&organization).remove(&format!("sha256:{}", hex(&image))))
        {
            fields.push(("release", name));
        }
        let fields: Vec<(&str, &str)> = fields
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        crate::fleet::record(&organization, &node.serial, &fields)?;
    }
    Ok(())
}

/// Attests the node at `endpoint` and judges every check `verify` prints:
/// what it verifiably runs, if its evidence verified, and the checks.
pub fn verified_checks(endpoint: &Endpoint) -> Result<(Option<Verified>, Vec<Check>), String> {
    Ok(match attest(endpoint) {
        Err(why) => (None, vec![Check::new("quote", Some(false), why)]),
        Ok(verified) => {
            let releases = releases_for(endpoint);
            let image = verified
                .image
                .map(|image| format!("sha256:{}", hex(&image)));
            let build = image
                .as_ref()
                .and_then(|image| releases.get(image))
                .map(|(name, _)| name.clone());
            let unexpected = unexpected(&verified, &releases);
            let proof = match verified.history {
                None => None,
                Some(certified) => {
                    let mut node = endpoint
                        .connect(Some(std::time::Duration::from_secs(10)))
                        .map_err(|err| err.to_string())?;
                    let changes: Vec<(u64, String)> = node
                        .list(&store::Collection::new(
                            "history",
                            "history.Change.v1.state",
                        ))
                        .map_err(|err| err.to_string())?
                        .into_iter()
                        .filter_map(|record| {
                            Some((
                                record.key.id.parse().ok()?,
                                String::from_utf8_lossy(&record.spec).into_owned(),
                            ))
                        })
                        .collect();
                    Some(prove(certified, &changes))
                }
            };
            let checks = checks(
                &verified,
                build.as_deref(),
                pinned(endpoint).as_ref(),
                proof.as_ref(),
                unexpected.as_deref(),
            );
            (Some(verified), checks)
        }
    })
}

/// Prints each check, a line each; fails if any doesn't hold.
pub fn print_checks(lines: &[Check]) -> Result<(), String> {
    let width = lines
        .iter()
        .map(|check| check.what.len())
        .max()
        .unwrap_or(0);
    for check in lines {
        println!("{}", check.line(width));
    }
    match lines
        .iter()
        .filter(|check| check.holds == Some(false))
        .count()
    {
        0 => Ok(()),
        n => Err(format!("{n} check{} failed", if n == 1 { "" } else { "s" })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verified(key: u8, image: u8) -> Verified {
        Verified {
            key: vec![key; 65],
            image: Some([image; 32]),
            recovered: false,
            locked: true,
            programs: Vec::new(),
            history: None,
            checkpoint: None,
            release: None,
        }
    }

    #[test]
    fn a_known_build_as_pinned_is_trusted() {
        let image = format!("sha256:{}", hex(&[2; 32]));
        let builds = BTreeMap::from([(image.clone(), "boot".to_owned())]);
        let pin = Pin {
            key: hex(&[1; 65]),
            image: image.clone(),
        };

        let (badge, keep) = judge(&verified(1, 2), &builds, Some(&pin));
        assert_eq!(
            badge,
            Badge::Trusted {
                build: "boot".to_owned(),
                image: image.clone()
            }
        );
        assert_eq!(keep, None);
        assert!(
            badge
                .line()
                .starts_with("✓ verified boot sha256:0202020202")
        );

        // Seen the first time, it is pinned as it is.
        let (_, keep) = judge(&verified(1, 2), &builds, None);
        assert_eq!(keep, Some(pin));
    }

    #[test]
    fn what_isnt_known_or_pinned_warns() {
        let builds = BTreeMap::new();
        let (badge, _) = judge(&verified(1, 2), &builds, None);
        assert!(matches!(badge, Badge::Unknown { .. }) && badge.warns());

        let pin = Pin {
            key: hex(&[1; 65]),
            image: format!("sha256:{}", hex(&[3; 32])),
        };
        let (badge, keep) = judge(&verified(1, 2), &builds, Some(&pin));
        assert!(matches!(badge, Badge::Changed(ref what) if what.contains("not the one pinned")));
        assert_eq!(keep, None);

        let (badge, _) = judge(&verified(9, 3), &builds, Some(&pin));
        assert_eq!(
            badge,
            Badge::Changed("attestation key changed since pinned".to_owned())
        );

        // A known build that isn't the pinned image is a rebuild, offered
        // to pin, not a warning.
        let image = format!("sha256:{}", hex(&[2; 32]));
        let builds = BTreeMap::from([(image.clone(), "boot".to_owned())]);
        let (badge, keep) = judge(&verified(1, 2), &builds, Some(&pin));
        assert_eq!(
            badge,
            Badge::Rebuilt {
                build: "boot".to_owned(),
                image
            }
        );
        assert!(!badge.warns() && badge.line().ends_with("· p pins it"));
        assert_eq!(keep, None);
    }

    #[test]
    fn break_glass_recovery_warns() {
        let mut recovered = verified(1, 2);
        recovered.recovered = true;
        let (badge, keep) = judge(&recovered, &BTreeMap::new(), None);
        assert_eq!(
            badge,
            Badge::Changed(
                concat!(
                    "break-glass recovery was used; ",
                    env!("CLI"),
                    " fetch trust.Recovery.v1.secret acknowledges it"
                )
                .to_owned()
            )
        );
        assert_eq!(keep, None);
    }

    #[test]
    fn a_build_is_known_by_its_signed_stamp_and_release() {
        let target = std::env::temp_dir().join(format!(
            concat!(env!("CLI"), "-builds-{}"),
            std::process::id()
        ));
        let work = target.join("work");
        let public = target.join("public");
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&public).unwrap();
        let release = "ab".repeat(32);
        let attested = "cd".repeat(32);
        fs::write(
            work.join("release.manifest"),
            format!(
                "format: release manifest v1\nrelease: dev\nimage:\n  - name: boot\n    sha256: {release}\n"
            ),
        )
        .unwrap();
        fs::write(
            work.join("stamp.text"),
            format!(
                "format: stamp v1\nrelease: dev\nimage:\n  name: boot\n  sha256: {release}\nauthenticode:\n  sha256: {attested}\n"
            ),
        )
        .unwrap();
        let made = std::process::Command::new("sh")
            .arg("-c")
            .arg(
                "cd \"$0\" && \
                 openssl ecparam -name prime256v1 -genkey -noout -out release.key 2>/dev/null && \
                 openssl req -x509 -new -key release.key -subj /CN=release -days 1 -out public/release.crt 2>/dev/null && \
                 openssl dgst -sha256 -sign release.key -out work/release.sig work/release.manifest && \
                 openssl genrsa -out db.key 2048 2>/dev/null && \
                 openssl req -x509 -new -key db.key -subj /CN=db -days 1 -out public/db.crt 2>/dev/null && \
                 openssl dgst -sha256 -sign db.key -out work/stamp.sig work/stamp.text",
            )
            .arg(&target)
            .status()
            .is_ok_and(|status| status.success());
        if !made {
            return; // no openssl here
        }
        let read = |name: &str| fs::read(work.join(name)).unwrap();
        let stamped = |text: Vec<u8>| platform::release::layout::Release {
            name: "dev".to_owned(),
            boot: b"MZ".to_vec(),
            extensions: Vec::new(),
            manifest: read("release.manifest"),
            signature: read("release.sig"),
            certificate: None,
            stamp: Some(platform::release::layout::Stamp {
                text,
                signature: read("stamp.sig"),
            }),
        };
        let write = |path: &Path, release: &platform::release::layout::Release| {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, release.write(platform::attest::sha256)).unwrap();
        };
        let kept = target.join("releases/boot.tar");
        write(&kept, &stamped(read("stamp.text")));
        let names = |target: &Path| -> BTreeMap<String, String> {
            builds_in(target)
                .into_iter()
                .map(|(image, (name, _))| (image, name))
                .collect()
        };
        assert_eq!(
            names(&target),
            BTreeMap::from([(format!("sha256:{attested}"), "boot".to_owned())])
        );

        // Only stamped releases count: anything else there is passed by.
        fs::write(target.join("releases/notes.txt"), "").unwrap();
        assert_eq!(names(&target).len(), 1);

        // A stamp the db key didn't sign is no known build.
        let text = String::from_utf8(read("stamp.text")).unwrap();
        write(&kept, &stamped(text.replace("dev", "evil").into_bytes()));
        assert!(builds_in(&target).is_empty());
        let _ = fs::remove_dir_all(target);
    }

    #[test]
    fn the_history_is_proven_as_far_as_the_tpm_extended_it() {
        let (a, b) = ([1u8; 32], [2u8; 32]);
        let spec = |hash: [u8; 32], anchor: Option<[u8; 32]>| {
            let mut spec = format!("hash: {}\n", hex(&hash));
            if let Some(anchor) = anchor {
                spec.push_str(&format!("anchor: {}\n", hex(&anchor)));
            }
            spec
        };
        let changes = vec![(1, spec(a, None)), (2, spec(b, None))];
        let both = platform::attest::replay([0; 32], &[a, b]);
        assert_eq!(prove(both, &changes), Proof::To(2));
        // A change published after the attestation isn't proven yet.
        assert_eq!(
            prove(platform::attest::replay([0; 32], &[a]), &changes),
            Proof::To(1)
        );
        // One the TPM never extended breaks the chain.
        assert_eq!(
            prove(platform::attest::replay([0; 32], &[b]), &changes),
            Proof::Broken
        );
        // The oldest kept carries what the index held before it.
        let kept = vec![(7, spec(b, Some(a)))];
        assert_eq!(
            prove(platform::attest::replay(a, &[b]), &kept),
            Proof::To(7)
        );
        // One set aside after an unclean shutdown was never extended: the
        // replay passes over it, and those after it still prove.
        let c = [3u8; 32];
        let aside = vec![
            (1, spec(a, None)),
            (2, format!("{}set-aside: yes\n", spec(b, None))),
            (3, spec(c, None)),
        ];
        assert_eq!(
            prove(platform::attest::replay([0; 32], &[a, c]), &aside),
            Proof::To(3)
        );
    }

    #[test]
    fn the_checkpoint_certifies_the_newest_change_checkpointed() {
        let (a, b) = ([1u8; 32], [2u8; 32]);
        let first = platform::attest::replay([0; 32], &[a]);
        let second = platform::attest::replay(first, &[b]);
        let change = |hash: [u8; 32], checkpointed: Option<[u8; 32]>| {
            let mut spec = format!("hash: {}\n", hex(&hash));
            if let Some(value) = checkpointed {
                spec.push_str(&format!(
                    "frame:\n  - checkpointed {} {}\n",
                    hex(&hash),
                    hex(&value)
                ));
            }
            spec
        };
        let changes = vec![
            (1, change(a, Some(first))),
            (2, change([5; 32], None)),
            (3, change(b, Some(second))),
        ];
        assert_eq!(prove_checkpoint(second, &changes), Some(3));
        // Only the newest: an older value is a checkpoint that went back.
        assert_eq!(prove_checkpoint(first, &changes), None);
        // One that doesn't follow from the one before breaks it.
        let forged = vec![(1, change(a, Some(first))), (3, change(b, Some([8; 32])))];
        assert_eq!(prove_checkpoint([8; 32], &forged), None);
        // The oldest kept, checkpointed, stands for what was forgotten.
        let kept = vec![
            (7, change(a, Some([4; 32]))),
            (8, change(b, Some(platform::attest::replay([4; 32], &[b])))),
        ];
        assert_eq!(
            prove_checkpoint(platform::attest::replay([4; 32], &[b]), &kept),
            Some(8)
        );
    }

    /// A frame as the node publishes it, an item of a change's `frame`
    /// list, and the index after it.
    fn frame_line(
        value: [u8; 32],
        head: [u8; 32],
        boot: &str,
        ended: Option<bool>,
    ) -> (String, [u8; 32]) {
        let digest = protocol::history::frame(&protocol::history::Hash(head), boot, ended).0;
        let after = platform::attest::replay(value, &[digest]);
        let kind = match ended {
            None => format!("down {} {boot}", hex(&head)),
            Some(orderly) => format!(
                "boot {} {boot} {}",
                hex(&head),
                if orderly { "orderly" } else { "unclean" }
            ),
        };
        (
            format!("  - {kind} {} {}\n", hex(&value), hex(&after)),
            after,
        )
    }

    /// A node's history as published with frames: change 1 carries the
    /// start written before it had any change, and its checkpoint; change 3
    /// a boot's orderly end and the next boot's start. Each line as the
    /// node writes it, and the index's value after them all.
    fn framed() -> (Vec<(u64, String)>, [u8; 32]) {
        let zero = [0u8; 32];
        let (a, b, c) = ([1u8; 32], [2u8; 32], [3u8; 32]);
        let (start, v1) = frame_line(zero, zero, "boot-1", Some(true));
        let v2 = platform::attest::replay(v1, &[a]);
        let (down, v3) = frame_line(v2, c, "boot-1", None);
        let (next, v4) = frame_line(v3, c, "boot-2", Some(true));
        let changes = vec![
            (
                1,
                format!(
                    "hash: {}\nframe:\n{start}  - checkpointed {} {}\n",
                    hex(&a),
                    hex(&a),
                    hex(&v2)
                ),
            ),
            (2, format!("hash: {}\n", hex(&b))),
            (3, format!("hash: {}\nframe:\n{down}{next}", hex(&c))),
        ];
        (changes, v4)
    }

    #[test]
    fn frames_replay_as_the_node_extended_the_index() {
        let (changes, value) = framed();
        assert_eq!(prove_checkpoint(value, &changes), Some(3));
    }

    #[test]
    fn a_frame_missing_extra_or_out_of_order_breaks_the_replay() {
        let (changes, value) = framed();
        let edited = |edit: &dyn Fn(&str) -> String| -> Vec<(u64, String)> {
            changes
                .iter()
                .map(|(n, spec)| (*n, if *n == 3 { edit(spec) } else { spec.clone() }))
                .collect()
        };
        let lines = |spec: &str| spec.lines().map(str::to_owned).collect::<Vec<_>>();
        // One missing: the orderly end.
        let missing = edited(&|spec| {
            lines(spec)
                .into_iter()
                .filter(|l| !l.starts_with("  - down"))
                .collect::<Vec<_>>()
                .join("\n")
        });
        assert_eq!(prove_checkpoint(value, &missing), None);
        // One extra: the start twice.
        let extra = edited(&|spec| {
            let l = lines(spec);
            [l.clone(), vec![l[3].clone()]].concat().join("\n")
        });
        assert_eq!(prove_checkpoint(value, &extra), None);
        // Two swapped: the start before the end.
        let swapped = edited(&|spec| {
            let l = lines(spec);
            [l[0].clone(), l[1].clone(), l[3].clone(), l[2].clone()].join("\n")
        });
        assert_eq!(prove_checkpoint(value, &swapped), None);
        // A start that says the boot before ended otherwise than it did.
        let retold = edited(&|spec| spec.replace("boot-2 orderly", "boot-2 unclean"));
        assert_eq!(prove_checkpoint(value, &retold), None);
    }

    #[test]
    fn a_frame_moved_to_another_change_is_refused() {
        let (changes, value) = framed();
        // Change 3's end and start, moved whole to change 2.
        let moved: Vec<(u64, String)> = changes
            .iter()
            .map(|(n, spec)| {
                let lines: Vec<&str> = spec.lines().collect();
                match n {
                    2 => (
                        *n,
                        format!(
                            "{spec}frame:\n{}\n{}\n",
                            lines_of(&changes, 3)[2],
                            lines_of(&changes, 3)[3]
                        ),
                    ),
                    3 => (*n, format!("{}\n", lines[0])),
                    _ => (*n, spec.clone()),
                }
            })
            .collect();
        assert_eq!(prove_checkpoint(value, &moved), None);
    }

    fn lines_of(changes: &[(u64, String)], number: u64) -> Vec<String> {
        changes
            .iter()
            .find(|(n, _)| *n == number)
            .map(|(_, spec)| spec.lines().map(str::to_owned).collect())
            .unwrap_or_default()
    }

    #[test]
    fn a_start_says_orderly_only_after_its_boot_s_end() {
        let zero = [0u8; 32];
        let a = [1u8; 32];
        let checkpointed = platform::attest::replay(zero, &[a]);
        // Orderly right after a checkpoint, with no end between: refused.
        let (start, after) = frame_line(checkpointed, a, "boot-2", Some(true));
        let changes = vec![(
            1,
            format!(
                "hash: {}\nframe:\n  - checkpointed {} {}\n{start}",
                hex(&a),
                hex(&a),
                hex(&checkpointed)
            ),
        )];
        assert_eq!(prove_checkpoint(after, &changes), None);
        // Unclean right after a checkpoint: the node's own caution, taken.
        let (start, after) = frame_line(checkpointed, a, "boot-2", Some(false));
        let changes = vec![(
            1,
            format!(
                "hash: {}\nframe:\n  - checkpointed {} {}\n{start}",
                hex(&a),
                hex(&a),
                hex(&checkpointed)
            ),
        )];
        assert_eq!(prove_checkpoint(after, &changes), Some(1));
        // Unclean right after an end: a change recorded after the end and
        // set aside makes the node say so, its start on the end's change.
        let (down, v) = frame_line(checkpointed, a, "boot-1", None);
        let (start, after) = frame_line(v, a, "boot-2", Some(false));
        let changes = vec![(
            1,
            format!(
                "hash: {}\nframe:\n  - checkpointed {} {}\n{down}{start}",
                hex(&a),
                hex(&a),
                hex(&checkpointed)
            ),
        )];
        assert_eq!(prove_checkpoint(after, &changes), Some(1));
        // Orderly after an end of the same boot it starts: refused.
        let (down, v) = frame_line(checkpointed, a, "boot-2", None);
        let (start, after) = frame_line(v, a, "boot-2", Some(true));
        let changes = vec![(
            1,
            format!(
                "hash: {}\nframe:\n  - checkpointed {} {}\n{down}{start}",
                hex(&a),
                hex(&a),
                hex(&checkpointed)
            ),
        )];
        assert_eq!(prove_checkpoint(after, &changes), None);
    }

    #[test]
    fn a_node_that_never_wrote_a_frame_replays_as_before() {
        let (a, b) = ([1u8; 32], [2u8; 32]);
        let first = platform::attest::replay([0; 32], &[a]);
        let second = platform::attest::replay(first, &[b]);
        let changes = vec![
            (
                1,
                format!(
                    "hash: {}\nframe:\n  - checkpointed {} {}\n",
                    hex(&a),
                    hex(&a),
                    hex(&first)
                ),
            ),
            (
                2,
                format!(
                    "hash: {}\nframe:\n  - checkpointed {} {}\n",
                    hex(&b),
                    hex(&b),
                    hex(&second)
                ),
            ),
        ];
        assert_eq!(prove_checkpoint(second, &changes), Some(2));
    }

    #[test]
    fn a_new_node_s_first_start_sits_on_its_first_change() {
        let (zero, a) = ([0u8; 32], [1u8; 32]);
        let (start, after) = frame_line(zero, zero, "boot-1", Some(true));
        let changes = vec![(1, format!("hash: {}\nframe:\n{start}", hex(&a)))];
        assert_eq!(prove_checkpoint(after, &changes), Some(1));
        // A frame naming no change, anywhere but the first: refused.
        let changes = vec![
            (1, format!("hash: {}\n", hex(&a))),
            (2, format!("hash: {}\nframe:\n{start}", hex(&[2u8; 32]))),
        ];
        assert_eq!(prove_checkpoint(after, &changes), None);
    }

    #[test]
    fn a_node_ran_only_what_its_release_holds_or_not() {
        let mut verified = verified(1, 2);
        let image = format!("sha256:{}", hex(&verified.image.unwrap()));
        verified.programs = vec![
            ("boot_aggregate".to_owned(), [0; 32]),
            ("/bin/init".to_owned(), [5; 32]),
            ("/bin/plugins/stranger".to_owned(), [6; 32]),
        ];
        let manifest = platform::release::Manifest {
            release: "dev".to_owned(),
            images: Vec::new(),
            extensions: Vec::new(),
            files: vec![platform::release::File {
                path: "/bin/init".to_owned(),
                hash: [5; 32],
            }],
        };
        let releases = BTreeMap::from([(image, ("boot".to_owned(), manifest))]);
        assert_eq!(
            unexpected(&verified, &releases),
            Some(vec!["/bin/plugins/stranger".to_owned()])
        );
        // A release this computer doesn't know isn't checked.
        assert_eq!(unexpected(&verified, &BTreeMap::new()), None);
    }

    #[test]
    fn every_check_is_a_line() {
        let mut verified = verified(1, 2);
        verified.programs = vec![("/bin/init".to_owned(), [5; 32])];
        let pin = Pin {
            key: hex(&[1; 65]),
            image: String::new(),
        };
        let all = checks(
            &verified,
            Some("boot"),
            Some(&pin),
            Some(&Proof::To(3)),
            Some(&[]),
        );
        assert!(all.iter().all(|check| check.holds == Some(true)));
        assert_eq!(all.len(), 8);
        assert!(all[2].line(8).starts_with("✓ release   the boot release"));
        // Each is described, in the order the descriptions are listed.
        let names: Vec<&str> = all.iter().map(|check| check.what).collect();
        let listed: Vec<&str> = CHECKS.iter().map(|(name, _)| *name).collect();
        assert_eq!(names, listed);
        assert!(all.iter().all(|check| !check.description.is_empty()));

        verified.recovered = true;
        verified.locked = false;
        let stranger = vec!["/bin/x".to_owned()];
        let bad = checks(&verified, None, None, Some(&Proof::Broken), Some(&stranger));
        let failed: Vec<&str> = bad
            .iter()
            .filter(|check| check.holds == Some(false))
            .map(|check| check.what)
            .collect();
        assert_eq!(
            failed,
            ["release", "lock", "recovery", "history", "programs"]
        );
        assert_eq!(bad[3].holds, None);
    }
}
