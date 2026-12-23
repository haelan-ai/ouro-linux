// SPDX-License-Identifier: MPL-2.0

//! The kernel's crypto, through its `AF_ALG` sockets: hashes, HMACs and
//! block ciphers the kernel already has, so no program carries its own.
//!
//! A transform socket is bound to an algorithm by name, such as `sha256`,
//! `hmac(sha256)` or `xts(aes)`, and given its key; each operation is then
//! a socket accepted from it: data written in, the result read out.

use std::{
    fs::File,
    io::{Read, Write},
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
};

use crate::{Errno, Result, raw};

const AF_ALG: usize = 38;
const SOCK_SEQPACKET: usize = 5;
const SOCK_CLOEXEC: usize = 0o2000000;
const SOL_ALG: usize = 279;
const ALG_SET_KEY: usize = 1;
const ALG_SET_IV: i32 = 2;
const ALG_SET_OP: i32 = 3;
const ALG_OP_DECRYPT: u32 = 0;
const ALG_OP_ENCRYPT: u32 = 1;
const MSG_MORE: usize = 0x8000;

/// The kernel's `struct sockaddr_alg`.
#[repr(C)]
struct SockaddrAlg {
    family: u16,
    kind: [u8; 14],
    feat: u32,
    mask: u32,
    name: [u8; 64],
}

/// A transform: an algorithm, keyed if it takes one.
struct Transform(OwnedFd);

impl Transform {
    fn new(kind: &str, name: &str, key: Option<&[u8]>) -> Result<Self> {
        if kind.len() >= 14 || name.len() >= 64 {
            return Err(Errno::INVAL);
        }
        // SAFETY: socket takes no pointers.
        let fd = unsafe {
            raw::syscall(
                raw::SOCKET,
                [AF_ALG, SOCK_SEQPACKET | SOCK_CLOEXEC, 0, 0, 0, 0],
            )
        };
        let fd = raw::check(fd)? as i32;
        // SAFETY: the kernel just made `fd`, and nothing else owns it.
        let transform = Self(unsafe { OwnedFd::from_raw_fd(fd) });

        let mut address = SockaddrAlg {
            family: AF_ALG as u16,
            kind: [0; 14],
            feat: 0,
            mask: 0,
            name: [0; 64],
        };
        address.kind[..kind.len()].copy_from_slice(kind.as_bytes());
        address.name[..name.len()].copy_from_slice(name.as_bytes());
        // SAFETY: bind reads one `struct sockaddr_alg`, which `address` is,
        // laid out as the kernel's, and it outlives the call.
        let ret = unsafe {
            raw::syscall(
                raw::BIND,
                [
                    fd as usize,
                    &address as *const SockaddrAlg as usize,
                    size_of::<SockaddrAlg>(),
                    0,
                    0,
                    0,
                ],
            )
        };
        raw::check(ret)?;
        if let Some(key) = key {
            // SAFETY: setsockopt reads `key.len()` bytes of `key`.
            let ret = unsafe {
                raw::syscall(
                    raw::SETSOCKOPT,
                    [
                        fd as usize,
                        SOL_ALG,
                        ALG_SET_KEY,
                        key.as_ptr() as usize,
                        key.len(),
                        0,
                    ],
                )
            };
            raw::check(ret)?;
        }
        Ok(transform)
    }

