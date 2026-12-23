// SPDX-License-Identifier: MPL-2.0

//! EROFS images, as Linux's `erofs` reads them (fs/erofs/erofs_fs.h): the
//! filesystem an extension is, read-only, written here from a tree of
//! directories, files and symbolic links. Only the plainest form: 4096-byte
//! blocks, uncompressed, each file's data in whole blocks of its own
//! (`EROFS_INODE_FLAT_PLAIN`), 32-byte inodes, no extended attributes, no
//! times, and everything owned by root. The same tree gives the same bytes
//! every time, so an extension's root hash is reproducible.
//!
//! ```text
//! block 0     the superblock, at byte 1024
//!             the inodes, from byte 2048, 32 bytes each: the root first,
//!             then each directory's entries together, in name order,
//!             then the first entry's subtree; on into later blocks
//! then        each inode's data, in the same order, from a block of its own
//! ```
//!
//! An inode's number (its "nid") is its byte offset over 32. A
//! directory's data is blocks of entries: in each, the 12-byte entries,
//! `.` and `..` among them, in name order, then their names, as the kernel
//! searches them.

#[cfg(test)]
mod tests;

use std::{collections::BTreeMap, fs, io, os::unix::fs::PermissionsExt, path::Path};

/// The filesystem's block, and its directories'.
pub const BLOCK: usize = 4096;

const MAGIC: u32 = 0xe0f5_e1e2;
/// Where the superblock is.
const SUPERBLOCK: usize = 1024;
/// Where the inodes start: after the superblock's 128 bytes, on a round
/// offset, as mkfs.erofs puts them.
const INODES: usize = 2048;
const INODE: usize = 32;
const DIRENT: usize = 12;

const S_IFREG: u16 = 0o100000;
const S_IFDIR: u16 = 0o040000;
const S_IFLNK: u16 = 0o120000;

/// The file types a directory entry names.
const FT_REG_FILE: u8 = 1;
const FT_DIR: u8 = 2;
const FT_SYMLINK: u8 = 7;

/// A tree to write: a directory, a file or a symbolic link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    /// Its permission bits, and its entries by name.
    Directory(u16, BTreeMap<String, Node>),
    /// Its permission bits, and its bytes.
    File(u16, Vec<u8>),
    /// Its target.
    Link(String),
}

impl Node {
    /// The tree at `path`, a directory: its directories, regular files and
    /// symbolic links, each with its permission bits but set-user-ID,
    /// set-group-ID and sticky. Anything else, such as a device, is
    /// refused, and so is a name that isn't UTF-8.
    pub fn read(path: &Path) -> io::Result<Node> {
        let metadata = fs::symlink_metadata(path)?;
        let permissions = (metadata.permissions().mode() & 0o777) as u16;
        let kind = metadata.file_type();
        if kind.is_symlink() {
            let target = fs::read_link(path)?;
            let target = target.to_str().ok_or_else(|| {
                io::Error::other(format!(
                    "{}: a link whose target isn't UTF-8",
                    path.display()
                ))
            })?;
            Ok(Node::Link(target.to_owned()))
        } else if kind.is_file() {
            Ok(Node::File(permissions, fs::read(path)?))
        } else if kind.is_dir() {
            let mut entries = BTreeMap::new();
            for entry in fs::read_dir(path)? {
                let entry = entry?;
                let name = entry.file_name().into_string().map_err(|name| {
                    io::Error::other(format!("{}: {name:?} isn't UTF-8", path.display()))
                })?;
                entries.insert(name, Node::read(&entry.path())?);
            }
            Ok(Node::Directory(permissions, entries))
        } else {
            Err(io::Error::other(format!(
                "{}: only directories, files and links go in an image",
                path.display()
            )))
        }
    }

    /// Each regular file in the tree, by its path from the tree's root
    /// (`bin/gpu`, no leading slash), in path order.
    pub fn files(&self) -> Vec<(String, &[u8])> {
        let mut files = Vec::new();
        self.collect("", &mut files);
        files
    }

    /// The node at `path` in the tree, from its root (`bin/gpu`, no
    /// leading slash), not following links.
    pub fn find(&self, path: &str) -> Option<&Node> {
        path.split('/').try_fold(self, |node, name| match node {
            Node::Directory(_, entries) => entries.get(name),
            _ => None,
        })
    }

    fn collect<'a>(&'a self, prefix: &str, files: &mut Vec<(String, &'a [u8])>) {
        match self {
            Node::Directory(_, entries) => {
                for (name, node) in entries {
                    node.collect(&format!("{prefix}{name}/"), files);
                }
            }
            Node::File(_, bytes) => {
                files.push((prefix.trim_end_matches('/').to_owned(), bytes));
            }
            Node::Link(_) => {}
        }
    }

    fn mode(&self) -> u16 {
        match self {
            Node::Directory(permissions, _) => S_IFDIR | permissions,
            Node::File(permissions, _) => S_IFREG | permissions,
            Node::Link(_) => S_IFLNK | 0o777,
        }
    }

    fn file_type(&self) -> u8 {
        match self {
            Node::Directory(..) => FT_DIR,
            Node::File(..) => FT_REG_FILE,
            Node::Link(_) => FT_SYMLINK,
        }
    }
}

/// One inode as it's laid out: its node, its parent's index, and its
/// entries' names and indexes, if it's a directory.
struct Inode<'a> {
    node: &'a Node,
    parent: usize,
    children: Vec<(&'a str, usize)>,
}

