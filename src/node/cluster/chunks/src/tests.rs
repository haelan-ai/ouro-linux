// SPDX-License-Identifier: MPL-2.0

use protocol::sha256;

use super::*;

/// The SHA-256 of `bytes`, as the node's hash is: one that can fail.
fn hashed(bytes: &[u8]) -> io::Result<[u8; 32]> {
    Ok(sha256(bytes))
}

fn file(length: usize) -> Vec<u8> {
    (0..length).map(|n| (n * 7 % 251) as u8).collect()
}

#[test]
fn a_file_splits_into_chunks_the_last_one_short() {
    let bytes = file(10);
    let chunks = Chunks::of(&mut &bytes[..], 4, hashed).unwrap();
    assert_eq!(chunks.length, 10);
    assert_eq!(chunks.digests.len(), 3);
    assert_eq!(chunks.span(0), Some((0, 4)));
    assert_eq!(chunks.span(2), Some((8, 2)));
    assert_eq!(chunks.span(3), None);
    assert_eq!(chunks.digests[2], sha256(&bytes[8..]));
}

#[test]
fn a_file_the_size_of_its_chunks_has_no_empty_last_chunk() {
    let bytes = file(8);
    let chunks = Chunks::of(&mut &bytes[..], 4, hashed).unwrap();
    assert_eq!(chunks.digests.len(), 2);
    assert_eq!(Chunks::count(8, 4), 2);
    let empty = Chunks::of(&mut &[][..], 4, hashed).unwrap();
    assert_eq!((empty.length, empty.digests.len()), (0, 0));
}

#[test]
fn a_chunk_checks_only_with_its_own_bytes() {
    let bytes = file(10);
    let chunks = Chunks::of(&mut &bytes[..], 4, hashed).unwrap();
    assert!(chunks.check(1, &bytes[4..8], hashed).unwrap());
    assert!(
        !chunks.check(1, &bytes[0..4], hashed).unwrap(),
        "another chunk's bytes passed"
    );
    assert!(
        !chunks.check(2, &bytes[8..9], hashed).unwrap(),
        "a short chunk passed"
    );
    assert!(
        !chunks.check(5, &bytes[0..4], hashed).unwrap(),
        "a chunk past the end passed"
    );
}

#[test]
fn a_chunk_list_reads_back_as_written() {
    let bytes = file(10);
    let chunks = Chunks::of(&mut &bytes[..], 4, hashed).unwrap();
    assert_eq!(Chunks::decode(&chunks.encode()), Some(chunks));
}

#[test]
fn a_chunk_list_that_does_not_fit_its_length_is_refused() {
    let digest = hex(&[0; 32]);
    assert_eq!(
        Chunks::decode(&format!("length=10\nsize=4\nchunk={digest}\n")),
        None
    );
    assert_eq!(Chunks::decode("length=10\nsize=0\n"), None);
    assert_eq!(
        Chunks::decode(&format!("length=1\nsize=4\nchunk={digest}\nowner=x\n")),
        None
    );
    assert_eq!(Chunks::decode("length=1\nsize=4\nchunk=zz\n"), None);
}

#[test]
fn held_chunks_join_into_ranges() {
    let mut held = Held::default();
    for index in [3, 0, 1, 5, 2] {
        held.insert(index);
    }
    assert_eq!(held.encode(), "0-3,5");
    assert_eq!(held.len(), 5);
    assert!(held.contains(5) && !held.contains(4));
    assert_eq!(held.missing(7), vec![4, 6]);
    held.insert(4);
    assert_eq!(held.encode(), "0-5");
}

#[test]
fn held_chunks_read_back_joined() {
    let held = Held::decode("5,0-2,3,9-9").unwrap();
    assert_eq!(held.encode(), "0-3,5,9");
    assert_eq!(Held::decode(""), Some(Held::default()));
    assert_eq!(Held::decode("3-1"), None);
    assert_eq!(Held::decode("x"), None);
    assert_eq!(Held::all(4).encode(), "0-3");
    assert_eq!(Held::all(0).encode(), "");
}

#[test]
fn a_huge_range_from_a_peer_costs_nothing() {
    let held = Held::decode("0-18446744073709551615").unwrap();
    assert!(held.contains(1 << 40));
    assert_eq!(held.len(), u64::MAX);
}

#[test]
fn every_member_computes_the_same_draw() {
    let digest = sha256(b"a model");
    let entrants: [(&[u8], u64); 3] = [(b"node-1", 1000), (b"node-2", 25000), (b"node-3", 1000)];
    let here: Vec<&[u8]> = draw_straws(&digest, &entrants, hashed)
        .unwrap()
        .into_iter()
        .map(|index| entrants[index].0)
        .collect();
    let reversed: Vec<(&[u8], u64)> = entrants.iter().rev().copied().collect();
    let there: Vec<&[u8]> = draw_straws(&digest, &reversed, hashed)
        .unwrap()
        .into_iter()
        .map(|index| reversed[index].0)
        .collect();
    assert_eq!(here, there);
}

#[test]
fn each_file_has_its_own_draw() {
    let keys: Vec<Vec<u8>> = (0..8).map(|n| format!("node-{n}").into_bytes()).collect();
    let entrants: Vec<(&[u8], u64)> = keys.iter().map(|key| (key.as_slice(), 1)).collect();
    let firsts: std::collections::BTreeSet<usize> = (0..32)
        .map(|n| {
            draw_straws(&sha256(format!("file {n}").as_bytes()), &entrants, hashed).unwrap()[0]
        })
        .collect();
    assert!(firsts.len() > 1, "one member was first for every file");
}

#[test]
fn a_heavier_member_draws_first_more_often() {
    // 25 GbE beside 1 GbE: the fast one should win about 25 draws in 26.
    let entrants: [(&[u8], u64); 2] = [(b"slow", 1000), (b"fast", 25000)];
    let fast = (0..520)
        .filter(|n| {
            draw_straws(&sha256(format!("file {n}").as_bytes()), &entrants, hashed).unwrap()[0] == 1
        })
        .count();
    assert!((460..=520).contains(&fast), "{fast} of 520");
    let none: [(&[u8], u64); 2] = [(b"wants", 1), (b"weightless", 0)];
    for n in 0..32 {
        assert_eq!(draw_straws(&sha256(&[n]), &none, hashed).unwrap()[0], 0);
    }
}

#[test]
fn a_plan_spreads_chunks_over_the_members_that_hold_them() {
    let holders = [Held::all(4), Held::all(4), Held::decode("0").unwrap()];
    let planned = plan(&[0, 1, 2, 3], &holders);
    assert_eq!(planned, vec![(0, 0), (1, 1), (2, 0), (3, 1)]);
    let only = plan(&[0], &[Held::default(), Held::decode("0").unwrap()]);
    assert_eq!(only, vec![(0, 1)]);
}

#[test]
fn a_chunk_nobody_holds_is_left_out_of_the_plan() {
    let holders = [Held::decode("0-1").unwrap()];
    assert_eq!(plan(&[1, 2], &holders), vec![(1, 0)]);
    assert_eq!(plan(&[0], &[]), vec![]);
}
