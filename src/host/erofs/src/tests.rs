// SPDX-License-Identifier: MPL-2.0

use std::collections::BTreeMap;

use super::{BLOCK, Node, image};

fn tree() -> Node {
    let mut bin = BTreeMap::new();
    bin.insert(
        "tool".to_owned(),
        Node::File(0o755, b"#!/bin/sh\n".to_vec()),
    );
    let mut many = BTreeMap::new();
    // Enough long names that the directory takes more than one block.
    for n in 0..300 {
        many.insert(
            format!("entry-with-a-long-name-{n:04}"),
            Node::File(0o644, vec![n as u8; n]),
        );
    }
    let mut root = BTreeMap::new();
    root.insert("bin".to_owned(), Node::Directory(0o755, bin));
    root.insert("many".to_owned(), Node::Directory(0o755, many));
    root.insert("empty".to_owned(), Node::File(0o644, Vec::new()));
    root.insert(
        "large".to_owned(),
        Node::File(0o644, vec![7; 3 * BLOCK + 5]),
    );
    root.insert("link".to_owned(), Node::Link("bin/tool".to_owned()));
    Node::Directory(0o755, root)
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

#[test]
fn the_same_tree_is_the_same_image() {
    assert_eq!(image(&tree()).unwrap(), image(&tree()).unwrap());
}

#[test]
fn the_superblock_names_the_root_and_counts_the_blocks() {
    let image = image(&tree()).unwrap();
    assert_eq!(image.len() % BLOCK, 0);
    assert_eq!(u32_at(&image, 1024), 0xe0f5_e1e2);
    assert_eq!(image[1024 + 12], 12);
    // The root's inode is the first, at byte 2048.
    assert_eq!(u16_at(&image, 1024 + 14), 2048 / 32);
    assert_eq!(u32_at(&image, 1024 + 36) as usize, image.len() / BLOCK);
    // 5 entries at the root, 1 in bin, 300 in many, and the root.
    assert_eq!(u32_at(&image, 1024 + 16), 1 + 5 + 1 + 300);
    // The root: a directory of mode 0755 with three links (., and bin's
    // and many's ..).
    assert_eq!(u16_at(&image, 2048 + 4), 0o040755);
    assert_eq!(u16_at(&image, 2048 + 6), 4);
}

#[test]
fn a_file_is_its_bytes_from_its_block() {
    let image = image(&tree()).unwrap();
    // A directory's entries together, then each subtree: root, bin, empty,
    // large, link, many, bin/tool, ...
    let inode = |at: usize| &image[2048 + at * 32..][..32];
    let large = inode(3);
    assert_eq!(u16_at(large, 4), 0o100644);
    assert_eq!(u32_at(large, 8) as usize, 3 * BLOCK + 5);
    let start = u32_at(large, 16) as usize * BLOCK;
    assert!(image[start..start + 3 * BLOCK + 5].iter().all(|&b| b == 7));
    // An empty file has no block.
    assert_eq!(u32_at(inode(2), 8), 0);
    let tool = inode(6);
    assert_eq!(u16_at(tool, 4), 0o100755);
    let start = u32_at(tool, 16) as usize * BLOCK;
    assert_eq!(&image[start..start + 10], b"#!/bin/sh\n");
}

#[test]
fn a_directory_lists_dot_and_dot_dot_with_its_entries_in_name_order() {
    let image = image(&tree()).unwrap();
    let root = &image[2048..2048 + 32];
    let start = u32_at(root, 16) as usize * BLOCK;
    let block = &image[start..start + BLOCK];
    let count = u16_at(block, 8) as usize / 12;
    let names: Vec<&str> = (0..count)
        .map(|n| {
            let at = u16_at(block, n * 12 + 8) as usize;
            let end = if n + 1 < count {
                u16_at(block, (n + 1) * 12 + 8) as usize
            } else {
                at + block[at..].iter().position(|&b| b == 0).unwrap()
            };
            std::str::from_utf8(&block[at..end]).unwrap()
        })
        .collect();
    assert_eq!(names, [".", "..", "bin", "empty", "large", "link", "many"]);
}

#[test]
fn the_files_are_listed_by_path() {
    let tree = tree();
    let files = tree.files();
    assert_eq!(files[0], ("bin/tool".to_owned(), &b"#!/bin/sh\n"[..]));
    assert_eq!(files[1].0, "empty");
    assert_eq!(files[3].0, "many/entry-with-a-long-name-0000");
    assert_eq!(files.len(), 1 + 2 + 300);
}

#[test]
fn a_root_that_isnt_a_directory_or_a_bad_name_is_refused() {
    assert!(image(&Node::File(0o644, Vec::new())).is_err());
    let mut root = BTreeMap::new();
    root.insert("a/b".to_owned(), Node::File(0o644, Vec::new()));
    assert!(image(&Node::Directory(0o755, root)).is_err());
}

#[test]
fn a_node_is_found_by_its_path() {
    let tree = tree();
    assert_eq!(
        tree.find("bin/tool"),
        Some(&Node::File(0o755, b"#!/bin/sh\n".to_vec()))
    );
    assert_eq!(tree.find("link"), Some(&Node::Link("bin/tool".to_owned())));
    assert_eq!(tree.find("link/tool"), None);
    assert_eq!(tree.find("bin/other"), None);
}
