// SPDX-License-Identifier: MPL-2.0

//! Extensions: read-only images an OS release adds, each an EROFS image
//! with its dm-verity hash tree on one of the disk's two extensions
//! partitions, `extensions-a` and `extensions-b` (`host::disk::
//! write_extension_at`): the image from where its pin places it, then the
//! tree, as `veritysetup format` writes it, superblock first, from the
//! next 4096-byte boundary. A half holds every extension of a release,
//! each from its own offset.
//!
//! The boot image pins each extension it carries in
//! `/etc/extensions/<name>`:
//!
//! ```text
//! hash=<the tree's root hash, in hex>
//! size=<the image's length in bytes>
//! offset=<where on the partition it starts, in bytes; 0 if left out>
//! ```
//!
//! The rest is fixed by how extensions are built (`cargo xtask
//! extension`), so the pin doesn't say it: SHA-256, 4096-byte data and
//! hash blocks, and no salt.
//!
//! Trust comes from the pin alone: it is inside the boot image, which is
//! signed and measured, and nothing on the disk decides anything. With no
//! salt, the root hash is the SHA-256 of the tree's top block, so the half
//! whose top block hashes to the pinned hash is the one opened, and a half
//! from another release simply doesn't match. dm-verity then checks every
//! block against the tree as it is read: a block changed on the disk is an
//! I/O error, never data.

/// Where the boot image pins its extensions, one file each, named for it.
pub const PINS: &str = "/etc/extensions";
/// Where each extension is mounted, at `/extensions/<name>`, a directory
/// the boot image has.
pub const MOUNTS: &str = "/extensions";
/// The partitions an extension can be on, by label.
pub const LABELS: [&str; 2] = ["extensions-a", "extensions-b"];
/// dm-verity's block, for data and hashes alike.
pub const BLOCK: u64 = 4096;
/// What a verity superblock starts with.
pub const MAGIC: &[u8; 8] = b"verity\0\0";
/// What each extension on a partition starts on.
pub const ALIGNMENT: u64 = 1 << 20;
/// The partition's own sector, which device mapper counts in.
const SECTOR: u64 = 512;

/// An extension as the boot image pins it.
#[derive(Debug, PartialEq, Eq)]
pub struct Pin {
    /// The root hash of its tree, in lowercase hex.
    pub hash: String,
    /// The length of its EROFS image, in bytes.
    pub size: u64,
    /// Where on the partition it starts, in bytes.
    pub offset: u64,
}

impl Pin {
    /// Reads a pin file, one YAML map: `hash` and `size`, and `offset`
    /// if it has one, each once.
    pub fn parse(text: &str) -> Result<Pin, String> {
        let (mut hash, mut size, mut offset) = (None, None, None);
        let mut documents =
            config::yaml::parse(text).map_err(|why| format!("it is not YAML: {why}"))?;
        let Some((_, config::yaml::Value::Map(fields))) = documents.pop() else {
            return Err("it is not YAML: a pin is one map".to_owned());
        };
        for (key, value) in &fields {
            let Some(value) = value.as_str() else {
                return Err(format!("{key} isn't text"));
            };
            match (key.as_str(), value) {
                ("hash", value) if hash.is_none() => hash = Some(value.to_ascii_lowercase()),
                ("size", value) if size.is_none() => {
                    size = Some(
                        value
                            .parse::<u64>()
                            .map_err(|_| format!("size {value:?} isn't a length in bytes"))?,
                    );
                }
                ("offset", value) if offset.is_none() => {
                    offset = Some(
                        value
                            .parse::<u64>()
                            .ok()
                            .filter(|offset| offset.is_multiple_of(ALIGNMENT))
                            .ok_or_else(|| format!("offset {value:?} isn't a whole MiB"))?,
                    );
                }
                _ => return Err(format!("{key} isn't a field a pin has, or is given twice")),
            }
        }
        let hash = hash.ok_or("there's no hash")?;
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("the hash {hash:?} isn't a SHA-256 in hex"));
        }
        let pin = Pin {
            hash,
            size: size.ok_or("there's no size")?,
            offset: offset.unwrap_or(0),
        };
        // An image of one block has no level of tree above it: extensions
        // are built larger than that.
        if pin.blocks() < 2 {
            return Err("the image is less than two blocks".to_owned());
        }
        Ok(pin)
    }

    /// How many blocks of data the image is.
    pub fn blocks(&self) -> u64 {
        self.size.div_ceil(BLOCK)
    }

    /// Where the tree starts on the partition, in bytes: its superblock,
    /// at the first block after the image.
    pub fn tree(&self) -> u64 {
        self.offset + self.blocks() * BLOCK
    }

    /// Where the tree's top block is, in bytes: right after its
    /// superblock, since `veritysetup` writes the highest level first.
    pub fn top(&self) -> u64 {
        self.tree() + BLOCK
    }

    /// The region of the partition it is read through: its image, and its
    /// tree right after it.
    pub fn region(&self) -> Region {
        Region {
            offset: self.offset,
            size: self.size,
            tree: self.tree(),
            root: self.hash.clone(),
        }
    }

    /// The device mapper table for the image alone: `Region::image`.
    pub fn image(&self, partition: &str) -> (u64, String) {
        self.region().image(partition)
    }

    /// The device mapper table for the extension: `Region::table`.
    pub fn table(&self, image: &str, partition: &str) -> (u64, String) {
        self.region().table(image, partition)
    }
}

