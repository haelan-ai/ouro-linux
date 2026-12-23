// SPDX-License-Identifier: MPL-2.0

//! A BPF map's entries, read and written by its file descriptor through
//! `bpf(2)`: the loader alone, which holds `CAP_BPF`, uses these, for the
//! maps of the probes it loaded, on behalf of the plugin that declared
//! them.

use std::{io, os::fd::RawFd};

use crate::raw;

const MAP_LOOKUP_ELEM: usize = 1;
const MAP_UPDATE_ELEM: usize = 2;
const MAP_GET_NEXT_KEY: usize = 4;
const MAP_FREEZE: usize = 22;

/// The attribute every map element command takes, as the kernel lays it
/// out (`union bpf_attr`, its element operations).
#[repr(C)]
struct Element {
    map_fd: u32,
    _pad: u32,
    key: u64,
    value: u64,
    flags: u64,
}

fn call(command: usize, attr: &Element) -> io::Result<()> {
    // SAFETY: `attr` is a whole `bpf_attr` element operation, its pointers
    // to buffers that outlive the call, each as long as the map's sizes
    // the caller gives.
    let ret = unsafe {
        raw::syscall(
            raw::BPF,
            [
                command,
                attr as *const Element as usize,
                std::mem::size_of::<Element>(),
                0,
                0,
                0,
            ],
        )
    };
    raw::check(ret).map(drop).map_err(io::Error::from)
}

/// The key after `key` in the map `fd`, whose keys are `key_size` bytes;
/// the first with `None`, and `None` after the last.
pub fn next_key(fd: RawFd, key: Option<&[u8]>, key_size: usize) -> io::Result<Option<Vec<u8>>> {
    let mut next = vec![0u8; key_size];
    let attr = Element {
        map_fd: fd as u32,
        _pad: 0,
        key: key.map_or(0, |key| key.as_ptr() as u64),
        value: next.as_mut_ptr() as u64,
        flags: 0,
    };
    match call(MAP_GET_NEXT_KEY, &attr) {
        Ok(()) => Ok(Some(next)),
        Err(err) if err.raw_os_error() == Some(2) => Ok(None),
        Err(err) => Err(err),
    }
}

/// The value at `key` in the map `fd`, `value_size` bytes (every CPU's,
/// one after another, for a per-CPU map); `None` if there's none.
pub fn lookup(fd: RawFd, key: &[u8], value_size: usize) -> io::Result<Option<Vec<u8>>> {
    let mut value = vec![0u8; value_size];
    let attr = Element {
        map_fd: fd as u32,
        _pad: 0,
        key: key.as_ptr() as u64,
        value: value.as_mut_ptr() as u64,
        flags: 0,
    };
    match call(MAP_LOOKUP_ELEM, &attr) {
        Ok(()) => Ok(Some(value)),
        Err(err) if err.raw_os_error() == Some(2) => Ok(None),
        Err(err) => Err(err),
    }
}

/// Sets `key` to `value` in the map `fd`.
pub fn update(fd: RawFd, key: &[u8], value: &[u8]) -> io::Result<()> {
    let attr = Element {
        map_fd: fd as u32,
        _pad: 0,
        key: key.as_ptr() as u64,
        value: value.as_ptr() as u64,
        flags: 0,
    };
    call(MAP_UPDATE_ELEM, &attr)
}

/// Freezes the map `fd`: no program on the host side may write it from
/// now on, the kernel's `BPF_MAP_FREEZE`. The BPF side still may, which
/// for a job map no probe does.
pub fn freeze(fd: RawFd) -> io::Result<()> {
    let attr = Element {
        map_fd: fd as u32,
        _pad: 0,
        key: 0,
        value: 0,
        flags: 0,
    };
    call(MAP_FREEZE, &attr)
}

/// Waits until `fd`, such as a ring buffer map's, has something to read,
/// or `client`, the connection the wait is for, closes or speaks: `ppoll`
/// on both, with no timeout and no signals changed. `true` for `fd`,
/// `false` for `client`. A signal that interrupts it is waited through.
pub fn readable(fd: RawFd, client: RawFd) -> io::Result<bool> {
    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }
    const POLLIN: i16 = 1;
    const EINTR: i32 = 4;
    loop {
        let mut two = [
            PollFd {
                fd,
                events: POLLIN,
                revents: 0,
            },
            PollFd {
                fd: client,
                events: POLLIN,
                revents: 0,
            },
        ];
        // SAFETY: two `pollfd`s, alive across the call, no timeout and no
        // signal mask: the kernel writes only their `revents`.
        let ret = unsafe { raw::syscall(raw::PPOLL, [two.as_mut_ptr() as usize, 2, 0, 0, 0, 0]) };
        match raw::check(ret) {
            Ok(_) if two[0].revents != 0 => return Ok(true),
            Ok(_) => return Ok(false),
            Err(errno) if errno.0 == EINTR => {}
            Err(errno) => return Err(io::Error::from(errno)),
        }
    }
}
