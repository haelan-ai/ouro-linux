// SPDX-License-Identifier: MPL-2.0

//! A release as one OCI image (image-spec v1.1), kept as an OCI image
//! layout in one tar file, so a single file is the whole release, and a
//! registry can hold it as it holds a container image.
//!
//! "Layout" is the spec's word for this: a directory of blobs named by
//! digest and an index naming the image. The tar holds:
//!
//! ```text
//! blobs/sha256/<hex>   each blob, named by its SHA-256
//! index.json           the image index: one image, its ref.name the release's name
//! oci-layout           {"imageLayoutVersion":"1.0.0"}
//! ```
//!
//! The image's manifest (`application/vnd.oci.image.manifest.v1+json`)
//! has artifactType [`ARTIFACT`], the empty config
//! (`application/vnd.oci.empty.v1+json`, `{}`), and its layers, in order,
//! each titled by `org.opencontainers.image.title`:
//!
//! | Layer | Media type | Title |
//! | --- | --- | --- |
//! | the boot image, the UKI | [`BOOT`], `application/efi`, IANA's for a UEFI PE image | `BOOTAA64.EFI` |
//! | each extension, as it goes on an extensions partition: its EROFS image padded to a 4096-byte block, then its dm-verity hash tree | [`EXTENSION`] | `<name>.extension` |
//! | the release manifest ([`crate::Manifest`]) | [`MANIFEST`] | `release.manifest` |
//! | the release key's signature over it, with the key's certificate | [`SIGNATURE`] | `release.sig` |
//! | a stamped release's stamp ([`crate::Stamp`]) | [`STAMP`] | `stamp` |
//! | the db key's signature over it | [`STAMP_SIGNATURE`] | `stamp.sig` |
//!
//! A generic release has no stamp; a stamped one has both, and its boot
//! image is the stamped, signed one. The signature part is PEM: the
//! release key's signature over the manifest (`SIGNATURE`, ECDSA P-256 in
//! DER), then the release key's certificate (`CERTIFICATE`), which the
//! project's release root issued: who signed, with the proof of who that
//! is, as a signature envelope carries it, beside what's signed and not in
//! it. A node gets them as `Chunk.signature` and `Chunk.certificate`.
//!
//! An extension an organization adds, as `ouro extension pack` packs
//! it, is laid out the same way, of artifactType [`EXTENSION_ARTIFACT`],
//! its ref.name the extension's name:
//!
//! | Layer | Media type | Title |
//! | --- | --- | --- |
//! | its extension, as a release's | [`EXTENSION`] | `<name>.extension` |
//! | its manifest ([`crate::extension::Manifest`]) | [`EXTENSION_MANIFEST`] | `extension.manifest` |
//! | the release key's signature over it, with the key's certificate, as a release's | [`SIGNATURE`] | `extension.sig` |
//! | each plugin it declares, if any: its declaration | [`DECLARATION`] | `<plugin>.declaration` |
//!
//! A project packs and signs an extension as it signs a release, and the
//! signature leaves its root hash as it was: that comes from the extension
//! layer alone. One packed before extensions were signed reads, with no
//! signature, so whoever takes it can say so.
//!
//! Our own types are in the vendor tree under `node`, as the OS's own
//! paths are (`/run/node`, `/etc/node`), with no product name.
//!
//! The tar is plain ustar: directories and regular files, owned by 0:0,
//! modes 0755 and 0644, times 0, in path order, so the same release always
//! gives the same bytes. Reading takes only that: anything but a directory
//! or a regular file, a path that leaves the layout, a file the layout
//! doesn't have, or a blob whose bytes don't come to its name is refused.
//!
//! As the rest of this library, it hashes nothing itself: the caller
//! passes SHA-256. A release is held in memory whole, written and read;
//! for a release with a CUDA extension, a few hundred MiB.

use crate::hex;
use crate::json::{self, Value};
use std::collections::BTreeMap;

