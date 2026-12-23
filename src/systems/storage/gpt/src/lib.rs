// SPDX-License-Identifier: MPL-2.0

//! A disk's GUID partition table, as UEFI defines it: a protective MBR in
//! block 0, the primary header in block 1 and its partition entries after
//! it, and a backup of both at the disk's end, entries then header in the
//! last block.
//!
//! An image is written smaller than the disk it goes on, so the backup
//! sits where the image ended, not where the disk does. [`grow`] moves the
//! backup to the disk's end and stretches one partition, which must be the
//! last on the disk, to meet it, as `growpart` does. Nothing else moves, and
//! nothing ever shrinks.
//!
//! It writes so that a crash at any point leaves a whole table: the new
//! backup at the disk's end first, which UEFI and Linux look for there when
//! the primary is broken; then the primary's entries, then its header.
//! Running it again finishes what a crash cut short, making the primary
//! again from the backup where it has to.

#[cfg(test)]
mod tests;

use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
};

/// The smallest header UEFI allows; one may be larger, up to a block.
const HEADER: usize = 92;

/// What became of the partition [`grow`] was asked to grow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grown {
    /// Its number, counting from 1, as in `vda4`.
    pub number: u32,
    /// Where it starts, in bytes, as before.
    pub start: u64,
    /// How long it is now, in bytes.
    pub length: u64,
}

