// SPDX-License-Identifier: MPL-2.0

//! A FAT16 filesystem, written whole: what the test disk's EFI system
//! partition holds, so UEFI firmware finds `\EFI\BOOT\BOOTAA64.EFI` there
//! and starts it. Only what that needs: 8.3 names, directories and files,
//! no long names, written once.

/// The sector size. The cluster size is the smallest from 4 KiB up, in
/// powers of two, that keeps the count of clusters FAT16's.
const SECTOR: usize = 512;
const RESERVED: usize = 4;
const FATS: usize = 2;
const ROOT_ENTRIES: usize = 512;

/// A directory entry's attributes.
const DIRECTORY: u8 = 0x10;
const ARCHIVE: u8 = 0x20;
const VOLUME_LABEL: u8 = 0x08;

/// Something to put on the filesystem.
enum Node {
    File(Vec<u8>),
    Directory(Vec<(String, Node)>),
}

/// A FAT16 filesystem `size` bytes long, which starts `hidden` sectors into
/// its disk, labeled `label`, with volume ID `volume`, holding `files`, each
/// a path such as `EFI/BOOT/BOOTAA64.EFI` and its contents. Every name must
/// fit 8.3, in capitals.
pub fn fat16(
    size: usize,
    hidden: u32,
    label: &str,
    volume: u32,
    files: &[(&str, &[u8])],
) -> Vec<u8> {
    let sectors = size / SECTOR;
    let root_sectors = ROOT_ENTRIES * 32 / SECTOR;
    let mut cluster_sectors = 8;
    while sectors / cluster_sectors >= 65525 {
        cluster_sectors *= 2;
    }
    // FAT16 entries are 2 bytes, one per cluster, the first two reserved.
    let clusters_guess = sectors / cluster_sectors;
    let fat_sectors = ((clusters_guess + 2) * 2).div_ceil(SECTOR);
    let data_start = RESERVED + FATS * fat_sectors + root_sectors;
    let clusters = (sectors - data_start) / cluster_sectors;
    assert!(
        (4085..65525).contains(&clusters),
        "{clusters} clusters is not FAT16"
    );

    let mut image = vec![0u8; size];
    let boot = &mut image[..SECTOR];
    boot[..3].copy_from_slice(&[0xeb, 0x3c, 0x90]);
    boot[3..11].copy_from_slice(b"MSWIN4.1");
    boot[11..13].copy_from_slice(&(SECTOR as u16).to_le_bytes());
    boot[13] = cluster_sectors as u8;
    boot[14..16].copy_from_slice(&(RESERVED as u16).to_le_bytes());
    boot[16] = FATS as u8;
    boot[17..19].copy_from_slice(&(ROOT_ENTRIES as u16).to_le_bytes());
    // Too many sectors for the 16-bit count: the 32-bit one at 32 holds it.
    boot[21] = 0xf8;
    boot[22..24].copy_from_slice(&(fat_sectors as u16).to_le_bytes());
    boot[24..26].copy_from_slice(&32u16.to_le_bytes());
    boot[26..28].copy_from_slice(&64u16.to_le_bytes());
    boot[28..32].copy_from_slice(&hidden.to_le_bytes());
    boot[32..36].copy_from_slice(&(sectors as u32).to_le_bytes());
    boot[36] = 0x80;
    boot[38] = 0x29;
    boot[39..43].copy_from_slice(&volume.to_le_bytes());
    boot[43..54].copy_from_slice(&name83(label, true));
    boot[54..62].copy_from_slice(b"FAT16   ");
    boot[510] = 0x55;
    boot[511] = 0xaa;

    let mut tree = Vec::new();
    for (path, contents) in files {
        insert(&mut tree, path, contents);
    }

    let mut writer = Writer {
        image: &mut image,
        fat: vec![0u16; clusters + 2],
        next: 2,
        data_start,
        cluster_sectors,
    };
    writer.fat[0] = 0xfff8;
    writer.fat[1] = 0xffff;

    let mut root = vec![entry(&name83(label, true), VOLUME_LABEL, 0, 0)];
    for (name, node) in &tree {
        root.push(writer.write(name, node, 0));
    }
    let root_at = (RESERVED + FATS * fat_sectors) * SECTOR;
    for (i, item) in root.iter().enumerate() {
        writer.image[root_at + i * 32..root_at + i * 32 + 32].copy_from_slice(item);
    }

    let fat: Vec<u8> = writer.fat.iter().flat_map(|e| e.to_le_bytes()).collect();
    for copy in 0..FATS {
        let at = (RESERVED + copy * fat_sectors) * SECTOR;
        writer.image[at..at + fat.len()].copy_from_slice(&fat);
    }
    image
}

struct Writer<'a> {
    image: &'a mut [u8],
    fat: Vec<u16>,
    /// The next free cluster.
    next: usize,
    data_start: usize,
    cluster_sectors: usize,
}

