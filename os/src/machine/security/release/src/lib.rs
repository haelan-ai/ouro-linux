// SPDX-License-Identifier: MPL-2.0

//! Releases, as the Key ceremony lays them out: the project's release key
//! signs a manifest naming each generic image of a release by its release
//! hash, and an organization's images are those images stamped with its
//! trust anchors and signed with its db key.
//!
//! An image's release hash is the same before stamping and signing and
//! after, so a node can check that the image it's handed is one a manifest
//! names: SHA-256 over the PE image as Authenticode covers it (its headers
//! less the checksum and the certificate table's entry, then its sections
//! in file order), with the trust anchors' file and the stamp place
//! zeroed, and nothing past the last section, where signing puts the
//! signature and its padding.
//!
//! This library hashes nothing itself: the caller passes SHA-256, the
//! kernel's on the node, so the node carries no crypto of its own.
//!
//! A manifest is one YAML document: what it is (`format`), the release,
//! each image by its release hash, each extension the release carries by
//! its dm-verity root hash, the one the boot image pins, and each program
//! by its SHA-256.
//!
//! ```text
//! format: release manifest v1
//! release: <name>
//! image:
//!   - name: <name>
//!     sha256: <hex>
//! extension:
//!   - name: <name>
//!     sha256: <hex>
//! file:
//!   - path: <path>
//!     sha256: <hex>
//! ```
//!
//! A release travels as one OCI image: see [`layout`]. So does an
//! extension an organization adds, packed with its own manifest: see
//! [`extension`].

pub mod extension;
mod json;
pub mod layout;
pub mod secureboot;
#[cfg(test)]
mod tests;

/// What a manifest says it is, its `format`.
const MANIFEST: &str = "release manifest v1";

/// A release: its name, each of its generic images, and each extension it
/// carries.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Manifest {
    pub release: String,
    pub images: Vec<Image>,
    pub extensions: Vec<Extension>,
    /// Each program its images and extensions hold, by its path as the node
    /// sees it, which is what IMA measures: so a verifier can check every
    /// file a node ran is one the release named.
    pub files: Vec<File>,
}

/// One program of a release: its absolute path on the node (an
/// extension's under `/extensions/<name>/`) and its SHA-256.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct File {
    pub path: String,
    pub hash: [u8; 32],
}

impl File {
    /// A file at `path`, an absolute path, with the SHA-256 `hash` in hex.
    pub fn new(path: &str, hash: &str) -> Option<Self> {
        path.starts_with('/').then_some(())?;
        Some(Self {
            path: path.to_owned(),
            hash: unhex(hash)?,
        })
    }

    fn value(&self) -> yaml::Value {
        map(vec![
            ("path", text(&self.path)),
            ("sha256", text(&hex(&self.hash))),
        ])
    }
}

/// A text value.
fn text(value: &str) -> yaml::Value {
    yaml::Value::Scalar(value.to_owned())
}

/// A map of `fields`, in order.
fn map(fields: Vec<(&str, yaml::Value)>) -> yaml::Value {
    yaml::Value::Map(
        fields
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
    )
}

/// A signed document's text: `format` first, then `fields` that say
/// something (an empty list is left out), through YAML's own writer.
fn signed_text(format: &str, fields: Vec<(&str, yaml::Value)>) -> String {
    let mut all = vec![("format", text(format))];
    all.extend(
        fields
            .into_iter()
            .filter(|(_, value)| !matches!(value, yaml::Value::List(items) if items.is_empty())),
    );
    yaml::render(&map(all))
}

/// `text` as a signed document of `format`, its fields, or why not: one
/// YAML map, `format` first and exactly that, and no restriction in its
/// `critical` map this reader doesn't understand (none, so far), as X.509
/// refuses a critical extension it doesn't know. Any other key is passed
/// over by its reader, so a later release can say more.
fn signed_fields(text: &str, format: &str) -> Result<Vec<(String, yaml::Value)>, String> {
    let mut documents = yaml::parse(text).map_err(|why| format!("it is not YAML: {why}"))?;
    let fields = match documents.pop() {
        Some((_, yaml::Value::Map(fields))) if documents.is_empty() => fields,
        _ => return Err("it is not YAML: it is one map".to_owned()),
    };
    match fields.first() {
        Some((key, yaml::Value::Scalar(said))) if key == "format" && said == format => {}
        _ => return Err(format!("it isn't a {format}")),
    }
    if let Some((_, critical)) = fields.iter().find(|(key, _)| key == "critical") {
        let yaml::Value::Map(restrictions) = critical else {
            return Err("critical isn't a map".to_owned());
        };
        if let Some((name, _)) = restrictions.first() {
            return Err(format!(
                "it has a critical {name}, which this node doesn't understand"
            ));
        }
    }
    Ok(fields)
}

