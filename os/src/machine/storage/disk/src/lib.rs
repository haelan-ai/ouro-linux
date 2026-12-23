// SPDX-License-Identifier: MPL-2.0

//! Which disk the node booted from, and whether a partition is on it, by
//! what the firmware and the kernel say, never by what another program
//! published: the UEFI stub records the partition it was started from as
//! `NodeBootPartition` (`<number> <start> <size>`, in the disk's logical
//! blocks), and the kernel's `/sys` gives every partition's number, start,
//! size, disk and GPT name. A partition on any other disk, such as a USB
//! stick's labeled `state`, is never opened, encrypted or grown.

use std::{fs, path::Path};

/// Where the stub's variable is, in efivarfs: four bytes of attributes,
/// then its text.
pub const VARIABLE: &str =
    "/sys/firmware/efi/efivars/NodeBootPartition-6e6f6465-6274-4b9a-9a53-747562706172";

/// The partition's unique GUID the stub recorded, as systemd's stub does:
/// four bytes of attributes, then the GUID as UTF-16 text.
pub const LOADER_VARIABLE: &str =
    "/sys/firmware/efi/efivars/LoaderDevicePartUUID-4a67b082-0a4c-41cf-b6c7-440b29bb8c4f";

/// Where init says which disk the node booted from, once it knows, for a
/// program that can't read whole disks to check (the TEE's supplicant): the
/// disk's name, or `none`. init writes it before any such program starts,
/// as root, in a directory where no other program can replace it.
pub const RESOLVED: &str = "/run/node/run/boot-disk";

/// The kernel's block devices.
pub const BLOCK: &str = "/sys/class/block";

/// The boot disk as init found it (`RESOLVED`): `None` until init has
/// said, `Some(None)` when there's none, as on a network boot.
pub fn resolved() -> Option<Option<String>> {
    let text = fs::read_to_string(RESOLVED).ok()?;
    match text.trim() {
        "" => None,
        "none" => Some(None),
        disk => Some(Some(disk.to_owned())),
    }
}

/// The partition GUID the stub recorded, upper case, from the variable's
/// bytes.
pub fn recorded_guid(variable: &[u8]) -> Option<String> {
    let units: Vec<u16> = variable
        .get(4..)?
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|unit| *unit != 0)
        .collect();
    let text = String::from_utf16(&units).ok()?.to_uppercase();
    (text.len() == 36).then_some(text)
}

/// The unique GUID of partition `number` in the GPT at the start of
/// `disk`, a device, upper case as the stub writes it: the header at the
/// disk's second logical block names where the entries are and how long
/// each is; an entry's bytes 16..32 are its unique GUID, mixed-endian.
pub fn partition_guid(disk: &Path, logical: u64, number: u32) -> Option<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = fs::File::open(disk).ok()?;
    let mut header = [0u8; 92];
    file.seek(SeekFrom::Start(logical)).ok()?;
    file.read_exact(&mut header).ok()?;
    if &header[..8] != b"EFI PART" {
        return None;
    }
    let entries = u64::from_le_bytes(header[72..80].try_into().ok()?);
    let count = u32::from_le_bytes(header[80..84].try_into().ok()?);
    let size = u64::from(u32::from_le_bytes(header[84..88].try_into().ok()?));
    if number == 0 || number > count || size < 128 {
        return None;
    }
    let mut entry = vec![0u8; size as usize];
    file.seek(SeekFrom::Start(
        entries * logical + u64::from(number - 1) * size,
    ))
    .ok()?;
    file.read_exact(&mut entry).ok()?;
    let g = &entry[16..32];
    Some(format!(
        "{:02X}{:02X}{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}",
        g[3],
        g[2],
        g[1],
        g[0],
        g[5],
        g[4],
        g[7],
        g[6],
        g[8],
        g[9],
        g[10],
        g[11],
        g[12],
        g[13],
        g[14],
        g[15]
    ))
}

