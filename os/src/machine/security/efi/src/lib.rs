// SPDX-License-Identifier: MPL-2.0

//! UEFI variables, through trust, and the boot entries made of them: the
//! boot plugin keeps its slots' entries with them, and the install plugin
//! makes slot A's before the first boot, so it comes through slot A.
//!
//! trust reads and writes them, one at a time with the TPM's commands: on
//! the Jetson both are served by one secure world, and a variable call that
//! overlaps a TPM command can wedge the TPM. efivarfs is trust's; the boot
//! and install plugins may write only the boot variables. Which variables there are is
//! efivarfs' listing, which the kernel keeps and reading calls no firmware.
//! The boot variables are the global vendor's: `Boot####`, each an entry
//! naming a file on a partition; `BootOrder`, the entries to try, in order;
//! and `BootCurrent`, the entry this boot came from.

use std::{
    fs, io,
    sync::{Mutex, OnceLock},
    time::Duration,
};

use store::client::Client;

const EFIVARS: &str = "/sys/firmware/efi/efivars";

/// The UEFI spec's own vendor GUID, for its global variables.
const GLOBAL: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";

/// Kept across power cycles, and seen by boot services and the OS.
const ATTRIBUTES: u32 = 0x7;

/// A boot entry's flag that it may be booted.
const LOAD_OPTION_ACTIVE: u32 = 1;

/// trust, reached once and kept.
fn trust<T>(call: impl FnOnce(&mut Client) -> store::client::Result<T>) -> io::Result<T> {
    static TRUST: OnceLock<Mutex<Client>> = OnceLock::new();
    let client = match TRUST.get() {
        Some(client) => client,
        None => {
            let mut client = Client::connect_waiting(store::TRUST_SOCKET, Duration::from_secs(30))?;
            // A trust stuck behind a wedged TPM fails the call, which is
            // tried again, instead of holding the plugin, and its going
            // back, forever.
            client.set_timeout(Some(Duration::from_secs(10)));
            TRUST.get_or_init(|| Mutex::new(client))
        }
    };
    let mut client = client
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    call(&mut client).map_err(|err| io::Error::other(err.to_string()))
}

/// A global variable's data, or `None` if there is no such variable.
pub fn read(name: &str) -> io::Result<Option<Vec<u8>>> {
    trust(|trust| trust.get_variable(name, GLOBAL)).map(|found| found.map(|(_, data)| data))
}

/// Sets a global variable to `data`, kept across power cycles, and reads
/// it back: firmware that takes a write and keeps something else, or
/// nothing, is an error, never a silent success.
pub fn write(name: &str, data: &[u8]) -> io::Result<()> {
    trust(|trust| trust.set_variable(name, GLOBAL, ATTRIBUTES, data))
        .map_err(|err| io::Error::other(format!("setting {name}: {err}")))?;
    match read(name)? {
        Some(kept) if kept == data => Ok(()),
        kept => Err(io::Error::other(format!(
            "setting {name}: the firmware took {data:02x?} and keeps {kept:02x?}"
        ))),
    }
}

/// A list of entry numbers, as `BootOrder` holds them.
pub fn numbers(data: &[u8]) -> Vec<u16> {
    data.chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect()
}

/// The numbers of every `Boot####` entry there is.
pub fn entries() -> io::Result<Vec<u16>> {
    let suffix = format!("-{GLOBAL}");
    let mut found = Vec::new();
    for entry in fs::read_dir(EFIVARS)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        let Some(number) = name
            .strip_suffix(&suffix)
            .and_then(|name| name.strip_prefix("Boot"))
            .filter(|n| n.len() == 4)
            .and_then(|n| u16::from_str_radix(n, 16).ok())
        else {
            continue;
        };
        found.push(number);
    }
    found.sort_unstable();
    Ok(found)
}

/// A partition, as a boot entry names it.
pub struct Partition {
    /// Its number in the GPT, counting from 1.
    pub number: u32,
    pub start: u64,
    pub blocks: u64,
    /// Its unique GUID, `partuuid`.
    pub uuid: String,
}