/// A region of a partition read through dm-verity, as an extension is,
/// or a model file: its data, `size` bytes from `offset`, and its tree,
/// superblock first, at `tree`, coming to `root`. SHA-256, 4 KiB blocks,
/// no salt; the data's last block, if partial, is read whole, so the tree
/// covers what follows it up to the block's end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Region {
    pub offset: u64,
    pub size: u64,
    pub tree: u64,
    /// The root hash, in lowercase hex.
    pub root: String,
}

impl Region {
    /// How many blocks of data it is.
    pub fn blocks(&self) -> u64 {
        self.size.div_ceil(BLOCK)
    }

    /// Whether it can be read so: its data and tree start on whole blocks,
    /// its data is at least one, and its root is a SHA-256 in hex.
    pub fn valid(&self) -> Result<(), String> {
        if !self.offset.is_multiple_of(BLOCK) || !self.tree.is_multiple_of(BLOCK) {
            return Err("its data and tree must start on whole 4 KiB blocks".to_owned());
        }
        if self.size == 0 {
            return Err("it has no data".to_owned());
        }
        if self.root.len() != 64 || !self.root.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("the root {:?} isn't a SHA-256 in hex", self.root));
        }
        Ok(())
    }

    /// The device mapper table for the data alone, on the partition at
    /// `partition`: its length in 512-byte sectors, and the `linear`
    /// target's parameters, from its offset. dm-verity reads its data from
    /// a device's start, so the data gets a device of its own.
    pub fn image(&self, partition: &str) -> (u64, String) {
        (
            self.blocks() * BLOCK / SECTOR,
            format!("{partition} {}", self.offset / SECTOR),
        )
    }

    /// The device mapper table for the region, its data the data's own
    /// device, `image`, and its hashes on the partition at `partition`:
    /// the data's length in 512-byte sectors, and the `verity` target's
    /// parameters, whose hash start, in blocks of the partition, skips the
    /// superblock.
    pub fn table(&self, image: &str, partition: &str) -> (u64, String) {
        let parameters = format!(
            "1 {image} {partition} {BLOCK} {BLOCK} {} {} sha256 {} -",
            self.blocks(),
            self.tree / BLOCK + 1,
            self.root
        );
        (self.blocks() * BLOCK / SECTOR, parameters)
    }
}

/// Of `halves`, each a partition's label and the digest of its top block
/// in hex, if it has a verity superblock where the pin says, the one whose
/// digest is the pinned root hash.
pub fn choose<'a>(pin: &Pin, halves: &'a [(String, Option<String>)]) -> Option<&'a str> {
    halves
        .iter()
        .find(|(_, digest)| digest.as_deref() == Some(pin.hash.as_str()))
        .map(|(label, _)| label.as_str())
}

