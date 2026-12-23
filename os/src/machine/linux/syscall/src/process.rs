// SPDX-License-Identifier: MPL-2.0

//! Processes: start a child, wait for any child, and power off.

use core::{fmt, ptr};
use std::{
    io,
    os::unix::process::CommandExt,
    process::{Child, Command},
};

use crate::{
    Errno, Result, raw,
    signal::{self, Signal, SignalSet},
};

/// Starts `command` with no signals blocked. std's `Command` hands the
/// child the caller's blocked set, and a program that blocks signals, as
/// init does, would otherwise start every child unable to receive them.
pub fn spawn(command: &mut Command) -> io::Result<Child> {
    // SAFETY: the closure runs in the child between fork and exec, where
    // only async-signal-safe calls are allowed; it makes one syscall.
    unsafe {
        command.pre_exec(|| {
            signal::block(SignalSet::NONE);
            Ok(())
        });
    }
    command.spawn()
}

/// Starts `command` as [`spawn`] does, as `identity`: its user, groups and
/// only its capabilities (see [`crate::identity`]).
pub fn spawn_as(command: &mut Command, identity: &crate::identity::Identity) -> io::Result<Child> {
    let identity = identity.clone();
    // SAFETY: the closure runs in the child between fork and exec; it makes
    // only system calls, and allocates nothing.
    unsafe {
        command.pre_exec(move || {
            signal::block(SignalSet::NONE);
            identity.assume().map_err(io::Error::from)
        });
    }
    command.spawn()
}

/// A process ID.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Pid(pub(crate) i32);

impl Pid {
    /// init's PID.
    pub const INIT: Self = Self(1);

    /// The process whose ID is `raw`, such as one a file names.
    pub const fn of(raw: i32) -> Self {
        Self(raw)
    }
}

impl fmt::Display for Pid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl From<u32> for Pid {
    /// A PID as std gives it, such as `Child::id`.
    fn from(pid: u32) -> Self {
        Self(pid as i32)
    }
}

/// How a child process ended.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// It exited with this code.
    Code(i32),
    /// This signal killed it.
    Signal(Signal),
}

impl fmt::Display for Exit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Code(code) => write!(f, "exit {code}"),
            Self::Signal(signal) => write!(f, "signal {signal}"),
        }
    }
}

/// Waits for any child to end, including orphans the kernel reparented to
/// this process. Fails with [`Errno::CHILD`] when there are none left.
pub fn wait() -> Result<(Pid, Exit)> {
    match wait4(0)? {
        Some(ended) => Ok(ended),
        None => unreachable!("a blocking wait returns only once a child ends"),
    }
}

/// Like [`wait`], but returns `None` at once if no child has ended yet.
pub fn try_wait() -> Result<Option<(Pid, Exit)>> {
    wait4(WNOHANG)
}

/// Return at once if no child has ended.
const WNOHANG: usize = 1;

fn wait4(options: usize) -> Result<Option<(Pid, Exit)>> {
    let mut status: i32 = 0;

    // SAFETY: wait4 writes one int to `status`, which outlives the call;
    // -1 means any child, and there is no rusage pointer.
    let ret = unsafe {
        raw::syscall(
            raw::WAIT4,
            [
                -1isize as usize,
                ptr::from_mut(&mut status) as usize,
                options,
                0,
                0,
                0,
            ],
        )
    };

    let pid = match raw::check(ret)? {
        0 => return Ok(None),
        pid => Pid(pid as i32),
    };

    // Without WUNTRACED or WCONTINUED, wait4 only reports children that
    // ended: the low 7 bits are 0 for an exit, or the killing signal.
    let exit = match status & 0x7f {
        0 => Exit::Code((status >> 8) & 0xff),
        signal => Exit::Signal(Signal::from_raw(signal)),
    };

    Ok(Some((pid, exit)))
}

// Arguments to reboot(2): two magic numbers that guard against stray calls,
// then the command.
const REBOOT_MAGIC1: usize = 0xfee1_dead;
const REBOOT_MAGIC2: usize = 0x2812_1969;
const REBOOT_POWER_OFF: usize = 0x4321_fedc;
const REBOOT_RESTART: usize = 0x0123_4567;

/// Powers the machine off. Returns only on failure.
pub fn power_off() -> Errno {
    reboot_syscall(REBOOT_POWER_OFF)
}

/// Restarts the machine. Returns only on failure.
pub fn restart() -> Errno {
    reboot_syscall(REBOOT_RESTART)
}

fn reboot_syscall(command: usize) -> Errno {
    // SAFETY: reboot takes plain integers here; no pointers.
    let ret = unsafe {
        raw::syscall(
            raw::REBOOT,
            [REBOOT_MAGIC1, REBOOT_MAGIC2, command, 0, 0, 0],
        )
    };

    match raw::check(ret) {
        Err(err) => err,
        Ok(_) => unreachable!("rebooting or powering off returns only on failure"),
    }
}

/// A file only in memory (`memfd_create`), named `name` for `/proc`: one a
/// program could be written to and run from, which IMA refuses to run.
pub fn memfd(name: &core::ffi::CStr) -> io::Result<std::fs::File> {
    use std::os::fd::FromRawFd;
    const MFD_CLOEXEC: usize = 1;
    // SAFETY: the name is NUL-terminated and outlives the call.
    let fd = crate::raw::check(unsafe {
        crate::raw::syscall(
            crate::raw::MEMFD_CREATE,
            [name.as_ptr() as usize, MFD_CLOEXEC, 0, 0, 0, 0],
        )
    })
    .map_err(io::Error::from)?;
    // SAFETY: the descriptor was just made, and is ours alone.
    Ok(unsafe { std::fs::File::from_raw_fd(fd as i32) })
}