/// The value `fields` gives `name`, if it gives one.
fn given<'a>(fields: &'a [(String, yaml::Value)], name: &str) -> Option<&'a yaml::Value> {
    fields
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}

/// A map's `name` and its `sha256`, or why not.
fn named(value: &yaml::Value, what: &str) -> Result<(String, [u8; 32]), String> {
    let name = value
        .get("name")
        .and_then(yaml::Value::as_str)
        .unwrap_or_default();
    let hash = value
        .get("sha256")
        .and_then(yaml::Value::as_str)
        .and_then(unhex);
    match (name.is_empty(), hash) {
        (false, Some(hash)) => Ok((name.to_owned(), hash)),
        _ => Err(format!("an {what} is its name and its sha256")),
    }
}

/// A list of maps, each read by `read`, or none given; anything else
/// refused, naming `what`.
fn each<T>(
    value: Option<&yaml::Value>,
    what: &str,
    read: impl Fn(&yaml::Value) -> Result<T, String>,
) -> Result<Vec<T>, String> {
    match value {
        None => Ok(Vec::new()),
        Some(yaml::Value::List(items)) => items.iter().map(read).collect(),
        Some(_) => Err(format!("{what} isn't a list")),
    }
}

/// A file's map, `path` and `sha256`, or why not.
fn file_of(value: &yaml::Value) -> Result<File, String> {
    let field = |name: &str| {
        value
            .get(name)
            .and_then(yaml::Value::as_str)
            .unwrap_or_default()
    };
    File::new(field("path"), field("sha256")).ok_or_else(|| {
        format!(
            "a file is an absolute path and its sha256: {:?}",
            field("path")
        )
    })
}

/// One image of a release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub name: String,
    /// Its release hash.
    pub hash: [u8; 32],
}

/// One extension of a release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Extension {
    pub name: String,
    /// Its dm-verity root hash, as the boot image pins it.
    pub hash: [u8; 32],
}

impl Manifest {
    pub fn encode(&self) -> String {
        let named = |name: &str, hash: &[u8; 32]| {
            map(vec![("name", text(name)), ("sha256", text(&hex(hash)))])
        };
        let mut files = self.files.clone();
        files.sort();
        signed_text(
            MANIFEST,
            vec![
                ("release", text(&self.release)),
                (
                    "image",
                    yaml::Value::List(
                        self.images
                            .iter()
                            .map(|i| named(&i.name, &i.hash))
                            .collect(),
                    ),
                ),
                (
                    "extension",
                    yaml::Value::List(
                        self.extensions
                            .iter()
                            .map(|e| named(&e.name, &e.hash))
                            .collect(),
                    ),
                ),
                (
                    "file",
                    yaml::Value::List(files.iter().map(File::value).collect()),
                ),
            ],
        )
    }

    /// The file the release names at `path`, if any.
    pub fn file(&self, path: &str) -> Option<&File> {
        self.files.iter().find(|file| file.path == path)
    }

    /// `text` as a manifest, if [`Manifest::read`] takes it.
    pub fn decode(text: &str) -> Option<Self> {
        Self::read(text).ok()
    }

    /// `text` as a manifest, or why not: its `format` first, its
    /// `release`, and its `image`, `extension` and `file` lists, each item
    /// whole. A key this node doesn't know is passed over, so a later
    /// release can say more and still install on a node from before; a
    /// restriction in its `critical` map it doesn't understand is refused,
    /// by name.
    pub fn read(text: &str) -> Result<Self, String> {
        let malformed = |why: String| format!("the manifest is malformed: {why}");
        let fields = signed_fields(text, MANIFEST).map_err(malformed)?;
        let release = given(&fields, "release")
            .and_then(yaml::Value::as_str)
            .filter(|release| !release.is_empty())
            .ok_or_else(|| malformed("it names no release".to_owned()))?
            .to_owned();
        let images = each(given(&fields, "image"), "image", |value| {
            named(value, "image").map(|(name, hash)| Image { name, hash })
        })
        .map_err(malformed)?;
        let extensions = each(given(&fields, "extension"), "extension", |value| {
            named(value, "extension").map(|(name, hash)| Extension { name, hash })
        })
        .map_err(malformed)?;
        let files = each(given(&fields, "file"), "file", file_of).map_err(malformed)?;
        Ok(Self {
            release,
            images,
            extensions,
            files,
        })
    }

    /// The extension of the release called `name`.
    pub fn extension(&self, name: &str) -> Option<&Extension> {
        self.extensions
            .iter()
            .find(|extension| extension.name == name)
    }

