// SPDX-License-Identifier: MPL-2.0

//! A node's disk, as installing writes it: a GPT, as a real machine's
//! disk has, with six partitions, or seven on a board whose OP-TEE keeps
//! its files through Linux, so the storage plugin has partitions and
//! filesystems to find. On the disk they go boot, pki, state,
//! extensions-a, extensions-b, tee, models, so `models` is last and can
//! grow; in the GPT, boot, state, pki, models, extensions-a,
//! extensions-b, tee, so each keeps the number it had before the ones
//! after it came.
//!
//! The sizes that differ between boards are a `Layout`, which a board's
//! file gives (`board`).
//!
//! - `boot`, as large as the `Layout` says, the EFI system
//!   partition: a FAT16 filesystem labeled `BOOT` holding
//!   `\EFI\BOOT\BOOTAA64.EFI`, the kernel with the OS inside, which UEFI
//!   firmware finds and starts;
//! - `pki`, 1 MiB after `boot`, where installing puts the node's
//!   identity, its server certificate and key (see the `pki` library),
//!   which the node encrypts at first boot;
//! - `state`, as large as the `Layout` says (256 MiB unless the board or
//!   the install chooses), for config's two slots, the first holding the
//!   first config (`write_config`), then the history, which takes the
//!   rest, under LUKS once the node encrypts it;
//! - `extensions-a` and `extensions-b`, each as large as the `Layout`
//!   says: the extensions the image pins, each its EROFS image and
//!   dm-verity hash tree from where its pin places it (see
//!   `write_extension_at`), or nothing;
//! - `tee`, 4 MiB, if the `Layout` has it: blank, raw, and not under LUKS,
//!   where OP-TEE keeps the files of the TPM it runs, encrypted by OP-TEE
//!   itself;
//! - `models`, the rest, last so it can grow: the model weights the
//!   inference plugin serves, in the clear.

use std::{
    fs,
    io::{self, Read, Seek, SeekFrom, Write},
    path::Path,
};

pub mod board;
mod fat;

/// The disk's logical block size.
const BLOCK: u64 = 512;

/// GPT's own reserved space: 128 entries of 128 bytes, 32 blocks.
const ENTRIES: u64 = 128;
const ENTRY_SIZE: u64 = 128;
const ENTRY_BLOCKS: u64 = ENTRIES * ENTRY_SIZE / BLOCK;

/// The EFI system partition's and Linux filesystem's partition types.
const ESP: &str = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";
const LINUX: &str = "0fc63daf-8483-4772-8e79-3d69d8477de4";

/// Where the boot partition starts, in blocks.
const BOOT_START: u64 = 2048;
/// How long the `pki` partition is, after `boot`.
const PKI_SIZE: u64 = 1 << 20;
/// How long the `state` partition is unless a board or an install says,
/// after `pki`, under LUKS: config's two slots, then the history, which
/// takes the rest.
pub const STATE: u64 = 256 << 20;

/// The least `state` may be: the config's slots, and room for the history
/// after them.
pub const STATE_LEAST: u64 = 128 << 20;
/// How long the `tee` partition is, after the extensions, where a layout
/// has one: OP-TEE's files, a TPM's state among them, are small.
const TEE_SIZE: u64 = 4 << 20;
/// The least room a disk leaves `models`.
const MODELS_LEAST: u64 = 1 << 20;

/// dm-verity's block, for data and hashes alike, as the extensions are
/// built with.
const VERITY_BLOCK: u64 = 4096;

/// The partitions that differ between boards, as a board's file gives
/// them (`board`): sizes in bytes, each a whole number of MiB. The
/// `models` partition takes what is left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// The boot partition, which holds both slots' images.
    pub boot: u64,
    /// Each of the two extensions partitions.
    pub extensions: u64,
    /// Whether the disk has a `tee` partition, for OP-TEE's files.
    pub tee: bool,
    /// The `state` partition: the config's slots, then the history, which
    /// takes what they leave.
    pub state: u64,
}

impl Layout {
    /// Where the `pki` partition starts, in blocks: right after `boot`.
    fn pki_start(&self) -> u64 {
        BOOT_START + self.boot / BLOCK
    }

    /// Where the `state` partition starts, after `pki`.
    fn state_start(&self) -> u64 {
        self.pki_start() + PKI_SIZE / BLOCK
    }

    /// Where the extensions partition `slot` starts: A after `state`, B
    /// after A.
    fn extensions_start(&self, slot: Slot) -> u64 {
        let a = self.state_start() + self.state / BLOCK;
        match slot {
            Slot::A => a,
            Slot::B => a + self.extensions / BLOCK,
        }
    }

    /// Where the `tee` partition starts, if there is one: after the
    /// extensions.
    fn tee_start(&self) -> u64 {
        self.extensions_start(Slot::B) + self.extensions / BLOCK
    }

    /// Where the `models` partition starts, after the extensions and the
    /// `tee` partition; it takes the rest: the model weights the inference
    /// plugin serves, in the clear, since public weights need integrity,
    /// not secrecy.
    fn models_start(&self) -> u64 {
        self.tee_start() + if self.tee { TEE_SIZE / BLOCK } else { 0 }
    }

