// SPDX-License-Identifier: MPL-2.0

//! The models partition's layout: the model files a node holds, each named
//! by its SHA-256, on the partition labeled `models`, with no filesystem.
//! Weights are large, written once and read whole, so they need no more
//! than an index of where each one starts and how long it is.
//!
//! ```text
//! 0        index slot 0   64 KiB
//! 64 KiB   index slot 1   64 KiB
//! 1 MiB    models, each starting on a MiB boundary
//! ```
//!
//! An index slot:
//!
//! ```text
//! magic       8 bytes   "NODEMODL"
//! generation  8 bytes   little-endian; the newest valid slot wins
//! count       4 bytes   little-endian; how many models
//! checksum    4 bytes   CRC-32 of generation, count and the entries
//! entries     count × 48 bytes: SHA-256 (32), offset (8), length (8)
//! ```
//!
//! Generation `n` lives in slot `n % 2`, so a new index goes to the older
//! slot, after the model's bytes are written and flushed: a crash halfway
//! leaves the last index whole, and the bytes it was writing unlisted.
//! Removing a model writes an index without it; its space is free again.
//! A blank partition has no valid slot, and holds nothing.

#[cfg(test)]
mod tests;

use std::io::{self, Read, Seek, SeekFrom, Write};

/// What starts an index slot.
const MAGIC: &[u8; 8] = b"NODEMODL";

/// An index slot's size; two of them sit at the partition's start.
pub const SLOT: usize = 64 << 10;

/// Where the first model may start, and the boundary each one starts on.
pub const ALIGNMENT: u64 = 1 << 20;

const HEADER: usize = 24;
const ENTRY: usize = 48;

/// The most models an index slot holds.
pub const MOST: usize = (SLOT - HEADER) / ENTRY;

/// A model file on the partition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    pub sha256: [u8; 32],
    /// Where its bytes start, from the partition's start.
    pub offset: u64,
    pub length: u64,
}

/// What the partition holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Index {
    pub generation: u64,
    pub models: Vec<Model>,
}

impl Index {
    /// The model whose SHA-256 is `sha256`.
    pub fn find(&self, sha256: &[u8; 32]) -> Option<&Model> {
        self.models.iter().find(|m| &m.sha256 == sha256)
    }

    /// Where a model of `length` bytes fits on a partition of `size`
    /// bytes: the first gap between the models, or after them, that holds
    /// it.
    pub fn place(&self, length: u64, size: u64) -> Option<u64> {
        self.place_beside(length, size, &[])
    }

    /// Where a model of `length` bytes fits, as `place` says, also clear of
    /// `reserved`: the start and end of each span being written, which the
    /// index doesn't list until its file is whole.
    pub fn place_beside(&self, length: u64, size: u64, reserved: &[(u64, u64)]) -> Option<u64> {
        let mut taken: Vec<(u64, u64)> = self
            .models
            .iter()
            .map(|m| (m.offset, m.offset + m.length))
            .chain(reserved.iter().copied())
            .collect();
        taken.sort_unstable();
        let mut at = ALIGNMENT;
        for (start, end) in taken {
            if at.checked_add(length)? <= start {
                return Some(at);
            }
            at = at.max(end.checked_next_multiple_of(ALIGNMENT)?);
        }
        (at.checked_add(length)? <= size).then_some(at)
    }

    /// The index as slot bytes.
    pub fn encode(&self) -> Vec<u8> {
        assert!(
            self.models.len() <= MOST,
            "an index holds at most {MOST} models"
        );
        let mut entries = Vec::with_capacity(self.models.len() * ENTRY);
        for model in &self.models {
            entries.extend_from_slice(&model.sha256);
            entries.extend_from_slice(&model.offset.to_le_bytes());
            entries.extend_from_slice(&model.length.to_le_bytes());
        }
        let count = self.models.len() as u32;
        let mut out = Vec::with_capacity(SLOT);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&self.generation.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&checksum(self.generation, count, &entries).to_le_bytes());
        out.extend_from_slice(&entries);
        out.resize(SLOT, 0);
        out
    }

    /// The index in a slot's bytes, if they hold a whole one.
    pub fn decode(slot: &[u8]) -> Option<Index> {
        if slot.get(..8)? != MAGIC {
            return None;
        }
        let generation = u64::from_le_bytes(slot[8..16].try_into().ok()?);
        let count = u32::from_le_bytes(slot[16..20].try_into().ok()?);
        let sum = u32::from_le_bytes(slot[20..24].try_into().ok()?);
        let entries = slot.get(HEADER..HEADER + (count as usize).checked_mul(ENTRY)?)?;
        if checksum(generation, count, entries) != sum {
            return None;
        }
        let models = entries
            .chunks_exact(ENTRY)
            .map(|e| Model {
                sha256: e[..32].try_into().unwrap(),
                offset: u64::from_le_bytes(e[32..40].try_into().unwrap()),
                length: u64::from_le_bytes(e[40..48].try_into().unwrap()),
            })
            .collect();
        Some(Index { generation, models })
    }
}