    /// Whether the release has an image with this release hash.
    pub fn names(&self, hash: &[u8; 32]) -> bool {
        self.images.iter().any(|image| &image.hash == hash)
    }
}

/// What an organization's stamping says it made: the release and image it
/// stamped, by name and release hash, and the stamped, signed image's
/// Authenticode SHA-256, which the firmware measures and a node attests.
/// Signed with the organization's db key, the key that signed the image,
/// so it says no more than the image's own signature does; it lets a
/// verifier that sees only an attested hash find the release behind it.
///
/// ```text
/// format: stamp v1
/// release: <name>
/// image:
///   name: <name>
///   sha256: <release hash>
/// authenticode:
///   sha256: <hex>
/// extension:
///   - name: <name>
///     sha256: <root hash>
/// file:
///   - path: <path>
///     sha256: <hex>
/// ```
///
/// The `extension` and `file` lists are for the extensions the
/// organization added: each one the stamp pinned in its stamp place
/// ([`stamp_place`]), which the release manifest doesn't name, and each
/// file in them, as the manifest names the release's own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stamp {
    pub release: String,
    pub image: Image,
    pub authenticode: [u8; 32],
    pub extensions: Vec<Extension>,
    pub files: Vec<File>,
}

impl Stamp {
    /// What a stamp says it is, its `format`.
    const FORMAT: &str = "stamp v1";

    pub fn encode(&self) -> String {
        let mut files = self.files.clone();
        files.sort();
        signed_text(
            Self::FORMAT,
            vec![
                ("release", text(&self.release)),
                (
                    "image",
                    map(vec![
                        ("name", text(&self.image.name)),
                        ("sha256", text(&hex(&self.image.hash))),
                    ]),
                ),
                (
                    "authenticode",
                    map(vec![("sha256", text(&hex(&self.authenticode)))]),
                ),
                (
                    "extension",
                    yaml::Value::List(
                        self.extensions
                            .iter()
                            .map(|e| {
                                map(vec![
                                    ("name", text(&e.name)),
                                    ("sha256", text(&hex(&e.hash))),
                                ])
                            })
                            .collect(),
                    ),
                ),
                (
                    "file",
                    yaml::Value::List(files.iter().map(File::value).collect()),
                ),
            ],
        )
    }

    /// `text` as a stamp, if it is one.
    pub fn decode(text: &str) -> Option<Self> {
        Self::read(text).ok()
    }

    /// `text` as a stamp, or why not; a key it doesn't know is passed over,
    /// and a restriction in its `critical` map it doesn't understand is
    /// refused, as a manifest's is.
    pub fn read(text: &str) -> Result<Self, String> {
        let fields = signed_fields(text, Self::FORMAT)?;
        let release = given(&fields, "release")
            .and_then(yaml::Value::as_str)
            .filter(|release| !release.is_empty())
            .ok_or("it names no release")?
            .to_owned();
        let (name, hash) = named(given(&fields, "image").ok_or("it names no image")?, "image")?;
        if hash == [0; 32] {
            return Err("its image's release hash is zeros".to_owned());
        }
        let authenticode = given(&fields, "authenticode")
            .and_then(|value| value.get("sha256"))
            .and_then(yaml::Value::as_str)
            .and_then(unhex)
            .ok_or("its authenticode is no sha256")?;
        let extensions = each(given(&fields, "extension"), "extension", |value| {
            named(value, "extension").map(|(name, hash)| Extension { name, hash })
        })?;
        let files = each(given(&fields, "file"), "file", file_of)?;
        Ok(Self {
            release,
            image: Image { name, hash },
            authenticode,
            extensions,
            files,
        })
    }

    /// The extension the organization accepted called `name`.
    pub fn extension(&self, name: &str) -> Option<&Extension> {
        self.extensions
            .iter()
            .find(|extension| extension.name == name)
    }
}

/// The stamp place's marker: an entry in an image's initramfs, saying
/// how many bytes after it are the stamp's to write (`size=<bytes>`).
pub const STAMP_PLACE: &str = "etc/node/stamp";

/// How many bytes an image keeps for the stamp, after the marker.
pub const STAMP_PLACE_SIZE: usize = 64 << 10;

