// SPDX-License-Identifier: MPL-2.0

//! Block devices: telling the kernel a partition's new size, through the
//! `BLKPG` ioctl on its disk, as `resizepart` from util-linux does. The
//! kernel reads a disk's partition table only when it finds the disk, or
//! when asked to again, which it refuses while any partition is in use;
//! this changes one partition in place, in use or not.

use std::{fs::File, io, os::fd::AsRawFd};

use crate::raw;

/// `_IO(0x12, 105)`.
const BLKPG: usize = 0x1269;
const BLKPG_RESIZE_PARTITION: i32 = 3;

/// The kernel's `struct blkpg_ioctl_arg`.
#[repr(C)]
struct BlkpgIoctlArg {
    op: i32,
    flags: i32,
    datalen: i32,
    data: *mut BlkpgPartition,
}

/// The kernel's `struct blkpg_partition`; the names are unused to resize.
#[repr(C)]
struct BlkpgPartition {
    start: i64,
    length: i64,
    pno: i32,
    devname: [u8; 64],
    volname: [u8; 64],
}

/// Tells the kernel that partition `number` of `disk`, counting from 1 as
/// its device name does, starts at byte `start` and is `length` bytes
/// long. The start must be where the kernel already has it.
pub fn resize_partition(disk: &File, number: u32, start: u64, length: u64) -> io::Result<()> {
    let too_large = |_| io::Error::other("a partition past what the kernel can address");
    let mut partition = BlkpgPartition {
        start: i64::try_from(start).map_err(too_large)?,
        length: i64::try_from(length).map_err(too_large)?,
        pno: i32::try_from(number).map_err(|_| io::Error::other("no such partition number"))?,
        devname: [0; 64],
        volname: [0; 64],
    };
    let mut arg = BlkpgIoctlArg {
        op: BLKPG_RESIZE_PARTITION,
        flags: 0,
        datalen: size_of::<BlkpgPartition>() as i32,
        data: &mut partition,
    };
    // SAFETY: BLKPG reads one `blkpg_ioctl_arg`, laid out as the kernel's,
    // and the `blkpg_partition` it points to; both outlive the call.
    let ret = unsafe {
        raw::syscall(
            raw::IOCTL,
            [
                disk.as_raw_fd() as usize,
                BLKPG,
                &raw mut arg as usize,
                0,
                0,
                0,
            ],
        )
    };
    raw::check(ret).map(drop).map_err(io::Error::from)
}