/// The artifactType of a release's image.
pub const ARTIFACT: &str = "application/vnd.node.release.v1";
/// The boot image: a UEFI program, IANA's type for one.
pub const BOOT: &str = "application/efi";
/// An extension: its EROFS image, padded to a block, then its hash tree.
pub const EXTENSION: &str = "application/vnd.node.extension.v1";
/// The release manifest, as text.
pub const MANIFEST: &str = "application/vnd.node.release.manifest.v1";
/// The release key's signature over the manifest.
pub const SIGNATURE: &str = "application/vnd.node.release.signature.v1";
/// A stamped release's stamp, as text.
pub const STAMP: &str = "application/vnd.node.stamp.v1";
/// The db key's signature over the stamp.
pub const STAMP_SIGNATURE: &str = "application/vnd.node.stamp.signature.v1";
/// The artifactType of a packed extension.
pub const EXTENSION_ARTIFACT: &str = "application/vnd.node.extension.artifact.v1";
/// A packed extension's manifest ([`crate::extension::Manifest`]), as text.
pub const EXTENSION_MANIFEST: &str = "application/vnd.node.extension.manifest.v1";
/// A plugin's declaration, as its author wrote it.
pub const DECLARATION: &str = "application/vnd.node.plugin.declaration.v1";

const IMAGE_MANIFEST: &str = "application/vnd.oci.image.manifest.v1+json";
const IMAGE_INDEX: &str = "application/vnd.oci.image.index.v1+json";
const EMPTY: &str = "application/vnd.oci.empty.v1+json";
const TITLE: &str = "org.opencontainers.image.title";
const REF_NAME: &str = "org.opencontainers.image.ref.name";
const BOOT_TITLE: &str = "BOOTAA64.EFI";
const EXTENSION_SUFFIX: &str = ".extension";
const MANIFEST_TITLE: &str = "release.manifest";
const SIGNATURE_TITLE: &str = "release.sig";
const STAMP_TITLE: &str = "stamp";
const STAMP_SIGNATURE_TITLE: &str = "stamp.sig";
const EXTENSION_MANIFEST_TITLE: &str = "extension.manifest";
const EXTENSION_SIGNATURE_TITLE: &str = "extension.sig";
const DECLARATION_SUFFIX: &str = ".declaration.yaml";
const LAYOUT: &str = r#"{"imageLayoutVersion":"1.0.0"}"#;
const BLOBS: &str = "blobs/sha256/";

/// A release, whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    /// Its name, as its manifest gives it.
    pub name: String,
    /// The boot image, the UKI.
    pub boot: Vec<u8>,
    /// Each extension, by name, as it goes on an extensions partition.
    pub extensions: Vec<(String, Vec<u8>)>,
    /// The release manifest, as text.
    pub manifest: Vec<u8>,
    /// The release key's signature over it.
    pub signature: Vec<u8>,
    /// The release key's certificate, in PEM, if the release carries it.
    pub certificate: Option<Vec<u8>>,
    /// A stamped release's stamp; a generic one has none.
    pub stamp: Option<Stamp>,
}

/// An extension, packed by `ouro extension pack` with the plugins it
/// declares, for an organization to add when it stamps
/// its image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Extension {
    /// The extension's name, which names the image.
    pub name: String,
    /// The extension, as it goes on an extensions partition.
    pub extension: Vec<u8>,
    /// Its manifest ([`crate::extension::Manifest`]), as text.
    pub manifest: Vec<u8>,
    /// The release key's signature over the manifest, ECDSA P-256 in DER,
    /// empty where it carries none.
    pub signature: Vec<u8>,
    /// The release key's certificate, PEM, which the project's release
    /// root issued, if it carries one.
    pub certificate: Option<Vec<u8>>,
    /// Each plugin it declares, if any, by name: its declaration, as its
    /// author wrote it, the same as the extension's `/plugins/<name>`.
    pub declarations: Vec<(String, Vec<u8>)>,
}

