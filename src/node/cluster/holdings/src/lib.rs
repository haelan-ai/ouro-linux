// SPDX-License-Identifier: MPL-2.0

//! The cluster system's holdings program: what fetches a file from the
//! members that hold it.
//!
//! A program on the node that wants a file, named by its SHA-256, asks the
//! holdings program on `store::HOLDINGS_SOCKET` as it would the file's
//! holder, in the holder protocol (`holder.v1.Holder`). The program asks
//! the cluster's members, and [`fetch`] reads the range asked for from
//! every member that gave the same chunk list at once, one chunk from each
//! in turn, checks each chunk against the list as it comes, and passes the
//! range on in order. A chunk that fails its check, or a member that
//! fails, is asked of another member, and that member is asked nothing
//! more.
//!
//! The list only guides: the program that asked checks the whole file
//! against the SHA-256 its document names, so a member whose list leads to
//! the wrong file has cost one fetch, nothing more. A member is a courier,
//! never an authority.

use std::{collections::BTreeMap, io, thread, time::Duration};

use chunks::Chunks;

#[cfg(test)]
mod tests;

/// How long a node waits, for each node ahead of it in a file's herd, for
/// one of them to start fetching it.
pub const GRACE: Duration = Duration::from_secs(20);

/// Whether it's this node's turn to fetch a file no member holds or is
/// fetching from its source: `ahead` nodes come before it in the file's
/// herd (`chunks::draw_straws`), and it has waited `waited` for them. The first
/// goes at once, and each further one a grace later, so a node ahead that
/// doesn't want the file, or can't be reached, holds the rest up a while,
/// and no more.
pub fn turn(ahead: usize, waited: Duration) -> bool {
    waited >= GRACE.saturating_mul(u32::try_from(ahead).unwrap_or(u32::MAX))
}

/// A member that holds a file, asked for the bytes of one chunk at a time.
pub trait Source: Send {
    /// `length` bytes of the file from `offset`.
    fn read(&mut self, offset: u64, length: u64) -> io::Result<Vec<u8>>;
}

/// Reads `length` bytes from `offset` of the file `list` describes, from
/// `sources` at once, and gives them to `emit` in order, in pieces, until
/// done or until `emit` returns false. Each chunk over the range is read
/// whole and checked by `hash` against the list; at most one chunk from
/// each source is held at a time. Fails once a chunk can't be had from any
/// source left.
pub fn fetch(
    list: &Chunks,
    mut sources: Vec<Box<dyn Source>>,
    offset: u64,
    length: u64,
    hash: &(dyn Fn(&[u8]) -> io::Result<[u8; 32]> + Sync),
    emit: &mut dyn FnMut(Vec<u8>) -> bool,
) -> io::Result<()> {
    let end = offset
        .checked_add(length)
        .filter(|end| *end <= list.length)
        .ok_or_else(|| {
            io::Error::other(format!(
                "{length} bytes from {offset} run past the file's {} bytes",
                list.length
            ))
        })?;
    if length == 0 {
        return Ok(());
    }
    let (first, last) = (offset / list.size, (end - 1) / list.size);
    // Chunks to read, in order, and those read and checked, not yet given.
    let mut wanted: Vec<u64> = (first..=last).collect();
    let mut checked: BTreeMap<u64, Vec<u8>> = BTreeMap::new();
    let mut next = first;
    let mut why = String::new();
    while next <= last {
        if sources.is_empty() {
            return Err(io::Error::other(format!(
                "no member gave chunk {next} of the file: {why}"
            )));
        }
        // One chunk to each source, in the order they're wanted.
        let round: Vec<u64> = wanted.iter().copied().take(sources.len()).collect();
        let answers: Vec<Answer> = thread::scope(|scope| {
            let asked: Vec<_> = sources
                .drain(..round.len())
                .zip(&round)
                .map(|(mut source, &index)| {
                    scope.spawn(move || {
                        let read = chunk(list, &mut *source, index, hash);
                        (source, index, read)
                    })
                })
                .collect();
            asked
                .into_iter()
                .map(|handle| handle.join().expect("a chunk's reader panicked"))
                .collect()
        });
        for (source, index, read) in answers {
            match read {
                Ok(bytes) => {
                    wanted.retain(|&chunk| chunk != index);
                    checked.insert(index, bytes);
                    // It goes on serving; one that failed is asked no more.
                    sources.push(source);
                }
                Err(err) => why = err.to_string(),
            }
        }
        while let Some(bytes) = checked.remove(&next) {
            let at = next * list.size;
            let from = offset.saturating_sub(at) as usize;
            let to = (end - at).min(bytes.len() as u64) as usize;
            if !emit(bytes[from..to].to_vec()) {
                return Ok(());
            }
            next += 1;
        }
    }
    Ok(())
}

/// A source, the chunk it was given, and what it gave.
type Answer = (Box<dyn Source>, u64, io::Result<Vec<u8>>);

/// Chunk `index`, read from `source` and checked against `list`.
fn chunk(
    list: &Chunks,
    source: &mut dyn Source,
    index: u64,
    hash: &(dyn Fn(&[u8]) -> io::Result<[u8; 32]> + Sync),
) -> io::Result<Vec<u8>> {
    let (at, length) = list
        .span(index)
        .ok_or_else(|| io::Error::other(format!("the list has no chunk {index}")))?;
    let bytes = source.read(at, length)?;
    if list.check(index, &bytes, hash)? {
        Ok(bytes)
    } else {
        Err(io::Error::other(format!(
            "chunk {index} isn't what the list says"
        )))
    }
}
