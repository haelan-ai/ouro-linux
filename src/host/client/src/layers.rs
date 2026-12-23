// SPDX-License-Identifier: MPL-2.0

//! What a release holds, in the three layers it was made in, each with
//! who signed it, for `cli release show` and any other client to show its
//! own way:
//!
//! - base: what the project built and its release key signed, the
//!   manifest: the release, its boot image, the images it pins, by root
//!   hash, every file by SHA-256, and each program the boot image declares;
//! - added: each image an organization added at stamping, by root hash,
//!   with the programs it declares and the files it holds;
//! - stamped: the organization's stamp, signed by its db key, which names
//!   the image as the firmware measures it (Authenticode) and everything
//!   added, so it covers the whole image.
//!
//! Read from a release's file, or from what a node shows of the release it
//! runs (`boot.Release.v1.state`). A node shows its manifest and stamp but
//! not its boot image, so its programs' declarations aren't there to read.

use std::{
    fs,
    path::{Path, PathBuf},
};

use platform::release::{self, Manifest, Stamp, layout::Release};

/// A release's layers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Layers {
    pub base: Base,
    /// What the organization added, an image each; none for a generic
    /// release, or a stamp that added nothing.
    pub added: Vec<Added>,
    /// The stamp, for a stamped release.
    pub stamped: Option<Stamped>,
}

/// What the project built and signed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Base {
    /// The release's name, its version.
    pub release: String,
    /// Each boot image, by name and release hash, `sha256:<hex>`.
    pub images: Vec<Named>,
    /// Each image the boot image pins, by name and dm-verity root hash.
    pub pinned: Vec<Named>,
    /// Every file it names, by path and SHA-256.
    pub files: Vec<Named>,
    /// Each program the boot image declares; `None` where the boot image
    /// isn't at hand, as for a node's.
    pub programs: Option<Vec<Program>>,
    /// Who signed the manifest.
    pub signer: Signer,
}

/// An image the organization added at stamping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Added {
    pub name: String,
    /// Its dm-verity root hash, `sha256:<hex>`, as the stamp names it.
    pub root: String,
    /// Each program it declares; `None` where the boot image isn't at hand.
    pub programs: Option<Vec<Program>>,
    /// Every file in it, as the stamp names it.
    pub files: Vec<Named>,
}

/// The organization's stamp.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamped {
    /// The image's Authenticode hash, `sha256:<hex>`: what the firmware
    /// measures into PCR 4.
    pub authenticode: String,
    /// Who signed the stamp.
    pub signer: Signer,
}

/// A name and its hash, `sha256:<hex>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Named {
    pub name: String,
    pub hash: String,
}

/// A program init starts from a signed declaration: its name, and what
/// the declaration grants it, a line each (`extension::grants`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Program {
    pub name: String,
    pub grants: Vec<String>,
}

/// Who signed a layer: the key, by its certificate's SHA-256, and the
/// project or organization in this home whose key it is, if any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Signer {
    /// `sha256:<hex>` of the signing key's certificate, when it's known.
    pub key: Option<String>,
    /// The folder's name in this home, such as `project` or `haelan`;
    /// `None` when no project or organization here vouches for it.
    pub by: Option<String>,
}

/// The layers of the release in the file at `path`.
pub fn of_file(path: &Path) -> Result<Layers, String> {
    let release = crate::stamp::read_release(path)?;
    let stamp = release.stamp.as_ref();
    layers(
        &release.manifest,
        &release.signature,
        release.certificate.as_deref(),
        stamp.map(|stamp| (&stamp.text[..], &stamp.signature[..])),
        Some(&release),
    )
    .map_err(|why| format!("{}: {why}", path.display()))
}