/// The stamp place as every image is built with it, put after the end of
/// its initramfs archive: an archive of the marker alone, which counts the
/// bytes after it, those being an archive's end and zeros. The kernel
/// unpacks archives one after the other and passes zeros between them, so
/// a stamp writes its own archive there, each extension it adds with its
/// pin and the plugins it declares, and the image keeps its size and its
/// release hash, which leaves the place out (see [`hash`]).
pub fn stamp_place_built() -> Vec<u8> {
    let marker = format!("size={STAMP_PLACE_SIZE}\n");
    let mut bytes = newc(STAMP_PLACE, 0o100444, marker.as_bytes());
    let place = bytes.len();
    bytes.extend(archive(&[]));
    bytes.resize(place + STAMP_PLACE_SIZE, 0);
    bytes
}

/// Where `image`'s stamp place is: the bytes its marker counts, right
/// after the marker. `None` unless the image has exactly one marker and
/// holds all of them.
pub fn stamp_place(image: &[u8]) -> Option<std::ops::Range<usize>> {
    let marker = file(image, STAMP_PLACE)?;
    let size: usize = std::str::from_utf8(&image[marker.clone()])
        .ok()?
        .strip_prefix("size=")?
        .strip_suffix('\n')?
        .parse()
        .ok()?;
    let start = marker.start + marker.len().next_multiple_of(4);
    (start + size <= image.len()).then_some(start..start + size)
}

/// Whether `place`, a stamp place's bytes, is as the image was built: no
/// stamp has written it.
pub fn unstamped(place: &[u8]) -> bool {
    let end = archive(&[]);
    place.starts_with(&end) && place[end.len()..].iter().all(|&byte| byte == 0)
}

/// `entries`, each a name (no leading slash), a mode and data, as a
/// `newc` archive with its end, as the kernel unpacks an initramfs: owned
/// by root, with no time.
pub fn archive(entries: &[(&str, u32, &[u8])]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for (name, mode, data) in entries {
        bytes.extend(newc(name, *mode, data));
    }
    bytes.extend(newc("TRAILER!!!", 0, &[]));
    bytes
}

/// One `newc` entry, its header and name, then its data, each padded to
/// four bytes.
fn newc(name: &str, mode: u32, data: &[u8]) -> Vec<u8> {
    let directory = mode & 0o170000 == 0o040000;
    // ino, mode, uid, gid, nlink, mtime, filesize, devmajor, devminor,
    // rdevmajor, rdevminor, namesize, check
    let fields = [
        0,
        mode as usize,
        0,
        0,
        if directory { 2 } else { 1 },
        0,
        data.len(),
        0,
        0,
        0,
        0,
        name.len() + 1,
        0,
    ];
    let mut bytes = b"070701".to_vec();
    for field in fields {
        bytes.extend(format!("{field:08x}").bytes());
    }
    bytes.extend(name.bytes());
    bytes.push(0);
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    bytes.extend(data);
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    bytes
}

/// Where the trust anchors' file (`pki::ANCHORS`) is in `image`: its data,
/// found by its entry in the uncompressed initramfs the kernel holds, a
/// `newc` cpio archive. `None` unless there's exactly one.
pub fn anchors(image: &[u8]) -> Option<std::ops::Range<usize>> {
    file(image, "etc/node/anchors")
}

/// Where the file `name` (such as `etc/board`, no leading slash) is in
/// `image`'s initramfs: its data, found by its archive entry. `None`
/// unless there's exactly one.
pub fn file(image: &[u8], name: &str) -> Option<std::ops::Range<usize>> {
    let mut found = entries(image, name)
        .into_iter()
        .filter(|(entry, _)| entry == name);
    let (_, data) = found.next()?;
    found.next().is_none().then_some(data)
}

/// Every file in `image`'s initramfs whose name starts with `prefix`, such
/// as `etc/extensions/`: its name and where its data is, in the order the
/// archive holds them. A name held twice is left out, as `file` refuses
/// it.
pub fn files(image: &[u8], prefix: &str) -> Vec<(String, std::ops::Range<usize>)> {
    let all = entries(image, prefix);
    all.iter()
        .filter(|(name, _)| all.iter().filter(|(other, _)| other == name).count() == 1)
        .cloned()
        .collect()
}

/// An extension an image pins, as its initramfs holds the pin at
/// `etc/extensions/<name>`, YAML: `hash` its dm-verity root hash, `size`
/// its EROFS image's length, and `offset`, where on its extensions
/// partition it starts, when it isn't the first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pin {
    pub name: String,
    pub hash: [u8; 32],
    pub size: u64,
    /// Where on its extensions partition it starts, in bytes: a whole
    /// number of [`EXTENSION_ALIGNMENT`], 0 for the first.
    pub offset: u64,
}

/// What each extension on an extensions partition starts on, so the
/// extensions of a half can each be written and opened alone.
pub const EXTENSION_ALIGNMENT: u64 = 1 << 20;

