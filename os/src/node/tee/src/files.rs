// SPDX-License-Identifier: MPL-2.0

//! OP-TEE's files, by name, and its file requests (`OPTEE_RPC_CMD_FS`).

use std::collections::{BTreeMap, VecDeque};

use crate::{
    ERROR_ACCESS_CONFLICT, ERROR_BAD_PARAMETERS, ERROR_ITEM_NOT_FOUND, ERROR_NOT_SUPPORTED,
    ERROR_SHORT_BUFFER, MEMREF_INOUT, MEMREF_INPUT, MEMREF_OUTPUT, Memory, Param, SUCCESS,
    VALUE_INOUT, VALUE_INPUT, VALUE_OUTPUT,
};

/// The file operations (`OPTEE_RPC_FS_*`), the first value's `a`.
const OPEN: u64 = 0;
const CREATE: u64 = 1;
const CLOSE: u64 = 2;
const READ: u64 = 3;
const WRITE: u64 = 4;
const TRUNCATE: u64 = 5;
const REMOVE: u64 = 6;
const RENAME: u64 = 7;
const OPENDIR: u64 = 8;
const CLOSEDIR: u64 = 9;
const READDIR: u64 = 10;

/// The longest name OP-TEE may give.
const NAME_MAX: u64 = 4096;

/// OP-TEE's files, and what it has open. A handle names a file's contents,
/// not its name, as a file descriptor does: a file renamed or removed
/// while open stays readable through it.
#[derive(Default)]
pub struct Files {
    /// Each name's contents.
    names: BTreeMap<String, u64>,
    contents: BTreeMap<u64, Vec<u8>>,
    next: u64,
    /// Open files, by handle.
    open: BTreeMap<u64, u64>,
    /// Open directories, by handle: the names still to list.
    dirs: BTreeMap<u64, VecDeque<String>>,
    handles: u64,
}

/// What a request did: its result, and whether the files changed, so
/// they must be kept again before it's answered.
#[derive(Debug, PartialEq, Eq)]
pub struct Done {
    pub result: u32,
    pub changed: bool,
}

impl Done {
    fn kept(result: u32) -> Self {
        Self {
            result,
            changed: false,
        }
    }

    fn changed() -> Self {
        Self {
            result: SUCCESS,
            changed: true,
        }
    }
}

impl Files {
    /// The files `kept` holds, by name, as the partition gave them.
    pub fn new(kept: BTreeMap<String, Vec<u8>>) -> Self {
        let mut files = Self::default();
        for (name, data) in kept {
            files.add(name, data);
        }
        files
    }

    /// Every named file, to keep.
    pub fn named(&self) -> BTreeMap<&str, &[u8]> {
        self.names
            .iter()
            .map(|(name, id)| (name.as_str(), self.contents[id].as_slice()))
            .collect()
    }