/// A boot entry: `description`, booting `file` on `partition`.
pub fn load_option(description: &str, partition: &Partition, file: &str) -> Vec<u8> {
    // The hard drive node: the partition by number, place and GUID.
    let mut path = vec![0x04, 0x01, 42, 0];
    path.extend_from_slice(&partition.number.to_le_bytes());
    path.extend_from_slice(&partition.start.to_le_bytes());
    path.extend_from_slice(&partition.blocks.to_le_bytes());
    path.extend_from_slice(&guid(&partition.uuid));
    path.extend_from_slice(&[2, 2]);
    // The file path node: the file, in UTF-16, ended by a NUL.
    let name = utf16(file);
    let length = u16::try_from(4 + name.len()).expect("a short path");
    path.extend_from_slice(&[0x04, 0x04]);
    path.extend_from_slice(&length.to_le_bytes());
    path.extend_from_slice(&name);
    // The end of the path.
    path.extend_from_slice(&[0x7f, 0xff, 0x04, 0x00]);

    let mut out = LOAD_OPTION_ACTIVE.to_le_bytes().to_vec();
    out.extend_from_slice(
        &u16::try_from(path.len())
            .expect("a short path")
            .to_le_bytes(),
    );
    out.extend_from_slice(&utf16(description));
    out.extend_from_slice(&path);
    out
}

/// The file a boot entry boots, if it names one: the file path node of its
/// device path.
pub fn entry_file(option: &[u8]) -> Option<String> {
    let node = node(option, (0x04, 0x04))?;
    let units: Vec<u16> = node
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .take_while(|&unit| unit != 0)
        .collect();
    Some(String::from_utf16_lossy(&units))
}

/// The unique GUID of the partition a boot entry names, as its hard drive
/// node holds it.
pub fn entry_partition(option: &[u8]) -> Option<[u8; 16]> {
    node(option, (0x04, 0x01))?.get(20..36)?.try_into().ok()
}