/// dm-verity's block, for data and hashes alike, as extensions are built.
const VERITY_BLOCK: u64 = 4096;

/// How many hashes a block of the tree holds: SHA-256, 32 bytes each.
const HASHES_PER_BLOCK: u64 = VERITY_BLOCK / 32;

impl Pin {
    /// How many bytes it takes on its partition, from its offset: its
    /// image, padded to a block, then its tree as `veritysetup format`
    /// writes it, a superblock and each level of hashes, a level for every
    /// 128 blocks below it, up to a level of one block.
    pub fn length(&self) -> u64 {
        let blocks = self.size.div_ceil(VERITY_BLOCK);
        let mut level = blocks;
        let mut tree = 0;
        loop {
            level = level.div_ceil(HASHES_PER_BLOCK);
            tree += level;
            if level <= 1 {
                break;
            }
        }
        (blocks + 1 + tree) * VERITY_BLOCK
    }
}

/// Every extension `image` pins, or why one of its pins isn't one.
pub fn pins(image: &[u8]) -> Result<Vec<Pin>, String> {
    const PINS: &str = "etc/extensions/";
    files(image, PINS)
        .into_iter()
        .map(|(entry, data)| {
            let name = &entry[PINS.len()..];
            let pin = || -> Option<Pin> {
                let text = std::str::from_utf8(&image[data]).ok()?;
                let (mut hash, mut size, mut offset) = (None, None, None);
                // One YAML map of texts: hash, size and offset, each once.
                let mut documents = yaml::parse(text).ok()?;
                let Some((_, yaml::Value::Map(fields))) = documents.pop() else {
                    return None;
                };
                for (key, value) in &fields {
                    let value = value.as_str()?;
                    match key.as_str() {
                        "hash" if hash.is_none() => hash = Some(unhex(value)?),
                        "size" if size.is_none() => size = Some(value.parse().ok()?),
                        "offset" if offset.is_none() => {
                            offset = Some(value.parse::<u64>().ok()?);
                        }
                        _ => return None,
                    }
                }
                let offset = offset.unwrap_or(0);
                if !offset.is_multiple_of(EXTENSION_ALIGNMENT) {
                    return None;
                }
                Some(Pin {
                    name: name.to_owned(),
                    hash: hash?,
                    size: size?,
                    offset,
                })
            };
            pin().ok_or_else(|| format!("the image's pin for the extension {name} isn't one"))
        })
        .collect::<Result<Vec<_>, _>>()
        .and_then(|pins| {
            // Each where no other is, on the half that holds them all.
            let mut placed: Vec<&Pin> = pins.iter().collect();
            placed.sort_by_key(|pin| pin.offset);
            for pair in placed.windows(2) {
                if pair[0].offset + pair[0].length() > pair[1].offset {
                    return Err(format!(
                        "the image pins the extensions {} and {} where they overlap",
                        pair[0].name, pair[1].name
                    ));
                }
            }
            Ok(pins)
        })
}

/// The archive entries in `image` whose names start with `prefix`: each
/// found by its name's bytes, with a `newc` header just before them that
/// counts that name, so a name a program merely holds is no entry.
/// Preserves repeated paths so a consumer checking a complete inventory
/// can refuse them. [files] omits ambiguous names.
pub fn entries(image: &[u8], prefix: &str) -> Vec<(String, std::ops::Range<usize>)> {
    const HEADER: usize = 110;
    let field = |header: &[u8], n: usize| -> Option<usize> {
        let text = std::str::from_utf8(header.get(6 + n * 8..14 + n * 8)?).ok()?;
        usize::from_str_radix(text, 16).ok()
    };
    let prefix = prefix.as_bytes();
    let mut found = Vec::new();
    if prefix.is_empty() {
        return found;
    }
    for at in image
        .windows(prefix.len())
        .enumerate()
        .filter(|(_, window)| *window == prefix)
        .map(|(at, _)| at)
    {
        let Some(start) = at.checked_sub(HEADER) else {
            continue;
        };
        let header = &image[start..at];
        if !header.starts_with(b"070701") {
            continue;
        }
        // The name's length counts its closing NUL.
        let (Some(length), Some(size)) = (field(header, 11), field(header, 6)) else {
            continue;
        };
        let Some(name) = image
            .get(at..at + length)
            .and_then(|name| name.strip_suffix(b"\0"))
            .and_then(|name| std::str::from_utf8(name).ok())
        else {
            continue;
        };
        if name.contains('\0') {
            continue;
        }
        // newc pads the header and name together to four bytes, counted
        // from the header, which starts four-aligned.
        let data = start + (HEADER + length).next_multiple_of(4);
        if image.len() < data + size {
            continue;
        }
        found.push((name.to_owned(), data..data + size));
    }
    found
}