/// The layers of the release a node runs, from the spec of its
/// `boot.Release.v1.state/booted`.
pub fn of_node(spec: &str) -> Result<Layers, String> {
    let shown = release::Shown::decode(spec)
        .map_err(|why| format!("the node shows no stamped release: {why}"))?;
    layers(
        &shown.manifest,
        &shown.signature,
        shown.certificate.as_deref().map(str::as_bytes),
        Some((&shown.stamp, &shown.stamp_signature)),
        None,
    )
}

/// The layers of the release the node at `endpoint` runs.
pub fn running(endpoint: &crate::endpoint::Endpoint) -> Result<Layers, String> {
    let mut node = endpoint
        .connect(Some(std::time::Duration::from_secs(10)))
        .map_err(|err| err.to_string())?;
    let record = node
        .get(&store::Key::new("boot", "boot.Release.v1.state", "booted"))
        .map_err(|err| err.to_string())?
        .ok_or("the node shows no release: it runs an unstamped boot image")?;
    of_node(&String::from_utf8_lossy(&record.spec))
}

fn layers(
    manifest: &[u8],
    signature: &[u8],
    certificate: Option<&[u8]>,
    stamp: Option<(&[u8], &[u8])>,
    whole: Option<&Release>,
) -> Result<Layers, String> {
    let read = Manifest::read(&String::from_utf8_lossy(manifest))?;
    let stamp = stamp
        .map(|(text, signature)| {
            Stamp::decode(&String::from_utf8_lossy(text))
                .map(|decoded| (decoded, text, signature))
                .ok_or("its stamp is malformed")
        })
        .transpose()?;
    // Each program the boot image declares, and whether the stamp added it.
    let declared = whole
        .map(|release| {
            let place =
                release::stamp_place(&release.boot).ok_or("the boot image has no stamp place")?;
            crate::extension::programs(&release.boot, &place, stamp.is_some())
        })
        .transpose()?;
    let programs = |added: bool, image: Option<&str>| {
        declared.as_ref().map(|all| {
            all.iter()
                .filter(|(declaration, stamped)| {
                    *stamped == added
                        && (image.is_none() || declaration.extension.as_deref() == image)
                })
                .map(|(declaration, _)| Program {
                    name: declaration.name.clone(),
                    grants: crate::extension::grants(declaration),
                })
                .collect()
        })
    };
    let hash = |bytes: &[u8; 32]| format!("sha256:{}", release::hex(bytes));
    let base = Base {
        release: read.release.clone(),
        images: read
            .images
            .iter()
            .map(|image| Named {
                name: image.name.clone(),
                hash: hash(&image.hash),
            })
            .collect(),
        pinned: read
            .extensions
            .iter()
            .map(|extension| Named {
                name: extension.name.clone(),
                hash: hash(&extension.hash),
            })
            .collect(),
        files: read
            .files
            .iter()
            .map(|file| Named {
                name: file.path.clone(),
                hash: hash(&file.hash),
            })
            .collect(),
        programs: programs(false, None),
        signer: {
            let known = known();
            let by = crate::stamp::signed(manifest, signature, certificate, &known).ok();
            Signer {
                // The certificate it carries, else the release key of the
                // folder that vouches for it.
                key: certificate.and_then(fingerprint).or_else(|| {
                    let pem = fs::read(by?.join("release.crt")).ok()?;
                    fingerprint(&pem)
                }),
                by: by.and_then(folder_name),
            }
        },
    };
    let Some((stamp, text, signature)) = stamp else {
        return Ok(Layers {
            base,
            added: Vec::new(),
            stamped: None,
        });
    };
    let added = stamp
        .extensions
        .iter()
        .map(|extension| {
            let inside = format!("/extensions/{}/", extension.name);
            Added {
                name: extension.name.clone(),
                root: hash(&extension.hash),
                programs: programs(true, Some(&extension.name)),
                files: stamp
                    .files
                    .iter()
                    .filter(|file| file.path.starts_with(&inside))
                    .map(|file| Named {
                        name: file.path.clone(),
                        hash: hash(&file.hash),
                    })
                    .collect(),
            }
        })
        .collect();
    // The organization whose db key signed the stamp, and that key.
    let signed = crate::home::all_organizations()
        .into_iter()
        .find_map(|organization| {
            let db = fs::read_to_string(organization.join("public/db.crt")).ok()?;
            platform::attest::verify_stamp(text, signature, &db).ok()?;
            Some((organization, db))
        });
    Ok(Layers {
        base,
        added,
        stamped: Some(Stamped {
            authenticode: hash(&stamp.authenticode),
            signer: Signer {
                key: signed
                    .as_ref()
                    .and_then(|(_, db)| fingerprint(db.as_bytes())),
                by: signed.and_then(|(organization, _)| folder_name(&organization)),
            },
        }),
    })
}

