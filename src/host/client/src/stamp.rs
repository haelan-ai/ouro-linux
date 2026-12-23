// SPDX-License-Identifier: MPL-2.0

//! Releases and `cli release stamp`, as the Key ceremony lays them out.
//!
//! A release is one file, an OCI image in a tar (`platform::release::layout`): the
//! boot image, the extensions it pins, as they go on an extensions
//! partition, and a manifest (`platform::release::Manifest`) naming the image by its
//! release hash and each extension by its dm-verity root hash, signed with
//! the project's release key.
//!
//! Stamping turns a generic release into an organization's: it checks the
//! manifest is the release key's and names the image, writes the
//! organization's trust anchors (`platform::pki::Anchors`) into the image, signs it
//! with the organization's db key, and adds a stamp
//! (`platform::release::Stamp`), which db signs too: which release the signed image
//! is, by the hash the firmware will measure. The extensions, manifest and
//! signature go into the stamped release as they were. Every image is
//! built with a place for the anchors: the file `platform::pki::ANCHORS` in its
//! initramfs, which the kernel holds uncompressed, `platform::pki::ANCHORS_SIZE`
//! zeros; `platform::release::anchors` finds it by its archive entry, and stamping
//! replaces it in place, so a stamped image's release hash is the generic
//! one's.
//!
//! Every signature is made with the AWS-LC cli links (`sign`), UEFI's
//! Authenticode included, so stamping needs nothing else on the computer.

use std::{
    fs,
    path::{Path, PathBuf},
};

use platform::release::layout::Release;

use crate::{ceremony::Ceremony, sign};

mod composition;
#[cfg(test)]
mod composition_tests;
pub(crate) use composition::verified;
pub use composition::{Approved, CheckedRelease, Decision, Prepared};

/// dm-verity's block, for data and hashes alike, as extensions are built.
const VERITY_BLOCK: u64 = 4096;

/// The anchors' place in an image as it's built: zeros.
pub fn placeholder() -> Vec<u8> {
    vec![0; platform::pki::ANCHORS_SIZE]
}

/// `generic`, an unsigned image, with `anchors` written over its place.
pub fn stamp(generic: &[u8], anchors: &platform::pki::Anchors) -> Result<Vec<u8>, String> {
    let text = anchors.encode();
    let place = platform::release::anchors(generic)
        .ok_or("the boot image doesn't hold exactly one place for trust anchors")?;
    if text.len() > place.len() {
        return Err(format!(
            "the anchors are {} bytes, more than the {} the boot image holds",
            text.len(),
            place.len()
        ));
    }
    if generic[place.clone()].iter().any(|byte| *byte != 0) {
        return Err("the boot image is stamped already".to_owned());
    }
    let mut stamped = generic.to_vec();
    stamped[place][..text.len()].copy_from_slice(text.as_bytes());
    Ok(stamped)
}

/// The anchors `ceremony` published.
pub fn anchors(ceremony: &Ceremony) -> Result<platform::pki::Anchors, String> {
    Ok(platform::pki::Anchors {
        release: ceremony.read("release")?,
        // So nodes take a release key it certifies, without a reinstall.
        release_root: Some(ceremony.release_root()?),
        access: ceremony.read("access-ca")?,
        // A ceremony with a config CA signs its config.
        config: ceremony.read("config-ca").ok(),
        // So nodes know each other as the organization's.
        node: ceremony.read("node-ca").ok(),
        // So nodes vouch for each other's images, each one it stamped.
        db: ceremony.read("db").ok(),
    })
}

/// The release in the file at `path`.
pub fn read_release(path: &Path) -> Result<Release, String> {
    let tar = fs::read(path).map_err(|err| format!("{}: {err}", path.display()))?;
    Release::read(&tar, platform::attest::sha256)
        .map_err(|why| format!("{}: {why}", path.display()))
}