/// What stamping adds to a release: the stamp and db's signature
/// over it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamp {
    /// The stamp ([`crate::Stamp`]), as text.
    pub text: Vec<u8>,
    /// The db key's signature over it.
    pub signature: Vec<u8>,
}

impl Release {
    /// The release as an OCI image layout in a tar file.
    pub fn write(&self, sha256: impl Fn(&[u8]) -> [u8; 32]) -> Vec<u8> {
        let titles: Vec<String> = self
            .extensions
            .iter()
            .map(|(name, _)| format!("{name}{EXTENSION_SUFFIX}"))
            .collect();
        let mut layers: Vec<(&str, &[u8], &str)> = vec![(BOOT, &self.boot, BOOT_TITLE)];
        for ((_, bytes), title) in self.extensions.iter().zip(&titles) {
            layers.push((EXTENSION, bytes, title));
        }
        layers.push((MANIFEST, &self.manifest, MANIFEST_TITLE));
        let signature = signature_part(&self.signature, self.certificate.as_deref());
        layers.push((SIGNATURE, signature.as_bytes(), SIGNATURE_TITLE));
        if let Some(stamp) = &self.stamp {
            layers.push((STAMP, &stamp.text, STAMP_TITLE));
            layers.push((STAMP_SIGNATURE, &stamp.signature, STAMP_SIGNATURE_TITLE));
        }
        write(ARTIFACT, &self.name, &layers, sha256)
    }

    /// The release in `tar`, an OCI image layout as [`Release::write`]
    /// writes one, with every blob checked against its digest.
    pub fn read(tar: &[u8], sha256: impl Fn(&[u8]) -> [u8; 32]) -> Result<Self, String> {
        Self::parse(tar, sha256, true)
    }

    /// As [`Release::read`], with its boot image and extensions left out,
    /// empty and unread: for what needs only what is signed, the manifest,
    /// its signature and the stamp, without reading every byte of a
    /// release of hundreds of MiB.
    pub fn read_signed(tar: &[u8], sha256: impl Fn(&[u8]) -> [u8; 32]) -> Result<Self, String> {
        Self::parse(tar, sha256, false)
    }

    /// The release in `tar`, its boot image and extensions too if `whole`;
    /// each blob it reads checked against its digest.
    fn parse(tar: &[u8], sha256: impl Fn(&[u8]) -> [u8; 32], whole: bool) -> Result<Self, String> {
        let (name, layers) = read(tar, ARTIFACT, sha256, |media| {
            whole || !matches!(media, BOOT | EXTENSION)
        })?;
        // A stamped release ends with its stamp and db's signature.
        let (layers, stamp) = match &layers[..] {
            [rest @ .., stamp, signature] if signature.media == STAMP_SIGNATURE => (
                rest,
                Some(Stamp {
                    text: stamp.bytes(STAMP)?.to_vec(),
                    signature: signature.bytes(STAMP_SIGNATURE)?.to_vec(),
                }),
            ),
            layers => (layers, None),
        };
        let [boot, extensions @ .., manifest, signature] = layers else {
            return Err("the image doesn't have a release's layers".to_owned());
        };
        let (signature, certificate) = read_signature_part(signature.bytes(SIGNATURE)?)?;
        let extensions = extensions
            .iter()
            .map(|layer| {
                Ok((
                    layer.named(EXTENSION_SUFFIX)?,
                    layer.bytes(EXTENSION)?.to_vec(),
                ))
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Self {
            name,
            boot: boot.bytes(BOOT)?.to_vec(),
            extensions,
            manifest: manifest.bytes(MANIFEST)?.to_vec(),
            signature,
            certificate,
            stamp,
        })
    }
}

impl Extension {
    /// The packed extension as an OCI image layout in a tar file.
    pub fn write(&self, sha256: impl Fn(&[u8]) -> [u8; 32]) -> Vec<u8> {
        let extension = format!("{}{EXTENSION_SUFFIX}", self.name);
        let titles: Vec<String> = self
            .declarations
            .iter()
            .map(|(name, _)| format!("{name}{DECLARATION_SUFFIX}"))
            .collect();
        let mut layers: Vec<(&str, &[u8], &str)> = vec![
            (EXTENSION, &self.extension, &extension),
            (EXTENSION_MANIFEST, &self.manifest, EXTENSION_MANIFEST_TITLE),
        ];
        let signature = signature_part(&self.signature, self.certificate.as_deref());
        if !self.signature.is_empty() {
            layers.push((SIGNATURE, signature.as_bytes(), EXTENSION_SIGNATURE_TITLE));
        }
        for ((_, bytes), title) in self.declarations.iter().zip(&titles) {
            layers.push((DECLARATION, bytes, title));
        }
        write(EXTENSION_ARTIFACT, &self.name, &layers, sha256)
    }