    /// The smallest disk this layout fits on, in bytes: every partition,
    /// and 1 MiB of `models`.
    pub fn least(&self) -> u64 {
        // The last usable block is `models`' last, and the backup GPT's
        // entries and header follow it.
        (self.models_start() + MODELS_LEAST / BLOCK + ENTRY_BLOCKS + 1) * BLOCK
    }

    /// How large the `models` partition of a disk of `size` bytes is.
    pub fn models_size(&self, size: u64) -> u64 {
        (last_usable(size) + 1).saturating_sub(self.models_start()) * BLOCK
    }

    /// The partitions in GPT order, on a disk whose last usable block is
    /// `last`: type, first and last block, label. Each disk's GUID and its
    /// partitions' unique GUIDs are new each time it's written (`write`).
    fn partitions(&self, last: u64) -> Vec<(&'static str, u64, u64, &'static str)> {
        let (a, b) = (
            self.extensions_start(Slot::A),
            self.extensions_start(Slot::B),
        );
        let mut partitions = vec![
            (ESP, BOOT_START, self.pki_start() - 1, "boot"),
            // `state` stays the second entry, `vda2`, and `pki` the third,
            // though `pki` sits before `state` on the disk; `models` is the
            // last on it, so it can grow at the end, and the extensions
            // came after it in the GPT.
            (LINUX, self.state_start(), a - 1, "state"),
            (LINUX, self.pki_start(), self.state_start() - 1, "pki"),
            (LINUX, self.models_start(), last, "models"),
            (LINUX, a, b - 1, Slot::A.label()),
            (LINUX, b, self.tee_start() - 1, Slot::B.label()),
        ];
        if self.tee {
            partitions.push((LINUX, self.tee_start(), self.models_start() - 1, "tee"));
        }
        partitions
    }
}

/// One of the two extensions partitions, as the boot partition has slots
/// A and B.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    A,
    B,
}

impl Slot {
    /// Its GPT entry, counting from 1: after the four the disk had before.
    fn number(self) -> u64 {
        match self {
            Slot::A => 5,
            Slot::B => 6,
        }
    }

    /// Its partition's label.
    pub fn label(self) -> &'static str {
        match self {
            Slot::A => "extensions-a",
            Slot::B => "extensions-b",
        }
    }
}

/// The last block a partition may use on a disk of `size` bytes: before
/// the backup GPT's entries and header.
fn last_usable(size: u64) -> u64 {
    size / BLOCK - 1 - ENTRY_BLOCKS - 1
}

/// The partition labeled `boot` on the disk at `path`, as its primary GPT
/// holds it: its number, counting from 1, its first block, how many blocks
/// it is, and its unique GUID as the GPT stores it; for a boot entry to name
/// it.
pub fn boot_partition(path: &Path) -> io::Result<(u32, u64, u64, [u8; 16])> {
    let mut disk = fs::File::open(path)?;
    disk.seek(SeekFrom::Start(2 * BLOCK))?;
    let mut entries = vec![0u8; (ENTRIES * ENTRY_SIZE) as usize];
    disk.read_exact(&mut entries)?;
    for (at, entry) in entries.chunks_exact(ENTRY_SIZE as usize).enumerate() {
        let units: Vec<u16> = entry[56..]
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .take_while(|&unit| unit != 0)
            .collect();
        if String::from_utf16_lossy(&units) != "boot" {
            continue;
        }
        let number = |range: std::ops::Range<usize>| {
            u64::from_le_bytes(entry[range].try_into().expect("eight bytes"))
        };
        let (start, end) = (number(32..40), number(40..48));
        let guid: [u8; 16] = entry[16..32].try_into().expect("sixteen bytes");
        return Ok((at as u32 + 1, start, end + 1 - start, guid));
    }
    Err(io::Error::other(format!(
        "{} has no partition labeled boot",
        path.display()
    )))
}