/// The release hash of `image`, a PE file, with `sha256` to hash with.
pub fn hash(image: &[u8], sha256: impl FnOnce(&[u8]) -> [u8; 32]) -> Option<[u8; 32]> {
    covered(image, true, sha256)
}

/// The Authenticode SHA-256 of `image`, a PE file, with `sha256` to hash
/// with: what its signature covers, and what UEFI firmware measures into
/// the TPM before starting it. As the release hash, but with the anchors as
/// they are, and anything after the sections but before the certificates.
pub fn authenticode(image: &[u8], sha256: impl FnOnce(&[u8]) -> [u8; 32]) -> Option<[u8; 32]> {
    covered(image, false, sha256)
}

fn covered(
    image: &[u8],
    release: bool,
    sha256: impl FnOnce(&[u8]) -> [u8; 32],
) -> Option<[u8; 32]> {
    let u16_at = |at: usize| {
        image
            .get(at..at + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
    };
    let u32_at = |at: usize| {
        image
            .get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    let header = u32_at(0x3c)?;
    let sections = u16_at(header + 6)? as usize;
    let optional = header + 24;
    let optional_size = u16_at(header + 20)? as usize;
    // PE32+: the checksum at 64, the headers' size at 60, the certificate
    // table's entry, data directory 4, at 144.
    let checksum = optional + 64;
    let certificates = optional + 144;
    let headers = u32_at(optional + 60)?;

    let certificates_size = u32_at(certificates + 4)?;
    let mut image = image.to_vec();
    if release && let Some(anchors) = anchors(&image) {
        image[anchors].fill(0);
    }
    if release && let Some(place) = stamp_place(&image) {
        image[place].fill(0);
    }
    let mut hashed = Vec::with_capacity(image.len());
    hashed.extend_from_slice(image.get(..checksum)?);
    hashed.extend_from_slice(image.get(checksum + 4..certificates)?);
    hashed.extend_from_slice(image.get(certificates + 8..headers)?);
    let table = optional + optional_size;
    let mut raw: Vec<(usize, usize)> = (0..sections)
        .filter_map(|n| {
            let section = table + n * 40;
            Some((u32_at(section + 20)?, u32_at(section + 16)?))
        })
        .filter(|&(_, size)| size > 0)
        .collect();
    raw.sort_unstable();
    let mut end = headers;
    for (at, size) in raw {
        hashed.extend_from_slice(image.get(at..at + size)?);
        end = end.max(at + size);
    }
    // Authenticode: anything after the sections, but before the
    // certificates.
    if !release {
        let trailing = image.len().checked_sub(certificates_size)?;
        if trailing > end {
            hashed.extend_from_slice(&image[end..trailing]);
        }
    }
    Some(sha256(&hashed))
}

/// The DER bytes of the first PEM block in `pem`.
pub fn der(pem: &str) -> Option<Vec<u8>> {
    let body: String = pem
        .lines()
        .skip_while(|line| !line.starts_with("-----BEGIN "))
        .skip(1)
        .take_while(|line| !line.starts_with("-----END "))
        .collect();
    unbase64(&body)
}

/// The PEM block labeled `label` in `text`, whole, if it holds one.
pub fn pem_block<'a>(text: &'a str, label: &str) -> Option<&'a str> {
    let begin = format!("-----BEGIN {label}-----");
    let end = format!("-----END {label}-----");
    let start = text.find(&begin)?;
    let stop = text[start..].find(&end)? + start + end.len();
    Some(&text[start..stop])
}

