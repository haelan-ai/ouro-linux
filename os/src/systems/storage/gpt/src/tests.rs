// SPDX-License-Identifier: MPL-2.0

use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::PathBuf,
};

use super::{Grown, crc32, grow, header_crc, u32_at, u64_at};

const BLOCK: u64 = 512;
const MIB: u64 = 1 << 20;

fn scratch(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("gpt-{}-{test}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir.join("disk.img")
}

/// An image `size` bytes long with boot, state and models, in that order,
/// `models` from 3 MiB to the end, and its GPT as an installer writes it.
fn image(test: &str, size: u64) -> PathBuf {
    let path = scratch(test);
    let blocks = size / BLOCK;
    let last_usable = blocks - 34;
    let mut entries = vec![0u8; 128 * 128];
    let parts = [
        (2048, 4095, "boot"),
        (4096, 6143, "state"),
        (6144, last_usable, "models"),
    ];
    for (at, (first, last, name)) in parts.iter().enumerate() {
        let entry = &mut entries[at * 128..][..128];
        entry[..16].fill(0x11);
        entry[16..32].fill(at as u8 + 1);
        entry[32..40].copy_from_slice(&u64::to_le_bytes(*first));
        entry[40..48].copy_from_slice(&u64::to_le_bytes(*last));
        for (i, unit) in name.encode_utf16().enumerate() {
            entry[56 + 2 * i..58 + 2 * i].copy_from_slice(&unit.to_le_bytes());
        }
    }
    let header = |own: u64, other: u64, entries_at: u64| {
        let mut header = vec![0u8; 92];
        header[..8].copy_from_slice(b"EFI PART");
        header[8..12].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        header[12..16].copy_from_slice(&92u32.to_le_bytes());
        header[24..32].copy_from_slice(&own.to_le_bytes());
        header[32..40].copy_from_slice(&other.to_le_bytes());
        header[40..48].copy_from_slice(&34u64.to_le_bytes());
        header[48..56].copy_from_slice(&last_usable.to_le_bytes());
        header[72..80].copy_from_slice(&entries_at.to_le_bytes());
        header[80..84].copy_from_slice(&128u32.to_le_bytes());
        header[84..88].copy_from_slice(&128u32.to_le_bytes());
        header[88..92].copy_from_slice(&crc32(&entries).to_le_bytes());
        let crc = header_crc(&header);
        header[16..20].copy_from_slice(&crc.to_le_bytes());
        header
    };
    let mut mbr = [0u8; 512];
    mbr[446 + 4] = 0xee;
    mbr[446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes());
    mbr[446 + 12..446 + 16].copy_from_slice(&((blocks - 1) as u32).to_le_bytes());
    mbr[510] = 0x55;
    mbr[511] = 0xaa;

    let mut disk = File::create(&path).unwrap();
    disk.set_len(size).unwrap();
    let mut put = |at: u64, bytes: &[u8]| {
        disk.seek(SeekFrom::Start(at * BLOCK)).unwrap();
        disk.write_all(bytes).unwrap();
    };
    put(0, &mbr);
    put(1, &header(1, blocks - 1, 2));
    put(2, &entries);
    put(blocks - 33, &entries);
    put(blocks - 1, &header(blocks - 1, 1, blocks - 33));
    path
}

fn open(path: &PathBuf) -> File {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap()
}

fn block_at(disk: &mut File, at: u64, length: usize) -> Vec<u8> {
    let mut bytes = vec![0; length];
    disk.seek(SeekFrom::Start(at * BLOCK)).unwrap();
    disk.read_exact(&mut bytes).unwrap();
    bytes
}

/// Checks the header at `at` and its entries as UEFI would, and gives the
/// header, its entries, and the entry labeled `models`'s first and last
/// blocks.
fn whole(disk: &mut File, at: u64) -> (Vec<u8>, Vec<u8>) {
    let header = block_at(disk, at, 92);
    assert_eq!(&header[..8], b"EFI PART");
    assert_eq!(u32_at(&header, 16), header_crc(&header), "header at {at}");
    assert_eq!(u64_at(&header, 24), at);
    let entries = block_at(disk, u64_at(&header, 72), 128 * 128);
    assert_eq!(u32_at(&header, 88), crc32(&entries), "entries of {at}");
    (header, entries)
}

#[test]
fn the_last_partition_and_the_backup_move_to_the_disks_end() {
    let path = image("grow", 8 * MIB);
    let mut disk = open(&path);
    disk.set_len(64 * MIB).unwrap();
    let blocks = 64 * MIB / BLOCK;

    let grown = grow(&mut disk, BLOCK, 64 * MIB, "models").unwrap();
    assert_eq!(
        grown,
        Some(Grown {
            number: 3,
            start: 6144 * BLOCK,
            length: (blocks - 34 - 6144 + 1) * BLOCK,
        })
    );

    let (primary, entries) = whole(&mut disk, 1);
    let (backup, backup_entries) = whole(&mut disk, blocks - 1);
    assert_eq!(u64_at(&primary, 32), blocks - 1);
    assert_eq!(u64_at(&backup, 32), 1);
    assert_eq!(u64_at(&backup, 72), blocks - 33);
    assert_eq!(u64_at(&primary, 48), blocks - 34);
    assert_eq!(entries, backup_entries);
    // models reaches the end; the others haven't moved.
    assert_eq!(u64_at(&entries, 2 * 128 + 40), blocks - 34);
    assert_eq!(u64_at(&entries, 40), 4095);
    assert_eq!(u64_at(&entries, 128 + 40), 6143);
    let mbr = block_at(&mut disk, 0, 512);
    assert_eq!(u32_at(&mbr, 446 + 12) as u64, blocks - 1);

    // Done is done.
    assert_eq!(grow(&mut disk, BLOCK, 64 * MIB, "models").unwrap(), None);
}

#[test]
fn a_disk_the_image_fills_is_left_alone() {
    let path = image("same", 8 * MIB);
    let mut disk = open(&path);
    let before = fs::read(&path).unwrap();
    assert_eq!(grow(&mut disk, BLOCK, 8 * MIB, "models").unwrap(), None);
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn a_crash_before_the_primary_leaves_a_table_and_running_again_finishes() {
    let path = image("crash", 8 * MIB);
    let mut disk = open(&path);
    let old_primary = block_at(&mut disk, 1, 512);
    let old_entries = block_at(&mut disk, 2, 128 * 128);
    disk.set_len(64 * MIB).unwrap();
    let blocks = 64 * MIB / BLOCK;
    grow(&mut disk, BLOCK, 64 * MIB, "models").unwrap().unwrap();

    // As if the power went after the backup was written: the old primary
    // is whole, and so is the new backup at the end.
    disk.seek(SeekFrom::Start(BLOCK)).unwrap();
    disk.write_all(&old_primary).unwrap();
    disk.seek(SeekFrom::Start(2 * BLOCK)).unwrap();
    disk.write_all(&old_entries).unwrap();
    whole(&mut disk, 1);
    whole(&mut disk, blocks - 1);
    assert!(
        grow(&mut disk, BLOCK, 64 * MIB, "models")
            .unwrap()
            .is_some()
    );
    whole(&mut disk, 1);

    // And after the entries but before the header: the primary is broken,
    // the backup at the end isn't, and the next run makes the primary
    // again from it.
    disk.seek(SeekFrom::Start(BLOCK)).unwrap();
    disk.write_all(&old_primary).unwrap();
    let (backup, backup_entries) = whole(&mut disk, blocks - 1);
    assert!(
        grow(&mut disk, BLOCK, 64 * MIB, "models")
            .unwrap()
            .is_some()
    );
    let (primary, entries) = whole(&mut disk, 1);
    assert_eq!(entries, backup_entries);
    assert_eq!(u64_at(&primary, 32), blocks - 1);
    assert_eq!(u64_at(&backup, 48), u64_at(&primary, 48));
    assert_eq!(grow(&mut disk, BLOCK, 64 * MIB, "models").unwrap(), None);
}

#[test]
fn only_the_last_partition_grows() {
    let path = image("middle", 8 * MIB);
    let mut disk = open(&path);
    disk.set_len(64 * MIB).unwrap();
    let err = grow(&mut disk, BLOCK, 64 * MIB, "state").unwrap_err();
    assert!(err.to_string().contains("isn't the disk's last"), "{err}");
    let err = grow(&mut disk, BLOCK, 64 * MIB, "swap").unwrap_err();
    assert!(
        err.to_string().contains("no partition labeled swap"),
        "{err}"
    );
}

#[test]
fn a_disk_without_a_table_is_refused() {
    let path = scratch("blank");
    File::create(&path).unwrap().set_len(8 * MIB).unwrap();
    let mut disk = open(&path);
    assert!(grow(&mut disk, BLOCK, 8 * MIB, "models").is_err());
}

#[test]
fn crc32_matches_the_standard_check_value() {
    assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
}