    /// The packed extension in `tar`, an OCI image layout as
    /// [`Extension::write`] writes one, with every blob checked against its
    /// digest.
    pub fn read(tar: &[u8], sha256: impl Fn(&[u8]) -> [u8; 32]) -> Result<Self, String> {
        let (name, layers) = read(tar, EXTENSION_ARTIFACT, sha256, |_| true)?;
        let [extension, manifest, rest @ ..] = &layers[..] else {
            return Err("the image doesn't have a packed extension's layers".to_owned());
        };
        // Signed, its signature comes before its declarations.
        let ((signature, certificate), declarations) = match rest {
            [signature, declarations @ ..] if signature.media == SIGNATURE => (
                read_signature_part(signature.bytes(SIGNATURE)?)?,
                declarations,
            ),
            declarations => ((Vec::new(), None), declarations),
        };
        if extension.named(EXTENSION_SUFFIX)? != name {
            return Err(format!(
                "the image {name} holds an extension that isn't titled {name}{EXTENSION_SUFFIX}"
            ));
        }
        let declarations = declarations
            .iter()
            .map(|layer| {
                Ok((
                    layer.named(DECLARATION_SUFFIX)?,
                    layer.bytes(DECLARATION)?.to_vec(),
                ))
            })
            .collect::<Result<Vec<(String, Vec<u8>)>, String>>()?;
        for (at, (plugin, _)) in declarations.iter().enumerate() {
            if declarations[..at].iter().any(|(other, _)| other == plugin) {
                return Err(format!(
                    "the image {name} declares the plugin {plugin} twice"
                ));
            }
        }
        Ok(Self {
            name: plain(&name)
                .then_some(name.clone())
                .ok_or_else(|| format!("{name:?} can't be an extension's name"))?,
            extension: extension.bytes(EXTENSION)?.to_vec(),
            manifest: manifest.bytes(EXTENSION_MANIFEST)?.to_vec(),
            signature,
            certificate,
            declarations,
        })
    }
}

/// A signature part, as a release and an extension carry it: the release
/// key's `signature`, PEM, then its `certificate`, if any.
fn signature_part(signature: &[u8], certificate: Option<&[u8]>) -> String {
    let mut part = crate::pem("SIGNATURE", signature);
    if let Some(certificate) = certificate {
        part.push_str(&String::from_utf8_lossy(certificate));
    }
    part
}

/// The signature and certificate in a signature part, `bytes`.
fn read_signature_part(bytes: &[u8]) -> Result<(Vec<u8>, Option<Vec<u8>>), String> {
    let part = String::from_utf8_lossy(bytes).into_owned();
    // A release from before release roots carries its signature as DER
    // alone, with no certificate: read as it was written.
    let signature = match crate::pem_block(&part, "SIGNATURE") {
        Some(pem) => crate::der(pem).ok_or("the signature part holds no signature")?,
        None if bytes.first() == Some(&0x30) => bytes.to_vec(),
        None => return Err("the signature part holds no signature".to_owned()),
    };
    let certificate =
        crate::pem_block(&part, "CERTIFICATE").map(|pem| format!("{pem}\n").into_bytes());
    Ok((signature, certificate))
}

/// Whether `name` can name an extension or a plugin: a directory's name,
/// with no whitespace.
fn plain(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains(|c: char| c == '/' || c.is_whitespace())
}

/// `layers`, each its media type, bytes and title, in order, as the one
/// image of an OCI image layout in a tar file: of artifactType
/// `artifact`, its ref.name `name`.
fn write(
    artifact: &str,
    name: &str,
    layers: &[(&str, &[u8], &str)],
    sha256: impl Fn(&[u8]) -> [u8; 32],
) -> Vec<u8> {
    let digest = |bytes: &[u8]| hex(&sha256(bytes));
    let descriptor = |media: &str, bytes: &[u8], title: Option<&str>| {
        let mut members = vec![
            ("mediaType".to_owned(), Value::string(media)),
            (
                "digest".to_owned(),
                Value::String(format!("sha256:{}", digest(bytes))),
            ),
            ("size".to_owned(), Value::Number(bytes.len() as u64)),
        ];
        if let Some(title) = title {
            members.push((
                "annotations".to_owned(),
                Value::object([(TITLE, Value::string(title))]),
            ));
        }
        Value::Object(members)
    };

    let config = b"{}";
    let manifest = Value::object([
        ("schemaVersion", Value::Number(2)),
        ("mediaType", Value::string(IMAGE_MANIFEST)),
        ("artifactType", Value::string(artifact)),
        ("config", descriptor(EMPTY, config, None)),
        (
            "layers",
            Value::Array(
                layers
                    .iter()
                    .map(|(media, bytes, title)| descriptor(media, bytes, Some(title)))
                    .collect(),
            ),
        ),
    ])
    .encode();

    let mut entry = descriptor(IMAGE_MANIFEST, manifest.as_bytes(), None);
    if let Value::Object(members) = &mut entry {
        members.push(("artifactType".to_owned(), Value::string(artifact)));
        members.push((
            "annotations".to_owned(),
            Value::object([(REF_NAME, Value::string(name))]),
        ));
    }
    let index = Value::object([
        ("schemaVersion", Value::Number(2)),
        ("mediaType", Value::string(IMAGE_INDEX)),
        ("manifests", Value::Array(vec![entry])),
    ])
    .encode();

    // Every path, in order; a directory has no bytes. A blob held twice
    // is one file.
    let mut files: BTreeMap<String, Option<&[u8]>> = BTreeMap::new();
    files.insert("blobs/".to_owned(), None);
    files.insert(BLOBS.to_owned(), None);
    let blobs = layers
        .iter()
        .map(|(_, bytes, _)| *bytes)
        .chain([&config[..], manifest.as_bytes()]);
    for bytes in blobs {
        files.insert(format!("{BLOBS}{}", digest(bytes)), Some(bytes));
    }
    files.insert("index.json".to_owned(), Some(index.as_bytes()));
    files.insert("oci-layout".to_owned(), Some(LAYOUT.as_bytes()));

    let mut tar = Vec::new();
    for (path, bytes) in files {
        tar.extend(header(&path, bytes.map_or(0, <[u8]>::len), bytes.is_none()));
        if let Some(bytes) = bytes {
            tar.extend(bytes);
            tar.resize(tar.len().next_multiple_of(BLOCK), 0);
        }
    }
    // Two zero blocks end the archive.
    tar.resize(tar.len() + 2 * BLOCK, 0);
    tar
}

/// One layer of an image as [`read`] reads it.
struct Layer<'a> {
    media: String,
    title: Option<String>,
    /// Its blob, checked against its digest; empty if it wasn't wanted.
    blob: &'a [u8],
}