/// `der` as a PEM block labeled `label`, 64 characters a line.
pub fn pem(label: &str, der: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut text = String::new();
    for chunk in der.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        for i in 0..4 {
            text.push(if i <= chunk.len() {
                ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    let mut out = format!("-----BEGIN {label}-----\n");
    for line in text.as_bytes().chunks(64) {
        out.push_str(&String::from_utf8_lossy(line));
        out.push('\n');
    }
    out.push_str(&format!("-----END {label}-----\n"));
    out
}

/// Base64's bytes, padding ignored.
pub fn unbase64(body: &str) -> Option<Vec<u8>> {
    let value = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let mut out = Vec::new();
    let (mut bits, mut count) = (0u32, 0);
    for c in body.bytes().filter(|&c| c != b'=') {
        bits = bits << 6 | value(c)?;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    (!out.is_empty()).then_some(out)
}

/// The parts of an X.509 certificate, in DER, that checking it and naming
/// it take: each as its whole DER element unless said otherwise.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Certificate<'a> {
    /// What its issuer signed: the tbsCertificate.
    pub signed: &'a [u8],
    pub serial: &'a [u8],
    pub issuer: &'a [u8],
    pub subject: &'a [u8],
    /// The subjectPublicKey's bits: for an ECDSA key the point,
    /// uncompressed; for RSA, the RSAPublicKey.
    pub key: &'a [u8],
    /// The issuer's signature's bits.
    pub signature: &'a [u8],
}

/// A DER element: its tag, its value, the whole element, and what follows
/// it.
type Element<'a> = (u8, &'a [u8], &'a [u8], &'a [u8]);

/// The DER element at the start of `der`.
fn element(der: &[u8]) -> Option<Element<'_>> {
    let tag = *der.first()?;
    let first = *der.get(1)? as usize;
    let (length, at) = if first < 0x80 {
        (first, 2)
    } else {
        let bytes = first & 0x7f;
        let length = der
            .get(2..2 + bytes)?
            .iter()
            .fold(0usize, |length, byte| length << 8 | *byte as usize);
        (length, 2 + bytes)
    };
    let value = der.get(at..at + length)?;
    Some((tag, value, &der[..at + length], &der[at + length..]))
}

/// The serial number of `der`, an X.509 certificate, as lowercase hex: its
/// value's bytes, as revocations name it.
pub fn serial(der: &[u8]) -> Option<String> {
    let (_, value, _, _) = element(certificate(der)?.serial)?;
    Some(value.iter().map(|b| format!("{b:02x}")).collect())
}

/// `der`, an X.509 certificate, in parts.
pub fn certificate(der: &[u8]) -> Option<Certificate<'_>> {
    let (_, certificate, _, _) = element(der)?;
    let (_, tbs, signed, rest) = element(certificate)?;
    let (_, _, _, rest) = element(rest)?; // signatureAlgorithm
    let (tag, signature, _, _) = element(rest)?;
    if tag != 0x03 {
        return None;
    }
    // tbsCertificate: [0] version, serial, signature, issuer, validity,
    // subject, then subjectPublicKeyInfo.
    let mut fields = tbs;
    let (tag, _, _, rest) = element(fields)?;
    if tag == 0xa0 {
        fields = rest;
    }
    let (_, _, serial, rest) = element(fields)?;
    let (_, _, _, rest) = element(rest)?;
    let (_, _, issuer, rest) = element(rest)?;
    let (_, _, _, rest) = element(rest)?; // validity
    let (_, _, subject, rest) = element(rest)?;
    let (_, info, _, _) = element(rest)?;
    let (_, _, _, key) = element(info)?;
    let (tag, bits, _, _) = element(key)?;
    (tag == 0x03).then_some(())?;
    Some(Certificate {
        signed,
        serial,
        issuer,
        subject,
        key: bits.get(1..)?,
        signature: signature.get(1..)?,
    })
}

/// The public key in `certificate`, an X.509 certificate in DER: its
/// subjectPublicKey's bits, which for an ECDSA key are the point,
/// uncompressed.
pub fn public_key(certificate: &[u8]) -> Option<Vec<u8>> {
    self::certificate(certificate).map(|parts| parts.key.to_vec())
}

/// What a node shows of the release it booted, so a peer can vouch for
/// it: the stamp the organization put beside its image and db's signature
/// over it, and the release's manifest, the release key's signature over it
/// and, where the release carries one, that key's certificate, in PEM.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Shown {
    pub stamp: Vec<u8>,
    pub stamp_signature: Vec<u8>,
    pub manifest: Vec<u8>,
    pub signature: Vec<u8>,
    pub certificate: Option<String>,
}

impl Shown {
    /// Where a slot keeps the release its image is of, on the boot
    /// partition: `\\EFI\\NODE\\<slot>.STM`, an 8.3 name, as the FAT the
    /// installer writes holds only those.
    pub fn file(slot: &str) -> String {
        format!("EFI/NODE/{slot}.STM")
    }

    /// Its fields, each value in hex, in order: as [`Shown::encode`]
    /// writes them, and as its node publishes them.
    pub fn fields(&self) -> Vec<(&'static str, String)> {
        let mut fields = vec![
            ("stamp", hex(&self.stamp)),
            ("stamp-signature", hex(&self.stamp_signature)),
            ("manifest", hex(&self.manifest)),
            ("signature", hex(&self.signature)),
        ];
        if let Some(certificate) = &self.certificate {
            fields.push(("certificate", hex(certificate.as_bytes())));
        }
        fields
    }