/// `bytes` in lowercase hex.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::{Pin, choose, hex};

    const HASH: &str = "312031d2d22294d0613db3b07f68250f24adda98a988ef38cd5e5de5ff6f0f11";

    #[test]
    fn a_pin_reads_its_hash_and_size() {
        let pin = Pin::parse(&format!("hash: {HASH}\nsize: 8192\n")).unwrap();
        assert_eq!(
            pin,
            Pin {
                hash: HASH.to_owned(),
                size: 8192,
                offset: 0,
            }
        );
        assert_eq!(
            Pin::parse(&format!("size: 8192\nhash: {}", HASH.to_uppercase())),
            Ok(pin)
        );
    }

    #[test]
    fn a_pin_that_is_wrong_is_refused() {
        for text in [
            "size: 8192".to_owned(),
            format!("hash: {HASH}"),
            format!("hash: {}\nsize: 8192", &HASH[1..]),
            format!("hash: {}g\nsize: 8192", &HASH[1..]),
            format!("hash: {HASH}\nsize: eight"),
            format!("hash: {HASH}\nsize: 8192\nsalt: 00"),
            format!("hash: {HASH}\nhash: {HASH}\nsize: 8192"),
            format!("hash: {HASH}\nsize: 8192\noffset: 4096"),
            format!("hash: {HASH}\nsize: 8192\noffset: 0\noffset: 0"),
            // One block: no tree above it.
            format!("hash: {HASH}\nsize: 4096"),
        ] {
            assert!(Pin::parse(&text).is_err(), "{text:?} was taken");
        }
    }

    #[test]
    fn the_table_covers_the_image_and_starts_the_hashes_after_the_superblock() {
        // The CUDA extension's length: 23360 blocks exactly.
        let pin = Pin {
            hash: HASH.to_owned(),
            size: 95_682_560,
            offset: 0,
        };
        assert_eq!(pin.tree(), 95_682_560);
        assert_eq!(pin.top(), 95_682_560 + 4096);
        assert_eq!(pin.image("/dev/vda5"), (186_880, "/dev/vda5 0".to_owned()));
        assert_eq!(
            pin.table("253:0", "/dev/vda5"),
            (
                186_880,
                format!("1 253:0 /dev/vda5 4096 4096 23360 23361 sha256 {HASH} -")
            )
        );
        // A partial last block counts whole.
        let pin = Pin {
            hash: HASH.to_owned(),
            size: 5000,
            offset: 0,
        };
        assert_eq!(pin.blocks(), 2);
        assert_eq!(pin.table("253:1", "/dev/vda6").0, 16);
        assert!(pin.table("253:1", "/dev/vda6").1.contains(" 2 3 sha256 "));
    }

    #[test]
    fn an_extension_past_the_first_starts_its_image_and_hashes_at_its_offset() {
        let pin = Pin::parse(&format!("hash: {HASH}\nsize: 8192\noffset: 104857600")).unwrap();
        assert_eq!(pin.offset, 100 << 20);
        // The image's device starts 100 MiB in, in sectors.
        assert_eq!(pin.image("/dev/vda5"), (16, "/dev/vda5 204800".to_owned()));
        // The tree follows the image there: block 25600 is the offset, the
        // image two blocks, the superblock one.
        assert_eq!(pin.tree(), (100 << 20) + 8192);
        assert_eq!(pin.top(), (100 << 20) + 8192 + 4096);
        assert!(
            pin.table("253:2", "/dev/vda5")
                .1
                .starts_with("1 253:2 /dev/vda5 4096 4096 2 25603 sha256 ")
        );
    }

    #[test]
    fn the_half_whose_top_block_hashes_to_the_pin_is_chosen() {
        let pin = Pin {
            hash: HASH.to_owned(),
            size: 8192,
            offset: 0,
        };
        let halves = |a: Option<&str>, b: Option<&str>| {
            vec![
                ("extensions-a".to_owned(), a.map(str::to_owned)),
                ("extensions-b".to_owned(), b.map(str::to_owned)),
            ]
        };
        let other = "00".repeat(32);
        assert_eq!(
            choose(&pin, &halves(Some(&other), Some(HASH))),
            Some("extensions-b")
        );
        assert_eq!(
            choose(&pin, &halves(Some(HASH), None)),
            Some("extensions-a")
        );
        assert_eq!(choose(&pin, &halves(Some(&other), None)), None);
        assert_eq!(choose(&pin, &[]), None);
    }

    #[test]
    fn hex_is_lowercase_two_digits_a_byte() {
        assert_eq!(hex(&[0x00, 0x0f, 0xab]), "000fab");
    }
}
