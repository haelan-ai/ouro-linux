// SPDX-License-Identifier: MPL-2.0

//! A hardware watchdog, through `/dev/watchdog`: a timer in the board that
//! restarts the machine unless it is petted in time. Opening the device arms
//! it; writing to it pets it; writing `V` before closing it disarms it.

use std::{
    fs::{File, OpenOptions},
    io::{self, Write},
    os::fd::AsRawFd,
};

use crate::raw;

const IOCTL: usize = 29;

/// `_IOWR('W', 6, int)`: set the timeout in seconds; the driver writes
/// back the one it took.
const WDIOC_SETTIMEOUT: usize = 0xc004_5706;

/// An armed watchdog.
pub struct Watchdog {
    file: File,
    /// The timeout the driver took, in seconds.
    pub timeout: u32,
}

impl Watchdog {
    /// Arms the watchdog at `path`, such as `/dev/watchdog`, to restart the
    /// machine after `seconds` without a pet, or as near as the driver
    /// allows.
    pub fn arm(path: &str, seconds: u32) -> io::Result<Self> {
        let file = OpenOptions::new().write(true).open(path)?;
        let mut timeout = seconds as i32;
        // SAFETY: the ioctl reads and writes one int, `timeout`, which
        // outlives the call.
        let ret = unsafe {
            raw::syscall(
                IOCTL,
                [
                    file.as_raw_fd() as usize,
                    WDIOC_SETTIMEOUT,
                    &raw mut timeout as usize,
                    0,
                    0,
                    0,
                ],
            )
        };
        raw::check(ret).map_err(io::Error::from)?;
        Ok(Self {
            file,
            timeout: u32::try_from(timeout).unwrap_or(seconds),
        })
    }

    /// Tells the watchdog the machine is alive, restarting its timer.
    pub fn pet(&mut self) -> io::Result<()> {
        self.file.write_all(b"\0")
    }

    /// Disarms the watchdog: the magic `V`, then closing it.
    pub fn disarm(mut self) -> io::Result<()> {
        self.file.write_all(b"V")
    }
}
