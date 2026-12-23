// SPDX-License-Identifier: MPL-2.0

//! A model file from the cluster's members, before its source: asked of
//! the cluster's holdings program (`store::HOLDINGS_SOCKET`), which fetches
//! it from every member that holds it at once, each chunk checked. The
//! loader still checks the whole file against the SHA-256 its document
//! names, as it does one from a URL.
//!
//! When no member holds it, the holdings program says which of the nodes
//! that want it goes first, by the herd's draw, each node weighted by its
//! own facts (`held::weight`): to the first, that none holds it, so it
//! fetches the file from its URL; to the rest, that it's coming, so they
//! wait, and then fetch it from that one.

use std::{
    io::{self, Read},
    sync::mpsc,
    thread,
    time::Duration,
};

use inference::NAMESPACE;
use store::{Collection, HOLDINGS_SOCKET, client::Client};

use super::files::FILE_STATE;

/// How long the holdings program has to answer: it asks every member.
const ASK: Duration = Duration::from_secs(120);

/// How many pieces a read holds for the loader.
const PIECES: usize = 16;

/// What the cluster says of a file.
pub enum Found {
    /// Its members hold it: its length, and its bytes as they come.
    Held(u64, Box<dyn Read + Send>),
    /// One is fetching it, or may first: why. Ask again later.
    Coming(String),
    /// None holds it, nor will: why. Fetch it from its source.
    Absent(String),
}

/// What the cluster's members say of the file named `sha256`, for this
/// node, whose weight in the file's herd is `weight` (`held::weight`); 0
/// to stay out of the draw.
pub fn ask(sha256: &[u8; 32], weight: u64) -> Found {
    let files = Collection::new(NAMESPACE, FILE_STATE);
    let mut holdings = match Client::connect(HOLDINGS_SOCKET) {
        Ok(holdings) => holdings,
        Err(err) => return Found::Absent(format!("the cluster's holdings aren't served: {err}")),
    };
    holdings.set_timeout(Some(ASK));
    match holdings.chunks(&files, sha256, weight) {
        Ok(list) if !list.coming.is_empty() => Found::Coming(list.coming),
        Ok(list) => Found::Held(list.length, read(holdings, files, *sha256, list.length)),
        Err(err) => Found::Absent(err.to_string()),
    }
}

/// The whole file, read through `holdings` on a thread of its own, as a
/// reader of its bytes as they come.
fn read(
    mut holdings: Client,
    files: Collection,
    sha256: [u8; 32],
    length: u64,
) -> Box<dyn Read + Send> {
    let (sender, pieces) = mpsc::sync_channel(PIECES);
    thread::spawn(move || {
        let read = holdings.read_held(&files, &sha256, 0, length, &mut |piece| {
            sender
                .send(Ok(piece.to_vec()))
                .map_err(|_| io::Error::other("the loader stopped reading"))
        });
        if let Err(err) = read {
            let _ = sender.send(Err(io::Error::other(err.to_string())));
        }
    });
    Box::new(Pieces {
        pieces,
        piece: Vec::new(),
        at: 0,
    })
}

/// The pieces a read gives, as one stream of bytes.
struct Pieces {
    pieces: mpsc::Receiver<io::Result<Vec<u8>>>,
    piece: Vec<u8>,
    at: usize,
}

impl Read for Pieces {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        while self.at == self.piece.len() {
            match self.pieces.recv() {
                Ok(piece) => (self.piece, self.at) = (piece?, 0),
                // Every piece given; a short file shows in its length.
                Err(_) => return Ok(0),
            }
        }
        let count = buffer.len().min(self.piece.len() - self.at);
        buffer[..count].copy_from_slice(&self.piece[self.at..self.at + count]);
        self.at += count;
        Ok(count)
    }
}