/// The boot partition the stub recorded, from the variable's bytes.
pub fn recorded(variable: &[u8]) -> Option<(u32, u64, u64)> {
    let text = std::str::from_utf8(variable.get(4..)?).ok()?;
    let mut numbers = text.trim_end_matches('\0').split(' ');
    let number = numbers.next()?.parse().ok()?;
    let start = numbers.next()?.parse().ok()?;
    let size = numbers.next()?.parse().ok()?;
    numbers.next().is_none().then_some((number, start, size))
}

/// The disk holding the partition `(number, start, size)`, from `block`,
/// the kernel's `/sys/class/block`: each partition whose number, start and
/// size, in 512-byte sectors, match, scaled by its disk's logical block
/// size, and, given `guid`, whose unique GUID in its disk's GPT (read from
/// `devices`, `/dev`) is it. `None` if none does, or more than one, which
/// would be ambiguous.
pub fn holding(
    block: &Path,
    (number, start, size): (u32, u64, u64),
    guid: Option<&str>,
    devices: &Path,
) -> Option<String> {
    let read = |path: &Path| {
        fs::read_to_string(path)
            .ok()
            .map(|text| text.trim().to_owned())
    };
    let mut found = Vec::new();
    for entry in fs::read_dir(block).ok()?.flatten() {
        let dir = entry.path();
        if read(&dir.join("partition")).and_then(|n| n.parse::<u32>().ok()) != Some(number) {
            continue;
        }
        let Some(disk) = disk_of(block, &entry.file_name().to_string_lossy()) else {
            continue;
        };
        let Some(blocks) = read(&block.join(&disk).join("queue/logical_block_size"))
            .and_then(|b| b.parse::<u64>().ok())
        else {
            continue;
        };
        let sectors = |name: &str| read(&dir.join(name)).and_then(|s| s.parse::<u64>().ok());
        if sectors("start").map(|s| s * 512) == Some(start * blocks)
            && sectors("size").map(|s| s * 512) == Some(size * blocks)
            && guid.is_none_or(|guid| {
                partition_guid(&devices.join(&disk), blocks, number).as_deref() == Some(guid)
            })
        {
            found.push(disk);
        }
    }
    (found.len() == 1).then(|| found.remove(0))
}

/// The disk a partition, by its name such as `vda2`, is on, as the kernel
/// lays `/sys` out: the partition's directory is inside its disk's.
pub fn disk_of(block: &Path, partition: &str) -> Option<String> {
    let real = fs::canonicalize(block.join(partition)).ok()?;
    let parent = real.parent()?;
    parent
        .join("queue")
        .exists()
        .then(|| parent.file_name().map(|n| n.to_string_lossy().into_owned()))
        .flatten()
}