/// Writes a node's disk to `path`, `size` bytes long, in `layout`, with
/// `efi` to boot. Only what isn't zero is written, so the file stays sparse
/// where the filesystem allows.
pub fn write(path: &Path, size: u64, layout: &Layout, efi: &[u8]) -> io::Result<()> {
    let blocks = size / BLOCK;
    // The partitions start at 1 MiB, as tools align them, and end before
    // the backup GPT.
    let last_usable = last_usable(size);
    if last_usable + 1 < layout.models_start() + MODELS_LEAST / BLOCK {
        return Err(io::Error::other(format!(
            "the disk is too small for its partitions: it needs at least {} MiB",
            layout.least().div_ceil(1 << 20)
        )));
    }
    let partitions = layout.partitions(last_usable);

    // The protective MBR: one partition of type 0xEE covering the disk, so
    // tools that only know MBR leave it alone.
    let mut mbr = [0u8; BLOCK as usize];
    mbr[446 + 4] = 0xee;
    mbr[446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes());
    let covered = u32::try_from(blocks - 1).unwrap_or(u32::MAX);
    mbr[446 + 12..446 + 16].copy_from_slice(&covered.to_le_bytes());
    mbr[510] = 0x55;
    mbr[511] = 0xaa;

    let mut entries = vec![0u8; (ENTRIES * ENTRY_SIZE) as usize];
    for (at, (kind, start, end, name)) in partitions.iter().enumerate() {
        let entry = &mut entries[at * ENTRY_SIZE as usize..][..ENTRY_SIZE as usize];
        entry[..16].copy_from_slice(&guid(kind));
        // Each partition's own, new on each disk: the stub records the boot
        // partition's, so no two disks may share one.
        entry[16..32].copy_from_slice(&random_guid()?);
        entry[32..40].copy_from_slice(&start.to_le_bytes());
        entry[40..48].copy_from_slice(&end.to_le_bytes());
        for (i, unit) in name.encode_utf16().enumerate() {
            entry[56 + 2 * i..58 + 2 * i].copy_from_slice(&unit.to_le_bytes());
        }
    }
    let entries_crc = crc32(&entries);

    // The primary GPT at block 1, its entries from block 2; the backup's
    // entries just before the last block, and its header in the last.
    let backup_entries = blocks - 1 - ENTRY_BLOCKS;
    // The disk's own GUID, new on each disk.
    let disk_guid = random_guid()?;
    let header = |own: u64, other: u64, entries_at: u64| {
        let mut header = vec![0u8; 92];
        header[..8].copy_from_slice(b"EFI PART");
        header[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        header[12..16].copy_from_slice(&92u32.to_le_bytes());
        header[24..32].copy_from_slice(&own.to_le_bytes());
        header[32..40].copy_from_slice(&other.to_le_bytes());
        header[40..48].copy_from_slice(&(2 + ENTRY_BLOCKS).to_le_bytes());
        header[48..56].copy_from_slice(&last_usable.to_le_bytes());
        header[56..72].copy_from_slice(&disk_guid);
        header[72..80].copy_from_slice(&entries_at.to_le_bytes());
        header[80..84].copy_from_slice(&(ENTRIES as u32).to_le_bytes());
        header[84..88].copy_from_slice(&(ENTRY_SIZE as u32).to_le_bytes());
        header[88..92].copy_from_slice(&entries_crc.to_le_bytes());
        let crc = crc32(&header);
        header[16..20].copy_from_slice(&crc.to_le_bytes());
        header
    };

    // A file is made new, at its size; a device keeps its own, and only
    // the blocks written change.
    let device = fs::metadata(path).is_ok_and(|metadata| {
        use std::os::unix::fs::FileTypeExt;
        metadata.file_type().is_block_device()
    });
    let mut disk = if device {
        fs::OpenOptions::new().write(true).open(path)?
    } else {
        let disk = fs::File::create(path)?;
        disk.set_len(size)?;
        disk
    };
    let mut put = |at: u64, bytes: &[u8]| -> io::Result<()> {
        disk.seek(SeekFrom::Start(at * BLOCK))?;
        disk.write_all(bytes)
    };
    put(0, &mbr)?;
    put(1, &header(1, blocks - 1, 2))?;
    put(2, &entries)?;
    put(backup_entries, &entries)?;
    put(blocks - 1, &header(blocks - 1, 1, backup_entries))?;
    put(BOOT_START, &boot(efi, None, layout.boot))
}

/// Whether the disk at `path` has this layout, in `layout`: a GPT whose
/// partitions are where `write` puts them, and no others, `models` reaching
/// wherever the disk ends. A disk from an older layout, such as one
/// without extensions partitions, doesn't, and `write_boot` would spill
/// over its other partitions.
pub fn is_current(path: &Path, layout: &Layout) -> bool {
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut header = [0u8; 8];
    if file.seek(SeekFrom::Start(BLOCK)).is_err() || file.read_exact(&mut header).is_err() {
        return false;
    }
    // Any last block: only the `models` partition's end depends on it.
    let wanted = layout.partitions(0);
    &header == b"EFI PART"
        && wanted
            .iter()
            .enumerate()
            .all(|(at, &(_, start, end, name))| {
                read_entry(&mut file, at as u64 + 1).is_ok_and(|entry| {
                    entry.0 == start && (name == "models" || entry.1 == end) && entry.2 == name
                })
            })
        // No partition after them, such as a `tee` this layout hasn't.
        && read_entry(&mut file, wanted.len() as u64 + 1).is_ok_and(|entry| entry.1 == 0)
}

/// Writes `bytes` to the start of the `models` partition of the disk at
/// `path`, which must hold them.
pub fn write_models(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = fs::OpenOptions::new().read(true).write(true).open(path)?;
    let (start, end, name) = read_entry(&mut file, 4)?;
    if name != "models" {
        return Err(io::Error::other("the disk has no models partition"));
    }
    if bytes.len() as u64 > (end + 1 - start) * BLOCK {
        return Err(io::Error::other(
            "the models are larger than their partition",
        ));
    }
    file.seek(SeekFrom::Start(start * BLOCK))?;
    file.write_all(bytes)
}

/// Writes an extension to the extensions partition `slot` of the disk at
/// `path`, which must hold it: its EROFS `image` at the partition's start,
/// then its dm-verity hash `tree`, as `veritysetup format` writes it
/// (superblock first), from the next 4096-byte boundary, the gap zeroed.
/// So in 4096-byte blocks the image is blocks 0 to ceil(len / 4096) - 1
/// of the partition and the tree starts at block ceil(len / 4096), where
/// dm-verity opens it, with the partition as both its data and hash
/// device.
pub fn write_extension(path: &Path, slot: Slot, image: &[u8], tree: &[u8]) -> io::Result<()> {
    write_extension_at(path, slot, 0, image, tree)
}

/// Writes an extension as [`write_extension`] does, from `offset` bytes
/// into the extensions partition `slot`, where its pin places it, so a
/// half holds several, each from its own offset.
pub fn write_extension_at(
    path: &Path,
    slot: Slot,
    offset: u64,
    image: &[u8],
    tree: &[u8],
) -> io::Result<()> {
    if !offset.is_multiple_of(VERITY_BLOCK) {
        return Err(io::Error::other(
            "an extension starts on a 4096-byte boundary",
        ));
    }
    let mut file = fs::OpenOptions::new().read(true).write(true).open(path)?;
    let (start, end, name) = read_entry(&mut file, slot.number())?;
    if name != slot.label() {
        return Err(io::Error::other(format!(
            "the disk has no {} partition",
            slot.label()
        )));
    }
    let tree_at = (image.len() as u64).div_ceil(VERITY_BLOCK) * VERITY_BLOCK;
    if offset + tree_at + tree.len() as u64 > (end + 1 - start) * BLOCK {
        return Err(io::Error::other(format!(
            "the extension doesn't fit in {} where it goes",
            slot.label()
        )));
    }
    file.seek(SeekFrom::Start(start * BLOCK + offset))?;
    file.write_all(image)?;
    file.write_all(&vec![0; (tree_at - image.len() as u64) as usize])?;
    file.write_all(tree)
}

/// The first `length` bytes of the `pki` partition and of the `state`
/// partition of the test disk at `path`, as they are on the disk.
pub fn node_partitions(path: &Path, length: usize) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let mut file = fs::File::open(path)?;
    let (state, _, _) = read_entry(&mut file, 2)?;
    let (pki, _, _) = read_entry(&mut file, 3)?;
    let mut read = |block: u64| -> io::Result<Vec<u8>> {
        let mut bytes = vec![0; length];
        file.seek(SeekFrom::Start(block * BLOCK))?;
        file.read_exact(&mut bytes)?;
        Ok(bytes)
    };
    Ok((read(pki)?, read(state)?))
}