/// The image of `root`, which must be a directory.
pub fn image(root: &Node) -> Result<Vec<u8>, String> {
    if !matches!(root, Node::Directory(..)) {
        return Err("an image's root is a directory".to_owned());
    }
    // The inodes: the root, then each directory's entries together, and
    // after them the first entry's subtree, depth first.
    let mut inodes = vec![Inode {
        node: root,
        parent: 0,
        children: Vec::new(),
    }];
    let mut pending = vec![0];
    while let Some(at) = pending.pop() {
        let Node::Directory(_, entries) = inodes[at].node else {
            continue;
        };
        let mut children = Vec::new();
        for (name, node) in entries {
            if name.is_empty() || name == "." || name == ".." || name.contains('/') {
                return Err(format!("{name:?} can't be a name in a directory"));
            }
            if name.len() > 255 {
                return Err(format!("{name} is longer than a name can be"));
            }
            children.push((name.as_str(), inodes.len()));
            inodes.push(Inode {
                node,
                parent: at,
                children: Vec::new(),
            });
        }
        // In name order: the first entry's subtree next.
        pending.extend(children.iter().rev().map(|&(_, child)| child));
        inodes[at].children = children;
    }
    let nid = |at: usize| ((INODES + at * INODE) / INODE) as u64;
    let last = nid(inodes.len() - 1);
    if u16::try_from(nid(0)).is_err() || last > u64::from(u32::MAX) {
        return Err("too many files for an image".to_owned());
    }

    // Each inode's data, in whole blocks.
    let mut data: Vec<Vec<u8>> = Vec::with_capacity(inodes.len());
    for (at, inode) in inodes.iter().enumerate() {
        data.push(match inode.node {
            Node::File(_, bytes) => bytes.clone(),
            Node::Link(target) => target.as_bytes().to_vec(),
            Node::Directory(..) => {
                let mut entries: Vec<(&str, u64, u8)> =
                    vec![(".", nid(at), FT_DIR), ("..", nid(inode.parent), FT_DIR)];
                entries.extend(
                    inode
                        .children
                        .iter()
                        .map(|&(name, child)| (name, nid(child), inodes[child].node.file_type())),
                );
                entries.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
                directory(&entries)
            }
        });
    }
    let first = (INODES + inodes.len() * INODE).div_ceil(BLOCK);
    let mut starts = Vec::with_capacity(inodes.len());
    let mut next = first;
    for bytes in &data {
        starts.push(if bytes.is_empty() { 0 } else { next });
        next += bytes.len().div_ceil(BLOCK);
    }
    let blocks = next;
    let blocks32 = u32::try_from(blocks).map_err(|_| "an image too large".to_owned())?;

    let mut image = vec![0u8; blocks * BLOCK];
    // The superblock.
    let sb = &mut image[SUPERBLOCK..SUPERBLOCK + 128];
    sb[0..4].copy_from_slice(&MAGIC.to_le_bytes());
    sb[12] = 12; // blkszbits: 4096
    sb[14..16].copy_from_slice(&(nid(0) as u16).to_le_bytes());
    sb[16..24].copy_from_slice(&(inodes.len() as u64).to_le_bytes());
    sb[36..40].copy_from_slice(&blocks32.to_le_bytes());

    // The inodes, compact, each with its data where `starts` says.
    for (at, (inode, bytes)) in inodes.iter().zip(&data).enumerate() {
        let size = match inode.node {
            Node::Directory(..) => bytes.len().div_ceil(BLOCK) * BLOCK,
            _ => bytes.len(),
        };
        let size = u32::try_from(size)
            .map_err(|_| "a file of 4 GiB or more, which this image can't hold".to_owned())?;
        let nlink: u16 = match inode.node {
            Node::Directory(..) => {
                let subdirectories = inode
                    .children
                    .iter()
                    .filter(|&&(_, child)| matches!(inodes[child].node, Node::Directory(..)))
                    .count();
                u16::try_from(2 + subdirectories).map_err(|_| "too many directories in one")?
            }
            _ => 1,
        };
        let raw = &mut image[INODES + at * INODE..][..INODE];
        // i_format 0: compact, flat and plain.
        raw[4..6].copy_from_slice(&inode.node.mode().to_le_bytes());
        raw[6..8].copy_from_slice(&nlink.to_le_bytes());
        raw[8..12].copy_from_slice(&size.to_le_bytes());
        raw[16..20].copy_from_slice(&(starts[at] as u32).to_le_bytes());
        raw[20..24].copy_from_slice(&(at as u32 + 1).to_le_bytes());
        if !bytes.is_empty() {
            image[starts[at] * BLOCK..][..bytes.len()].copy_from_slice(bytes);
        }
    }
    Ok(image)
}

/// A directory's data: its `entries`, each a name, an inode's number and
/// a file type, in name order, in blocks, each its entries' 12-byte heads
/// then their names, zeros after the last.
fn directory(entries: &[(&str, u64, u8)]) -> Vec<u8> {
    let mut data = Vec::new();
    let mut rest = entries;
    while !rest.is_empty() {
        // As many as fit a block.
        let mut count = 0;
        let mut used = 0;
        while count < rest.len() && used + DIRENT + rest[count].0.len() <= BLOCK {
            used += DIRENT + rest[count].0.len();
            count += 1;
        }
        let mut block = vec![0u8; BLOCK];
        let mut name_at = count * DIRENT;
        for (n, &(name, nid, file_type)) in rest[..count].iter().enumerate() {
            let head = &mut block[n * DIRENT..][..DIRENT];
            head[0..8].copy_from_slice(&nid.to_le_bytes());
            head[8..10].copy_from_slice(&(name_at as u16).to_le_bytes());
            head[10] = file_type;
            block[name_at..name_at + name.len()].copy_from_slice(name.as_bytes());
            name_at += name.len();
        }
        data.extend(block);
        rest = &rest[count..];
    }
    data
}
