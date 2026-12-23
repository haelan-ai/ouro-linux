// SPDX-License-Identifier: MPL-2.0

use std::{collections::BTreeMap, io::Cursor};

use crate::*;

/// Shared memory as a map of buffers, by ID.
#[derive(Default)]
struct Buffers(BTreeMap<u64, Vec<u8>>);

impl Memory for Buffers {
    fn read(&self, id: u64, offset: u64, len: u64) -> Option<Vec<u8>> {
        let buffer = self.0.get(&id)?;
        let end = offset.checked_add(len)? as usize;
        buffer.get(offset as usize..end).map(<[u8]>::to_vec)
    }

    fn write(&mut self, id: u64, offset: u64, bytes: &[u8]) -> bool {
        let Some(buffer) = self.0.get_mut(&id) else {
            return false;
        };
        let start = offset as usize;
        match buffer.get_mut(start..start + bytes.len()) {
            Some(range) => {
                range.copy_from_slice(bytes);
                true
            }
            None => false,
        }
    }
}

fn value(a: u64, b: u64, c: u64) -> Param {
    Param {
        kind: VALUE_INPUT,
        a,
        b,
        c,
    }
}

fn out() -> Param {
    Param {
        kind: VALUE_OUTPUT,
        ..Param::default()
    }
}

/// A memory reference to all of buffer `id`.
fn memref(kind: u64, id: u64, memory: &Buffers) -> Param {
    Param {
        kind,
        a: 0,
        b: memory.0[&id].len() as u64,
        c: id,
    }
}

/// A node's OP-TEE, talking to its files through memory: buffer 1 holds
/// names, 2 data.
struct Tee {
    files: Files,
    memory: Buffers,
}

impl Tee {
    fn new(files: Files) -> Self {
        Self {
            files,
            memory: Buffers::default(),
        }
    }

    fn name(&mut self, id: u64, name: &str) -> Param {
        let mut bytes = name.as_bytes().to_vec();
        bytes.push(0);
        self.memory.0.insert(id, bytes);
        memref(MEMREF_INPUT, id, &self.memory)
    }

    fn call(&mut self, params: &mut [Param]) -> Done {
        self.files.request(params, &mut self.memory)
    }

    fn create(&mut self, name: &str) -> u64 {
        let name = self.name(1, name);
        let mut params = [value(1, 0, 0), name, out()];
        assert_eq!(self.call(&mut params).result, SUCCESS);
        params[2].a
    }

    fn open(&mut self, name: &str) -> Result<u64, u32> {
        let name = self.name(1, name);
        let mut params = [value(0, 0, 0), name, out()];
        match self.call(&mut params).result {
            SUCCESS => Ok(params[2].a),
            error => Err(error),
        }
    }

    fn write(&mut self, handle: u64, at: u64, data: &[u8]) -> Done {
        self.memory.0.insert(2, data.to_vec());
        let data = memref(MEMREF_INPUT, 2, &self.memory);
        self.call(&mut [value(4, handle, at), data])
    }

    fn read(&mut self, handle: u64, at: u64, len: usize) -> Vec<u8> {
        self.memory.0.insert(2, vec![0; len]);
        let mut params = [value(3, handle, at), memref(MEMREF_OUTPUT, 2, &self.memory)];
        assert_eq!(self.call(&mut params).result, SUCCESS);
        self.memory.0[&2][..params[1].b as usize].to_vec()
    }

    fn close(&mut self, handle: u64) {
        assert_eq!(self.call(&mut [value(2, handle, 0)]).result, SUCCESS);
    }