/// Writes `node`'s PKI to the `pki` partition of the test disk at `path`,
/// as an installer would: the node encrypts the partition at first boot,
/// keeping it.
pub fn write_pki(path: &Path, node: &pki::Node) -> io::Result<()> {
    let mut file = fs::OpenOptions::new().read(true).write(true).open(path)?;
    let (start, _, name) = read_entry(&mut file, 3)?;
    if name != "pki" {
        return Err(io::Error::other("the disk has no pki partition"));
    }
    file.seek(SeekFrom::Start(start * BLOCK))?;
    let mut bytes = node.encode().into_bytes();
    bytes.resize(PKI_SIZE as usize, 0);
    file.write_all(&bytes)
}

/// Writes `text`, the node's first config as config keeps it (each apply
/// with its signature), into the first saved-config slot at the start of
/// the `state` partition, generation 1: the volume plugin keeps its first
/// 64 KiB when it encrypts the partition at first boot, so the node loads
/// it, and checks each signature, as on any boot.
pub fn write_config(path: &Path, text: &str) -> io::Result<()> {
    let slot = config::saved::encode(1, text);
    if slot.len() > FIRST_CONFIG {
        return Err(io::Error::other(format!(
            "the first config is {} bytes; it has to fit in {FIRST_CONFIG}",
            slot.len()
        )));
    }
    let mut file = fs::OpenOptions::new().read(true).write(true).open(path)?;
    let (start, _, name) = read_entry(&mut file, 2)?;
    if name != "state" {
        return Err(io::Error::other("the disk has no state partition"));
    }
    file.seek(SeekFrom::Start(start * BLOCK))?;
    file.write_all(&slot)
}

/// Why a node in install mode refuses to write a disk that holds a node
/// unless the person confirmed erasing it: ouro asks them on these words.
pub const HOLDS_NODE: &str =
    "the disk holds a node, whose keys didn't open here: confirm erasing it";

/// What starts the refusal of an install to a disk the node hasn't got,
/// before its disks are listed.
pub const NO_DISK: &str = "no such disk on this node";

/// A whole disk the node has, as an install names it: the first of its
/// names under `/dev/disk/by-id` (as udev makes them, sorted), its kernel
/// name, such as `nvme0n1`, its size in bytes and its model, if the kernel
/// says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Disk {
    pub by_id: String,
    pub kernel: String,
    pub size: u64,
    pub model: String,
}

/// Every whole disk under `by_id` (`/dev/disk/by-id`), read through
/// `sys` (`/sys/class/block`) for its size and model; partitions left out.
pub fn disks(by_id: &std::path::Path, sys: &std::path::Path) -> Vec<Disk> {
    let Ok(entries) = std::fs::read_dir(by_id) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    let mut disks: Vec<Disk> = Vec::new();
    for name in names {
        let Some(kernel) = std::fs::canonicalize(by_id.join(&name))
            .ok()
            .and_then(|device| Some(device.file_name()?.to_string_lossy().into_owned()))
        else {
            continue;
        };
        let block = sys.join(&kernel);
        if block.join("partition").exists() || disks.iter().any(|disk| disk.kernel == kernel) {
            continue;
        }
        let read = |file: &str| {
            std::fs::read_to_string(block.join(file))
                .map(|text| text.trim().to_owned())
                .unwrap_or_default()
        };
        disks.push(Disk {
            by_id: name,
            size: read("size").parse::<u64>().unwrap_or(0) * 512,
            model: read("device/model"),
            kernel,
        });
    }
    disks
}