/// A partition's GPT name, as the kernel read it (`PARTNAME` in its
/// uevent), by its name, such as `vda2`.
pub fn name(block: &Path, partition: &str) -> Option<String> {
    fs::read_to_string(block.join(partition).join("uevent"))
        .ok()?
        .lines()
        .find_map(|line| line.strip_prefix("PARTNAME=").map(str::to_owned))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `/sys` of `disks`, each `(name, block size, partitions)`, each
    /// partition `(number, start, size, GPT name)` in sectors.
    /// A partition, `(number, start, size, GPT name)` in sectors.
    type Part<'a> = (u32, u64, u64, &'a str);

    fn sys(name: &str, disks: &[(&str, u64, &[Part])]) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("volumes-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let devices = root.join("devices");
        let block = root.join("class/block");
        fs::create_dir_all(&block).unwrap();
        for (disk, size, partitions) in disks {
            let dir = devices.join(disk);
            fs::create_dir_all(dir.join("queue")).unwrap();
            fs::write(dir.join("queue/logical_block_size"), size.to_string()).unwrap();
            std::os::unix::fs::symlink(&dir, block.join(disk)).unwrap();
            for (number, start, length, label) in *partitions {
                let part = format!("{disk}{number}");
                let pdir = dir.join(&part);
                fs::create_dir_all(&pdir).unwrap();
                fs::write(pdir.join("partition"), number.to_string()).unwrap();
                fs::write(pdir.join("start"), start.to_string()).unwrap();
                fs::write(pdir.join("size"), length.to_string()).unwrap();
                fs::write(
                    pdir.join("uevent"),
                    format!("PARTN={number}\nPARTNAME={label}\n"),
                )
                .unwrap();
                std::os::unix::fs::symlink(&pdir, block.join(&part)).unwrap();
            }
        }
        block
    }

    #[test]
    fn the_boot_disk_is_the_one_holding_the_recorded_partition() {
        let block = sys(
            "boot",
            &[
                (
                    "vda",
                    512,
                    &[(1, 2048, 524288, "boot"), (2, 526336, 131072, "state")],
                ),
                (
                    "sda",
                    512,
                    &[(1, 2048, 1024, "stick"), (2, 4096, 131072, "state")],
                ),
            ],
        );
        assert_eq!(
            recorded(b"\x06\0\0\x001 2048 524288"),
            Some((1, 2048, 524288))
        );
        assert_eq!(
            holding(&block, (1, 2048, 524288), None, Path::new("/dev")).as_deref(),
            Some("vda")
        );
        assert_eq!(disk_of(&block, "vda2").as_deref(), Some("vda"));
        assert_eq!(disk_of(&block, "sda2").as_deref(), Some("sda"));
        assert_eq!(name(&block, "sda2").as_deref(), Some("state"));
        // A 4 KiB-block disk's partition, in its own blocks.
        let nvme = sys("nvme", &[("nvme0n1", 4096, &[(1, 2048, 65536, "boot")])]);
        assert_eq!(
            holding(&nvme, (1, 256, 8192), None, Path::new("/dev")).as_deref(),
            Some("nvme0n1")
        );
        // None, or two that match: no boot disk.
        assert_eq!(holding(&block, (1, 99, 99), None, Path::new("/dev")), None);
        let twins = sys(
            "twins",
            &[
                ("vda", 512, &[(1, 2048, 1024, "boot")]),
                ("vdb", 512, &[(1, 2048, 1024, "boot")]),
            ],
        );
        assert_eq!(
            holding(&twins, (1, 2048, 1024), None, Path::new("/dev")),
            None
        );
        // Told apart by their partitions' unique GUIDs, read from each GPT.
        let devices = twins.parent().unwrap().join("dev");
        fs::create_dir_all(&devices).unwrap();
        let gpt = |unique: [u8; 16]| {
            let mut disk = vec![0u8; 512 * 4];
            disk[512..520].copy_from_slice(b"EFI PART");
            disk[512 + 72..512 + 80].copy_from_slice(&2u64.to_le_bytes());
            disk[512 + 80..512 + 84].copy_from_slice(&1u32.to_le_bytes());
            disk[512 + 84..512 + 88].copy_from_slice(&128u32.to_le_bytes());
            disk[1024 + 16..1024 + 32].copy_from_slice(&unique);
            disk
        };
        let mut a = [0u8; 16];
        a[..4].copy_from_slice(&0x0a0b0c0du32.to_le_bytes());
        fs::write(devices.join("vda"), gpt(a)).unwrap();
        fs::write(devices.join("vdb"), gpt([0x11; 16])).unwrap();
        let wanted = partition_guid(&devices.join("vda"), 512, 1).unwrap();
        assert!(wanted.starts_with("0A0B0C0D-"), "{wanted}");
        assert_eq!(
            holding(&twins, (1, 2048, 1024), Some(&wanted), &devices).as_deref(),
            Some("vda")
        );
        let mut utf16 = vec![6, 0, 0, 0];
        for unit in wanted.to_lowercase().encode_utf16().chain([0]) {
            utf16.extend_from_slice(&unit.to_le_bytes());
        }
        assert_eq!(recorded_guid(&utf16).as_deref(), Some(wanted.as_str()));
        assert_eq!(recorded(b"\x06\0\0\x001 2048"), None);
    }
}
