// SPDX-License-Identifier: MPL-2.0

//! The system clock, through `adjtimex`: what `std` can read with
//! `SystemTime` but not change.

use std::time::Duration;

use crate::{Result, raw};

// `modes` bits: which fields the kernel should take.
const ADJ_MAXERROR: u32 = 0x0004;
const ADJ_ESTERROR: u32 = 0x0008;
const ADJ_STATUS: u32 = 0x0010;
const ADJ_SETOFFSET: u32 = 0x0100;
const ADJ_NANO: u32 = 0x2000;
/// The old `adjtime`: slew by `offset` microseconds, then stop.
const ADJ_OFFSET_SINGLESHOT: u32 = 0x8001;

/// The `status` bit that says the clock is not synchronized. While it is
/// clear, the kernel writes the time to the real-time clock every 11
/// minutes.
const STA_UNSYNC: i32 = 0x0040;

/// The kernel's `struct __kernel_timex` on 64-bit targets.
#[repr(C)]
#[derive(Default)]
struct Timex {
    modes: u32,
    offset: i64,
    freq: i64,
    maxerror: i64,
    esterror: i64,
    status: i32,
    constant: i64,
    precision: i64,
    tolerance: i64,
    time_sec: i64,
    /// Microseconds, or nanoseconds with `ADJ_NANO`.
    time_frac: i64,
    tick: i64,
    ppsfreq: i64,
    jitter: i64,
    shift: i32,
    stabil: i64,
    jitcnt: i64,
    calcnt: i64,
    errcnt: i64,
    stbcnt: i64,
    tai: i32,
    _reserved: [i32; 11],
}

// The kernel's struct is 208 bytes; a field out of place would shift the
// rest.
const _: () = assert!(size_of::<Timex>() == 208);

fn adjtimex(timex: &mut Timex) -> Result<usize> {
    // SAFETY: adjtimex reads and writes one `struct timex`, which `timex`
    // is, laid out as the kernel's, and it outlives the call.
    let ret = unsafe { raw::syscall(raw::ADJTIMEX, [timex as *mut Timex as usize, 0, 0, 0, 0, 0]) };
    raw::check(ret)
}

/// Moves the clock by `nanoseconds` at once, forward or back.
pub fn step(nanoseconds: i64) -> Result {
    let mut timex = Timex {
        modes: ADJ_SETOFFSET | ADJ_NANO,
        time_sec: nanoseconds.div_euclid(1_000_000_000),
        time_frac: nanoseconds.rem_euclid(1_000_000_000),
        ..Timex::default()
    };
    adjtimex(&mut timex).map(drop)
}

/// Moves the clock by `microseconds` gradually: the kernel runs it slightly
/// fast or slow, at most half a millisecond a second, until it has, so time
/// never jumps or runs backward.
pub fn slew(microseconds: i64) -> Result {
    let mut timex = Timex {
        modes: ADJ_OFFSET_SINGLESHOT,
        offset: microseconds,
        ..Timex::default()
    };
    adjtimex(&mut timex).map(drop)
}

/// Marks the clock synchronized, within `microseconds` of the source.
pub fn synchronized(microseconds: i64) -> Result {
    let mut now = Timex::default();
    adjtimex(&mut now)?;
    let mut timex = Timex {
        modes: ADJ_STATUS | ADJ_MAXERROR | ADJ_ESTERROR,
        status: now.status & !STA_UNSYNC,
        maxerror: microseconds,
        esterror: microseconds,
        ..Timex::default()
    };
    adjtimex(&mut timex).map(drop)
}

/// Whether the clock is marked synchronized.
pub fn is_synchronized() -> Result<bool> {
    let mut timex = Timex::default();
    adjtimex(&mut timex)?;
    Ok(timex.status & STA_UNSYNC == 0)
}

/// The clock that counts from boot and keeps counting through suspend.
const CLOCK_BOOTTIME: usize = 7;

/// The kernel's `struct timespec` on 64-bit targets.
#[repr(C)]
#[derive(Default)]
struct Timespec {
    sec: i64,
    nsec: i64,
}

/// How long since the kernel started, as every program on the node counts
/// it, unmoved by changes to the wall clock.
pub fn since_boot() -> Result<Duration> {
    let mut now = Timespec::default();
    // SAFETY: clock_gettime writes one `struct timespec`, which `now` is,
    // laid out as the kernel's, and it outlives the call.
    let ret = unsafe {
        raw::syscall(
            raw::CLOCK_GETTIME,
            [
                CLOCK_BOOTTIME,
                &mut now as *mut Timespec as usize,
                0,
                0,
                0,
                0,
            ],
        )
    };
    raw::check(ret)?;
    Ok(Duration::new(now.sec as u64, now.nsec as u32))
}
