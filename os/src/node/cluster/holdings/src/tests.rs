// SPDX-License-Identifier: MPL-2.0

use std::{
    io,
    sync::{Arc, Mutex},
};

use chunks::Chunks;
use protocol::sha256;

use super::*;

fn hashed(bytes: &[u8]) -> io::Result<[u8; 32]> {
    Ok(sha256(bytes))
}

/// 10 bytes in chunks of 4.
const FILE: &[u8] = b"abcdefghij";

fn list() -> Chunks {
    Chunks::of(&mut &FILE[..], 4, hashed).unwrap()
}

/// A member that holds `bytes`, and notes each offset it's asked for.
struct Member {
    bytes: Vec<u8>,
    asked: Arc<Mutex<Vec<u64>>>,
}

impl Source for Member {
    fn read(&mut self, offset: u64, length: u64) -> io::Result<Vec<u8>> {
        self.asked.lock().unwrap().push(offset);
        let range = offset as usize..(offset + length) as usize;
        self.bytes
            .get(range)
            .map(<[u8]>::to_vec)
            .ok_or_else(|| io::Error::other("not that much here"))
    }
}

fn member(bytes: &[u8]) -> (Box<dyn Source>, Arc<Mutex<Vec<u64>>>) {
    let asked = Arc::new(Mutex::new(Vec::new()));
    let member = Member {
        bytes: bytes.to_vec(),
        asked: Arc::clone(&asked),
    };
    (Box::new(member), asked)
}

fn fetched(sources: Vec<Box<dyn Source>>, offset: u64, length: u64) -> io::Result<Vec<u8>> {
    let mut got = Vec::new();
    fetch(&list(), sources, offset, length, &hashed, &mut |piece| {
        got.extend_from_slice(&piece);
        true
    })?;
    Ok(got)
}

#[test]
fn a_range_comes_in_order_from_every_member_at_once() {
    let (one, asked_one) = member(FILE);
    let (two, asked_two) = member(FILE);
    assert_eq!(fetched(vec![one, two], 2, 7).unwrap(), b"cdefghi");
    // Chunks 0 and 1 at once, one from each; then chunk 2 from the first.
    assert_eq!(*asked_one.lock().unwrap(), vec![0, 8]);
    assert_eq!(*asked_two.lock().unwrap(), vec![4]);
    let (only, _) = member(FILE);
    assert_eq!(fetched(vec![only], 0, 10).unwrap(), FILE);
}

#[test]
fn a_member_that_gives_a_wrong_chunk_is_asked_no_more() {
    let (liar, asked_liar) = member(b"abcdXXXXij");
    let (honest, _) = member(FILE);
    assert_eq!(fetched(vec![honest, liar], 0, 10).unwrap(), FILE);
    // Chunk 1 was wrong; chunk 2 went to the honest member alone.
    assert_eq!(*asked_liar.lock().unwrap(), vec![4]);
}

#[test]
fn a_chunk_no_member_gives_fails_the_fetch() {
    let (short, _) = member(b"abcd");
    let failed = fetched(vec![short], 0, 10).unwrap_err().to_string();
    assert!(failed.contains("no member gave chunk 1"), "{failed}");
    assert!(fetched(Vec::new(), 0, 1).is_err());
}

#[test]
fn a_range_past_the_file_is_refused() {
    for (offset, length) in [(8, 3), (11, 0), (u64::MAX, 2)] {
        let (whole, asked) = member(FILE);
        assert!(fetched(vec![whole], offset, length).is_err());
        assert!(asked.lock().unwrap().is_empty());
    }
    let (whole, _) = member(FILE);
    assert_eq!(fetched(vec![whole], 10, 0).unwrap(), b"");
}

#[test]
fn a_fetch_stops_when_the_asker_goes() {
    let (whole, asked) = member(FILE);
    let mut pieces = 0;
    fetch(&list(), vec![whole], 0, 10, &hashed, &mut |_| {
        pieces += 1;
        false
    })
    .unwrap();
    assert_eq!(pieces, 1);
    assert_eq!(*asked.lock().unwrap(), vec![0]);
}

#[test]
fn the_herd_goes_one_grace_apart() {
    use std::time::Duration;
    assert!(turn(0, Duration::ZERO));
    assert!(!turn(1, GRACE - Duration::from_secs(1)));
    assert!(turn(1, GRACE));
    assert!(!turn(3, GRACE * 2));
    assert!(turn(3, GRACE * 3));
    assert!(!turn(usize::MAX, Duration::from_secs(60 * 60)));
}