/// The disk among `disks` that `name` names, by any of the ways a person
/// would: its kernel name (`nvme0n1`), its path (`/dev/nvme0n1`) or its
/// name under `/dev/disk/by-id`, with or without that path; or, if none,
/// a refusal starting with [`NO_DISK`] that lists them.
pub fn resolve<'a>(
    name: &str,
    disks: &'a [Disk],
    aliases: &[(String, String)],
) -> Result<&'a Disk, String> {
    let name = name.trim();
    let short = name
        .strip_prefix("/dev/disk/by-id/")
        .or_else(|| name.strip_prefix("/dev/"))
        .unwrap_or(name);
    // Any by-id name, the first or another of the same disk's.
    let kernel = aliases
        .iter()
        .find(|(alias, _)| alias == short)
        .map(|(_, kernel)| kernel.as_str())
        .unwrap_or(short);
    disks
        .iter()
        .find(|disk| disk.kernel == kernel || disk.by_id == short)
        .ok_or_else(|| {
            let listed: Vec<String> = disks.iter().map(Disk::line).collect();
            let heard = if name.is_empty() {
                "none named".to_owned()
            } else {
                format!("{name:?}")
            };
            match listed.is_empty() {
                true => format!("{NO_DISK}: {heard}, and it has no disks"),
                false => format!("{NO_DISK}: {heard}. Its disks:\n{}", listed.join("\n")),
            }
        })
}

/// Every name under `by_id` with the kernel name of the disk it points at,
/// so any of a disk's names finds it.
pub fn aliases(by_id: &std::path::Path) -> Vec<(String, String)> {
    let Ok(entries) = std::fs::read_dir(by_id) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let kernel = std::fs::canonicalize(entry.path()).ok()?;
            Some((
                entry.file_name().to_string_lossy().into_owned(),
                kernel.file_name()?.to_string_lossy().into_owned(),
            ))
        })
        .collect()
}

impl Disk {
    /// The disk in a line: `nvme0n1  2.0 TiB  Samsung SSD 990  (nvme-…)`.
    pub fn line(&self) -> String {
        let size = match self.size {
            n if n >= 1 << 40 => format!("{:.1} TiB", n as f64 / (1u64 << 40) as f64),
            n => format!("{:.1} GiB", n as f64 / (1u64 << 30) as f64),
        };
        let model = if self.model.is_empty() {
            String::new()
        } else {
            format!("  {}", self.model)
        };
        format!("  {}  {size}{model}  ({})", self.kernel, self.by_id)
    }
}

/// Whether the disk at `path` holds a node: laid out as installing lays
/// one out, with an identity on its `pki` partition, as installing wrote
/// it or under the LUKS2 header the node put over it at its first boot.
pub fn holds_node(path: &Path) -> bool {
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut header = [0u8; 8];
    if file.seek(SeekFrom::Start(BLOCK)).is_err() || file.read_exact(&mut header).is_err() {
        return false;
    }
    let Ok((start, _, name)) = read_entry(&mut file, 3) else {
        return false;
    };
    let mut first = [0u8; 14];
    &header == b"EFI PART"
        && name == "pki"
        && file.seek(SeekFrom::Start(start * BLOCK)).is_ok()
        && file.read_exact(&mut first).is_ok()
        && (first.starts_with(b"LUKS\xba\xbe") || first.starts_with(b"# node pki v1\n"))
}

/// An extension as it goes on an extensions half: its EROFS image, and its
/// dm-verity hash tree, from where its pin places it on the half.
pub struct Extension<'a> {
    pub name: String,
    /// Where on its half its pin places it.
    pub offset: u64,
    /// Its EROFS image.
    pub image: &'a [u8],
    /// Its dm-verity hash tree.
    pub tree: &'a [u8],
}

/// A node on the disk at `path`, `size` bytes, laid out by `layout`: `efi`
/// as slot A and the fallback, `node`'s identity on `pki`, `config`, its
/// first config as config keeps it, in the first slot of `state`, and
/// `extensions` on `extensions-a`. Whoever calls it has checked each is
/// The image a node boots, as installing writes it: `efi`, slot A's, and
/// `shown`, the release it is of with its stamp (`release::Shown::encode`),
/// which the node shows peers so they vouch for it.
#[derive(Clone, Copy)]
pub struct Image<'a> {
    pub efi: &'a [u8],
    pub shown: Option<&'a str>,
}

/// the organization's; this only writes them.
pub fn write_node(
    path: &Path,
    size: u64,
    layout: &Layout,
    image: Image,
    node: &pki::Node,
    config: &str,
    extensions: &[Extension],
) -> Result<(), String> {
    let Image { efi, shown } = image;
    let failed = |err: io::Error| format!("{}: {err}", path.display());
    write(path, size, layout, efi).map_err(failed)?;
    // Its release beside slot A, what the node shows peers to be vouched for.
    if let Some(shown) = shown {
        write_boot_shown(path, efi, Some(shown)).map_err(failed)?;
    }
    write_pki(path, node).map_err(failed)?;
    write_config(path, config).map_err(failed)?;
    for extension in extensions {
        write_extension_at(
            path,
            Slot::A,
            extension.offset,
            extension.image,
            extension.tree,
        )
        .map_err(|err| format!("the extension {}: {}", extension.name, failed(err)))?;
    }
    Ok(())
}

