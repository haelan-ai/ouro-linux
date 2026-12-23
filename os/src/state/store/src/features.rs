// SPDX-License-Identifier: MPL-2.0

//! Disposable, private encoder features. No locators, text, permissions,
//! versions or postings survive a restart. The owner has to disclose every
//! source again before a feature can be used.
use protocol::history::Hash;
use std::collections::BTreeMap;

const MAGIC: &[u8; 8] = b"OUROV001";
const FOOTER: usize = 56;
const MAX: usize = 8 << 20;
const MAX_ENTRIES: usize = 32768;
const MAX_DIM: usize = 16384;

#[derive(Default)]
pub(crate) struct Table {
    map: BTreeMap<[u8; 32], Vec<f32>>,
    bytes: usize,
}

impl Table {
    pub(crate) fn get(&self, id: &[u8; 32]) -> Option<&Vec<f32>> {
        self.map.get(id)
    }
    pub(crate) fn insert(&mut self, id: [u8; 32], v: Vec<f32>) -> bool {
        if v.is_empty()
            || v.len() > MAX_DIM
            || !v.iter().all(|x| x.is_finite())
            || !v.iter().any(|x| *x != 0.)
            || self.map.len() >= MAX_ENTRIES
            || self.map.contains_key(&id)
        {
            return false;
        }
        let len = 36 + 4 * v.len();
        if len > MAX - self.bytes {
            return false;
        }
        self.bytes += len;
        self.map.insert(id, v);
        true
    }

    pub(crate) fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.bytes);
        for (id, values) in &self.map {
            out.extend(id);
            out.extend((values.len() as u32).to_le_bytes());
            for x in values {
                out.extend(x.to_le_bytes());
            }
        }
        out
    }

    pub(crate) fn decode(mut bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX {
            return None;
        }
        let mut table = Self::default();
        while !bytes.is_empty() {
            let (id, tail) = bytes.split_first_chunk::<32>()?;
            let (n, tail) = tail.split_first_chunk::<4>()?;
            let n = u32::from_le_bytes(*n) as usize;
            if n > MAX_DIM {
                return None;
            }
            let (vector, rest) = tail.split_at_checked(n * 4)?;
            if !table.insert(
                *id,
                vector
                    .chunks_exact(4)
                    .map(|v| f32::from_le_bytes(v.try_into().unwrap()))
                    .collect(),
            ) {
                return None;
            }
            bytes = rest;
        }
        Some(table)
    }
}

// Reserve a complete block beyond the history terminator. The history
// writer may reclaim *all* this space without consulting the index.
fn offset(size: u64, after_terminator: u64, len: usize) -> Option<u64> {
    if len > MAX {
        return None;
    }
    let start = size.checked_sub((len + FOOTER) as u64)?;
    (start >= after_terminator.checked_add(4096)?).then_some(start)
}

/// Place a bounded cache in unused space following a committed prefix.
/// Only the segment owner writes it, serialized with ordinary appends.
pub fn pack(
    size: u64,
    sequence: u64,
    after_terminator: u64,
    mut data: Vec<u8>,
) -> Option<(u64, Vec<u8>)> {
    let start = offset(size, after_terminator, data.len())?;
    let len = data.len() as u64;
    data.extend(MAGIC);
    data.extend(sequence.to_le_bytes());
    data.extend(len.to_le_bytes());
    data.extend(Hash::of(&data).0);
    Some((start, data))
}

/// Ignore reclaimed, torn, foreign and malformed tails.
pub fn unpack(bytes: &[u8], sequence: u64, end: usize, terminator: usize) -> Option<&[u8]> {
    let after = end.checked_add(terminator)?;
    if bytes.get(end..after)?.iter().any(|b| *b != 0) {
        return None;
    }
    let footer = bytes.len().checked_sub(FOOTER)?;
    let tail = &bytes[footer..];
    if &tail[..8] != MAGIC || tail[8..16] != sequence.to_le_bytes() {
        return None;
    }
    let len = usize::try_from(u64::from_le_bytes(tail[16..24].try_into().ok()?)).ok()?;
    let start = offset(bytes.len() as u64, after as u64, len)? as usize;
    (Hash::of(&bytes[start..footer + 24]).0 == tail[24..]).then_some(&bytes[start..footer])
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_complete_unreclaimed_features_survive() {
        let mut table = Table::default();
        assert!(table.insert([7; 32], vec![0.5, -1.]));
        let raw = table.encode();
        let mut slot = vec![0; 16384];
        slot[..400].fill(13);
        let (at, blob) = pack(16384, 2, 432, raw.clone()).unwrap();
        slot[at as usize..].copy_from_slice(&blob);
        assert_eq!(slot[..400], [13; 400]);
        let read = |s: &[u8]| {
            unpack(s, 2, 400, 32)
                .and_then(Table::decode)
                .and_then(|t| t.get(&[7; 32]).cloned())
        };
        assert_eq!(read(&slot), Some(vec![0.5, -1.]));
        assert!(unpack(&slot, 3, 400, 32).is_none());
        assert!(unpack(&slot, 2, 13240, 32).is_none());
        assert!(pack(16384, 2, 12288, raw.clone()).is_none());
        assert!(pack(16384, 2, u64::MAX, raw.clone()).is_none());
        assert!(read(&slot[..16383]).is_none());
        assert!(Table::decode(&raw[..raw.len() - 1]).is_none());
        assert!(Table::decode(&[255; 36]).is_none());
        slot[at as usize] ^= 1;
        assert!(read(&slot).is_none());
    }
}
