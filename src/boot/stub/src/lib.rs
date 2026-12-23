// SPDX-License-Identifier: MPL-2.0

//! What the stub works out without the firmware, kept apart from it so it
//! is tested on the host: whether bytes are a device tree, and which
//! partition a device path's hard-drive node names.

#![no_std]
#![forbid(unsafe_code)]

/// A flattened device tree's magic, big-endian at its start.
const FDT_MAGIC: u32 = 0xd00d_feed;

/// How long the device tree at the start of `bytes` is, by its header's
/// `totalsize`, if `bytes` starts with one and holds it whole.
pub fn tree_size(bytes: &[u8]) -> Option<usize> {
    let word = |at: usize| -> Option<u32> {
        Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
    };
    if word(0)? != FDT_MAGIC {
        return None;
    }
    let size = usize::try_from(word(4)?).ok()?;
    // The header alone is 40 bytes.
    (40..=bytes.len()).contains(&size).then_some(size)
}

/// The partition a UEFI device path's hard-drive node names (UEFI 2.10,
/// 10.3.5.1): its number, where it starts and how long it is, in the
/// disk's logical blocks, and its GPT unique GUID, as the node holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Partition {
    pub number: u32,
    pub start: u64,
    pub size: u64,
    pub guid: [u8; 16],
}

/// A hard-drive node's type, subtype and length.
pub const HARD_DRIVE: (u8, u8, usize) = (4, 1, 42);

/// The GPT partition `node`, a whole hard-drive node, names; `None` for an
/// MBR partition or a node that isn't one.
pub fn partition(node: &[u8]) -> Option<Partition> {
    let (kind, subtype, length) = HARD_DRIVE;
    let length_field = u16::from_le_bytes(node.get(2..4)?.try_into().ok()?);
    if node.len() != length
        || node.first() != Some(&kind)
        || node.get(1) != Some(&subtype)
        || usize::from(length_field) != length
    {
        return None;
    }
    // Signature type 2 is a GUID, and the partition format 2 a GPT.
    if node[41] != 2 || node[40] != 2 {
        return None;
    }
    let u64_at = |at: usize| u64::from_le_bytes(node[at..at + 8].try_into().unwrap_or_default());
    Some(Partition {
        number: u32::from_le_bytes(node[4..8].try_into().ok()?),
        start: u64_at(8),
        size: u64_at(16),
        guid: node[24..40].try_into().ok()?,
    })
}

impl Partition {
    /// Its GUID as text, `XXXXXXXX-XXXX-XXXX-XXXX-XXXXXXXXXXXX` in capitals,
    /// UTF-16 and NUL-terminated, as `LoaderDevicePartUUID` holds it: the
    /// first three fields little-endian, the rest in order.
    pub fn guid_text(&self) -> [u16; 37] {
        let g = &self.guid;
        let order = [3, 2, 1, 0, 5, 4, 7, 6, 8, 9, 10, 11, 12, 13, 14, 15];
        let digits = b"0123456789ABCDEF";
        let mut out = [0u16; 37];
        let mut at = 0;
        for (i, index) in order.iter().enumerate() {
            if matches!(i, 4 | 6 | 8 | 10) {
                out[at] = u16::from(b'-');
                at += 1;
            }
            out[at] = u16::from(digits[usize::from(g[*index] >> 4)]);
            out[at + 1] = u16::from(digits[usize::from(g[*index] & 0xf)]);
            at += 2;
        }
        out
    }

    /// Where it is, as `NodeBootPartition` holds it for the node to find
    /// the disk it booted from through the kernel: `<number> <start>
    /// <size>`, in logical blocks, ASCII.
    pub fn place(&self, out: &mut [u8; 64]) -> usize {
        let mut at = 0;
        for (i, value) in [u64::from(self.number), self.start, self.size]
            .into_iter()
            .enumerate()
        {
            if i > 0 {
                out[at] = b' ';
                at += 1;
            }
            let mut digits = [0u8; 20];
            let mut n = value;
            let mut count = 0;
            loop {
                digits[count] = b'0' + (n % 10) as u8;
                count += 1;
                n /= 10;
                if n == 0 {
                    break;
                }
            }
            for d in digits[..count].iter().rev() {
                out[at] = *d;
                at += 1;
            }
        }
        at
    }
}

#[cfg(test)]
mod tests {
    use super::{Partition, partition, tree_size};

    /// 128 bytes starting with a device tree header claiming `size`.
    fn tree(size: u32) -> [u8; 128] {
        let mut bytes = [0u8; 128];
        bytes[..4].copy_from_slice(&0xd00d_feedu32.to_be_bytes());
        bytes[4..8].copy_from_slice(&size.to_be_bytes());
        bytes
    }

    #[test]
    fn a_device_tree_is_its_magic_and_its_whole_size() {
        assert_eq!(tree_size(&tree(100)), Some(100));
        assert_eq!(tree_size(&tree(128)), Some(128));
        // Longer than the bytes, shorter than its header, or no magic.
        assert_eq!(tree_size(&tree(129)), None);
        assert_eq!(tree_size(&tree(39)), None);
        let mut other = tree(100);
        other[0] = 0;
        assert_eq!(tree_size(&other), None);
        assert_eq!(tree_size(&[]), None);
        assert_eq!(tree_size(&[0xd0, 0x0d]), None);
    }

    #[test]
    fn a_hard_drive_node_names_its_gpt_partition() {
        let mut node = [0u8; 42];
        node[0] = 4;
        node[1] = 1;
        node[2..4].copy_from_slice(&42u16.to_le_bytes());
        node[4..8].copy_from_slice(&1u32.to_le_bytes());
        node[8..16].copy_from_slice(&2048u64.to_le_bytes());
        node[16..24].copy_from_slice(&524288u64.to_le_bytes());
        node[24..40].copy_from_slice(&[
            0x33, 0x22, 0x11, 0x00, 0x55, 0x44, 0x77, 0x66, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
            0xee, 0xff,
        ]);
        node[40] = 2;
        node[41] = 2;
        let found = partition(&node).unwrap();
        assert_eq!((found.number, found.start, found.size), (1, 2048, 524288));
        let text: [u16; 37] = found.guid_text();
        let expected: [u16; 36] =
            core::array::from_fn(|i| u16::from(b"00112233-4455-6677-8899-AABBCCDDEEFF"[i]));
        assert_eq!(&text[..36], &expected);
        assert_eq!(text[36], 0);
        let mut place = [0u8; 64];
        let length = found.place(&mut place);
        assert_eq!(&place[..length], b"1 2048 524288");
        // An MBR partition, or a node of another kind, names none.
        let mut mbr = node;
        mbr[40] = 1;
        assert_eq!(partition(&mbr), None);
        assert_eq!(partition(&node[..41]), None);
        let _: Option<Partition> = None;
    }
}
