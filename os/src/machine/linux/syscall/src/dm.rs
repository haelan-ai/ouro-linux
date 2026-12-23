// SPDX-License-Identifier: MPL-2.0

//! The device mapper: a block device made of parts of others, such as one
//! that encrypts and decrypts its way to a partition (`crypt`), or one that
//! checks every block it reads against a hash tree (`verity`), through the
//! ioctls on `/dev/mapper/control`.

use std::{fs::OpenOptions, io, os::fd::AsRawFd};

use crate::raw;

const CONTROL: &str = "/dev/mapper/control";

// _IOWR(0xfd, n, struct dm_ioctl), where the struct is 312 bytes.
const fn command(n: usize) -> usize {
    (3 << 30) | (312 << 16) | (0xfd << 8) | n
}
const DEV_CREATE: usize = command(3);
const DEV_REMOVE: usize = command(4);
const DEV_SUSPEND: usize = command(6);
const TABLE_LOAD: usize = command(9);

/// The table's devices are opened read-only, and so is the device made:
/// what `verity` requires.
const READONLY_FLAG: u32 = 1;

/// The kernel's `struct dm_ioctl`, version 4.
#[repr(C)]
struct DmIoctl {
    version: [u32; 3],
    data_size: u32,
    data_start: u32,
    target_count: u32,
    open_count: i32,
    flags: u32,
    event_nr: u32,
    padding: u32,
    dev: u64,
    name: [u8; 128],
    uuid: [u8; 129],
    data: [u8; 7],
}

const _: () = assert!(size_of::<DmIoctl>() == 312);

/// One target of a table: `length` sectors of 512 bytes from `start`, made
/// by `kind`, such as `crypt`, with its parameters.
pub struct Target<'a> {
    pub start: u64,
    pub length: u64,
    pub kind: &'a str,
    pub parameters: &'a str,
}

/// Makes the device `name` from `targets` and starts it. Returns its
/// device number, whose node is `/dev/dm-<minor>`.
pub fn create(name: &str, targets: &[Target]) -> io::Result<(u32, u32)> {
    create_with(name, targets, 0)
}

/// Makes the device `name` as `create` does, read-only, opening its
/// targets' devices only to read, as a `verity` target must.
pub fn create_read_only(name: &str, targets: &[Target]) -> io::Result<(u32, u32)> {
    create_with(name, targets, READONLY_FLAG)
}

fn create_with(name: &str, targets: &[Target], flags: u32) -> io::Result<(u32, u32)> {
    let control = OpenOptions::new().read(true).write(true).open(CONTROL)?;
    let mut header = header(name)?;
    call(&control, DEV_CREATE, &mut header_bytes(&header))?;

    // The table: the header, then each target spec and its parameters.
    let mut table = Vec::new();
    for target in targets {
        let mut spec = Vec::new();
        spec.extend_from_slice(&target.start.to_ne_bytes());
        spec.extend_from_slice(&target.length.to_ne_bytes());
        spec.extend_from_slice(&0i32.to_ne_bytes()); // status
        let next_at = spec.len();
        spec.extend_from_slice(&0u32.to_ne_bytes()); // next
        let mut kind = [0u8; 16];
        let bytes = target.kind.as_bytes();
        kind[..bytes.len().min(15)].copy_from_slice(&bytes[..bytes.len().min(15)]);
        spec.extend_from_slice(&kind);
        spec.extend_from_slice(target.parameters.as_bytes());
        spec.push(0);
        while !spec.len().is_multiple_of(8) {
            spec.push(0);
        }
        // `next` is the offset from this spec to the next one.
        let next = spec.len() as u32;
        spec[next_at..next_at + 4].copy_from_slice(&next.to_ne_bytes());
        table.extend_from_slice(&spec);
    }
    header.target_count = targets.len() as u32;
    header.flags = flags;
    header.data_start = 312;
    header.data_size = 312 + table.len() as u32;
    let mut load = header_bytes(&header);
    load.extend_from_slice(&table);
    if let Err(err) = call(&control, TABLE_LOAD, &mut load) {
        let _ = remove(name);
        return Err(err);
    }

    // Resuming a device with a table loaded starts it.
    let mut resume = header_bytes(&self::header(name)?);
    call(&control, DEV_SUSPEND, &mut resume)?;
    let dev = u64::from_ne_bytes(resume[40..48].try_into().expect("8 bytes"));
    Ok((major(dev), minor(dev)))
}

/// Removes the device `name`.
pub fn remove(name: &str) -> io::Result<()> {
    let control = OpenOptions::new().read(true).write(true).open(CONTROL)?;
    call(&control, DEV_REMOVE, &mut header_bytes(&header(name)?))
}

fn header(name: &str) -> io::Result<DmIoctl> {
    if name.len() >= 128 {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "name too long"));
    }
    let mut header = DmIoctl {
        version: [4, 0, 0],
        data_size: 312,
        data_start: 312,
        target_count: 0,
        open_count: 0,
        flags: 0,
        event_nr: 0,
        padding: 0,
        dev: 0,
        name: [0; 128],
        uuid: [0; 129],
        data: [0; 7],
    };
    header.name[..name.len()].copy_from_slice(name.as_bytes());
    Ok(header)
}

fn header_bytes(header: &DmIoctl) -> Vec<u8> {
    // SAFETY: `DmIoctl` is plain data with no padding the compiler adds
    // beyond what the kernel's struct has; reading it as bytes is sound.
    unsafe { std::slice::from_raw_parts((header as *const DmIoctl).cast::<u8>(), 312) }.to_vec()
}

/// Makes ioctl `request` with `buffer`, a `struct dm_ioctl` and what
/// follows, which the kernel reads and writes in place.
fn call(control: &impl AsRawFd, request: usize, buffer: &mut [u8]) -> io::Result<()> {
    // SAFETY: the device mapper reads and writes `data_size` bytes from
    // `buffer`, which is that long and outlives the call.
    let ret = unsafe {
        raw::syscall(
            raw::IOCTL,
            [
                control.as_raw_fd() as usize,
                request,
                buffer.as_mut_ptr() as usize,
                0,
                0,
                0,
            ],
        )
    };
    raw::check(ret).map(drop).map_err(io::Error::from)
}

/// A device number's major and minor, as the kernel's `new_encode_dev`
/// splits them.
fn major(dev: u64) -> u32 {
    ((dev >> 8) & 0xfff) as u32 | ((dev >> 32) & !0xfff) as u32
}

fn minor(dev: u64) -> u32 {
    (dev & 0xff) as u32 | ((dev >> 12) & !0xff) as u32
}