/// The data of the first node of `kind` in a boot entry's device path.
fn node(option: &[u8], kind: (u8, u8)) -> Option<&[u8]> {
    let path_length = u16::from_le_bytes(option.get(4..6)?.try_into().ok()?) as usize;
    // The description: UTF-16 up to its NUL.
    let mut at = 6;
    while option.get(at..at + 2)? != [0, 0] {
        at += 2;
    }
    let mut path = option.get(at + 2..at + 2 + path_length)?;
    while path.len() >= 4 {
        let length = u16::from_le_bytes([path[2], path[3]]) as usize;
        if length < 4 || length > path.len() {
            return None;
        }
        if (path[0], path[1]) == kind {
            return Some(&path[4..length]);
        }
        path = &path[length..];
    }
    None
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// A GUID as UEFI stores it: the first three fields little-endian.
pub fn guid(uuid: &str) -> [u8; 16] {
    let hex: Vec<u8> = uuid.bytes().filter(u8::is_ascii_hexdigit).collect();
    let mut out = [0u8; 16];
    for (i, pair) in hex.chunks(2).take(16).enumerate() {
        let text = std::str::from_utf8(pair).unwrap_or("00");
        out[i] = u8::from_str_radix(text, 16).unwrap_or(0);
    }
    out[..4].reverse();
    out[4..6].reverse();
    out[6..8].reverse();
    out
}

/// A GUID as text, `partuuid`'s form, from the bytes UEFI and the GPT store
/// it in: the inverse of [`guid`].
pub fn uuid(bytes: &[u8; 16]) -> String {
    let mut b = *bytes;
    b[..4].reverse();
    b[4..6].reverse();
    b[6..8].reverse();
    let hex: String = b.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// Every entry naming `file`, and whether it's on the EFI partition whose
/// unique GUID is `esp`, as a boot entry holds it.
pub fn entries_for(file: &str, esp: &[u8; 16]) -> io::Result<Vec<(u16, bool)>> {
    let mut found = Vec::new();
    for number in entries()? {
        let Some(option) = read(&format!("Boot{number:04X}"))? else {
            continue;
        };
        if entry_file(&option).is_some_and(|named| named.eq_ignore_ascii_case(file)) {
            found.push((number, entry_partition(&option).as_ref() == Some(esp)));
        }
    }
    Ok(found)
}

/// The entry that boots `file` from the EFI partition `esp`. One naming the
/// file on another partition, as an earlier install of this disk or another
/// disk left, isn't it: the firmware can't find it.
pub fn entry_for(file: &str, esp: &[u8; 16]) -> io::Result<Option<u16>> {
    Ok(entries_for(file, esp)?
        .into_iter()
        .find_map(|(number, ours)| ours.then_some(number)))
}

/// An entry naming `file` on another partition than `esp`, for a new one
/// to take its number instead of leaving it behind.
pub fn stale_entry_for(file: &str, esp: &[u8; 16]) -> io::Result<Option<u16>> {
    Ok(entries_for(file, esp)?
        .into_iter()
        .find_map(|(number, ours)| (!ours).then_some(number)))
}

/// An entry number no entry has.
pub fn free_entry() -> io::Result<u16> {
    let taken = entries()?;
    (0..=0xffff)
        .find(|n| !taken.contains(n))
        .ok_or_else(|| io::Error::other("every boot entry number is taken"))
}

/// The entry `description` that boots `file` from `partition`: the one
/// there already, else a stale one's number pointed at it, else a free one.
/// Another device's entries are left as they are. Whether it was made.
pub fn slot_entry(description: &str, partition: &Partition, file: &str) -> io::Result<(u16, bool)> {
    let esp = guid(&partition.uuid);
    if let Some(entry) = entry_for(file, &esp)? {
        return Ok((entry, false));
    }
    let entry = match stale_entry_for(file, &esp)? {
        Some(stale) => stale,
        None => free_entry()?,
    };
    write(
        &format!("Boot{entry:04X}"),
        &load_option(description, partition, file),
    )?;
    Ok((entry, true))
}

/// Removes a global variable, as a write of no data does, and checks it's
/// gone.
pub fn remove(name: &str) -> io::Result<()> {
    trust(|trust| trust.set_variable(name, GLOBAL, ATTRIBUTES, &[]))
        .map_err(|err| io::Error::other(format!("removing {name}: {err}")))?;
    match read(name)? {
        None => Ok(()),
        Some(_) => Err(io::Error::other(format!(
            "removing {name}: the firmware keeps it"
        ))),
    }
}

/// A boot entry as the firmware keeps it: its number, label, and where it
/// boots from, as far as its device path names a partition and a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub number: u16,
    pub label: String,
    /// The partition's unique GUID, its number, start and size in blocks.
    pub partition: Option<([u8; 16], u32, u64, u64)>,
    pub file: Option<String>,
}

/// Every boot entry there is, read.
pub fn listed() -> io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    for number in entries()? {
        if let Some(option) = read(&format!("Boot{number:04X}"))? {
            out.push(entry(number, &option));
        }
    }
    Ok(out)
}

/// The entry `number` whose load option is `option`.
pub fn entry(number: u16, option: &[u8]) -> Entry {
    let label = option
        .get(6..)
        .map(|rest| {
            let units: Vec<u16> = rest
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .take_while(|&unit| unit != 0)
                .collect();
            String::from_utf16_lossy(&units)
        })
        .unwrap_or_default();
    let partition = node(option, (0x04, 0x01)).and_then(|hd| {
        Some((
            hd.get(20..36)?.try_into().ok()?,
            u32::from_le_bytes(hd.get(0..4)?.try_into().ok()?),
            u64::from_le_bytes(hd.get(4..12)?.try_into().ok()?),
            u64::from_le_bytes(hd.get(12..20)?.try_into().ok()?),
        ))
    });
    Entry {
        number,
        label,
        partition,
        file: entry_file(option),
    }
}

/// The default file firmware boots from a disk with no entry of its own,
/// as UEFI names it for arm64.
pub const DEFAULT_FILE: &str = "\\EFI\\BOOT\\BOOTAA64.EFI";

