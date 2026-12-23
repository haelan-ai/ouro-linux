// SPDX-License-Identifier: MPL-2.0

//! What cluster members hold, and how one node fetches a file from
//! several of them at once.
//!
//! A file is known by its SHA-256, the digest a signed document or release
//! names. So that it can come in pieces from several members, a holder
//! splits it into chunks of [`CHUNK`] bytes and publishes their digests in
//! order, its [`Chunks`]. A fetcher takes one holder's list and checks
//! each chunk against it as it arrives, from whichever member sent it,
//! and the whole file against the named digest at the end. The list only
//! guides; the named digest is the proof. A holder whose list leads to the
//! wrong file has cost one fetch, and is known by it.
//!
//! A member that holds part of a file, because it is fetching the file
//! itself, says which chunks it has: [`Held`]. When no member holds a file,
//! the members that want it pick one of them to fetch it from its URL, by
//! [`draw_straws`], and the rest fetch from that one once it has the whole
//! file. A wrong pick only costs a second download, so the pick is crude: no
//! terms, no votes, the same order computed by everyone.
//!
//! Nothing here hashes on its own: the caller hands in a SHA-256 function,
//! the kernel's or trust's on the node, so this stays plain code.

use std::io::{self, Read};

#[cfg(test)]
mod tests;

/// How many bytes a chunk holds: the last one in a file may hold fewer.
pub const CHUNK: u64 = 4 << 20;

/// A file's chunks: its length, the size of each chunk, and each chunk's
/// SHA-256, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunks {
    pub length: u64,
    pub size: u64,
    pub digests: Vec<[u8; 32]>,
}

impl Chunks {
    /// The chunks of what `reader` gives, `size` bytes each, hashed with
    /// `hash`, read one chunk at a time. A hash that fails, as when trust
    /// can't be reached, fails the list.
    pub fn of(
        reader: &mut impl Read,
        size: u64,
        mut hash: impl FnMut(&[u8]) -> io::Result<[u8; 32]>,
    ) -> io::Result<Self> {
        if size == 0 {
            return Err(io::Error::other("a chunk can't be empty"));
        }
        let mut chunk = vec![0; size as usize];
        let (mut length, mut digests) = (0, Vec::new());
        loop {
            let read = fill(reader, &mut chunk)?;
            if read == 0 {
                break;
            }
            length += read as u64;
            digests.push(hash(&chunk[..read])?);
            if read < chunk.len() {
                break;
            }
        }
        Ok(Self {
            length,
            size,
            digests,
        })
    }

    /// How many chunks of `size` bytes a file of `length` bytes takes.
    pub fn count(length: u64, size: u64) -> u64 {
        length.div_ceil(size)
    }

    /// Where chunk `index` is in the file: its offset and its length.
    pub fn span(&self, index: u64) -> Option<(u64, u64)> {
        if index >= self.digests.len() as u64 {
            return None;
        }
        let offset = index * self.size;
        Some((offset, self.size.min(self.length - offset)))
    }

    /// Whether `bytes` are chunk `index`: its length, and its digest by
    /// `hash`.
    pub fn check(
        &self,
        index: u64,
        bytes: &[u8],
        hash: impl FnOnce(&[u8]) -> io::Result<[u8; 32]>,
    ) -> io::Result<bool> {
        Ok(match self.span(index) {
            Some((_, length)) if length == bytes.len() as u64 => {
                hash(bytes)? == self.digests[index as usize]
            }
            _ => false,
        })
    }

    /// The list as a state record's lines: `length=`, `size=`, then a
    /// `chunk=` line for each chunk's digest, in order.
    pub fn encode(&self) -> String {
        let mut text = format!("length={}\nsize={}\n", self.length, self.size);
        for digest in &self.digests {
            text.push_str("chunk=");
            text.push_str(&hex(digest));
            text.push('\n');
        }
        text
    }

    /// A list from its lines, if they hold one whose chunks fit its length.
    pub fn decode(text: &str) -> Option<Self> {
        let (mut length, mut size, mut digests) = (None, None, Vec::new());
        for line in text.lines() {
            let (key, value) = line.split_once('=')?;
            match key {
                "length" => length = Some(value.parse().ok()?),
                "size" => size = Some(value.parse().ok()?),
                "chunk" => digests.push(unhex(value)?),
                _ => return None,
            }
        }
        let (length, size) = (length?, size?);
        if size == 0 || Self::count(length, size) != digests.len() as u64 {
            return None;
        }
        Some(Self {
            length,
            size,
            digests,
        })
    }
}

/// Which chunks of a file a member holds, as ranges.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Held {
    /// Each range's first and last chunk, in order, apart.
    ranges: Vec<(u64, u64)>,
}

impl Held {
    /// Every one of `count` chunks: a whole file.
    pub fn all(count: u64) -> Self {
        let ranges = if count == 0 {
            Vec::new()
        } else {
            vec![(0, count - 1)]
        };
        Self { ranges }
    }

    /// Whether chunk `index` is held.
    pub fn contains(&self, index: u64) -> bool {
        self.ranges
            .iter()
            .any(|&(first, last)| first <= index && index <= last)
    }

