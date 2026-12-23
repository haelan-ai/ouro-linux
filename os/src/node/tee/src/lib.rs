// SPDX-License-Identifier: MPL-2.0

//! The normal world's side of the trusted execution environment, OP-TEE:
//! what its supplicant does for it, on a board whose OP-TEE keeps its
//! files through Linux (`tee=ree` in the board's file, OP-TEE's
//! `CFG_REE_FS`). The fTPM's state is among those files: OP-TEE encrypts
//! and authenticates each one itself, and asks the normal world only to
//! keep them.
//!
//! OP-TEE asks through the kernel's TEE device. Each request is a function
//! and its parameters ([`Param`]); this crate answers two kinds:
//!
//! - shared memory, which OP-TEE asks the supplicant to allocate and free
//!   (the device side, in `main.rs`, does that);
//! - files ([`Files`]): open, create, close, read, write, truncate, remove,
//!   rename, and listing a directory, by name.
//!
//! Anything else (loading a trusted application from a file, sockets,
//! profiling) isn't supported: the Jetson's OP-TEE has its trusted
//! applications built in.
//!
//! The files live in memory and are kept on the `tee` partition, raw, in
//! two slots ([`Partition`]), the way config keeps its own: every change
//! is written whole to the older slot and flushed before it is answered,
//! so a power cut leaves the last whole state, and OP-TEE, which makes its
//! own changes safe by writing new blocks before the one that names them,
//! never finds a change it was told was made gone.

mod files;
mod partition;

pub use files::{Done, Files};
pub use partition::{Device, Partition};

#[cfg(test)]
mod tests;

/// A parameter of a request, as the kernel's TEE device gives it: for a
/// value, `a`, `b` and `c`; for a memory reference, `a` the offset into a
/// piece of shared memory, `b` the size and `c` the memory's ID.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Param {
    pub kind: u64,
    pub a: u64,
    pub b: u64,
    pub c: u64,
}

/// A parameter's kind (`TEE_IOCTL_PARAM_ATTR_TYPE_*`).
pub const VALUE_INPUT: u64 = 1;
pub const VALUE_OUTPUT: u64 = 2;
pub const VALUE_INOUT: u64 = 3;
pub const MEMREF_INPUT: u64 = 5;
pub const MEMREF_OUTPUT: u64 = 6;
pub const MEMREF_INOUT: u64 = 7;

/// The functions OP-TEE asks for (`OPTEE_RPC_CMD_*`).
pub const FS: u32 = 2;
pub const SHM_ALLOC: u32 = 6;
pub const SHM_FREE: u32 = 7;

/// Results (`TEEC_*`).
pub const SUCCESS: u32 = 0;
pub const ERROR_GENERIC: u32 = 0xffff_0000;
pub const ERROR_ACCESS_CONFLICT: u32 = 0xffff_0003;
pub const ERROR_BAD_PARAMETERS: u32 = 0xffff_0006;
pub const ERROR_ITEM_NOT_FOUND: u32 = 0xffff_0008;
pub const ERROR_NOT_SUPPORTED: u32 = 0xffff_000a;
pub const ERROR_OUT_OF_MEMORY: u32 = 0xffff_000c;
pub const ERROR_SHORT_BUFFER: u32 = 0xffff_0010;
pub const ERROR_STORAGE_NO_SPACE: u32 = 0xffff_3041;

/// Shared memory, as the file requests read and write it: by ID, offset
/// and length.
pub trait Memory {
    /// The `len` bytes at `offset` in memory `id`, or `None` if that isn't
    /// all inside it.
    fn read(&self, id: u64, offset: u64, len: u64) -> Option<Vec<u8>>;
    /// Writes `bytes` at `offset` in memory `id`; false if they don't fit.
    fn write(&mut self, id: u64, offset: u64, bytes: &[u8]) -> bool;
}
