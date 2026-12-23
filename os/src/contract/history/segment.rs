// SPDX-License-Identifier: MPL-2.0

//! The history as it's kept: a region of bytes cut into equal segments,
//! written in turn. A segment starts with its header, then the
//! change it carries on from, whole (`History::snapshot`), then each object
//! as it's added. When one is full, the next takes over, the oldest
//! dropped, so the region holds the latest history and every hash in it
//! still checks, back to the oldest segment's first change.
//!
//! ```text
//! header   magic "NODEHIST", sequence (u64, little-endian), anchor
//!          (32 bytes: the history's chained value before the change it starts
//!          with, so the chain replays from here when older ones are gone)
//! frame   length (u32), CRC-32 of the bytes (u32), the object's bytes
//! end      a length of 0, or the segment's end
//! ```

/// What starts a segment.
const MAGIC: &[u8; 8] = b"NODEHIST";
/// A segment's header's length.
pub const HEADER: usize = 48;
/// A frame's header's length.
pub const FRAME_HEADER: usize = 8;

/// A segment's header, the `sequence`th written.
pub fn header(sequence: u64, anchor: [u8; 32]) -> Vec<u8> {
    let mut out = MAGIC.to_vec();
    out.extend_from_slice(&sequence.to_le_bytes());
    out.extend_from_slice(&anchor);
    out
}

/// `object` as a frame.
pub fn frame(object: &[u8]) -> Vec<u8> {
    let length = u32::try_from(object.len()).expect("an object under 4 GiB");
    let mut out = length.to_le_bytes().to_vec();
    out.extend_from_slice(&crc32(object).to_le_bytes());
    out.extend_from_slice(object);
    out
}

/// A segment's sequence, anchor, objects and where its next frame goes.
pub type Read = (u64, [u8; 32], Vec<Vec<u8>>, usize);

/// One segment, as read.
pub struct Segment {
    /// Its index among the region's segments.
    pub index: usize,
    pub sequence: u64,
    pub anchor: [u8; 32],
    pub objects: Vec<Vec<u8>>,
    /// Where its next frame would go.
    pub end: usize,
}

/// The segment in `bytes`: its sequence, anchor, each whole object in it,
/// and where the next frame would go. `None` if it holds no segment.
pub fn read(bytes: &[u8]) -> Option<Read> {
    if bytes.len() < HEADER || &bytes[..8] != MAGIC {
        return None;
    }
    let sequence = u64::from_le_bytes(bytes[8..16].try_into().ok()?);
    let anchor: [u8; 32] = bytes[16..48].try_into().ok()?;
    let mut objects = Vec::new();
    let mut at = HEADER;
    while let Some(head) = bytes.get(at..at + FRAME_HEADER) {
        let length = u32::from_le_bytes(head[..4].try_into().ok()?) as usize;
        let sum = u32::from_le_bytes(head[4..].try_into().ok()?);
        let Some(object) = bytes.get(at + FRAME_HEADER..at + FRAME_HEADER + length) else {
            break;
        };
        if length == 0 || crc32(object) != sum {
            break;
        }
        objects.push(object.to_vec());
        at += FRAME_HEADER + length;
    }
    Some((sequence, anchor, objects, at))
}

/// Every segment in `segments`, oldest first.
pub fn order(segments: &[Vec<u8>]) -> Vec<Segment> {
    let mut found: Vec<Segment> = segments
        .iter()
        .enumerate()
        .filter_map(|(index, bytes)| {
            read(bytes).map(|(sequence, anchor, objects, end)| Segment {
                index,
                sequence,
                anchor,
                objects,
                end,
            })
        })
        .collect();
    found.sort_by_key(|segment| segment.sequence);
    found
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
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
