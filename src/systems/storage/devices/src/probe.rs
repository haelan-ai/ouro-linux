// SPDX-License-Identifier: MPL-2.0

//! Reading a disk's own structures: its GPT, and the filesystem at the start
//! of a device, from the first blocks alone. Nothing here writes.
//!
//! The names follow blkid's, as udev publishes them: a partition's
//! `partuuid`, `partlabel` and `parttype`, a partition table's `ptuuid`, and
//! a filesystem's `filesystem` (blkid's TYPE), `uuid` and `label`.

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

/// A disk's GPT: its own GUID, and its partitions by number.
pub struct Table {
    pub uuid: String,
    pub partitions: Vec<Entry>,
}

/// One partition in a GPT.
pub struct Entry {
    /// Its number, counting from 1, as in `vda1`.
    pub number: u32,
    /// Its type, such as the EFI system partition's.
    pub kind: String,
    pub uuid: String,
    pub name: String,
}

/// A filesystem found at the start of a device.
pub struct Filesystem {
    /// Its type, as blkid names it: `ext4`, `vfat`, `xfs`, `swap`, or
    /// `crypto_LUKS` for an encrypted partition.
    pub kind: &'static str,
    pub uuid: Option<String>,
    pub label: Option<String>,
}

/// The GPT on `device`, whose logical blocks are `block` bytes, if it has
/// a valid one.
pub fn gpt(device: &Path, block: u64) -> Option<Table> {
    let mut file = File::open(device).ok()?;
    let header = read(&mut file, block, 92).ok()?;
    if &header[..8] != b"EFI PART" {
        return None;
    }
    let u32_at = |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().expect("4 bytes"));
    let u64_at = |at: usize| u64::from_le_bytes(header[at..at + 8].try_into().expect("8 bytes"));
    let (entries_at, count, size) = (u64_at(72), u32_at(80), u32_at(84) as usize);
    if size < 128 || count > 1024 {
        return None;
    }
    let entries = read(&mut file, entries_at * block, count as usize * size).ok()?;

    let partitions = entries
        .chunks(size)
        .enumerate()
        .filter(|(_, entry)| entry[..16].iter().any(|&b| b != 0))
        .map(|(at, entry)| {
            let units: Vec<u16> = entry[56..128]
                .chunks(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .take_while(|&unit| unit != 0)
                .collect();
            Entry {
                number: at as u32 + 1,
                kind: guid(&entry[..16]),
                uuid: guid(&entry[16..32]),
                name: String::from_utf16_lossy(&units),
            }
        })
        .collect();
    Some(Table {
        uuid: guid(&header[56..72]),
        partitions,
    })
}

/// The filesystem at the start of `device`, if it is one this knows.
pub fn filesystem(device: &Path) -> Option<Filesystem> {
    let mut file = File::open(device).ok()?;
    let start = read(&mut file, 0, 8192).ok()?;
    let text = |bytes: &[u8]| {
        let text = String::from_utf8_lossy(bytes);
        let text = text.trim_end_matches(['\0', ' ']);
        (!text.is_empty()).then(|| text.to_owned())
    };

    // LUKS, an encrypted partition: its header's magic, then its label and
    // UUID as text.
    if start[..6] == *b"LUKS\xba\xbe" {
        return Some(Filesystem {
            kind: "crypto_LUKS",
            uuid: text(&start[168..208]),
            label: text(&start[24..72]),
        });
    }

    // ext2, ext3 and ext4 share a superblock 1 KiB in: magic, features,
    // UUID and label.
    let ext = &start[1024..2048];
    if ext[56..58] == 0xef53u16.to_le_bytes() {
        let compat = u32::from_le_bytes(ext[92..96].try_into().ok()?);
        let incompat = u32::from_le_bytes(ext[96..100].try_into().ok()?);
        let kind = if incompat & 0x40 != 0 {
            "ext4"
        } else if compat & 0x4 != 0 {
            "ext3"
        } else {
            "ext2"
        };
        return Some(Filesystem {
            kind,
            uuid: Some(uuid(&ext[104..120])),
            label: text(&ext[120..136]),
        });
    }

    // XFS: its superblock is the first block, with its UUID and label.
    if &start[..4] == b"XFSB" {
        return Some(Filesystem {
            kind: "xfs",
            uuid: Some(uuid(&start[32..48])),
            label: text(&start[108..120]),
        });
    }

    // FAT32, then FAT12 and 16: the boot sector names its type, with a
    // volume ID, written as XXXX-XXXX, and a label.
    let fat = |at: usize| {
        let id = u32::from_le_bytes(start[at..at + 4].try_into().ok()?);
        Some(format!("{:04X}-{:04X}", id >> 16, id & 0xffff))
    };
    if &start[82..87] == b"FAT32" {
        return Some(Filesystem {
            kind: "vfat",
            uuid: fat(67),
            label: text(&start[71..82]).filter(|label| label != "NO NAME"),
        });
    }
    if &start[54..57] == b"FAT" {
        return Some(Filesystem {
            kind: "vfat",
            uuid: fat(39),
            label: text(&start[43..54]).filter(|label| label != "NO NAME"),
        });
    }

    // Swap: its signature ends the first 4 KiB page, and its UUID and
    // label sit 1 KiB in.
    if &start[4086..4096] == b"SWAPSPACE2" {
        return Some(Filesystem {
            kind: "swap",
            uuid: Some(uuid(&start[1024 + 12..1024 + 28])),
            label: text(&start[1024 + 28..1024 + 44]),
        });
    }
    None
}

fn read(file: &mut File, at: u64, len: usize) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(at))?;
    let mut buf = vec![0; len];
    file.read_exact(&mut buf)?;
    Ok(buf)
}

/// 16 bytes as a UUID, in the order they're stored.
fn uuid(bytes: &[u8]) -> String {
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// A GUID as GPT stores it, with its first three fields little-endian.
fn guid(bytes: &[u8]) -> String {
    let mut ordered = bytes.to_vec();
    ordered[..4].reverse();
    ordered[4..6].reverse();
    ordered[6..8].reverse();
    uuid(&ordered)
}