    /// Answers a file request, changing `params` as the answer carries
    /// them.
    pub fn request(&mut self, params: &mut [Param], memory: &mut impl Memory) -> Done {
        let Some(first) = params.first() else {
            return Done::kept(ERROR_BAD_PARAMETERS);
        };
        if !is_value(first) {
            return Done::kept(ERROR_BAD_PARAMETERS);
        }
        let (op, handle, at) = (first.a, first.b, first.c);
        match (op, params.len()) {
            (OPEN | CREATE, 3) => {
                let Some(name) = name(&params[1], memory) else {
                    return Done::kept(ERROR_BAD_PARAMETERS);
                };
                let id = match (op, self.names.get(&name)) {
                    (OPEN, Some(&id)) => id,
                    (OPEN, None) => return Done::kept(ERROR_ITEM_NOT_FOUND),
                    (_, Some(&id)) => {
                        self.contents.insert(id, Vec::new());
                        id
                    }
                    (_, None) => self.add(name, Vec::new()),
                };
                self.handles += 1;
                self.open.insert(self.handles, id);
                params[2].a = self.handles;
                Done {
                    result: SUCCESS,
                    changed: op == CREATE,
                }
            }
            (CLOSE, 1) => match self.open.remove(&handle) {
                Some(_) => {
                    self.collect();
                    Done::kept(SUCCESS)
                }
                None => Done::kept(ERROR_BAD_PARAMETERS),
            },
            (READ, 2) if is_memref(&params[1]) => {
                let Some(data) = self.open.get(&handle).map(|id| &self.contents[id]) else {
                    return Done::kept(ERROR_BAD_PARAMETERS);
                };
                let start = (at as usize).min(data.len());
                let end = start.saturating_add(params[1].b as usize).min(data.len());
                if !memory.write(params[1].c, params[1].a, &data[start..end]) {
                    return Done::kept(ERROR_BAD_PARAMETERS);
                }
                params[1].b = (end - start) as u64;
                Done::kept(SUCCESS)
            }
            (WRITE, 2) if is_memref(&params[1]) => {
                let Some(&id) = self.open.get(&handle) else {
                    return Done::kept(ERROR_BAD_PARAMETERS);
                };
                let Some(bytes) = memory.read(params[1].c, params[1].a, params[1].b) else {
                    return Done::kept(ERROR_BAD_PARAMETERS);
                };
                let data = self
                    .contents
                    .get_mut(&id)
                    .expect("open files have contents");
                let at = at as usize;
                if data.len() < at + bytes.len() {
                    data.resize(at + bytes.len(), 0);
                }
                data[at..at + bytes.len()].copy_from_slice(&bytes);
                Done::changed()
            }
            (TRUNCATE, 1) => {
                let Some(&id) = self.open.get(&handle) else {
                    return Done::kept(ERROR_BAD_PARAMETERS);
                };
                self.contents
                    .get_mut(&id)
                    .expect("open files have contents")
                    .resize(at as usize, 0);
                Done::changed()
            }
            (REMOVE, 2) => {
                let Some(name) = name(&params[1], memory) else {
                    return Done::kept(ERROR_BAD_PARAMETERS);
                };
                if self.names.remove(&name).is_none() {
                    return Done::kept(ERROR_ITEM_NOT_FOUND);
                }
                self.collect();
                Done::changed()
            }
            (RENAME, 3) => {
                let (Some(old), Some(new)) = (name(&params[1], memory), name(&params[2], memory))
                else {
                    return Done::kept(ERROR_BAD_PARAMETERS);
                };
                let overwrite = handle != 0;
                if !overwrite && self.names.contains_key(&new) {
                    return Done::kept(ERROR_ACCESS_CONFLICT);
                }
                let Some(id) = self.names.remove(&old) else {
                    return Done::kept(ERROR_ITEM_NOT_FOUND);
                };
                self.names.insert(new, id);
                self.collect();
                Done::changed()
            }
            (OPENDIR, 3) => {
                let Some(dir) = name(&params[1], memory) else {
                    return Done::kept(ERROR_BAD_PARAMETERS);
                };
                let entries = self.entries(&dir);
                if entries.is_empty() {
                    return Done::kept(ERROR_ITEM_NOT_FOUND);
                }
                self.handles += 1;
                self.dirs.insert(self.handles, entries);
                params[2].a = self.handles;
                Done::kept(SUCCESS)
            }
            (CLOSEDIR, 1) => match self.dirs.remove(&handle) {
                Some(_) => Done::kept(SUCCESS),
                None => Done::kept(ERROR_BAD_PARAMETERS),
            },
            (READDIR, 2) if is_memref(&params[1]) => {
                let Some(entries) = self.dirs.get_mut(&handle) else {
                    return Done::kept(ERROR_BAD_PARAMETERS);
                };
                let Some(entry) = entries.pop_front() else {
                    return Done::kept(ERROR_ITEM_NOT_FOUND);
                };
                let mut bytes = entry.into_bytes();
                bytes.push(0);
                let room = params[1].b;
                params[1].b = bytes.len() as u64;
                if (bytes.len() as u64) > room {
                    return Done::kept(ERROR_SHORT_BUFFER);
                }
                if !memory.write(params[1].c, params[1].a, &bytes) {
                    return Done::kept(ERROR_BAD_PARAMETERS);
                }
                Done::kept(SUCCESS)
            }
            (OPEN..=READDIR, _) => Done::kept(ERROR_BAD_PARAMETERS),
            _ => Done::kept(ERROR_NOT_SUPPORTED),
        }
    }

    /// Adds a file named `name` holding `data`, and returns its contents'
    /// ID.
    fn add(&mut self, name: String, data: Vec<u8>) -> u64 {
        self.next += 1;
        self.contents.insert(self.next, data);
        self.names.insert(name, self.next);
        self.next
    }

    /// Forgets contents neither a name nor a handle holds any longer.
    fn collect(&mut self) {
        let held: Vec<u64> = self
            .names
            .values()
            .chain(self.open.values())
            .copied()
            .collect();
        self.contents.retain(|id, _| held.contains(id));
    }

    /// What `dir` holds: each name one step inside it, files and the
    /// directories files are in alike, as listing a directory gives them.
    fn entries(&self, dir: &str) -> VecDeque<String> {
        let prefix = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        let mut entries: Vec<String> = self
            .names
            .keys()
            .filter_map(|name| name.strip_prefix(&prefix))
            .map(|rest| rest.split('/').next().unwrap_or(rest).to_owned())
            .collect();
        entries.dedup();
        entries.into()
    }
}

fn is_value(param: &Param) -> bool {
    matches!(param.kind, VALUE_INPUT | VALUE_OUTPUT | VALUE_INOUT)
}

fn is_memref(param: &Param) -> bool {
    matches!(param.kind, MEMREF_INPUT | MEMREF_OUTPUT | MEMREF_INOUT)
}

/// The name a memory reference holds: text up to its first NUL, without
/// a leading `/`, and with no empty, `.` or `..` part, since a name only
/// ever means one of OP-TEE's own files.
fn name(param: &Param, memory: &impl Memory) -> Option<String> {
    if !is_memref(param) || param.b > NAME_MAX {
        return None;
    }
    let bytes = memory.read(param.c, param.a, param.b)?;
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let text = std::str::from_utf8(&bytes[..end]).ok()?;
    let text = text.trim_start_matches('/').trim_end_matches('/');
    if text
        .split('/')
        .any(|part| part.is_empty() || part == "." || part == "..")
        && !text.is_empty()
    {
        return None;
    }
    Some(text.to_owned())
}