/// The public folders of every project and organization in this home,
/// whose keys may have signed a release.
fn known() -> Vec<PathBuf> {
    std::iter::once(crate::home::project())
        .chain(crate::home::all_organizations())
        .map(|folder| folder.join("public"))
        .filter(|public| public.is_dir())
        .collect()
}

/// The name of the project or organization a folder in this home is, or
/// whose `public/` it is.
fn folder_name(folder: &Path) -> Option<String> {
    let folder = if folder.ends_with("public") {
        folder.parent()?
    } else {
        folder
    };
    Some(folder.file_name()?.to_string_lossy().into_owned())
}

/// `sha256:<hex>` of a PEM certificate's DER.
fn fingerprint(pem: &[u8]) -> Option<String> {
    let der = release::der(std::str::from_utf8(pem).ok()?)?;
    Some(format!(
        "sha256:{}",
        release::hex(&platform::attest::sha256(&der))
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use platform::release::{Extension, File, Image};

    #[test]
    fn a_node_s_release_is_read_in_its_layers() {
        let image = Image {
            name: "boot".to_owned(),
            hash: [1; 32],
        };
        let manifest = Manifest {
            release: "v1".to_owned(),
            images: vec![image.clone()],
            extensions: vec![Extension {
                name: "cuda".to_owned(),
                hash: [2; 32],
            }],
            files: vec![File {
                path: "/bin/init".to_owned(),
                hash: [3; 32],
            }],
        };
        let stamp = Stamp {
            release: "v1".to_owned(),
            image,
            authenticode: [4; 32],
            extensions: vec![Extension {
                name: "inventory".to_owned(),
                hash: [5; 32],
            }],
            files: vec![
                File {
                    path: "/extensions/inventory/bin/inventory".to_owned(),
                    hash: [6; 32],
                },
                File {
                    path: "/extensions/other/x".to_owned(),
                    hash: [7; 32],
                },
            ],
        };
        let shown = release::Shown {
            stamp: stamp.encode().into_bytes(),
            stamp_signature: vec![8; 4],
            manifest: manifest.encode().into_bytes(),
            signature: vec![9; 4],
            certificate: None,
        };
        let layers = of_node(&shown.encode()).unwrap();
        assert_eq!(layers.base.release, "v1");
        assert_eq!(layers.base.pinned[0].name, "cuda");
        assert_eq!(layers.base.files.len(), 1);
        // A node doesn't show its boot image, so no declarations.
        assert_eq!(layers.base.programs, None);
        assert_eq!(layers.added.len(), 1);
        assert_eq!(layers.added[0].name, "inventory");
        assert_eq!(layers.added[0].root, format!("sha256:{}", "05".repeat(32)));
        // Each added image holds only the files under it.
        assert_eq!(layers.added[0].files.len(), 1);
        let stamped = layers.stamped.unwrap();
        assert_eq!(stamped.authenticode, format!("sha256:{}", "04".repeat(32)));
        // Nothing here signed it: no key is claimed for anyone.
        assert_eq!(stamped.signer.by, None);
        assert!(of_node("release=v1\n").is_err());
    }
}