/// How much of the `state` partition survives its encryption at first
/// boot, so the most a first config takes.
pub const FIRST_CONFIG: usize = 64 << 10;

/// Writes `efi` to the boot partition of the test disk at `path`, leaving
/// the rest, such as the saved config, as it is. The disk must be current:
/// see `is_current`.
pub fn write_boot(path: &Path, efi: &[u8]) -> io::Result<()> {
    write_boot_shown(path, efi, None)
}

/// As [`write_boot`], with `shown`, the release slot A's image is of
/// (`release::Shown::encode`), beside it as `\EFI\NODE\A.STM`.
pub fn write_boot_shown(path: &Path, efi: &[u8], shown: Option<&str>) -> io::Result<()> {
    let mut file = fs::OpenOptions::new().read(true).write(true).open(path)?;
    let (start, end, name) = read_entry(&mut file, 1)?;
    if name != "boot" || start != BOOT_START {
        return Err(io::Error::other("the disk's first partition isn't boot"));
    }
    file.seek(SeekFrom::Start(start * BLOCK))?;
    file.write_all(&boot(efi, shown, (end + 1 - start) * BLOCK))
}

/// The boot partition, `size` bytes: FAT16 labeled `BOOT`, with `efi` as
/// slot A, `\EFI\NODE\A.EFI`, and as the fallback, where UEFI firmware
/// looks on a disk it has no boot entries for. The fallback is always the
/// committed slot's copy. `shown`, the release it is of, goes beside slot
/// A (`release::Shown::file`).
fn boot(efi: &[u8], shown: Option<&str>, size: u64) -> Vec<u8> {
    let mut files = vec![("EFI/BOOT/BOOTAA64.EFI", efi), ("EFI/NODE/A.EFI", efi)];
    let file = release::Shown::file("A");
    if let Some(shown) = shown {
        files.push((&file, shown.as_bytes()));
    }
    fat::fat16(
        size as usize,
        BOOT_START as u32,
        "BOOT",
        0x1234_abcd,
        &files,
    )
}

/// GPT entry `number`, counting from 1, of the disk `file`: its first and
/// last block and its label.
fn read_entry(file: &mut fs::File, number: u64) -> io::Result<(u64, u64, String)> {
    let mut entry = [0u8; ENTRY_SIZE as usize];
    file.seek(SeekFrom::Start(2 * BLOCK + (number - 1) * ENTRY_SIZE))?;
    file.read_exact(&mut entry)?;
    let start = u64::from_le_bytes(entry[32..40].try_into().expect("8 bytes"));
    let end = u64::from_le_bytes(entry[40..48].try_into().expect("8 bytes"));
    let units: Vec<u16> = entry[56..]
        .chunks(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|&unit| unit != 0)
        .collect();
    Ok((start, end, String::from_utf16_lossy(&units)))
}

/// A new random GUID (version 4, RFC 9562's variant), from the system's
/// random numbers.
fn random_guid() -> io::Result<[u8; 16]> {
    let mut out = [0u8; 16];
    fs::File::open("/dev/urandom")?.read_exact(&mut out)?;
    out[7] = (out[7] & 0x0f) | 0x40;
    out[8] = (out[8] & 0x3f) | 0x80;
    Ok(out)
}

/// A UUID's 16 bytes in the order it's written.
fn bytes(uuid: &str) -> [u8; 16] {
    let hex: Vec<u8> = uuid.bytes().filter(u8::is_ascii_hexdigit).collect();
    let mut out = [0; 16];
    for (i, pair) in hex.chunks(2).enumerate() {
        let text = std::str::from_utf8(pair).expect("hex digits");
        out[i] = u8::from_str_radix(text, 16).expect("hex digits");
    }
    out
}

/// A GUID as GPT stores it: the first three fields little-endian.
fn guid(uuid: &str) -> [u8; 16] {
    let mut out = bytes(uuid);
    out[..4].reverse();
    out[4..6].reverse();
    out[6..8].reverse();
    out
}

