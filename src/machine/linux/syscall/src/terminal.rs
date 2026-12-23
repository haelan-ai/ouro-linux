// SPDX-License-Identifier: MPL-2.0

//! The terminal: raw mode, through the `termios` ioctls, and its size.

use std::{io, os::fd::AsRawFd};

use crate::raw;

const TCGETS: usize = 0x5401;
const TCSETS: usize = 0x5402;
const TIOCGWINSZ: usize = 0x5413;

// Input, output and local mode bits, from asm-generic/termbits.h.
const BRKINT: u32 = 0o2;
const ICRNL: u32 = 0o400;
const INPCK: u32 = 0o20;
const ISTRIP: u32 = 0o40;
const IXON: u32 = 0o2000;
const OPOST: u32 = 0o1;
const CS8: u32 = 0o60;
const ISIG: u32 = 0o1;
const ICANON: u32 = 0o2;
const ECHO: u32 = 0o10;
const IEXTEN: u32 = 0o100000;
const VTIME: usize = 5;
const VMIN: usize = 6;

/// The kernel's `struct termios`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Termios {
    iflag: u32,
    oflag: u32,
    cflag: u32,
    lflag: u32,
    line: u8,
    cc: [u8; 19],
}

/// The kernel's `struct winsize`.
#[repr(C)]
#[derive(Default)]
struct Winsize {
    rows: u16,
    columns: u16,
    xpixel: u16,
    ypixel: u16,
}

fn ioctl(fd: &impl AsRawFd, request: usize, arg: usize) -> io::Result<()> {
    // SAFETY: each request here reads or writes one struct at `arg`, which
    // the callers pass laid out as the kernel's and alive for the call.
    let ret = unsafe { raw::syscall(raw::IOCTL, [fd.as_raw_fd() as usize, request, arg, 0, 0, 0]) };
    raw::check(ret).map(drop).map_err(io::Error::from)
}

/// The terminal at `fd` in raw mode: keys arrive one at a time, unechoed,
/// and nothing is done to what's written. Its old mode comes back when
/// this is dropped.
pub struct Raw<'a, F: AsRawFd> {
    fd: &'a F,
    old: Termios,
}

impl<'a, F: AsRawFd> Raw<'a, F> {
    pub fn enter(fd: &'a F) -> io::Result<Self> {
        let mut old = Termios::default();
        ioctl(fd, TCGETS, &mut old as *mut Termios as usize)?;
        let mut raw = old;
        raw.iflag &= !(BRKINT | ICRNL | INPCK | ISTRIP | IXON);
        raw.oflag &= !OPOST;
        raw.cflag |= CS8;
        raw.lflag &= !(ECHO | ICANON | IEXTEN | ISIG);
        raw.cc[VMIN] = 1;
        raw.cc[VTIME] = 0;
        ioctl(fd, TCSETS, &raw as *const Termios as usize)?;
        Ok(Self { fd, old })
    }
}

impl<F: AsRawFd> Drop for Raw<'_, F> {
    fn drop(&mut self) {
        let _ = ioctl(self.fd, TCSETS, &self.old as *const Termios as usize);
    }
}

/// The terminal's size, in rows and columns, if it knows: a serial line
/// doesn't, and says 0 by 0.
pub fn size(fd: &impl AsRawFd) -> Option<(u16, u16)> {
    let mut size = Winsize::default();
    ioctl(fd, TIOCGWINSZ, &mut size as *mut Winsize as usize).ok()?;
    (size.rows > 0 && size.columns > 0).then_some((size.rows, size.columns))
}