/// Of `entries`, those for this disk that aren't `keep`, its slots': each
/// booting from its EFI partition (`esp`: GUID, number, start, size), or
/// from one where it is that no longer exists anywhere (`present` holds
/// every partition GUID the node has), as an earlier install of this disk
/// left. The firmware's own entry for the disk, booting the default file
/// (or naming no file, which means it), stays: firmware makes it again on
/// its own, and the default file is the committed slot's copy, kept so a
/// node boots after its firmware forgets its entries. An entry for another
/// partition that exists, or naming none (a device, the network), is
/// another device's, and stays.
pub fn strays<'a>(
    entries: &'a [Entry],
    esp: &([u8; 16], u32, u64, u64),
    present: &[[u8; 16]],
    keep: &[u16],
) -> Vec<&'a Entry> {
    entries
        .iter()
        .filter(|entry| !keep.contains(&entry.number))
        .filter(|entry| {
            entry
                .file
                .as_deref()
                .is_some_and(|file| !file.eq_ignore_ascii_case(DEFAULT_FILE))
        })
        .filter(|entry| match &entry.partition {
            Some((guid, number, start, size)) => {
                guid == &esp.0
                    || (!present.contains(guid)
                        && (number, start, size) == (&esp.1, &esp.2, &esp.3))
            }
            None => false,
        })
        .collect()
}

/// Takes `gone` out of `BootOrder`, writing it only if it held one.
pub fn unorder(gone: &[u16]) -> io::Result<()> {
    let Some(order) = read("BootOrder")? else {
        return Ok(());
    };
    let order = numbers(&order);
    if !order.iter().any(|number| gone.contains(number)) {
        return Ok(());
    }
    let kept: Vec<u8> = order
        .into_iter()
        .filter(|number| !gone.contains(number))
        .flat_map(u16::to_le_bytes)
        .collect();
    write("BootOrder", &kept)
}