/// What a release's file is called, so a file on its own says what it is:
/// the distribution (as the build names it), the image, which is its
/// board, the release's name, which is its version, and the architecture,
/// dashes between; a stamped one, then the organization that stamped it,
/// since only its nodes take it. `ouro-linux-jetson-v0.2.0-4-g1a2b3c4-arm64.tar`,
/// `….haelan.tar`. Every image is arm64.
pub fn file_name(image: &str, release: &str, organization: Option<&str>) -> String {
    let distribution = env!("DISTRIBUTION").to_lowercase().replace(' ', "-");
    let stamped = organization
        .map(|name| format!(".{name}"))
        .unwrap_or_default();
    format!("{distribution}-{image}-{release}-arm64{stamped}.tar")
}

/// The file name of the release at `path`: its own, if the build named it,
/// else from its manifest; stamped for `organization` if one is named.
pub fn named(path: &Path, organization: Option<&str>) -> Result<String, String> {
    // A file named as the build names it keeps its name, the organization
    // added: its board, which its manifest doesn't say, stays as it was.
    let distribution = env!("DISTRIBUTION").to_lowercase().replace(' ', "-");
    if let Some(file) = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        && file.starts_with(&format!("{distribution}-"))
        && let Some(stem) = file.strip_suffix("-arm64.tar")
    {
        let stamped = organization
            .map(|name| format!(".{name}"))
            .unwrap_or_default();
        return Ok(format!("{stem}-arm64{stamped}.tar"));
    }
    let release = read_release(path)?;
    let manifest = platform::release::Manifest::read(&String::from_utf8_lossy(&release.manifest))
        .map_err(|why| format!("{}: {why}", path.display()))?;
    let image = manifest
        .images
        .first()
        .map(|image| image.name.clone())
        .ok_or_else(|| format!("{}: its manifest names no boot image", path.display()))?;
    Ok(file_name(&image, &manifest.release, organization))
}

/// Writes `release` to the file at `path`, making its directory.
pub fn write_release(path: &Path, release: &Release) -> Result<(), String> {
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        fs::create_dir_all(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    }
    fs::write(path, release.write(platform::attest::sha256))
        .map_err(|err| format!("{}: {err}", path.display()))
}

/// The release hash of `image`.
pub fn release_hash(image: &[u8]) -> Result<[u8; 32], String> {
    platform::release::hash(image, platform::attest::sha256)
        .ok_or_else(|| "the boot image isn't a PE file".to_owned())
}

/// Makes the release `name` of `generic`, a generic boot image called
/// `image`, with `extensions`, each by name as it goes on an extensions
/// partition: its manifest names the image and each extension the image
/// pins, by the root hash it pins, and each program in the image's `/bin`
/// and `extension_files`, the extensions' files by their paths on the node,
/// by its SHA-256, so a verifier can check each program a node ran; and the
/// release key signs it. Every extension the image pins must be there, and
/// no other.
pub fn release(
    ceremony: &Ceremony,
    generic: Vec<u8>,
    image: &str,
    name: &str,
    mut extensions: Vec<(String, Vec<u8>)>,
    extension_files: Vec<platform::release::File>,
) -> Result<Release, String> {
    let pins = platform::release::pins(&generic)?;
    let mut pinned = Vec::new();
    for pin in &pins {
        let at = extensions
            .iter()
            .position(|(name, _)| *name == pin.name)
            .ok_or_else(|| {
                format!(
                    "the boot image pins the image {}, which isn't here",
                    pin.name
                )
            })?;
        let (name, bytes) = extensions.remove(at);
        if (bytes.len() as u64) <= pin.size.next_multiple_of(VERITY_BLOCK) {
            return Err(format!(
                "the image {name} is {} bytes, too few for its {}-byte file system and a hash tree",
                bytes.len(),
                pin.size
            ));
        }
        pinned.push((name, bytes));
    }
    if let Some((name, _)) = extensions.first() {
        return Err(format!("the boot image doesn't pin the image {name}"));
    }
    let manifest = platform::release::Manifest {
        release: name.to_owned(),
        images: vec![platform::release::Image {
            name: image.to_owned(),
            hash: release_hash(&generic)?,
        }],
        extensions: pins
            .into_iter()
            .map(|pin| platform::release::Extension {
                name: pin.name,
                hash: pin.hash,
            })
            .collect(),
        // Every program in the image: those under /bin, and init itself,
        // which IMA measures too when it runs again as the module loader.
        files: platform::release::files(&generic, "bin/")
            .into_iter()
            .chain(
                platform::release::files(&generic, "init")
                    .into_iter()
                    .filter(|(path, _)| path == "init"),
            )
            .map(|(path, at)| platform::release::File {
                path: format!("/{path}"),
                hash: platform::attest::sha256(&generic[at]),
            })
            .chain(extension_files)
            .collect(),
    };
    let (manifest, signature) = sign_manifest(ceremony, &manifest)?;
    Ok(Release {
        name: name.to_owned(),
        boot: generic,
        extensions: pinned,
        manifest,
        signature,
        // The release key's certificate, which the project's release root
        // issued: a node pinning the root takes a new release key without
        // a reinstall.
        certificate: Some(ceremony.read("release")?.into_bytes()),
        stamp: None,
    })
}