/// Grows the partition labeled `label` on `disk`, whose logical blocks
/// are `block` bytes and which is `size` bytes long, to the disk's end,
/// and puts the backup table there. Gives `None` when it already reaches
/// it and the backup is in place. Refuses a disk with neither a valid
/// primary table nor a valid backup at its end, a label no partition has,
/// or a partition that isn't the last.
pub fn grow(disk: &mut File, block: u64, size: u64, label: &str) -> io::Result<Option<Grown>> {
    let invalid = |why: &str| io::Error::new(io::ErrorKind::InvalidData, why.to_owned());
    let block_bytes = usize::try_from(block).map_err(|_| invalid("a block too large"))?;
    if block_bytes < 512 || !block_bytes.is_power_of_two() {
        return Err(invalid(
            "a logical block that isn't a power of two from 512",
        ));
    }

    // The primary table, or, where a crash or anything else broke it, the
    // backup at the disk's end, which then makes the primary again.
    let blocks = size / block;
    let (header, mut entries, primary) = match table(disk, block, 1) {
        Ok((header, entries)) => (header, entries, true),
        Err(broken) => match table(disk, block, blocks.saturating_sub(1)) {
            Ok((header, entries)) => (header, entries, false),
            Err(_) => return Err(broken),
        },
    };
    let (count, entry_size) = (u32_at(&header, 80) as usize, u32_at(&header, 84) as usize);
    // The primary's entries are where its header says, or, made again from
    // the backup, in block 2, right after it, as UEFI puts them.
    let entries_at = if primary { u64_at(&header, 72) } else { 2 };

    // The partition, and that none ends after it.
    let used = |entry: &[u8]| entry[..16].iter().any(|&b| b != 0);
    let named = |entry: &[u8]| {
        let units: Vec<u16> = entry[56..128]
            .chunks(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .take_while(|&unit| unit != 0)
            .collect();
        String::from_utf16_lossy(&units) == label
    };
    let at = entries
        .chunks(entry_size)
        .position(|entry| used(entry) && named(entry))
        .ok_or_else(|| invalid(&format!("no partition labeled {label}")))?;
    let entry = &entries[at * entry_size..][..entry_size];
    let (first, last) = (u64_at(entry, 32), u64_at(entry, 40));
    if entries
        .chunks(entry_size)
        .any(|other| used(other) && u64_at(other, 40) > last)
    {
        return Err(invalid(&format!("{label} isn't the disk's last partition")));
    }

    // Where the backup goes, and the last block a partition may use.
    let entry_blocks = (count * entry_size).div_ceil(block_bytes) as u64;
    let backup_entries = blocks
        .checked_sub(1 + entry_blocks)
        .ok_or_else(|| invalid("a disk smaller than its own table"))?;
    let last_usable = backup_entries - 1;
    if last_usable < last {
        return Err(invalid(&format!("{label} ends past the disk's end")));
    }
    if primary && last == last_usable && u64_at(&header, 32) == blocks - 1 {
        return Ok(None);
    }

    entries[at * entry_size + 40..][..8].copy_from_slice(&last_usable.to_le_bytes());
    let entries_crc = crc32(&entries);
    let header_for = |own: u64, other: u64, entries_at: u64| {
        let mut header = header.clone();
        header[24..32].copy_from_slice(&own.to_le_bytes());
        header[32..40].copy_from_slice(&other.to_le_bytes());
        header[48..56].copy_from_slice(&last_usable.to_le_bytes());
        header[72..80].copy_from_slice(&entries_at.to_le_bytes());
        header[88..92].copy_from_slice(&entries_crc.to_le_bytes());
        let crc = header_crc(&header);
        header[16..20].copy_from_slice(&crc.to_le_bytes());
        header
    };

    // The backup first, so a crash leaves it whole at the disk's end, then
    // the primary, its header last.
    write(disk, backup_entries * block, &entries)?;
    write(
        disk,
        (blocks - 1) * block,
        &header_for(blocks - 1, 1, backup_entries),
    )?;
    disk.sync_data()?;
    write(disk, entries_at * block, &entries)?;
    disk.sync_data()?;
    write(disk, block, &header_for(1, blocks - 1, entries_at))?;
    disk.sync_data()?;

    // The protective MBR covers the whole disk too, as far as it can count.
    let mut mbr = read(disk, 0, 512)?;
    if mbr[510..512] == [0x55, 0xaa] && mbr[446 + 4] == 0xee {
        let covered = u32::try_from(blocks - 1).unwrap_or(u32::MAX);
        mbr[446 + 12..446 + 16].copy_from_slice(&covered.to_le_bytes());
        write(disk, 0, &mbr)?;
        disk.sync_data()?;
    }

    Ok(Some(Grown {
        number: at as u32 + 1,
        start: first * block,
        length: (last_usable + 1 - first) * block,
    }))
}

/// The header in block `at` and its entries, if both are whole.
fn table(disk: &mut File, block: u64, at: u64) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let invalid = |why: &str| io::Error::new(io::ErrorKind::InvalidData, why.to_owned());
    let block_bytes = block as usize;
    let mut header = read(disk, at * block, block_bytes)?;
    if &header[..8] != b"EFI PART" {
        return Err(invalid("no GPT"));
    }
    let header_size = u32_at(&header, 12) as usize;
    if !(HEADER..=block_bytes).contains(&header_size) {
        return Err(invalid("a GPT header of an unknown size"));
    }
    header.truncate(header_size);
    if u32_at(&header, 16) != header_crc(&header) {
        return Err(invalid("a GPT header whose checksum is wrong"));
    }
    if u64_at(&header, 24) != at {
        return Err(invalid("a GPT header that isn't where it says it is"));
    }
    let (count, entry_size) = (u32_at(&header, 80) as usize, u32_at(&header, 84) as usize);
    if entry_size < 128 || !entry_size.is_multiple_of(8) || count == 0 || count > 1024 {
        return Err(invalid("GPT entries of an unknown size"));
    }
    let entries = read(disk, u64_at(&header, 72) * block, count * entry_size)?;
    if u32_at(&header, 88) != crc32(&entries) {
        return Err(invalid("GPT entries whose checksum is wrong"));
    }
    Ok((header, entries))
}

fn read(disk: &mut File, at: u64, length: usize) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; length];
    disk.seek(SeekFrom::Start(at))?;
    disk.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn write(disk: &mut File, at: u64, bytes: &[u8]) -> io::Result<()> {
    disk.seek(SeekFrom::Start(at))?;
    disk.write_all(bytes)
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("4 bytes"))
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().expect("8 bytes"))
}

/// A header's checksum: over its own size, with the checksum's field zero.
fn header_crc(header: &[u8]) -> u32 {
    let mut zeroed = header.to_vec();
    zeroed[16..20].fill(0);
    crc32(&zeroed)
}

/// CRC-32 as UEFI uses it (IEEE 802.3, reflected).
pub fn crc32(data: &[u8]) -> u32 {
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