/// Puts `entry` first in `BootOrder`, the rest in their order: whether it
/// had to move.
pub fn first(entry: u16) -> io::Result<bool> {
    let mut order = read("BootOrder")?
        .map(|data| numbers(&data))
        .unwrap_or_default();
    if order.first() == Some(&entry) {
        return Ok(false);
    }
    order.retain(|number| *number != entry);
    order.insert(0, entry);
    let data: Vec<u8> = order.iter().flat_map(|n| n.to_le_bytes()).collect();
    write("BootOrder", &data)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    /// Only this disk's entries that aren't its slots go: its EFI
    /// partition's, and one left by an earlier install where it is now;
    /// another partition's that exists, and one naming none, stay.
    #[test]
    fn only_this_disks_other_entries_are_strays() {
        let esp = ([1; 16], 1, 2048, 524_288);
        let entry = |number, partition| super::Entry {
            number,
            label: format!("entry {number}"),
            partition,
            file: Some(format!("\\EFI\\NODE\\{number}.EFI")),
        };
        let firmware = |number, file: Option<&str>| super::Entry {
            number,
            label: "UEFI OS".to_owned(),
            partition: Some(esp),
            file: file.map(str::to_owned),
        };
        let entries = [
            entry(0, Some(esp)),
            entry(1, Some(esp)),
            firmware(7, Some("\\efi\\boot\\bootaa64.efi")),
            firmware(8, None),
            entry(2, Some(([2; 16], 1, 2048, 524_288))),
            entry(3, None),
            entry(4, Some(esp)),
            entry(5, Some(([3; 16], 1, 2048, 524_288))),
            entry(6, Some(([4; 16], 2, 4096, 100))),
        ];
        // Slots A (0) and B (4); 1 a stale entry for this disk; 7 and 8
        // the firmware's own for its default file, which stay; 2
        // another disk's, there; 3 the network's; 5 an earlier install's
        // where this one is; 6 gone, but not where ours is.
        let present = [[1; 16], [2; 16]];
        let strays: Vec<u16> = super::strays(&entries, &esp, &present, &[0, 4])
            .iter()
            .map(|entry| entry.number)
            .collect();
        assert_eq!(strays, [1, 5]);
        assert!(super::strays(&entries, &esp, &present, &[0, 1, 4, 5]).is_empty());
    }

    /// An entry's label and where it boots read back from its load option.
    #[test]
    fn an_entry_reads_back_its_label_partition_and_file() {
        let partition = super::Partition {
            number: 1,
            start: 2048,
            blocks: 524_288,
            uuid: "c12a7328-f81f-11d2-ba4b-00a0c93ec93b".to_owned(),
        };
        let file = "\\EFI\\NODE\\A.EFI";
        let option = super::load_option("Slot A", &partition, file);
        let entry = super::entry(7, &option);
        assert_eq!(entry.label, "Slot A");
        assert_eq!(entry.file.as_deref(), Some(file));
        assert_eq!(
            entry.partition,
            Some((super::guid(&partition.uuid), 1, 2048, 524_288))
        );
    }

    /// A GUID as text and as UEFI stores it, each the other's inverse.
    #[test]
    fn a_guid_reads_back_as_its_text() {
        let text = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";
        let bytes = super::guid(text);
        assert_eq!(&bytes[..4], &[0x28, 0x73, 0x2a, 0xc1]);
        assert_eq!(super::uuid(&bytes), text);
    }

    /// A slot's entry names its file and partition, and reads back as
    /// such.
    #[test]
    fn a_slot_entry_names_its_file_and_partition() {
        let partition = super::Partition {
            number: 1,
            start: 2048,
            blocks: 524_288,
            uuid: "0f3a7c2e-1b4d-4e5f-8a9b-0c1d2e3f4a5b".to_owned(),
        };
        let option = super::load_option("Slot A", &partition, "\\EFI\\NODE\\A.EFI");
        assert_eq!(
            super::entry_file(&option).as_deref(),
            Some("\\EFI\\NODE\\A.EFI")
        );
        assert_eq!(
            super::entry_partition(&option),
            Some(super::guid(&partition.uuid))
        );
    }

    /// The boot menu's cleanup takes only this disk's own leftovers: an
    /// entry booting from its EFI partition, or from one that no longer
    /// exists where its EFI partition is (an earlier install of it), and
    /// never the slots kept, the default file, another partition that
    /// exists, or an entry naming no partition or no file.
    #[test]
    fn strays_are_this_disks_leftovers_alone() {
        let esp = ([1u8; 16], 1, 2048, 524_288);
        let elsewhere = [2u8; 16];
        let gone = [3u8; 16];
        let entry = |number: u16,
                     partition: Option<([u8; 16], u32, u64, u64)>,
                     file: Option<&str>| super::Entry {
            number,
            label: format!("entry {number}"),
            partition,
            file: file.map(str::to_owned),
        };
        let entries = [
            // A slot, kept.
            entry(0x0001, Some(esp), Some("\\EFI\\NODE\\A.EFI")),
            // This disk's: another file on its EFI partition.
            entry(0x0002, Some(esp), Some("\\EFI\\NODE\\OLD.EFI")),
            // The default file on it, as firmware makes it: stays, in any case.
            entry(0x0003, Some(esp), Some("\\efi\\boot\\bootaa64.efi")),
            // No file, which means the default: stays.
            entry(0x0004, Some(esp), None),
            // An earlier install of this disk: a partition gone, where ours is.
            entry(
                0x0005,
                Some((gone, 1, 2048, 524_288)),
                Some("\\EFI\\NODE\\A.EFI"),
            ),
            // A partition gone, but not where ours is: another disk's, stays.
            entry(
                0x0006,
                Some((gone, 1, 4096, 524_288)),
                Some("\\EFI\\NODE\\A.EFI"),
            ),
            // Another partition that exists, where ours is: stays.
            entry(
                0x0007,
                Some((elsewhere, 1, 2048, 524_288)),
                Some("\\EFI\\NODE\\A.EFI"),
            ),
            // A device or the network, naming no partition: stays.
            entry(0x0008, None, Some("\\EFI\\NODE\\A.EFI")),
        ];
        let present = [esp.0, elsewhere];
        let strays: Vec<u16> = super::strays(&entries, &esp, &present, &[0x0001])
            .iter()
            .map(|entry| entry.number)
            .collect();
        assert_eq!(strays, [0x0002, 0x0005]);
        // Nothing kept: the slot's own entry is this disk's too.
        let strays: Vec<u16> = super::strays(&entries, &esp, &present, &[])
            .iter()
            .map(|entry| entry.number)
            .collect();
        assert_eq!(strays, [0x0001, 0x0002, 0x0005]);
    }
}