/// Whether a project whose public folder is one of `known` (each holding
/// its `project-root.crt` and `release.crt`) signed `release`: its
/// manifest, with the release key it carries, certified by that project's
/// root, or with the project's own release key. Gives the folder.
pub fn signed_by<'a>(release: &Release, known: &'a [PathBuf]) -> Result<&'a Path, String> {
    signed(
        &release.manifest,
        &release.signature,
        release.certificate.as_deref(),
        known,
    )
}

/// As [`signed_by`], for a release's `manifest`, the release key's
/// `signature` over it and the `certificate` it carries, if any, such as
/// a node shows of the release it runs.
pub fn signed<'a>(
    manifest: &[u8],
    signature: &[u8],
    certificate: Option<&[u8]>,
    known: &'a [PathBuf],
) -> Result<&'a Path, String> {
    signed_as::<platform::release::Manifest>(manifest, signature, certificate, known)
        .map(|(_, folder)| folder)
}

/// The manifest `manifest` says, a release's or an extension's (`M`), and
/// the folder in `known` (each a project's or an organization's `public/`)
/// whose project signed it: with the release key its project root
/// certified, the `certificate` it carries, or the project's own release
/// key. One check for both kinds.
pub fn signed_as<'a, M: platform::attest::Signed>(
    manifest: &[u8],
    signature: &[u8],
    certificate: Option<&[u8]>,
    known: &'a [PathBuf],
) -> Result<(M, &'a Path), String> {
    let carried = certificate.and_then(|pem| std::str::from_utf8(pem).ok());
    known
        .iter()
        .find_map(|public| {
            let read = |name: &str| fs::read_to_string(public.join(format!("{name}.crt"))).ok();
            let rooted = match (carried, read("project-root")) {
                (Some(certificate), Some(root)) => {
                    platform::attest::verify_signed_rooted(manifest, signature, certificate, &root)
                        .ok()
                }
                _ => None,
            };
            rooted
                .or_else(|| {
                    read("release").and_then(|key| {
                        platform::attest::verify_signed(manifest, signature, &key).ok()
                    })
                })
                .map(|manifest| (manifest, public.as_path()))
        })
        .ok_or_else(|| {
            if known.is_empty() {
                "there's no project or organization in this home to check its signature against"
                    .to_owned()
            } else {
                "its project didn't sign it: no project root or release key in this home \
                 vouches for the key that did"
                    .to_owned()
            }
        })
}

/// `manifest`, as text, and `ceremony`'s release key's signature over it.
pub fn sign_manifest(
    ceremony: &Ceremony,
    manifest: &platform::release::Manifest,
) -> Result<(Vec<u8>, Vec<u8>), String> {
    let text = manifest.encode();
    let signature = sign::ecdsa(&ceremony.private("release")?, text.as_bytes())?;
    Ok((text.into_bytes(), signature))
}

