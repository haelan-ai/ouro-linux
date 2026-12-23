// SPDX-License-Identifier: MPL-2.0

//! dm-verity hash trees, as `veritysetup format --salt=- --uuid=` with
//! the zero UUID writes them for an extension: SHA-256, 4096-byte data and
//! hash blocks, no salt.
//!
//! ```text
//! block 0     the superblock (cryptsetup's `struct verity_sb`), zeros after
//! then        the levels, highest first: each the hashes of the blocks
//!             below it, 32 bytes each, zeros to a whole block; the
//!             lowest hashes the image's blocks, the highest is one block
//! ```
//!
//! The root hash is the SHA-256 of the highest level's block. The kernel
//! reads only the levels: the superblock is there so the tree is the same
//! bytes `veritysetup` gives, and so `veritysetup verify` reads it.
//!
//! The SHA-256 is the caller's, so this library needs no crate for it.

#[cfg(test)]
mod tests;

/// The block size, of the image's blocks and of the tree's.
pub const BLOCK: usize = 4096;

/// A tree and the root hash it comes to.
pub struct Tree {
    /// The superblock's block, then the levels, highest first.
    pub bytes: Vec<u8>,
    pub root: [u8; 32],
}

/// The tree of `image`, which must be at least one whole block and whole
/// blocks only, hashed with `sha256`.
pub fn tree(image: &[u8], sha256: fn(&[u8]) -> [u8; 32]) -> Result<Tree, String> {
    if image.is_empty() || !image.len().is_multiple_of(BLOCK) {
        return Err(format!(
            "an image of {} bytes isn't whole {BLOCK}-byte blocks",
            image.len()
        ));
    }
    let leaves: Vec<[u8; 32]> = image.chunks(BLOCK).map(sha256).collect();
    tree_of(&leaves, sha256)
}

/// The tree whose image's blocks hash to `leaves`, one each, in order:
/// what `tree` gives for the image, without holding it, so a file too
/// large for memory is hashed a block at a time, on as many threads as the
/// caller likes, and its tree made from that.
pub fn tree_of(leaves: &[[u8; 32]], sha256: fn(&[u8]) -> [u8; 32]) -> Result<Tree, String> {
    if leaves.is_empty() {
        return Err("an image of no blocks has no tree".to_owned());
    }
    let whole = |hashes: Vec<u8>| -> Vec<u8> {
        let mut hashes = hashes;
        hashes.resize(hashes.len().next_multiple_of(BLOCK), 0);
        hashes
    };
    let mut levels = vec![whole(leaves.concat())];
    while levels[levels.len() - 1].len() > BLOCK {
        let next = whole(
            levels[levels.len() - 1]
                .chunks(BLOCK)
                .flat_map(sha256)
                .collect(),
        );
        levels.push(next);
    }
    let mut bytes = superblock(leaves.len());
    for level in levels.iter().rev() {
        bytes.extend(level);
    }
    let root = sha256(&bytes[BLOCK..2 * BLOCK]);
    Ok(Tree { bytes, root })
}

/// The superblock's block for an image of `blocks` blocks: cryptsetup's
/// `struct verity_sb`, 512 bytes, then zeros.
fn superblock(blocks: usize) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(BLOCK);
    bytes.extend(b"verity\0\0");
    bytes.extend(1u32.to_le_bytes()); // version
    bytes.extend(1u32.to_le_bytes()); // hash type: the one without the salt first
    bytes.extend([0; 16]); // UUID
    let mut algorithm = [0; 32];
    algorithm[..6].copy_from_slice(b"sha256");
    bytes.extend(algorithm);
    bytes.extend((BLOCK as u32).to_le_bytes()); // data block size
    bytes.extend((BLOCK as u32).to_le_bytes()); // hash block size
    bytes.extend((blocks as u64).to_le_bytes());
    bytes.extend(0u16.to_le_bytes()); // salt size
    bytes.resize(BLOCK, 0);
    bytes
}