    /// As a slot keeps it beside its image (`<slot>.STM`), and as
    /// attestation carries it: one YAML document of its fields.
    pub fn encode(&self) -> String {
        yaml::render(&yaml::Value::Map(
            self.fields()
                .into_iter()
                .map(|(name, value)| (name.to_owned(), yaml::Value::Scalar(value)))
                .collect(),
        ))
    }

    /// What [`Shown::encode`] wrote, or why it isn't that. A key it
    /// doesn't know is passed over: a peer's or another slot's file may
    /// come from another release.
    pub fn decode(text: &str) -> Result<Self, String> {
        let mut documents = yaml::parse(text).map_err(|why| format!("it is not YAML: {why}"))?;
        let value = match documents.pop() {
            Some((_, value @ yaml::Value::Map(_))) if documents.is_empty() => value,
            _ => return Err("it is not YAML: it is one map".to_owned()),
        };
        let field = |name: &str| value.get(name)?.as_str().and_then(bytes);
        let needed = |name: &str| field(name).ok_or_else(|| format!("its {name} isn't hex"));
        Ok(Self {
            stamp: needed("stamp")?,
            stamp_signature: needed("stamp-signature")?,
            manifest: needed("manifest")?,
            signature: needed("signature")?,
            certificate: field("certificate").and_then(|pem| String::from_utf8(pem).ok()),
        })
    }
}

/// What a slot has staged, as the boot plugin keeps it beside the slot's
/// image, `EFI/NODE/<slot>.release`. A project image can be stamped
/// more than once. A stamp can arrive more than once. The measurement
/// distinguishes stamps and the transfer distinguishes deliveries.
/// One YAML document. A key it doesn't know is passed over, since a
/// release that falls back reads what a newer one wrote.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Marker {
    pub release: String,
    pub image: String,
    pub measurement: String,
    pub transfer: String,
    /// Set before BootNext. Even a retry of this exact delivery gets
    /// its own identity so a prior commit cannot answer a new request.
    pub trial: Option<String>,
}

impl Marker {
    /// As the slot keeps it, written through YAML's own writer.
    pub fn encode(&self) -> String {
        let mut fields = vec![
            (
                "release".to_owned(),
                yaml::Value::Scalar(self.release.clone()),
            ),
            ("image".to_owned(), yaml::Value::Scalar(self.image.clone())),
            (
                "measurement".to_owned(),
                yaml::Value::Scalar(self.measurement.clone()),
            ),
            (
                "transfer".to_owned(),
                yaml::Value::Scalar(self.transfer.clone()),
            ),
        ];
        if let Some(trial) = &self.trial {
            fields.push(("trial".to_owned(), yaml::Value::Scalar(trial.clone())));
        }
        yaml::render(&yaml::Value::Map(fields))
    }

    /// What [`Marker::encode`] wrote, or why it isn't one.
    pub fn decode(text: &str) -> Result<Self, String> {
        let mut documents = yaml::parse(text).map_err(|why| format!("it is not YAML: {why}"))?;
        let value = match documents.pop() {
            Some((_, value @ yaml::Value::Map(_))) if documents.is_empty() => value,
            _ => return Err("it is not YAML: it is one map".to_owned()),
        };
        let mut seen = std::collections::BTreeSet::new();
        if let yaml::Value::Map(fields) = &value
            && fields.iter().any(|(name, _)| !seen.insert(name))
        {
            return Err("a slot marker repeats a field".to_owned());
        }
        let field = |name: &str| {
            value
                .get(name)
                .and_then(yaml::Value::as_str)
                .filter(|text| !text.trim().is_empty())
                .map(str::to_owned)
                .ok_or_else(|| format!("it has no {name}"))
        };
        let digest = |name: &str| {
            let text = field(name)?;
            if !text
                .strip_prefix("sha256:")
                .is_some_and(|hex| lower_hex(hex, 64))
            {
                return Err(format!("its {name} isn't a SHA-256"));
            }
            Ok(text)
        };
        let image = digest("image")?;
        let measurement = digest("measurement")?;
        let transfer = field("transfer")?;
        if !lower_hex(&transfer, 32) || transfer.bytes().all(|b| b == b'0') {
            return Err("its transfer isn't an upload identity".to_owned());
        }
        let trial = value.get("trial").map(|_| field("trial")).transpose()?;
        Ok(Self {
            release: field("release")?,
            image,
            measurement,
            transfer,
            trial,
        })
    }
}

fn lower_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// `text`, hex, as bytes, any number of them.
fn bytes(text: &str) -> Option<Vec<u8>> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(text.get(at..at + 2)?, 16).ok())
        .collect()
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Option<[u8; 32]> {
    let mut out = [0u8; 32];
    if text.len() != 64 {
        return None;
    }
    for (n, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(n * 2..n * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}