    /// Chunk `index`, now held too.
    pub fn insert(&mut self, index: u64) {
        if self.contains(index) {
            return;
        }
        let at = self.ranges.partition_point(|&(_, last)| last < index);
        self.ranges.insert(at, (index, index));
        // Joins it to a neighbor it touches.
        if at + 1 < self.ranges.len() && self.ranges[at + 1].0 == index + 1 {
            self.ranges[at].1 = self.ranges[at + 1].1;
            self.ranges.remove(at + 1);
        }
        if at > 0 && self.ranges[at - 1].1 + 1 == index {
            self.ranges[at - 1].1 = self.ranges[at].1;
            self.ranges.remove(at);
        }
    }

    /// How many chunks are held.
    pub fn len(&self) -> u64 {
        self.ranges.iter().fold(0u64, |sum, &(first, last)| {
            sum.saturating_add(last - first).saturating_add(1)
        })
    }

    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    /// The chunks of `count` not held, in order.
    pub fn missing(&self, count: u64) -> Vec<u64> {
        (0..count).filter(|&index| !self.contains(index)).collect()
    }

    /// As a state record's value: ranges apart by commas, such as
    /// `0-15,18`; empty when nothing is held.
    pub fn encode(&self) -> String {
        let ranges: Vec<String> = self
            .ranges
            .iter()
            .map(|&(first, last)| match first == last {
                true => first.to_string(),
                false => format!("{first}-{last}"),
            })
            .collect();
        ranges.join(",")
    }

    /// The chunks a value names, its ranges in any order. Ranges are
    /// joined, never walked, so a huge one from a peer costs nothing.
    pub fn decode(text: &str) -> Option<Self> {
        let mut ranges = Vec::new();
        for range in text.split(',').filter(|range| !range.is_empty()) {
            let (first, last) = match range.split_once('-') {
                Some((first, last)) => (first.parse().ok()?, last.parse().ok()?),
                None => {
                    let only = range.parse().ok()?;
                    (only, only)
                }
            };
            if first > last {
                return None;
            }
            ranges.push((first, last));
        }
        ranges.sort();
        let mut joined: Vec<(u64, u64)> = Vec::new();
        for (first, last) in ranges {
            match joined.last_mut() {
                Some(before) if first <= before.1.saturating_add(1) => {
                    before.1 = before.1.max(last)
                }
                _ => joined.push((first, last)),
            }
        }
        Some(Self { ranges: joined })
    }
}

/// The herd draws straws for the file named `digest`, and the longest
/// goes first. Each entrant's straw has its own length. Every member works
/// out every entrant's straw on its own, so all of them see the same
/// straws and agree on who holds the longest without talking. Returns the
/// indices of `entrants`, each a member's key and weight, longest straw
/// first.
///
/// The key is anything every member knows of that member alike, such as
/// the digest of its certificate; the weight comes from its own published
/// facts, such as how fast its links are. A member's straw is its weight
/// over `-ln(h)`, `h` the SHA-256 of the digest then its key, read as a
/// number between 0 and 1: weighted rendezvous hashing, which Ceph's CRUSH
/// calls straw2. The weight makes a member's straws longer on average, so
/// a member weighing twice another draws the longest straw twice as often;
/// a weight of 0 never does. Each file is a fresh draw, so no member
/// always goes first.
pub fn draw_straws(
    digest: &[u8; 32],
    entrants: &[(&[u8], u64)],
    mut hash: impl FnMut(&[u8]) -> io::Result<[u8; 32]>,
) -> io::Result<Vec<usize>> {
    let mut straws = Vec::with_capacity(entrants.len());
    for (index, (key, weight)) in entrants.iter().enumerate() {
        let hashed = hash(&[&digest[..], key].concat())?;
        let mut top = [0; 8];
        top.copy_from_slice(&hashed[..8]);
        // 53 bits, as many as a float holds, and never 0 or 1.
        let h = ((u64::from_be_bytes(top) >> 11) as f64 + 0.5) / (1u64 << 53) as f64;
        straws.push((*weight as f64 / -h.ln(), index));
    }
    // Longest first; equal straws, as a weight of 0 gives, by index.
    straws.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    Ok(straws.into_iter().map(|(_, index)| index).collect())
}

/// Which member to ask for each chunk in `wanted`: one that holds it, of
/// those the one given fewest so far, the first in `holders` among equals.
/// A chunk no member holds is left out.
pub fn plan(wanted: &[u64], holders: &[Held]) -> Vec<(u64, usize)> {
    let mut given = vec![0usize; holders.len()];
    let mut planned = Vec::new();
    for &index in wanted {
        let pick = (0..holders.len())
            .filter(|&member| holders[member].contains(index))
            .min_by_key(|&member| given[member]);
        if let Some(member) = pick {
            given[member] += 1;
            planned.push((index, member));
        }
    }
    planned
}

/// Reads until `buffer` is full or the reader ends, and says how much it
/// read.
fn fill(reader: &mut impl Read, buffer: &mut [u8]) -> io::Result<usize> {
    let mut read = 0;
    while read < buffer.len() {
        match reader.read(&mut buffer[read..]) {
            Ok(0) => break,
            Ok(n) => read += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
    Ok(read)
}

/// `bytes` as lowercase hex.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A SHA-256 from its hex.
pub fn unhex(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 {
        return None;
    }
    let mut digest = [0; 32];
    for (n, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(n * 2..n * 2 + 2)?, 16).ok()?;
    }
    Some(digest)
}