    fn list(&mut self, dir: &str) -> Result<Vec<String>, u32> {
        let name = self.name(1, dir);
        let mut params = [value(8, 0, 0), name, out()];
        let result = self.call(&mut params).result;
        if result != SUCCESS {
            return Err(result);
        }
        let handle = params[2].a;
        let mut names = Vec::new();
        loop {
            self.memory.0.insert(2, vec![0; 64]);
            let mut params = [value(10, handle, 0), memref(MEMREF_OUTPUT, 2, &self.memory)];
            match self.call(&mut params).result {
                SUCCESS => {
                    let bytes = &self.memory.0[&2][..params[1].b as usize - 1];
                    names.push(String::from_utf8(bytes.to_vec()).unwrap());
                }
                ERROR_ITEM_NOT_FOUND => break,
                error => panic!("readdir: {error:#x}"),
            }
        }
        assert_eq!(self.call(&mut [value(9, handle, 0)]).result, SUCCESS);
        Ok(names)
    }
}

#[test]
fn a_file_is_created_written_read_and_truncated() {
    let mut tee = Tee::new(Files::default());
    let file = tee.create("/dirf.db");
    assert!(tee.write(file, 0, b"hello").changed);
    assert!(tee.write(file, 8, b"world").changed);
    assert_eq!(tee.read(file, 0, 64), b"hello\0\0\0world");
    assert_eq!(tee.read(file, 6, 4), b"\0\0wo");
    assert_eq!(tee.read(file, 100, 4), b"");
    assert!(tee.call(&mut [value(5, file, 3)]).changed);
    assert_eq!(tee.read(file, 0, 64), b"hel");
    tee.close(file);
    assert_eq!(tee.files.named()["dirf.db"], b"hel");
}

#[test]
fn opening_a_missing_file_is_not_found_and_creating_one_empties_it() {
    let mut tee = Tee::new(Files::default());
    assert_eq!(tee.open("/0"), Err(ERROR_ITEM_NOT_FOUND));
    let file = tee.create("/0");
    tee.write(file, 0, b"old");
    tee.close(file);
    let again = tee.create("/0");
    assert_eq!(tee.read(again, 0, 8), b"");
}

#[test]
fn renaming_respects_overwrite_and_open_handles_follow_the_contents() {
    let mut tee = Tee::new(Files::default());
    let a = tee.create("/a");
    tee.write(a, 0, b"A");
    let b = tee.create("/b");
    tee.write(b, 0, b"B");
    tee.close(b);

    let old = tee.name(1, "/a");
    let new = tee.name(3, "/b");
    assert_eq!(
        tee.call(&mut [value(7, 0, 0), old, new]).result,
        ERROR_ACCESS_CONFLICT
    );
    assert_eq!(tee.call(&mut [value(7, 1, 0), old, new]).result, SUCCESS);
    assert_eq!(tee.open("/a"), Err(ERROR_ITEM_NOT_FOUND));
    // The handle opened as /a reads what is now /b.
    assert_eq!(tee.read(a, 0, 4), b"A");
    let b = tee.open("/b").unwrap();
    assert_eq!(tee.read(b, 0, 4), b"A");
}

#[test]
fn a_removed_file_stays_readable_through_its_handle_until_closed() {
    let mut tee = Tee::new(Files::default());
    let file = tee.create("/gone");
    tee.write(file, 0, b"still here");
    let name = tee.name(1, "/gone");
    assert!(tee.call(&mut [value(6, 0, 0), name]).changed);
    assert_eq!(
        tee.call(&mut [value(6, 0, 0), name]).result,
        ERROR_ITEM_NOT_FOUND
    );
    assert_eq!(tee.read(file, 0, 16), b"still here");
    assert!(tee.files.named().is_empty());
    tee.close(file);
}

#[test]
fn a_directory_lists_each_name_one_step_inside_it() {
    let mut tee = Tee::new(Files::default());
    for name in ["/dirf.db", "/0", "/ta/1", "/ta/2", "/ta/x/3"] {
        let file = tee.create(name);
        tee.close(file);
    }
    assert_eq!(tee.list("/").unwrap(), ["0", "dirf.db", "ta"]);
    assert_eq!(tee.list("/ta").unwrap(), ["1", "2", "x"]);
    assert_eq!(tee.list("/none"), Err(ERROR_ITEM_NOT_FOUND));
}

