// SPDX-License-Identifier: MPL-2.0

//! Mounts, and device nodes.

use core::{ffi::CStr, ops::BitOr, ptr};

use crate::{Result, raw};

/// Mount options.
#[derive(Clone, Copy)]
pub struct MountFlags(usize);

impl MountFlags {
    pub const RDONLY: Self = Self(1);
    pub const NOSUID: Self = Self(2);
    pub const NODEV: Self = Self(4);
    pub const NOEXEC: Self = Self(8);

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitOr for MountFlags {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        self.union(other)
    }
}

/// Mounts a filesystem of type `fstype` on `target`, with `options` for
/// the filesystem itself, such as `mode=0755`. The source is the filesystem
/// type too, which is the convention for virtual filesystems.
pub fn mount(fstype: &CStr, target: &CStr, flags: MountFlags, options: Option<&CStr>) -> Result {
    // SAFETY: every string is NUL-terminated and outlives the call, and
    // null means no options.
    let ret = unsafe {
        raw::syscall(
            raw::MOUNT,
            [
                fstype.as_ptr() as usize,
                target.as_ptr() as usize,
                fstype.as_ptr() as usize,
                flags.0,
                options.map_or(ptr::null(), CStr::as_ptr) as usize,
                0,
            ],
        )
    };

    raw::check(ret).map(drop)
}

/// Mounts the filesystem of type `fstype` on the block device `source` at
/// `target`.
pub fn mount_device(
    source: &CStr,
    fstype: &CStr,
    target: &CStr,
    flags: MountFlags,
    options: Option<&CStr>,
) -> Result {
    // SAFETY: every string is NUL-terminated and outlives the call, and
    // null means no options.
    let ret = unsafe {
        raw::syscall(
            raw::MOUNT,
            [
                source.as_ptr() as usize,
                target.as_ptr() as usize,
                fstype.as_ptr() as usize,
                flags.0,
                options.map_or(ptr::null(), CStr::as_ptr) as usize,
                0,
            ],
        )
    };

    raw::check(ret).map(drop)
}

/// Changes the file system mounted on `target` to read-only, for every
/// mount of it.
pub fn remount_read_only(target: &CStr) -> Result {
    const MS_RDONLY: usize = 1;
    const MS_REMOUNT: usize = 32;

    // SAFETY: target is NUL-terminated and outlives the call; a remount
    // takes no source, type or options.
    let ret = unsafe {
        raw::syscall(
            raw::MOUNT,
            [0, target.as_ptr() as usize, 0, MS_REMOUNT | MS_RDONLY, 0, 0],
        )
    };

    raw::check(ret).map(drop)
}

/// Makes the mount on `target`, and every mount under it, shared: a
/// mount namespace copied from this one, made a slave of it, hears what is
/// mounted here from then on.
pub fn share_all(target: &CStr) -> Result {
    const MS_REC: usize = 16384;
    const MS_SHARED: usize = 1 << 20;

    // SAFETY: target is NUL-terminated and outlives the call; a change of
    // propagation takes no source, type or options.
    let ret = unsafe {
        raw::syscall(
            raw::MOUNT,
            [0, target.as_ptr() as usize, 0, MS_REC | MS_SHARED, 0, 0],
        )
    };

    raw::check(ret).map(drop)
}

/// Unmounts the filesystem mounted on `target`.
pub fn unmount(target: &CStr) -> Result {
    // SAFETY: target is NUL-terminated and outlives the call.
    let ret = unsafe { raw::syscall(raw::UMOUNT2, [target.as_ptr() as usize, 0, 0, 0, 0, 0]) };

    raw::check(ret).map(drop)
}

/// Unmounts the filesystem mounted on `target` once nothing uses it, and
/// takes it out of the tree now (`MNT_DETACH`).
pub fn detach(target: &CStr) -> Result {
    const MNT_DETACH: usize = 2;
    // SAFETY: target is NUL-terminated and outlives the call.
    let ret = unsafe {
        raw::syscall(
            raw::UMOUNT2,
            [target.as_ptr() as usize, MNT_DETACH, 0, 0, 0, 0],
        )
    };

    raw::check(ret).map(drop)
}

/// Writes every filesystem's pending changes to disk.
pub fn sync() {
    // SAFETY: sync takes no arguments and cannot fail.
    let _ = unsafe { raw::syscall(raw::SYNC, [0; 6]) };
}

/// Makes a character device node at `path`, for the device `major`:`minor`,
/// with `mode`'s permissions (less the umask): for a driver that registers
/// its devices without making their nodes, so devtmpfs never shows them.
pub fn make_char_device(path: &CStr, major: u32, minor: u32, mode: u32) -> Result {
    const AT_FDCWD: usize = -100isize as usize;
    const S_IFCHR: u32 = 0o020000;
    // The kernel's own encoding of a device number for mknod: the minor's
    // low byte, the major above it, then the minor's high bits.
    let device = (minor & 0xff) | ((major & 0xfff) << 8) | ((minor & !0xff) << 12);
    // SAFETY: path is NUL-terminated and outlives the call.
    let ret = unsafe {
        raw::syscall(
            raw::MKNODAT,
            [
                AT_FDCWD,
                path.as_ptr() as usize,
                (S_IFCHR | (mode & 0o7777)) as usize,
                device as usize,
                0,
                0,
            ],
        )
    };

    raw::check(ret).map(drop)
}

/// Clears the immutable attribute of the open file `file`, as `chattr -i`
/// does: efivarfs sets it on every variable the kernel doesn't know as
/// safe to change, such as Secure Boot's `db`, so an authenticated write
/// to one needs it cleared first. Needs `LINUX_IMMUTABLE`.
pub fn clear_immutable(file: &std::fs::File) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    // FS_IOC_GETFLAGS and FS_IOC_SETFLAGS: _IOR and _IOW('f', 1 and 2, long).
    const GET: usize = 0x8008_6601;
    const SET: usize = 0x4008_6602;
    const IMMUTABLE: u64 = 0x10;
    let mut flags: u64 = 0;
    let ioctl = |request: usize, arg: *mut u64| {
        // SAFETY: both requests read or write the one `long` at `arg`, a
        // local alive for the call.
        let ret = unsafe {
            raw::syscall(
                raw::IOCTL,
                [file.as_raw_fd() as usize, request, arg as usize, 0, 0, 0],
            )
        };
        raw::check(ret).map(drop).map_err(std::io::Error::from)
    };
    ioctl(GET, &mut flags)?;
    if flags & IMMUTABLE == 0 {
        return Ok(());
    }
    flags &= !IMMUTABLE;
    ioctl(SET, &mut flags)
}
