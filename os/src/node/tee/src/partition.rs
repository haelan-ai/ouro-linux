// SPDX-License-Identifier: MPL-2.0

//! The `tee` partition: OP-TEE's files, kept in two slots with no
//! filesystem, each half the partition. A slot is a header, then the
//! files:
//!
//! ```text
//! magic     8 bytes, NODETEE and a zero
//! generation  u64, one more than the slot written before
//! length      u64, of what follows the header
//! crc32       u32, of what follows the header
//! (reserved)  u32
//! count       u32, then each file: name length u16, name, length u32, bytes
//! ```
//!
//! Numbers are little-endian. A save goes to the older slot, files first,
//! header last, and is flushed, so the newest whole slot is always the
//! last save that finished.

use std::{
    collections::BTreeMap,
    io::{self, Read, Seek, SeekFrom, Write},
};

const MAGIC: &[u8; 8] = b"NODETEE\0";
const HEADER: usize = 32;

/// What the partition is written through: a block device, or memory in
/// tests.
pub trait Device: Read + Write + Seek {
    /// Makes what was written stay through a power cut.
    fn flush_through(&mut self) -> io::Result<()>;
}

impl Device for std::fs::File {
    fn flush_through(&mut self) -> io::Result<()> {
        self.sync_data()
    }
}

impl Device for io::Cursor<Vec<u8>> {
    fn flush_through(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The partition, and which of its slots holds the newest save.
pub struct Partition<D> {
    device: D,
    slot: u64,
    generation: u64,
    /// Which slot the newest save is in, if any.
    newest: Option<usize>,
}

impl<D: Device> Partition<D> {
    /// The partition `device` is, and the files its newest whole slot
    /// holds: none on a blank one.
    pub fn open(mut device: D) -> io::Result<(Self, BTreeMap<String, Vec<u8>>)> {
        let size = device.seek(SeekFrom::End(0))?;
        let slot = size / 2 / 4096 * 4096;
        if slot < HEADER as u64 + 4 {
            return Err(io::Error::other(format!("{size} bytes is too small")));
        }
        let mut newest: Option<(usize, u64, BTreeMap<String, Vec<u8>>)> = None;
        for index in 0..2 {
            device.seek(SeekFrom::Start(index as u64 * slot))?;
            let mut header = [0; HEADER];
            device.read_exact(&mut header)?;
            if &header[..8] != MAGIC {
                continue;
            }
            let generation = u64::from_le_bytes(header[8..16].try_into().expect("8 bytes"));
            let length = u64::from_le_bytes(header[16..24].try_into().expect("8 bytes"));
            let crc = u32::from_le_bytes(header[24..28].try_into().expect("4 bytes"));
            if length > slot - HEADER as u64 {
                continue;
            }
            let mut body = vec![0; length as usize];
            device.read_exact(&mut body)?;
            if crc32(&body) != crc {
                continue;
            }
            let Some(files) = decode(&body) else {
                continue;
            };
            if newest.as_ref().is_none_or(|(_, g, _)| generation > *g) {
                newest = Some((index, generation, files));
            }
        }
        let (index, generation, files) = match newest {
            Some((index, generation, files)) => (Some(index), generation, files),
            None => (None, 0, BTreeMap::new()),
        };
        Ok((
            Self {
                device,
                slot,
                generation,
                newest: index,
            },
            files,
        ))
    }

    /// Saves `files` to the older slot, flushed: false if they don't fit.
    pub fn save(&mut self, files: &BTreeMap<&str, &[u8]>) -> io::Result<bool> {
        let body = encode(files);
        if body.len() as u64 > self.slot - HEADER as u64 {
            return Ok(false);
        }
        let index = match self.newest {
            Some(0) => 1,
            _ => 0,
        };
        let generation = self.generation + 1;
        let mut header = [0; HEADER];
        header[..8].copy_from_slice(MAGIC);
        header[8..16].copy_from_slice(&generation.to_le_bytes());
        header[16..24].copy_from_slice(&(body.len() as u64).to_le_bytes());
        header[24..28].copy_from_slice(&crc32(&body).to_le_bytes());

        let start = index as u64 * self.slot;
        // The files first, flushed, then the header that makes them the
        // newest: a cut between the two leaves the slot unreadable, and the
        // other one, the last save, stands.
        self.device.seek(SeekFrom::Start(start))?;
        self.device.write_all(&[0; HEADER])?;
        self.device.write_all(&body)?;
        self.device.flush_through()?;
        self.device.seek(SeekFrom::Start(start))?;
        self.device.write_all(&header)?;
        self.device.flush_through()?;

        self.generation = generation;
        self.newest = Some(index);
        Ok(true)
    }

    /// The device, to look at in tests.
    #[cfg(test)]
    pub fn device(&self) -> &D {
        &self.device
    }
}

fn encode(files: &BTreeMap<&str, &[u8]>) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(&(files.len() as u32).to_le_bytes());
    for (name, data) in files {
        body.extend_from_slice(&(name.len() as u16).to_le_bytes());
        body.extend_from_slice(name.as_bytes());
        body.extend_from_slice(&(data.len() as u32).to_le_bytes());
        body.extend_from_slice(data);
    }
    body
}

fn decode(body: &[u8]) -> Option<BTreeMap<String, Vec<u8>>> {
    let mut at: usize = 0;
    let mut take = |len: usize| {
        let bytes = body.get(at..at.checked_add(len)?)?;
        at += len;
        Some(bytes)
    };
    let count = u32::from_le_bytes(take(4)?.try_into().ok()?);
    let mut files = BTreeMap::new();
    for _ in 0..count {
        let len = u16::from_le_bytes(take(2)?.try_into().ok()?) as usize;
        let name = String::from_utf8(take(len)?.to_vec()).ok()?;
        let len = u32::from_le_bytes(take(4)?.try_into().ok()?) as usize;
        files.insert(name, take(len)?.to_vec());
    }
    Some(files)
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