/// CRC-32 as GPT uses it (IEEE 802.3, reflected).
fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use super::{BLOCK, Layout, Slot, VERITY_BLOCK, crc32, guid, read_entry};

    /// QEMU's, as `src/machine/boards/qemu` gives it.
    const QEMU: Layout = Layout {
        boot: 256 << 20,
        extensions: 64 << 20,
        tee: false,
        state: super::STATE,
    };

    /// A file for one test, in a directory of its own.
    fn scratch(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("layout-{}-{test}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir.join("disk.img")
    }

    /// Every GPT entry of the disk at `path` that is in use: its first and
    /// last block and its label.
    fn entries(path: &std::path::Path) -> Vec<(u64, u64, String)> {
        let mut file = fs::File::open(path).unwrap();
        (1..=128)
            .map(|number| read_entry(&mut file, number).unwrap())
            .filter(|entry| entry.1 != 0)
            .collect()
    }

    #[test]
    fn crc32_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
    }

    #[test]
    fn guids_store_their_first_fields_little_endian() {
        assert_eq!(
            guid("c12a7328-f81f-11d2-ba4b-00a0c93ec93b"),
            [
                0x28, 0x73, 0x2a, 0xc1, 0x1f, 0xf8, 0xd2, 0x11, 0xba, 0x4b, 0x00, 0xa0, 0xc9, 0x3e,
                0xc9, 0x3b
            ]
        );
    }

    #[test]
    fn the_old_partitions_keep_their_numbers_and_the_extensions_follow() {
        let path = scratch("entries");
        let mib = (1 << 20) / BLOCK;
        let size = 768u64 << 20;
        super::write(&path, size, &QEMU, b"efi").unwrap();
        let last = super::last_usable(size);
        let at = |n: u64| 2048 + n * mib;
        assert_eq!(
            entries(&path),
            [
                (at(0), at(256) - 1, "boot".to_owned()),
                (at(257), at(513) - 1, "state".to_owned()),
                (at(256), at(257) - 1, "pki".to_owned()),
                (at(641), last, "models".to_owned()),
                (at(513), at(577) - 1, "extensions-a".to_owned()),
                (at(577), at(641) - 1, "extensions-b".to_owned()),
            ]
        );

        // The Jetson's: a larger boot partition and extensions, and a
        // `tee` partition before `models`.
        let jetson = Layout {
            boot: 512 << 20,
            extensions: 512 << 20,
            tee: true,
            state: super::STATE,
        };
        super::write(&path, 8 << 30, &jetson, b"efi").unwrap();
        let entries = entries(&path);
        assert_eq!(entries[0], (at(0), at(512) - 1, "boot".to_owned()));
        assert_eq!(
            entries[4],
            (at(769), at(1281) - 1, "extensions-a".to_owned())
        );
        assert_eq!(
            entries[5],
            (at(1281), at(1793) - 1, "extensions-b".to_owned())
        );
        assert_eq!(entries[6], (at(1793), at(1797) - 1, "tee".to_owned()));
        assert_eq!(entries[3].0, at(1797));
        assert!(super::is_current(&path, &jetson));
        assert!(!super::is_current(&path, &QEMU));
        // The same, but without the `tee` partition: not this disk.
        let without = Layout {
            tee: false,
            ..jetson
        };
        assert!(!super::is_current(&path, &without));
        // Too small for the Jetson's partitions, it's refused.
        assert!(super::write(&path, jetson.least() - BLOCK, &jetson, b"efi").is_err());
        assert!(super::write(&path, jetson.least(), &jetson, b"efi").is_ok());
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// The boot partition reads back from the disk as written: the first,
    /// at 1 MiB, its size the layout's, and its GUID the one in its entry.
    #[test]
    fn the_boot_partition_reads_back_for_a_boot_entry() {
        let path = scratch("boot-entry");
        super::write(&path, 768 << 20, &QEMU, b"efi").unwrap();
        let (number, start, blocks, guid) = super::boot_partition(&path).unwrap();
        let bytes = fs::read(&path).unwrap();
        let entry = 2 * BLOCK as usize;
        assert_eq!((number, start), (1, super::BOOT_START));
        assert_eq!(blocks, QEMU.boot / BLOCK);
        assert_eq!(&guid[..], &bytes[entry + 16..entry + 32]);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn no_two_disks_share_a_partition_guid() {
        let path = scratch("guids");
        let unique = |path: &std::path::Path| {
            let bytes = fs::read(path).unwrap();
            // The boot partition's entry, the first, from block 2; its own
            // GUID after its type's; and the disk's in the header.
            let entry = 2 * BLOCK as usize;
            (
                bytes[entry + 16..entry + 32].to_vec(),
                bytes[BLOCK as usize + 56..BLOCK as usize + 72].to_vec(),
            )
        };
        super::write(&path, 768 << 20, &QEMU, b"efi").unwrap();
        let first = unique(&path);
        super::write(&path, 768 << 20, &QEMU, b"efi").unwrap();
        let second = unique(&path);
        assert_ne!(first.0, second.0);
        assert_ne!(first.1, second.1);
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_disk_holds_a_node_once_it_has_an_identity() {
        let path = scratch("holds");
        super::write(&path, 768 << 20, &QEMU, b"efi").unwrap();
        assert!(!super::holds_node(&path));
        // As the node keeps it after its first boot: under LUKS2.
        let mut file = fs::OpenOptions::new().write(true).open(&path).unwrap();
        let pki = (2048 + 256 * ((1 << 20) / BLOCK)) * BLOCK;
        std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(pki)).unwrap();
        std::io::Write::write_all(&mut file, b"LUKS\xba\xbe\x00\x02").unwrap();
        assert!(super::holds_node(&path));
        assert!(!super::holds_node(&path.with_extension("none")));
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_written_disk_is_current_and_an_old_one_is_not() {
        let path = scratch("current");
        let layout = QEMU;
        // Too small for its partitions, it's refused.
        assert!(super::write(&path, 512 << 20, &layout, b"efi").is_err());
        super::write(&path, 768 << 20, &layout, b"efi").unwrap();
        assert!(super::is_current(&path, &layout));
        super::write_models(&path, b"weights").unwrap();
        let bytes = fs::read(&path).unwrap();
        let at = (layout.models_start() * BLOCK) as usize;
        assert_eq!(&bytes[at..at + 7], b"weights");
        let room = layout.models_size(768 << 20) as usize;
        assert!(super::write_models(&path, &vec![0; room + 1]).is_err());

        // The layout before extensions: entries 5 and 6 empty, and
        // `models` right after `state`.
        let mut old = bytes.clone();
        old[1024 + 4 * 128..1024 + 6 * 128].fill(0);
        let models = layout.extensions_start(Slot::A);
        old[1024 + 3 * 128 + 32..][..8].copy_from_slice(&models.to_le_bytes());
        fs::write(&path, &old).unwrap();
        assert!(!super::is_current(&path, &layout));

        // An older one still: an 8 MiB boot partition.
        let mut old = bytes;
        let end = 2048u64 + (8 << 20) / 512 - 1;
        old[1024 + 40..1024 + 48].copy_from_slice(&end.to_le_bytes());
        fs::write(&path, old).unwrap();
        assert!(!super::is_current(&path, &layout));
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn an_extension_is_its_image_then_its_tree_at_the_next_verity_block() {
        let path = scratch("extension");
        let layout = QEMU;
        super::write(&path, 768 << 20, &layout, b"efi").unwrap();
        let image = vec![0xe0; 5000];
        super::write_extension(&path, Slot::B, &image, b"verity").unwrap();
        let bytes = fs::read(&path).unwrap();
        let start = (layout.extensions_start(Slot::B) * BLOCK) as usize;
        assert_eq!(&bytes[start..start + 5000], &image[..]);
        let tree = start + 2 * VERITY_BLOCK as usize;
        assert!(bytes[start + 5000..tree].iter().all(|&b| b == 0));
        assert_eq!(&bytes[tree..tree + 6], b"verity");

        // Too big, with its tree, for the partition: refused.
        let room = layout.extensions as usize;
        let image = vec![0; room - 2 * 4096 + 1];
        assert!(super::write_extension(&path, Slot::A, &image, &[0; 4097]).is_err());
        assert!(super::write_extension(&path, Slot::A, &image, &[0; 4096]).is_ok());
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_half_holds_several_extensions_each_from_its_offset() {
        let path = scratch("several");
        let layout = QEMU;
        super::write(&path, 768 << 20, &layout, b"efi").unwrap();
        let start = (layout.extensions_start(Slot::A) * BLOCK) as usize;
        super::write_extension_at(&path, Slot::A, 0, &[0xa0; 8192], b"verity-a").unwrap();
        super::write_extension_at(&path, Slot::A, 1 << 20, &[0xb0; 8192], b"verity-b").unwrap();
        let bytes = fs::read(&path).unwrap();
        assert_eq!(&bytes[start..start + 8192], &[0xa0; 8192][..]);
        assert_eq!(&bytes[start + 8192..start + 8200], b"verity-a");
        let second = start + (1 << 20);
        assert_eq!(&bytes[second..second + 8192], &[0xb0; 8192][..]);
        assert_eq!(&bytes[second + 8192..second + 8200], b"verity-b");

        // Off a block boundary, or past the half's end: refused.
        assert!(super::write_extension_at(&path, Slot::A, 100, &[0; 8192], b"v").is_err());
        let end = layout.extensions - 8192;
        assert!(super::write_extension_at(&path, Slot::A, end, &[0; 8192], b"v").is_err());
        fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }
}

#[cfg(test)]
mod named {
    use super::*;

    #[test]
    fn a_disk_is_named_by_kernel_name_path_or_by_id() {
        let root = std::env::temp_dir().join(format!("layout-disks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (dev, by_id, sys) = (root.join("dev"), root.join("by-id"), root.join("sys"));
        for dir in [
            &dev,
            &by_id,
            &sys.join("nvme0n1/device"),
            &sys.join("nvme0n1p1"),
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(dev.join("nvme0n1"), b"").unwrap();
        std::fs::write(dev.join("nvme0n1p1"), b"").unwrap();
        std::fs::write(sys.join("nvme0n1/size"), "4194304\n").unwrap();
        std::fs::write(sys.join("nvme0n1/device/model"), "Samsung SSD 990\n").unwrap();
        std::fs::write(sys.join("nvme0n1p1/partition"), "1\n").unwrap();
        let long = "nvme-Samsung_SSD_990_S7KGNU0X123456-1";
        std::os::unix::fs::symlink(dev.join("nvme0n1"), by_id.join(long)).unwrap();
        std::os::unix::fs::symlink(dev.join("nvme0n1"), by_id.join("nvme-eui.0025385a41b0e1f3"))
            .unwrap();
        std::os::unix::fs::symlink(dev.join("nvme0n1p1"), by_id.join(format!("{long}-part1")))
            .unwrap();

        let disks = disks(&by_id, &sys);
        let aliases = aliases(&by_id);
        assert_eq!(disks.len(), 1, "{disks:?}");
        assert_eq!(disks[0].by_id, "nvme-Samsung_SSD_990_S7KGNU0X123456-1");
        for name in [
            "nvme0n1",
            "/dev/nvme0n1",
            long,
            "nvme-eui.0025385a41b0e1f3",
            &format!("/dev/disk/by-id/{long}"),
        ] {
            assert_eq!(
                resolve(name, &disks, &aliases).unwrap().by_id,
                long,
                "{name}"
            );
        }
        let refused = resolve("sda", &disks, &aliases).unwrap_err();
        assert_eq!(
            refused,
            format!(
                "{NO_DISK}: \"sda\". Its disks:\n  nvme0n1  2.0 GiB  Samsung SSD 990  ({long})"
            )
        );
        assert!(
            resolve("", &disks, &aliases)
                .unwrap_err()
                .contains("none named")
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
