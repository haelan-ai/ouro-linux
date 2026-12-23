// SPDX-License-Identifier: MPL-2.0

use protocol::sha256;

use super::{BLOCK, tree, tree_of};

#[test]
fn one_level_hashes_the_image_and_its_block_is_the_root() {
    let image: Vec<u8> = (0..3 * BLOCK).map(|n| (n / BLOCK) as u8).collect();
    let tree = tree(&image, sha256).unwrap();
    assert_eq!(tree.bytes.len(), 2 * BLOCK);
    assert_eq!(&tree.bytes[..8], b"verity\0\0");
    // The image's block count, in the superblock.
    assert_eq!(tree.bytes[72..80], 3u64.to_le_bytes());
    for (n, block) in image.chunks(BLOCK).enumerate() {
        assert_eq!(tree.bytes[BLOCK + n * 32..][..32], sha256(block));
    }
    assert!(tree.bytes[BLOCK + 96..].iter().all(|&byte| byte == 0));
    assert_eq!(tree.root, sha256(&tree.bytes[BLOCK..]));
}

#[test]
fn more_than_128_blocks_take_a_level_above_and_it_comes_first() {
    let image: Vec<u8> = (0..129 * BLOCK).map(|n| (n % 251) as u8).collect();
    let tree = tree(&image, sha256).unwrap();
    // The superblock, the top level, then two blocks of the image's hashes.
    assert_eq!(tree.bytes.len(), 4 * BLOCK);
    let lowest = &tree.bytes[2 * BLOCK..];
    assert_eq!(lowest[128 * 32..][..32], sha256(&image[128 * BLOCK..]));
    assert_eq!(tree.bytes[BLOCK..][..32], sha256(&lowest[..BLOCK]));
    assert_eq!(tree.bytes[BLOCK + 32..][..32], sha256(&lowest[BLOCK..]));
    assert_eq!(tree.root, sha256(&tree.bytes[BLOCK..2 * BLOCK]));
}

#[test]
fn an_image_of_part_of_a_block_is_refused() {
    assert!(tree(&[], sha256).is_err());
    assert!(tree(&[0; BLOCK + 1], sha256).is_err());
}

#[test]
fn a_tree_from_the_blocks_hashes_is_the_images_tree() {
    for blocks in [1, 128, 129, 128 * 128 + 1] {
        let image: Vec<u8> = (0..blocks * BLOCK).map(|n| (n % 253) as u8).collect();
        let leaves: Vec<[u8; 32]> = image.chunks(BLOCK).map(sha256).collect();
        let (whole, from) = (
            tree(&image, sha256).unwrap(),
            tree_of(&leaves, sha256).unwrap(),
        );
        assert_eq!(whole.root, from.root, "{blocks} blocks");
        assert!(whole.bytes == from.bytes, "{blocks} blocks");
    }
    assert!(tree_of(&[], sha256).is_err());
}