impl Layer<'_> {
    /// Its blob, if it's of the media type `media`.
    fn bytes(&self, media: &str) -> Result<&[u8], String> {
        if self.media != media {
            return Err(format!("expected a {media}, found {}", self.media));
        }
        Ok(self.blob)
    }

    /// The name its title gives with `suffix`, such as `cuda` for
    /// `cuda.extension`.
    fn named(&self, suffix: &str) -> Result<String, String> {
        self.title
            .as_deref()
            .and_then(|title| title.strip_suffix(suffix))
            .filter(|name| plain(name))
            .map(str::to_owned)
            .ok_or_else(|| format!("a {} isn't titled <name>{suffix}", self.media))
    }
}

/// The one image in `tar`, an OCI image layout, if its artifactType is
/// `artifact`: its ref.name and its layers, in order, the blob of each
/// whose media type `wanted` takes read and checked against its digest.
fn read<'a>(
    tar: &'a [u8],
    artifact: &str,
    sha256: impl Fn(&[u8]) -> [u8; 32],
    wanted: impl Fn(&str) -> bool,
) -> Result<(String, Vec<Layer<'a>>), String> {
    let files = entries(tar)?;
    for path in files.keys() {
        match path.as_str() {
            "oci-layout" | "index.json" => {}
            _ => {
                path.strip_prefix(BLOBS)
                    .filter(|name| {
                        name.len() == 64
                            && name.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
                    })
                    .ok_or_else(|| format!("the layout holds {path}, which it has no place for"))?;
            }
        }
    }
    let parse = |path: &str| -> Result<Value, String> {
        let bytes = files
            .get(path)
            .ok_or_else(|| format!("the layout has no {path}"))?;
        std::str::from_utf8(bytes)
            .ok()
            .and_then(json::parse)
            .ok_or_else(|| format!("{path} isn't JSON"))
    };
    let version = parse("oci-layout")?;
    if version.get("imageLayoutVersion").and_then(Value::as_str) != Some("1.0.0") {
        return Err("oci-layout isn't version 1.0.0".to_owned());
    }
    // A descriptor's media type, and its blob, checked.
    let media = |descriptor: &Value| -> Result<String, String> {
        descriptor
            .get("mediaType")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "a descriptor has no media type".to_owned())
    };
    let blob = |descriptor: &Value| -> Result<&'a [u8], String> {
        let media = media(descriptor)?;
        let digest = descriptor
            .get("digest")
            .and_then(Value::as_str)
            .and_then(|digest| digest.strip_prefix("sha256:"))
            .ok_or_else(|| format!("a {media} has no SHA-256 digest"))?;
        let path = format!("{BLOBS}{digest}");
        let bytes: &'a [u8] = files
            .get(&path)
            .ok_or_else(|| format!("the layout has no blob sha256:{digest}"))?;
        if descriptor.get("size").and_then(Value::as_u64) != Some(bytes.len() as u64) {
            return Err(format!(
                "the blob sha256:{digest} isn't the size its descriptor says"
            ));
        }
        if hex(&sha256(bytes)) != digest {
            return Err(format!("the blob {path} doesn't come to its digest"));
        }
        Ok(bytes)
    };
    // A blob of the media type expected.
    let typed = |descriptor: &Value, expected: &str| -> Result<&'a [u8], String> {
        let found = media(descriptor)?;
        if found != expected {
            return Err(format!("expected a {expected}, found {found}"));
        }
        blob(descriptor)
    };

    let index = parse("index.json")?;
    let [entry] = index
        .get("manifests")
        .and_then(Value::as_array)
        .unwrap_or_default()
    else {
        return Err("index.json doesn't name exactly one image".to_owned());
    };
    let name = entry
        .get("annotations")
        .and_then(|annotations| annotations.get(REF_NAME))
        .and_then(Value::as_str)
        .ok_or("index.json doesn't name the image")?
        .to_owned();
    let manifest = std::str::from_utf8(typed(entry, IMAGE_MANIFEST)?)
        .ok()
        .and_then(json::parse)
        .ok_or("the image manifest isn't JSON")?;
    if manifest.get("schemaVersion").and_then(Value::as_u64) != Some(2) {
        return Err("the image manifest isn't schema version 2".to_owned());
    }
    let found = manifest.get("artifactType").and_then(Value::as_str);
    if found != Some(artifact) {
        return Err(format!(
            "the image is a {}, not a {artifact}",
            found.unwrap_or("thing of no artifactType")
        ));
    }
    typed(
        manifest.get("config").ok_or("the image has no config")?,
        EMPTY,
    )?;
    let layers = manifest
        .get("layers")
        .and_then(Value::as_array)
        .unwrap_or_default()
        .iter()
        .map(|layer| {
            let media = media(layer)?;
            Ok(Layer {
                blob: if wanted(&media) { blob(layer)? } else { &[] },
                title: layer
                    .get("annotations")
                    .and_then(|annotations| annotations.get(TITLE))
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                media,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok((name, layers))
}

/// A tar block.
const BLOCK: usize = 512;

/// A ustar header for `path`, a directory or a file of `size` bytes.
fn header(path: &str, size: usize, directory: bool) -> [u8; BLOCK] {
    let mut block = [0u8; BLOCK];
    let mut put = |at: usize, field: &[u8]| block[at..at + field.len()].copy_from_slice(field);
    // Our paths are at most blobs/sha256/ and 64 digits, well inside the
    // name field's 100 bytes.
    put(0, path.as_bytes());
    put(
        100,
        format!("{:07o}\0", if directory { 0o755 } else { 0o644 }).as_bytes(),
    );
    put(108, b"0000000\0"); // uid
    put(116, b"0000000\0"); // gid
    put(124, format!("{size:011o}\0").as_bytes());
    put(136, b"00000000000\0"); // mtime
    put(148, b"        "); // the checksum counts its own field as spaces
    put(156, if directory { b"5" } else { b"0" });
    put(257, b"ustar\0");
    put(263, b"00");
    let sum: u32 = block.iter().map(|&b| b as u32).sum();
    block[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    block
}

/// The regular files in `tar`, a ustar archive, by path.
fn entries(tar: &[u8]) -> Result<BTreeMap<String, &[u8]>, String> {
    let text = |field: &[u8]| -> Result<String, String> {
        let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
        String::from_utf8(field[..end].to_vec()).map_err(|_| "a tar path isn't UTF-8".to_owned())
    };
    let octal = |field: &[u8]| -> Option<usize> {
        let digits = std::str::from_utf8(field)
            .ok()?
            .trim_matches(|c| c == '\0' || c == ' ');
        usize::from_str_radix(digits, 8).ok()
    };
    let mut files = BTreeMap::new();
    let mut at = 0;
    loop {
        let block = tar
            .get(at..at + BLOCK)
            .ok_or("the tar ends without its end blocks")?;
        if block.iter().all(|&b| b == 0) {
            return Ok(files);
        }
        if &block[257..262] != b"ustar" {
            return Err("the tar isn't ustar".to_owned());
        }
        let sum: usize = block
            .iter()
            .enumerate()
            .map(|(n, &b)| if (148..156).contains(&n) { b' ' } else { b } as usize)
            .sum();
        if octal(&block[148..156]) != Some(sum) {
            return Err("a tar header's checksum is wrong".to_owned());
        }
        let (name, prefix) = (text(&block[..100])?, text(&block[345..500])?);
        let path = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let size = octal(&block[124..136]).ok_or_else(|| format!("{path} has no size"))?;
        let data = at + BLOCK;
        let path = path.strip_prefix("./").unwrap_or(&path);
        let path = path.strip_suffix('/').unwrap_or(path);
        if path.split('/').any(|part| matches!(part, "" | "." | "..")) {
            return Err(format!("the tar holds {path}, outside the layout"));
        }
        match block[156] {
            b'0' | b'\0' => {
                let bytes = tar
                    .get(data..data + size)
                    .ok_or_else(|| format!("{path} ends early"))?;
                if files.insert(path.to_owned(), bytes).is_some() {
                    return Err(format!("the tar holds {path} twice"));
                }
            }
            b'5' => {}
            _ => {
                return Err(format!(
                    "the tar holds {path}, which isn't a file or a directory"
                ));
            }
        }
        at = data + size.next_multiple_of(BLOCK);
    }
}
