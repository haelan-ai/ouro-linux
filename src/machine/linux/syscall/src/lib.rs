// SPDX-License-Identifier: MPL-2.0

//! The Linux syscalls our programs need that Rust's std does not offer:
//!
//! - [`block`]: tell the kernel a partition's new size;
//! - [`clock`]: step and slew the system clock, and mark it synchronized;
//! - [`fs`]: mount, unmount and sync, and make a device node;
//! - [`inotify`]: hear when files in a directory change;
//! - [`module`]: load a kernel module;
//! - [`netlink`]: a socket for the kernel's network setup messages;
//! - [`process`]: start a child with no signals blocked, wait for any
//!   child, including orphans, and power off;
//! - [`signal`]: block, wait for, ignore and send signals;
//! - [`socket`]: binding a socket to one link, and who is at the other
//!   end of a Unix socket;
//! - [`watchdog`]: arm, pet and disarm a hardware watchdog.
//!
//! Each is a raw arm64 syscall wrapped in a safe function, and all `unsafe`
//! code lives in this crate.

#[cfg(not(all(target_os = "linux", target_arch = "aarch64")))]
compile_error!("syscall supports arm64 Linux only");

pub mod block;
pub mod bpf;
pub mod clock;
pub mod crypto;
pub mod dm;
pub mod fs;
pub mod identity;
pub mod inotify;
pub mod module;
pub mod netlink;
pub mod process;
mod raw;
pub mod signal;
pub mod socket;
pub mod tee;
pub mod terminal;
pub mod watchdog;

use core::fmt;

/// A syscall's result: a value, or the error the kernel returned.
pub type Result<T = ()> = core::result::Result<T, Errno>;

/// An error number returned by the kernel.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Errno(i32);

impl Errno {
    pub const NOENT: Self = Self(2);
    pub const INTR: Self = Self(4);
    pub const CHILD: Self = Self(10);
    pub const AGAIN: Self = Self(11);
    pub const EXIST: Self = Self(17);
    pub const INVAL: Self = Self(22);
    pub const OPNOTSUPP: Self = Self(95);

    pub const fn raw(self) -> i32 {
        self.0
    }

    /// The symbolic name of the most common errors.
    fn name(self) -> Option<&'static str> {
        Some(match self.0 {
            1 => "EPERM",
            2 => "ENOENT",
            4 => "EINTR",
            5 => "EIO",
            7 => "E2BIG",
            8 => "ENOEXEC",
            10 => "ECHILD",
            11 => "EAGAIN",
            12 => "ENOMEM",
            13 => "EACCES",
            14 => "EFAULT",
            16 => "EBUSY",
            17 => "EEXIST",
            19 => "ENODEV",
            20 => "ENOTDIR",
            22 => "EINVAL",
            74 => "EBADMSG",
            95 => "EOPNOTSUPP",
            129 => "EKEYREJECTED",
            _ => return None,
        })
    }
}

impl fmt::Display for Errno {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(name) => write!(f, "{name}"),
            None => write!(f, "errno {}", self.0),
        }
    }
}

impl fmt::Debug for Errno {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl From<Errno> for std::io::Error {
    fn from(errno: Errno) -> Self {
        Self::from_raw_os_error(errno.0)
    }
}

impl std::error::Error for Errno {}
