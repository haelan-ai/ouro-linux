// SPDX-License-Identifier: MPL-2.0

//! A trusted execution environment's supplicant side, through the kernel's
//! TEE subsystem (`include/uapi/linux/tee.h`): the privileged device, such
//! as `/dev/teepriv0`, on which the secure world's requests for the normal
//! world arrive, and the shared memory they carry their data in.
//!
//! A request is a function number and up to [`PARAMS`] parameters, each a
//! value (three numbers) or a memory reference (an offset and size into a
//! piece of shared memory, named by its ID). The supplicant answers each
//! with a result code and the parameters as it changed them.

use std::{
    fs::{File, OpenOptions},
    io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::Path,
    ptr::NonNull,
};

use crate::raw;

/// The most parameters one request carries: OP-TEE's RPCs use at most 5.
pub const PARAMS: usize = 5;

/// `TEE_GEN_CAP_PRIVILEGED`: the device is a supplicant's.
pub const PRIVILEGED: u32 = 1 << 1;

/// A parameter's type, from its attributes (`TEE_IOCTL_PARAM_ATTR_TYPE_*`).
pub const NONE: u64 = 0;
pub const VALUE_INPUT: u64 = 1;
pub const VALUE_OUTPUT: u64 = 2;
pub const VALUE_INOUT: u64 = 3;
pub const MEMREF_INPUT: u64 = 5;
pub const MEMREF_OUTPUT: u64 = 6;
pub const MEMREF_INOUT: u64 = 7;
const TYPE_MASK: u64 = 0xff;

// The ioctls: _IOR/_IOWR('\xa4', n, size).
const VERSION: usize = 0x800c_a400;
const SHM_ALLOC: usize = 0xc010_a401;
const SUPPL_RECV: usize = 0x8010_a406;
const SUPPL_SEND: usize = 0x8010_a407;

const PROT_READ: usize = 1;
const PROT_WRITE: usize = 2;
const MAP_SHARED: usize = 1;

/// One parameter, `struct tee_ioctl_param`: for a value, `a`, `b` and `c`;
/// for a memory reference, `a` the offset into the shared memory, `b` the
/// size and `c` the shared memory's ID.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Param {
    pub attr: u64,
    pub a: u64,
    pub b: u64,
    pub c: u64,
}

impl Param {
    /// The parameter's type: one of the constants above.
    pub fn kind(&self) -> u64 {
        self.attr & TYPE_MASK
    }
}

/// A request from the secure world: its function and parameters.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Request {
    /// The function asked for, on receiving; the result, on answering.
    pub func: u32,
    pub count: u32,
    pub params: [Param; PARAMS],
}

impl Request {
    /// Its parameters.
    pub fn params(&self) -> &[Param] {
        &self.params[..(self.count as usize).min(PARAMS)]
    }

    /// Its parameters, to change in the answer.
    pub fn params_mut(&mut self) -> &mut [Param] {
        let count = (self.count as usize).min(PARAMS);
        &mut self.params[..count]
    }
}

/// `struct tee_ioctl_buf_data`.
#[repr(C)]
struct Buffer {
    ptr: u64,
    len: u64,
}

/// The privileged device.
pub struct Device {
    file: File,
}

/// What the device reports about itself, `struct tee_ioctl_version_data`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct Version {
    /// Which TEE: 1 is OP-TEE.
    pub implementation: u32,
    /// The TEE's own capabilities.
    pub capabilities: u32,
    /// The subsystem's: [`PRIVILEGED`] for a supplicant's device.
    pub general: u32,
}

impl Device {
    /// Opens the device at `path`, such as `/dev/teepriv0`.
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = OpenOptions::new().read(true).write(true).open(path)?;
        Ok(Self { file })
    }

    /// What the device is.
    pub fn version(&self) -> io::Result<Version> {
        let mut version = Version::default();
        self.ioctl(VERSION, &raw mut version as usize)?;
        Ok(version)
    }

    /// Waits for the secure world's next request. `request` says how many
    /// parameters it has room for, [`PARAMS`].
    pub fn receive(&self) -> io::Result<Request> {
        let mut request = Request {
            count: PARAMS as u32,
            ..Request::default()
        };
        let buffer = Buffer {
            ptr: &raw mut request as u64,
            len: size_of::<Request>() as u64,
        };
        loop {
            match self.ioctl(SUPPL_RECV, &raw const buffer as usize) {
                Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
                result => return result.map(|_| request),
            }
        }
    }

    /// Answers the request last received with `result` and its parameters
    /// as `request` holds them now.
    pub fn answer(&self, result: u32, request: &Request) -> io::Result<()> {
        let mut answer = *request;
        answer.func = result;
        let buffer = Buffer {
            ptr: &raw mut answer as u64,
            len: size_of::<Request>() as u64,
        };
        self.ioctl(SUPPL_SEND, &raw const buffer as usize).map(drop)
    }

    /// Allocates `size` bytes of memory shared with the secure world.
    pub fn allocate(&self, size: usize) -> io::Result<Shared> {
        #[repr(C)]
        struct Alloc {
            size: u64,
            flags: u32,
            id: i32,
        }
        let mut alloc = Alloc {
            size: size as u64,
            flags: 0,
            id: 0,
        };
        let fd = self.ioctl(SHM_ALLOC, &raw mut alloc as usize)?;
        // SAFETY: SHM_ALLOC returns a new file descriptor, ours to own.
        let fd = unsafe { OwnedFd::from_raw_fd(fd as i32) };
        let len = (alloc.size as usize).max(1);
        // SAFETY: maps the shared memory's file, `len` bytes from its
        // start; the kernel picks the address.
        let addr = unsafe {
            raw::syscall(
                raw::MMAP,
                [
                    0,
                    len,
                    PROT_READ | PROT_WRITE,
                    MAP_SHARED,
                    fd.as_raw_fd() as usize,
                    0,
                ],
            )
        };
        let addr = raw::check(addr).map_err(io::Error::from)?;
        Ok(Shared {
            id: alloc.id,
            ptr: NonNull::new(addr as *mut u8).ok_or_else(|| io::Error::other("mmap gave null"))?,
            len,
            _fd: fd,
        })
    }

    fn ioctl(&self, request: usize, arg: usize) -> io::Result<usize> {
        // SAFETY: each caller passes the request's own argument, which
        // outlives the call.
        let ret = unsafe {
            raw::syscall(
                raw::IOCTL,
                [self.file.as_raw_fd() as usize, request, arg, 0, 0, 0],
            )
        };
        raw::check(ret).map_err(io::Error::from)
    }
}

/// Memory shared with the secure world, mapped into this process.
pub struct Shared {
    /// The ID requests name it by.
    pub id: i32,
    ptr: NonNull<u8>,
    len: usize,
    _fd: OwnedFd,
}

impl Shared {
    /// Its bytes.
    pub fn bytes(&self) -> &[u8] {
        // SAFETY: the mapping is `len` bytes and lives as long as `self`.
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }

    /// Its bytes, to write.
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        // SAFETY: as above, and `&mut self` makes this the only view.
        unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        // SAFETY: unmaps exactly what `allocate` mapped.
        unsafe {
            raw::syscall(
                raw::MUNMAP,
                [self.ptr.as_ptr() as usize, self.len, 0, 0, 0, 0],
            );
        }
    }
}