/// Check the project signature, base image and every extension carried
/// by a generic release. Only [`Prepared`] can go on to review.
pub fn check_release(
    ceremony: &Ceremony,
    release: &Release,
) -> Result<platform::release::Manifest, String> {
    composition::generic(
        &ceremony.release_root()?,
        &ceremony.read("release")?,
        release,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_file_says_what_it_is() {
        let distribution = env!("DISTRIBUTION").to_lowercase().replace(' ', "-");
        assert_eq!(
            file_name("jetson", "dev-1c0f22b9", None),
            format!("{distribution}-jetson-dev-1c0f22b9-arm64.tar")
        );
        assert_eq!(
            file_name("spark", "v0.2.0-4-g1a2b3c4-dirty", Some("haelan")),
            format!("{distribution}-spark-v0.2.0-4-g1a2b3c4-dirty-arm64.haelan.tar")
        );
    }

    /// An initramfs entry, `newc`, for `name` holding `data`.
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
        let mut entry = b"070701".to_vec();
        for field in fields {
            entry.extend(format!("{field:08x}").bytes());
        }
        entry.extend(name.bytes());
        entry.push(0);
        entry.resize(entry.len().next_multiple_of(4), 0);
        entry.extend(data);
        entry.resize(entry.len().next_multiple_of(4), 0);
        entry
    }

    /// An image holding an initramfs entry for the anchors, as xtask packs.
    fn image() -> Vec<u8> {
        let mut image = b"MZ kernel text, a".to_vec();
        image.resize(32, 0);
        image.extend(entry("etc/node/anchors", &placeholder()));
        image.extend(b" more of the kernel");
        image
    }

    fn anchors() -> platform::pki::Anchors {
        platform::pki::Anchors {
            release: "-----BEGIN CERTIFICATE-----\nrelease\n-----END CERTIFICATE-----\n".into(),
            release_root: None,
            access: "-----BEGIN CERTIFICATE-----\naccess\n-----END CERTIFICATE-----\n".into(),
            config: None,
            node: None,
            db: None,
        }
    }

    #[test]
    fn stamping_replaces_the_placeholder_alone() {
        let generic = image();
        let place = platform::release::anchors(&generic).unwrap();
        let stamped = stamp(&generic, &anchors()).unwrap();
        assert_eq!(stamped.len(), generic.len());
        assert_eq!(stamped[..place.start], generic[..place.start]);
        assert_eq!(stamped[place.end..], generic[place.end..]);
        assert_eq!(
            platform::pki::Anchors::decode(&stamped[place]),
            Some(anchors())
        );
        assert_eq!(stamp(&generic, &anchors()).unwrap(), stamped);
        assert_eq!(platform::pki::Anchors::decode(&placeholder()), None);
    }

    #[test]
    fn an_image_without_its_place_or_stamped_already_is_refused() {
        assert!(stamp(b"no place here", &anchors()).is_err());
        let stamped = stamp(&image(), &anchors()).unwrap();
        assert!(stamp(&stamped, &anchors()).is_err());
    }

    #[test]
    fn a_release_holds_exactly_the_extensions_its_image_pins() {
        let mut generic = image();
        let pin = format!("hash: {}\nsize: 4096\n", "ab".repeat(32));
        generic.extend(entry("etc/extensions/fixture", pin.as_bytes()));
        // Refused before anything is signed, so no ceremony is needed.
        let ceremony = Ceremony::new("/nonexistent");
        let made = |extensions: Vec<(&str, usize)>| {
            let extensions = extensions
                .into_iter()
                .map(|(name, size)| (name.to_owned(), vec![0; size]))
                .collect();
            release(
                &ceremony,
                generic.clone(),
                "run",
                "dev",
                extensions,
                Vec::new(),
            )
            .unwrap_err()
        };
        assert!(made(vec![]).contains("pins the image fixture, which isn't here"));
        assert!(made(vec![("fixture", 4096)]).contains("too few"));
        let extra = made(vec![("fixture", 8192), ("cuda", 8192)]);
        assert!(extra.contains("doesn't pin the image cuda"), "{extra}");
    }

    /// A node vouches for a peer's image when the peer shows the stamp db
    /// signed for it and a manifest its release key signed, and ran only
    /// what that release holds.
    #[test]
    fn a_peer_is_vouched_for_by_its_organizations_stamp() {
        let dir = std::env::temp_dir().join(format!(
            concat!(env!("CLI"), "-vouch-{}"),
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        let ceremony = Ceremony::new(&dir);
        ceremony.make().unwrap();
        let file = |path: &str, byte: u8| platform::release::File {
            path: path.to_owned(),
            hash: [byte; 32],
        };
        let manifest = platform::release::Manifest {
            release: "jetson-7".to_owned(),
            images: vec![platform::release::Image {
                name: "jetson".to_owned(),
                hash: [1; 32],
            }],
            extensions: Vec::new(),
            files: vec![file("/bin/state", 3)],
        }
        .encode();
        let stamp = |authenticode: [u8; 32]| {
            let text = platform::release::Stamp {
                release: "jetson-7".to_owned(),
                image: platform::release::Image {
                    name: "jetson".to_owned(),
                    hash: [1; 32],
                },
                authenticode,
                extensions: Vec::new(),
                files: vec![file("/bin/plugins/extra", 4)],
            }
            .encode();
            let signature = sign::rsa(&ceremony.private("db").unwrap(), text.as_bytes()).unwrap();
            (text.into_bytes(), signature)
        };
        let (text, stamp_signature) = stamp([2; 32]);
        let shown = platform::release::Shown {
            stamp: text,
            stamp_signature,
            signature: sign::ecdsa(&ceremony.private("release").unwrap(), manifest.as_bytes())
                .unwrap(),
            manifest: manifest.into_bytes(),
            certificate: Some(ceremony.read("release").unwrap()),
        };
        let verified = |image: [u8; 32], programs: &[(&str, u8)]| platform::attest::Verified {
            key: vec![4],
            image: Some(image),
            recovered: false,
            locked: true,
            programs: programs
                .iter()
                .map(|(path, byte)| ((*path).to_owned(), [*byte; 32]))
                .collect(),
            history: None,
            checkpoint: None,
            release: None,
        };
        assert_eq!(
            platform::release::Shown::decode(&shown.encode()),
            Ok(shown.clone())
        );
        let anchors = super::anchors(&ceremony).unwrap();
        // Its release's programs, and what the stamp added.
        let ran = [
            ("boot_aggregate", 0),
            ("/bin/state", 3),
            ("/bin/plugins/extra", 4),
        ];
        assert_eq!(
            platform::attest::vouch(&verified([2; 32], &ran), &shown, &anchors),
            Ok("jetson-7/jetson".to_owned())
        );
        // Another image than the stamp names.
        assert!(platform::attest::vouch(&verified([9; 32], &ran), &shown, &anchors).is_err());
        // A program its release doesn't hold.
        let stranger = [("/bin/state", 3), ("/tmp/payload", 5)];
        let why =
            platform::attest::vouch(&verified([2; 32], &stranger), &shown, &anchors).unwrap_err();
        assert!(why.contains("/tmp/payload"), "{why}");
        // A stamp db didn't sign.
        let forged = platform::release::Shown {
            stamp_signature: vec![0; 256],
            ..shown.clone()
        };
        assert!(platform::attest::vouch(&verified([2; 32], &ran), &forged, &anchors).is_err());
        // A node whose image pins no db vouches for none.
        let without = platform::pki::Anchors {
            db: None,
            ..anchors.clone()
        };
        assert!(platform::attest::vouch(&verified([2; 32], &ran), &shown, &without).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