/// The partition's index: the newer of its two whole slots, or an empty
/// one if neither is.
pub fn read(partition: &mut (impl Read + Seek)) -> io::Result<Index> {
    let mut slots = vec![0; 2 * SLOT];
    partition.seek(SeekFrom::Start(0))?;
    partition.read_exact(&mut slots)?;
    let (first, second) = slots.split_at(SLOT);
    Ok([Index::decode(first), Index::decode(second)]
        .into_iter()
        .flatten()
        .max_by_key(|index| index.generation)
        .unwrap_or_default())
}

/// Adds a model to a partition of `size` bytes: its `length` bytes from
/// `bytes`, then the index naming it. The caller vouches for `sha256`;
/// whoever reads the model checks it again. Returns the new index.
pub fn add(
    partition: &mut (impl Read + Write + Seek),
    size: u64,
    sha256: [u8; 32],
    length: u64,
    bytes: &mut impl Read,
) -> io::Result<Index> {
    let index = read(partition)?;
    if index.find(&sha256).is_some() {
        return Ok(index);
    }
    if index.models.len() >= MOST {
        return Err(io::Error::other("the models partition's index is full"));
    }
    let offset = index
        .place(length, size)
        .ok_or_else(|| io::Error::other("the models partition has no room for the model"))?;
    partition.seek(SeekFrom::Start(offset))?;
    let copied = io::copy(&mut bytes.take(length), partition)?;
    if copied != length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    partition.flush()?;
    list(
        partition,
        Model {
            sha256,
            offset,
            length,
        },
    )
}

/// Lists a model whose bytes are already written and flushed where
/// `model` says: a new index naming it, so it is whole from now on. The
/// caller vouches for its SHA-256, and placed it clear of the others.
/// Returns the new index.
pub fn list(partition: &mut (impl Read + Write + Seek), model: Model) -> io::Result<Index> {
    let mut index = read(partition)?;
    if index.find(&model.sha256).is_some() {
        return Ok(index);
    }
    if index.models.len() >= MOST {
        return Err(io::Error::other("the models partition's index is full"));
    }
    index.generation += 1;
    index.models.push(model);
    partition.seek(SeekFrom::Start((index.generation % 2) * SLOT as u64))?;
    partition.write_all(&index.encode())?;
    partition.flush()?;
    Ok(index)
}

/// Takes the model whose SHA-256 is `sha256` off the partition's index,
/// so its space can be used again; its bytes stay until something is
/// written over them. Returns the new index, the same one if the model
/// wasn't there.
pub fn remove(partition: &mut (impl Read + Write + Seek), sha256: &[u8; 32]) -> io::Result<Index> {
    let mut index = read(partition)?;
    let before = index.models.len();
    index.models.retain(|m| &m.sha256 != sha256);
    if index.models.len() == before {
        return Ok(index);
    }
    index.generation += 1;
    partition.seek(SeekFrom::Start((index.generation % 2) * SLOT as u64))?;
    partition.write_all(&index.encode())?;
    partition.flush()?;
    Ok(index)
}

fn checksum(generation: u64, count: u32, entries: &[u8]) -> u32 {
    let mut data = Vec::with_capacity(12 + entries.len());
    data.extend_from_slice(&generation.to_le_bytes());
    data.extend_from_slice(&count.to_le_bytes());
    data.extend_from_slice(entries);
    crc32(&data)
}

/// CRC-32 (IEEE 802.3, reflected), as GPT and the saved config use.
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
