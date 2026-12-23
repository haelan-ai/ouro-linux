// SPDX-License-Identifier: MPL-2.0

//! Raw arm64 Linux syscalls.

use core::arch::asm;

use crate::{Errno, Result};

// Syscall numbers, from include/uapi/asm-generic/unistd.h.
pub const INOTIFY_INIT1: usize = 26;
pub const INOTIFY_ADD_WATCH: usize = 27;
pub const IOCTL: usize = 29;
pub const MKNODAT: usize = 33;
pub const UMOUNT2: usize = 39;
pub const MOUNT: usize = 40;
pub const MEMFD_CREATE: usize = 279;
pub const LANDLOCK_RESTRICT_SELF: usize = 446;
pub const LANDLOCK_ADD_RULE: usize = 445;
pub const LANDLOCK_CREATE_RULESET: usize = 444;
pub const CLOSE: usize = 57;
pub const OPENAT: usize = 56;
pub const WRITE: usize = 64;
pub const UNSHARE: usize = 97;
pub const SYNC: usize = 81;
pub const PPOLL: usize = 73;
pub const KILL: usize = 129;
pub const CLOCK_GETTIME: usize = 113;
pub const ADJTIMEX: usize = 171;
pub const RT_SIGACTION: usize = 134;
pub const RT_SIGPROCMASK: usize = 135;
pub const RT_SIGTIMEDWAIT: usize = 137;
pub const REBOOT: usize = 142;
pub const SOCKET: usize = 198;
pub const BIND: usize = 200;
pub const SENDTO: usize = 206;
pub const RECVFROM: usize = 207;
pub const SETSOCKOPT: usize = 208;
pub const ACCEPT: usize = 202;
pub const SENDMSG: usize = 211;
pub const CAPSET: usize = 91;
pub const SETRESUID: usize = 147;
pub const SETRESGID: usize = 149;
pub const SETGROUPS: usize = 159;
pub const SETHOSTNAME: usize = 161;
pub const PRCTL: usize = 167;
pub const WAIT4: usize = 260;
pub const FINIT_MODULE: usize = 273;
pub const BPF: usize = 280;
pub const MUNMAP: usize = 215;
pub const MMAP: usize = 222;

/// Makes syscall `nr` and returns what the kernel returned: a value, or an
/// error number negated into -4095..=-1.
///
/// # Safety
///
/// The arguments must be what syscall `nr` expects, and every pointer among
/// them must be valid for what the kernel does with it.
#[inline(always)]
pub unsafe fn syscall(nr: usize, args: [usize; 6]) -> isize {
    let ret: isize;

    // SAFETY: the caller vouches for the arguments. The kernel changes only
    // x0, and touches no memory besides what the arguments point to.
    unsafe {
        asm!(
            "svc 0",
            in("x8") nr,
            inlateout("x0") args[0] => ret,
            in("x1") args[1],
            in("x2") args[2],
            in("x3") args[3],
            in("x4") args[4],
            in("x5") args[5],
            options(nostack),
        );
    }

    ret
}

/// Turns a raw syscall return into a result.
#[inline]
pub fn check(ret: isize) -> Result<usize> {
    if (-4095..0).contains(&ret) {
        Err(Errno(-ret as i32))
    } else {
        Ok(ret as usize)
    }
}