    /// A socket for one operation at a time with this transform.
    fn operation(&self) -> Result<File> {
        // SAFETY: accept with no address takes no pointers.
        let fd = unsafe { raw::syscall(raw::ACCEPT, [self.0.as_raw_fd() as usize, 0, 0, 0, 0, 0]) };
        let fd = raw::check(fd)? as i32;
        // SAFETY: the kernel just made `fd`, and nothing else owns it.
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

/// A hash or keyed hash, such as `sha256` or `hmac(sha256)`, kept ready for
/// many messages with the same key.
pub struct Hash {
    _transform: Transform,
    operation: File,
}

impl Hash {
    /// `name`, keyed with `key` if it takes one, as an HMAC does.
    pub fn new(name: &str, key: Option<&[u8]>) -> Result<Self> {
        let transform = Transform::new("hash", name, key)?;
        let operation = transform.operation()?;
        Ok(Self {
            _transform: transform,
            operation,
        })
    }

    /// The digest of `message`, which may be any length.
    pub fn digest(&mut self, message: &[u8]) -> Result<Vec<u8>> {
        let fd = self.operation.as_raw_fd() as usize;
        let mut chunks = message.chunks(4096).peekable();
        if chunks.peek().is_none() {
            self.operation.write_all(&[]).map_err(errno)?;
        }
        while let Some(chunk) = chunks.next() {
            let more = if chunks.peek().is_some() { MSG_MORE } else { 0 };
            // SAFETY: sendto reads `chunk.len()` bytes of `chunk`.
            let ret = unsafe {
                raw::syscall(
                    raw::SENDTO,
                    [fd, chunk.as_ptr() as usize, chunk.len(), more, 0, 0],
                )
            };
            raw::check(ret)?;
        }
        let mut digest = vec![0; 64];
        let len = self.operation.read(&mut digest).map_err(errno)?;
        digest.truncate(len);
        Ok(digest)
    }
}

/// A block cipher in a mode, such as `xts(aes)`, with its key.
pub struct Cipher {
    transform: Transform,
}

impl Cipher {
    pub fn new(name: &str, key: &[u8]) -> Result<Self> {
        Ok(Self {
            transform: Transform::new("skcipher", name, Some(key))?,
        })
    }

    pub fn encrypt(&self, iv: &[u8; 16], data: &[u8]) -> Result<Vec<u8>> {
        self.apply(ALG_OP_ENCRYPT, iv, data)
    }

    pub fn decrypt(&self, iv: &[u8; 16], data: &[u8]) -> Result<Vec<u8>> {
        self.apply(ALG_OP_DECRYPT, iv, data)
    }

    fn apply(&self, op: u32, iv: &[u8; 16], data: &[u8]) -> Result<Vec<u8>> {
        let mut operation = self.transform.operation()?;

        // Two control messages: the operation, then the IV.
        let mut control = Vec::new();
        control_message(&mut control, ALG_SET_OP, &op.to_ne_bytes());
        let mut ivs = 16u32.to_ne_bytes().to_vec();
        ivs.extend_from_slice(iv);
        control_message(&mut control, ALG_SET_IV, &ivs);

        let iov = [data.as_ptr() as usize, data.len()];
        let message = MsgHdr {
            name: 0,
            namelen: 0,
            _pad: 0,
            iov: iov.as_ptr() as usize,
            iovlen: 1,
            control: control.as_ptr() as usize,
            controllen: control.len(),
            flags: 0,
            _pad2: 0,
        };
        // SAFETY: sendmsg reads one `struct msghdr`, which `message` is, and
        // the iovec and control buffer it points to, all of which outlive
        // the call.
        let ret = unsafe {
            raw::syscall(
                raw::SENDMSG,
                [
                    operation.as_raw_fd() as usize,
                    &message as *const MsgHdr as usize,
                    0,
                    0,
                    0,
                    0,
                ],
            )
        };
        raw::check(ret)?;
        let mut out = vec![0; data.len()];
        operation.read_exact(&mut out).map_err(errno)?;
        Ok(out)
    }
}

/// The kernel's `struct msghdr` on 64-bit targets.
#[repr(C)]
struct MsgHdr {
    name: usize,
    namelen: u32,
    _pad: u32,
    iov: usize,
    iovlen: usize,
    control: usize,
    controllen: usize,
    flags: i32,
    _pad2: u32,
}

/// Appends a `struct cmsghdr` of level `SOL_ALG` and type `kind`, with
/// `data`, padded to 8 bytes.
fn control_message(out: &mut Vec<u8>, kind: i32, data: &[u8]) {
    out.extend_from_slice(&((16 + data.len()) as u64).to_ne_bytes());
    out.extend_from_slice(&(SOL_ALG as i32).to_ne_bytes());
    out.extend_from_slice(&kind.to_ne_bytes());
    out.extend_from_slice(data);
    while !out.len().is_multiple_of(8) {
        out.push(0);
    }
}

fn errno(err: std::io::Error) -> Errno {
    err.raw_os_error().map_or(Errno::INVAL, Errno)
}