impl Writer<'_> {
    /// A cluster's size, in bytes.
    fn cluster(&self) -> usize {
        self.cluster_sectors * SECTOR
    }

    /// Writes `node` in clusters of its own, and returns its directory
    /// entry. `parent` is the cluster of the directory it's in, 0 for root.
    fn write(&mut self, name: &str, node: &Node, parent: u16) -> [u8; 32] {
        match node {
            Node::File(contents) => {
                let first = self.store(contents);
                entry(&name83(name, false), ARCHIVE, first, contents.len() as u32)
            }
            Node::Directory(children) => {
                // Its cluster first, so `.` and `..` can name it.
                let own = self.allocate(self.cluster());
                let mut entries = vec![
                    entry(b".          ", DIRECTORY, own, 0),
                    entry(b"..         ", DIRECTORY, parent, 0),
                ];
                for (child, node) in children {
                    entries.push(self.write(child, node, own));
                }
                assert!(
                    entries.len() * 32 <= self.cluster(),
                    "a directory fits one cluster"
                );
                let at = self.offset(own);
                for (i, item) in entries.iter().enumerate() {
                    self.image[at + i * 32..at + i * 32 + 32].copy_from_slice(item);
                }
                entry(&name83(name, false), DIRECTORY, own, 0)
            }
        }
    }

    /// Writes `contents` in a chain of clusters, and returns the first.
    fn store(&mut self, contents: &[u8]) -> u16 {
        if contents.is_empty() {
            return 0;
        }
        let first = self.allocate(contents.len());
        let at = self.offset(first);
        self.image[at..at + contents.len()].copy_from_slice(contents);
        first
    }

    /// Takes enough clusters, in a row, for `len` bytes, chains them in the
    /// FAT, and returns the first.
    fn allocate(&mut self, len: usize) -> u16 {
        let count = len.div_ceil(self.cluster()).max(1);
        let first = self.next;
        assert!(first + count <= self.fat.len(), "the filesystem is full");
        for cluster in first..first + count {
            self.fat[cluster] = if cluster + 1 < first + count {
                (cluster + 1) as u16
            } else {
                0xffff
            };
        }
        self.next += count;
        first as u16
    }

    fn offset(&self, cluster: u16) -> usize {
        (self.data_start + (cluster as usize - 2) * self.cluster_sectors) * SECTOR
    }
}

/// Adds `path` to `tree`, making the directories on the way.
fn insert(tree: &mut Vec<(String, Node)>, path: &str, contents: &[u8]) {
    match path.split_once('/') {
        None => tree.push((path.to_owned(), Node::File(contents.to_vec()))),
        Some((dir, rest)) => {
            let at = match tree.iter().position(|(name, _)| name == dir) {
                Some(at) => at,
                None => {
                    tree.push((dir.to_owned(), Node::Directory(Vec::new())));
                    tree.len() - 1
                }
            };
            let Node::Directory(children) = &mut tree[at].1 else {
                panic!("{dir} is a file");
            };
            insert(children, rest, contents);
        }
    }
}

/// A 32-byte directory entry.
fn entry(name: &[u8; 11], attributes: u8, cluster: u16, size: u32) -> [u8; 32] {
    let mut out = [0u8; 32];
    out[..11].copy_from_slice(name);
    out[11] = attributes;
    out[26..28].copy_from_slice(&cluster.to_le_bytes());
    out[28..32].copy_from_slice(&size.to_le_bytes());
    out
}

/// `name` as an 8.3 name: 8 characters, then the 3 of its extension, each
/// padded with spaces. A label is 11 characters, with no extension.
fn name83(name: &str, label: bool) -> [u8; 11] {
    let mut out = [b' '; 11];
    if label {
        out[..name.len()].copy_from_slice(name.as_bytes());
        return out;
    }
    let (base, extension) = name.split_once('.').unwrap_or((name, ""));
    assert!(base.len() <= 8 && extension.len() <= 3, "{name} is not 8.3");
    out[..base.len()].copy_from_slice(base.as_bytes());
    out[8..8 + extension.len()].copy_from_slice(extension.as_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::fat16;

    #[test]
    fn a_file_reads_back_through_its_directories() {
        let efi = vec![7u8; 5000];
        let image = fat16(
            32 << 20,
            4096,
            "BOOT",
            0x1234_abcd,
            &[("EFI/BOOT/BOOTAA64.EFI", &efi)],
        );
        assert_eq!(&image[54..59], b"FAT16");
        assert_eq!(&image[43..47], b"BOOT");

        let sector = 512;
        let fat_sectors = u16::from_le_bytes([image[22], image[23]]) as usize;
        let fat = |cluster: usize| {
            u16::from_le_bytes([
                image[4 * sector + cluster * 2],
                image[4 * sector + cluster * 2 + 1],
            ])
        };
        let root = (4 + 2 * fat_sectors) * sector;
        let data = root + 32 * sector;
        let cluster_at = |cluster: usize| data + (cluster - 2) * 4096;
        let find = |at: usize, name: &[u8]| {
            (0..64).find_map(|i| {
                let entry = &image[at + i * 32..at + i * 32 + 32];
                (&entry[..11] == name).then(|| {
                    let cluster = u16::from_le_bytes([entry[26], entry[27]]) as usize;
                    let size = u32::from_le_bytes(entry[28..32].try_into().unwrap()) as usize;
                    (cluster, size)
                })
            })
        };

        let (efi_dir, _) = find(root, b"EFI        ").unwrap();
        let (boot_dir, _) = find(cluster_at(efi_dir), b"BOOT       ").unwrap();
        let (file, size) = find(cluster_at(boot_dir), b"BOOTAA64EFI").unwrap();
        assert_eq!(size, 5000);
        // 5000 bytes take two 4 KiB clusters, chained.
        assert_eq!(fat(file) as usize, file + 1);
        assert_eq!(fat(file + 1), 0xffff);
        assert_eq!(&image[cluster_at(file)..cluster_at(file) + 5000], &efi[..]);
    }
}
