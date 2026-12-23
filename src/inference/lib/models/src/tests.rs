// SPDX-License-Identifier: MPL-2.0

use std::io::Cursor;

use super::*;

const MIB: u64 = 1 << 20;

fn model(n: u8, offset: u64, length: u64) -> Model {
    Model {
        sha256: [n; 32],
        offset,
        length,
    }
}

#[test]
fn crc32_matches_the_standard_check_value() {
    assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
}

#[test]
fn encodes_and_decodes() {
    let index = Index {
        generation: 7,
        models: vec![model(1, MIB, 5), model(2, 2 * MIB, MIB)],
    };
    let slot = index.encode();
    assert_eq!(slot.len(), SLOT);
    assert_eq!(Index::decode(&slot), Some(index.clone()));
    assert_eq!(index.find(&[2; 32]), Some(&index.models[1]));
    assert_eq!(index.find(&[3; 32]), None);

    // A flipped bit, a blank slot or a count past the slot are nothing.
    let mut damaged = slot.clone();
    damaged[30] ^= 1;
    assert_eq!(Index::decode(&damaged), None);
    assert_eq!(Index::decode(&[0; SLOT]), None);
    let mut long = slot;
    long[16..20].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(Index::decode(&long), None);
}

#[test]
fn places_models_in_the_first_gap_that_fits() {
    let empty = Index::default();
    assert_eq!(empty.place(5, 4 * MIB), Some(MIB));
    assert_eq!(empty.place(3 * MIB, 4 * MIB), Some(MIB));
    assert_eq!(empty.place(3 * MIB + 1, 4 * MIB), None);

    // A gap of 2 MiB between models at 1 and 4 MiB.
    let index = Index {
        generation: 1,
        models: vec![model(2, 4 * MIB, MIB), model(1, MIB, MIB - 1)],
    };
    assert_eq!(index.place(2 * MIB, 8 * MIB), Some(2 * MIB));
    assert_eq!(index.place(2 * MIB + 1, 8 * MIB), Some(5 * MIB));
    assert_eq!(index.place(3 * MIB + 1, 8 * MIB), None);
    assert_eq!(index.place(u64::MAX, u64::MAX), None);
}

#[test]
fn adds_models_and_survives_a_torn_index() {
    let size = 8 * MIB;
    let mut partition = Cursor::new(vec![0u8; size as usize]);
    assert_eq!(read(&mut partition).unwrap(), Index::default());

    let first = vec![1u8; 1000];
    let index = add(&mut partition, size, [1; 32], 1000, &mut &first[..]).unwrap();
    assert_eq!(index.generation, 1);
    assert_eq!(index.models, [model(1, MIB, 1000)]);
    let second = vec![2u8; 3000];
    let index = add(&mut partition, size, [2; 32], 3000, &mut &second[..]).unwrap();
    assert_eq!(index.models[1], model(2, 2 * MIB, 3000));
    assert_eq!(read(&mut partition).unwrap(), index);

    // The bytes are where the index says.
    let bytes = partition.get_ref();
    assert_eq!(&bytes[MIB as usize..][..1000], &first[..]);
    assert_eq!(&bytes[2 * MIB as usize..][..3000], &second[..]);

    // Adding one already there changes nothing.
    assert_eq!(
        add(&mut partition, size, [2; 32], 3000, &mut &second[..]).unwrap(),
        index
    );

    // Generation 2 is in slot 0; tear it, and generation 1 in slot 1 is
    // what the partition holds.
    partition.get_mut()[40] ^= 0xff;
    assert_eq!(read(&mut partition).unwrap().models, [model(1, MIB, 1000)]);
}

#[test]
fn places_models_clear_of_spans_being_written() {
    let index = Index {
        generation: 1,
        models: vec![model(1, MIB, MIB)],
    };
    // A file being written at 2 MiB, not listed yet.
    let reserved = [(2 * MIB, 3 * MIB)];
    assert_eq!(index.place(MIB, 8 * MIB), Some(2 * MIB));
    assert_eq!(index.place_beside(MIB, 8 * MIB, &reserved), Some(3 * MIB));
    assert_eq!(index.place_beside(5 * MIB + 1, 8 * MIB, &reserved), None);
}

#[test]
fn lists_a_model_written_beforehand() {
    let size = 4 * MIB;
    let mut partition = Cursor::new(vec![0u8; size as usize]);
    let offset = read(&mut partition).unwrap().place(10, size).unwrap();
    partition.get_mut()[offset as usize..offset as usize + 10].fill(7);
    // Until it's listed, the partition holds nothing.
    assert_eq!(read(&mut partition).unwrap(), Index::default());

    let listed = model(1, offset, 10);
    let index = list(&mut partition, listed.clone()).unwrap();
    assert_eq!(index.models, std::slice::from_ref(&listed));
    assert_eq!(read(&mut partition).unwrap(), index);
    // Listing it again changes nothing.
    assert_eq!(list(&mut partition, listed).unwrap(), index);
}

#[test]
fn refuses_what_doesnt_fit_or_runs_short() {
    let size = 2 * MIB;
    let mut partition = Cursor::new(vec![0u8; size as usize]);
    let big = vec![0u8; MIB as usize + 1];
    assert!(
        add(
            &mut partition,
            size,
            [1; 32],
            big.len() as u64,
            &mut &big[..]
        )
        .is_err()
    );
    assert!(add(&mut partition, size, [1; 32], 10, &mut &[0u8; 5][..]).is_err());
    assert_eq!(read(&mut partition).unwrap(), Index::default());
}

#[test]
fn removes_models_and_reuses_their_space() {
    let size = 8 * MIB;
    let mut partition = Cursor::new(vec![0u8; size as usize]);
    let bytes = vec![1u8; MIB as usize];
    add(&mut partition, size, [1; 32], MIB, &mut &bytes[..]).unwrap();
    add(&mut partition, size, [2; 32], MIB, &mut &bytes[..]).unwrap();

    let index = remove(&mut partition, &[1; 32]).unwrap();
    assert_eq!(index.models, [model(2, 2 * MIB, MIB)]);
    assert_eq!(read(&mut partition).unwrap(), index);
    // Removing what isn't there changes nothing.
    assert_eq!(remove(&mut partition, &[9; 32]).unwrap(), index);

    // The next model goes where the removed one was.
    let index = add(&mut partition, size, [3; 32], MIB, &mut &bytes[..]).unwrap();
    assert_eq!(index.find(&[3; 32]).unwrap().offset, MIB);
}