#[test]
fn readdir_into_too_small_a_buffer_says_how_much_it_needs() {
    let mut tee = Tee::new(Files::default());
    let file = tee.create("/long-name");
    tee.close(file);
    let name = tee.name(1, "/");
    let mut params = [value(8, 0, 0), name, out()];
    tee.call(&mut params);
    tee.memory.0.insert(2, vec![0; 4]);
    let mut params = [
        value(10, params[2].a, 0),
        memref(MEMREF_OUTPUT, 2, &tee.memory),
    ];
    assert_eq!(tee.call(&mut params).result, ERROR_SHORT_BUFFER);
    assert_eq!(params[1].b, 10);
}

#[test]
fn names_that_leave_the_files_are_refused() {
    let mut tee = Tee::new(Files::default());
    for bad in ["/../x", "/a//b", "/a/./b"] {
        let name = tee.name(1, bad);
        assert_eq!(
            tee.call(&mut [value(1, 0, 0), name, out()]).result,
            ERROR_BAD_PARAMETERS,
            "{bad}"
        );
    }
}

#[test]
fn malformed_requests_are_refused_and_others_not_supported() {
    let mut tee = Tee::new(Files::default());
    assert_eq!(tee.call(&mut []).result, ERROR_BAD_PARAMETERS);
    assert_eq!(
        tee.call(&mut [value(3, 99, 0)]).result,
        ERROR_BAD_PARAMETERS
    );
    assert_eq!(tee.call(&mut [value(42, 0, 0)]).result, ERROR_NOT_SUPPORTED);
    // A memory reference past the end of its buffer.
    let file = tee.create("/f");
    tee.memory.0.insert(2, vec![0; 4]);
    let mut params = [
        value(4, file, 0),
        Param {
            kind: MEMREF_INPUT,
            a: 2,
            b: 4,
            c: 2,
        },
    ];
    assert_eq!(tee.call(&mut params).result, ERROR_BAD_PARAMETERS);
}

#[test]
fn the_partition_keeps_the_newest_whole_save() {
    let device = Cursor::new(vec![0; 1 << 20]);
    let (mut partition, files) = Partition::open(device).unwrap();
    assert!(files.is_empty());

    let first: BTreeMap<&str, &[u8]> = [("dirf.db", &b"one"[..]), ("0", b"zero")].into();
    assert!(partition.save(&first).unwrap());
    let second: BTreeMap<&str, &[u8]> = [("dirf.db", &b"two"[..])].into();
    assert!(partition.save(&second).unwrap());

    let device = partition.device().clone();
    let (_, files) = Partition::open(device.clone()).unwrap();
    assert_eq!(files, [("dirf.db".to_owned(), b"two".to_vec())].into());

    // A save cut before its header leaves the one before it standing:
    // the second save went to slot 1, so spoil that slot's files.
    let mut cut = device.into_inner();
    let slot = cut.len() / 2;
    cut[slot + 40] ^= 0xff;
    let (_, files) = Partition::open(Cursor::new(cut)).unwrap();
    assert_eq!(files["dirf.db"], b"one");
    assert_eq!(files["0"], b"zero");
}

#[test]
fn the_partition_refuses_files_that_do_not_fit() {
    let (mut partition, _) = Partition::open(Cursor::new(vec![0; 16 << 10])).unwrap();
    let big = vec![0; 8 << 10];
    let files: BTreeMap<&str, &[u8]> = [("big", big.as_slice())].into();
    assert!(!partition.save(&files).unwrap());
}

#[test]
fn files_come_back_from_what_was_kept() {
    let kept = [("dirf.db".to_owned(), b"kept".to_vec())].into();
    let mut tee = Tee::new(Files::new(kept));
    let file = tee.open("/dirf.db").unwrap();
    assert_eq!(tee.read(file, 0, 8), b"kept");
}
