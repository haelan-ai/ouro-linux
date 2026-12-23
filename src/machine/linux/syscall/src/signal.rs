// SPDX-License-Identifier: MPL-2.0

//! Signals: block them, wait for them, ignore them, send them.
//!
//! Nothing here installs a handler. A process that wants signals blocks them
//! and takes them one at a time with [`wait`], so a signal never interrupts
//! code halfway through.

use core::{fmt, ptr, time::Duration};

use crate::{Errno, Result, process::Pid, raw};

/// A signal number.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Signal(i32);

impl Signal {
    pub const HUP: Self = Self(1);
    pub const INT: Self = Self(2);
    pub const KILL: Self = Self(9);
    pub const USR1: Self = Self(10);
    pub const TERM: Self = Self(15);
    pub const CHLD: Self = Self(17);

    pub(crate) const fn from_raw(raw: i32) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> i32 {
        self.0
    }

    /// The symbolic name of the common signals.
    fn name(self) -> Option<&'static str> {
        Some(match self.0 {
            1 => "SIGHUP",
            2 => "SIGINT",
            3 => "SIGQUIT",
            6 => "SIGABRT",
            9 => "SIGKILL",
            10 => "SIGUSR1",
            11 => "SIGSEGV",
            12 => "SIGUSR2",
            13 => "SIGPIPE",
            14 => "SIGALRM",
            15 => "SIGTERM",
            17 => "SIGCHLD",
            30 => "SIGPWR",
            _ => return None,
        })
    }
}

impl fmt::Display for Signal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.name() {
            Some(name) => write!(f, "{name}"),
            None => write!(f, "{}", self.0),
        }
    }
}

/// A set of signals, one bit each.
#[derive(Clone, Copy)]
pub struct SignalSet(u64);

impl SignalSet {
    pub const NONE: Self = Self(0);
    /// Every signal. The kernel leaves out SIGKILL and SIGSTOP, which can't
    /// be blocked.
    pub const ALL: Self = Self(!0);

    pub const fn with(self, signal: Signal) -> Self {
        Self(self.0 | 1 << (signal.0 - 1))
    }
}

/// How rt_sigprocmask applies the set: replace the blocked set with it.
const SIG_SETMASK: usize = 2;
/// The kernel's signal set is 64 bits.
const SET_SIZE: usize = 8;

/// Blocks exactly `signals`. A blocked signal stays pending until it is
/// unblocked or taken with [`wait`]. The blocked set survives fork and exec.
pub fn block(signals: SignalSet) {
    // SAFETY: rt_sigprocmask reads one set, which outlives the call; there
    // is no pointer for the old set. It fails only on bad arguments.
    let _ = unsafe {
        raw::syscall(
            raw::RT_SIGPROCMASK,
            [
                SIG_SETMASK,
                ptr::from_ref(&signals.0) as usize,
                0,
                SET_SIZE,
                0,
                0,
            ],
        )
    };
}

/// Takes one pending signal out of `signals`, which must be blocked,
/// waiting up to `timeout` for one to arrive, or forever if there is none.
/// Returns the signal and the process that sent it (0 for the kernel), or
/// `None` once the time is up.
pub fn wait(signals: SignalSet, timeout: Option<Duration>) -> Result<Option<(Signal, Pid)>> {
    // The kernel's siginfo_t is 128 bytes; the sender's PID is at byte 16.
    let mut info = [0i32; 32];
    let timeout = timeout.map(|t| Timespec {
        sec: i64::try_from(t.as_secs()).unwrap_or(i64::MAX),
        nsec: i64::from(t.subsec_nanos()),
    });
    let timeout = timeout.as_ref().map_or(0, |t| ptr::from_ref(t) as usize);

    // SAFETY: rt_sigtimedwait reads the set and the timeout, which outlive
    // the call, and writes at most 128 bytes to `info`.
    let ret = unsafe {
        raw::syscall(
            raw::RT_SIGTIMEDWAIT,
            [
                ptr::from_ref(&signals.0) as usize,
                info.as_mut_ptr() as usize,
                timeout,
                SET_SIZE,
                0,
                0,
            ],
        )
    };

    match raw::check(ret) {
        Ok(signal) => Ok(Some((Signal(signal as i32), Pid(info[4])))),
        Err(Errno::AGAIN) => Ok(None),
        Err(err) => Err(err),
    }
}

/// The kernel's `struct timespec`.
#[repr(C)]
struct Timespec {
    sec: i64,
    nsec: i64,
}

/// The kernel's `struct sigaction` on arm64.
#[repr(C)]
struct Action {
    handler: usize,
    flags: u64,
    restorer: usize,
    mask: u64,
}

/// The handler value that means "ignore".
const SIG_IGN: usize = 1;

/// Ignores `signal` from now on. Ignoring survives exec.
pub fn ignore(signal: Signal) -> Result {
    let action = Action {
        handler: SIG_IGN,
        flags: 0,
        restorer: 0,
        mask: 0,
    };

    // SAFETY: rt_sigaction reads one sigaction, which outlives the call, and
    // installs no code: SIG_IGN is not a function pointer.
    let ret = unsafe {
        raw::syscall(
            raw::RT_SIGACTION,
            [
                signal.0 as usize,
                ptr::from_ref(&action) as usize,
                0,
                SET_SIZE,
                0,
                0,
            ],
        )
    };

    raw::check(ret).map(drop)
}

/// Sends `signal` to process `to`.
pub fn send(to: Pid, signal: Signal) -> Result {
    kill(to.0 as isize, signal)
}

/// Sends `signal` to every process except PID 1 and the caller.
pub fn send_all(signal: Signal) -> Result {
    kill(-1, signal)
}

fn kill(to: isize, signal: Signal) -> Result {
    // SAFETY: kill takes plain integers; no pointers.
    let ret = unsafe { raw::syscall(raw::KILL, [to as usize, signal.0 as usize, 0, 0, 0, 0]) };

    raw::check(ret).map(drop)
}
