// SPDX-License-Identifier: MPL-2.0

//! Who a process runs as: its user, its groups, and only the capabilities
//! it needs. init gives each program one before it runs it, in the child
//! between fork and exec, so the program starts with them and can't gain
//! more.
//!
//! The capabilities are kept across the change of user as *ambient*
//! capabilities, so they survive the exec of a program with no file
//! capabilities; every other is cut from the bounding set, and
//! `no_new_privs` keeps anything the program runs from gaining more.

use std::ffi::{CStr, CString};

use crate::{Errno, Result, raw};

/// A capability's number, as `<linux/capability.h>` has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capability(pub u32);

impl Capability {
    pub const CHOWN: Self = Self(0);
    pub const DAC_OVERRIDE: Self = Self(1);
    pub const DAC_READ_SEARCH: Self = Self(2);
    pub const FOWNER: Self = Self(3);
    pub const KILL: Self = Self(5);
    pub const NET_BIND_SERVICE: Self = Self(10);
    pub const SYS_MODULE: Self = Self(16);
    pub const NET_ADMIN: Self = Self(12);
    pub const NET_RAW: Self = Self(13);
    pub const SYS_ADMIN: Self = Self(21);
    pub const SYS_TIME: Self = Self(25);
    pub const SYSLOG: Self = Self(34);
    /// Performance monitoring: perf events, which eBPF probes attach by.
    pub const PERFMON: Self = Self(38);
    /// Loading eBPF programs and maps.
    pub const BPF: Self = Self(39);
}

/// Every capability's name, without `CAP_`, by number, as
/// `<linux/capability.h>` has them.
const NAMES: [&str; 41] = [
    "CHOWN",
    "DAC_OVERRIDE",
    "DAC_READ_SEARCH",
    "FOWNER",
    "FSETID",
    "KILL",
    "SETGID",
    "SETUID",
    "SETPCAP",
    "LINUX_IMMUTABLE",
    "NET_BIND_SERVICE",
    "NET_BROADCAST",
    "NET_ADMIN",
    "NET_RAW",
    "IPC_LOCK",
    "IPC_OWNER",
    "SYS_MODULE",
    "SYS_RAWIO",
    "SYS_CHROOT",
    "SYS_PTRACE",
    "SYS_PACCT",
    "SYS_ADMIN",
    "SYS_BOOT",
    "SYS_NICE",
    "SYS_RESOURCE",
    "SYS_TIME",
    "SYS_TTY_CONFIG",
    "MKNOD",
    "LEASE",
    "AUDIT_WRITE",
    "AUDIT_CONTROL",
    "SETFCAP",
    "MAC_OVERRIDE",
    "MAC_ADMIN",
    "SYSLOG",
    "WAKE_ALARM",
    "BLOCK_SUSPEND",
    "AUDIT_READ",
    "PERFMON",
    "BPF",
    "CHECKPOINT_RESTORE",
];

impl Capability {
    /// The capability called `name`, without `CAP_`, such as `NET_ADMIN`.
    pub fn named(name: &str) -> Option<Self> {
        NAMES
            .iter()
            .position(|known| *known == name)
            .map(|number| Self(number as u32))
    }
}

/// The highest capability number this kernel may know.
const LAST_CAPABILITY: u32 = 63;

/// A process's identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub user: u32,
    pub group: u32,
    pub groups: Vec<u32>,
    pub capabilities: Vec<Capability>,
    /// Its own mount namespace, where `/run` is read-only but for these
    /// paths in it, or `None` to share its parent's: for a program whose
    /// mounts the others must see.
    pub writable: Option<Vec<CString>>,
    /// Landlock, behind the namespace: what it may write and make, under
    /// these paths, besides reading and running anything; `None` for no
    /// sandbox, for a program that mounts, which Landlock forbids.
    pub sandbox: Option<Vec<CString>>,
    /// Landlock's fence on its network, with the sandbox: the ports it may
    /// bind, and none it may connect to; `None` leaves its network as
    /// every program's.
    pub bind: Option<Vec<Port>>,
    /// Landlock's fence on its unix sockets, with the sandbox: the folders
    /// whose sockets it may connect to (each program it reaches has one),
    /// besides those it may write. Every other path's socket, and every
    /// abstract socket outside its domain, it may not reach.
    pub reach: Vec<CString>,
    /// Whether it may signal processes outside its Landlock domain, as a
    /// program declaring `KILL` does; else Landlock scopes its signals to
    /// its own domain.
    pub signals: bool,
    /// Its cgroup's `cgroup.procs`, which it joins first, while still
    /// root, so it runs in its group from its first instruction; `None`
    /// keeps its parent's.
    pub cgroup: Option<CString>,
}

/// A port a process may bind, with its protocol.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Port {
    Tcp(u16),
    Udp(u16),
}

const PR_SET_KEEPCAPS: usize = 8;
const PR_CAPBSET_DROP: usize = 24;
const PR_SET_NO_NEW_PRIVS: usize = 38;
const PR_CAP_AMBIENT: usize = 47;
const PR_CAP_AMBIENT_RAISE: usize = 2;
/// `_LINUX_CAPABILITY_VERSION_3`: two 32-bit words per set.
const CAPABILITY_VERSION: u32 = 0x2008_0522;

/// `struct __user_cap_header_struct`.
#[repr(C)]
struct Header {
    version: u32,
    pid: i32,
}

/// `struct __user_cap_data_struct`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Data {
    effective: u32,
    permitted: u32,
    inheritable: u32,
}

fn prctl(option: usize, argument: usize) -> Result<()> {
    // SAFETY: these prctl options take integers, no pointers.
    raw::check(unsafe { raw::syscall(raw::PRCTL, [option, argument, 0, 0, 0, 0]) }).map(drop)
}

impl Identity {
    /// Becomes this identity: the calling process, which must be root.
    /// Only system calls, so it is safe between fork and exec.
    pub fn assume(&self) -> Result<()> {
        if let Some(procs) = &self.cgroup {
            join(procs)?;
        }
        if let Some(writable) = &self.writable {
            confine(writable)?;
        }
        // Every capability but ours out of the bounding set, while root
        // still may.
        for number in 0..=LAST_CAPABILITY {
            if !self.capabilities.iter().any(|c| c.0 == number) {
                match prctl(PR_CAPBSET_DROP, number as usize) {
                    // Past the last this kernel knows.
                    Err(Errno::INVAL) => break,
                    other => other?,
                }
            }
        }
        // Keep the permitted set across the change of user.
        prctl(PR_SET_KEEPCAPS, 1)?;
        // SAFETY: the pointer and length describe `groups`, which outlives
        // the call; the kernel copies it.
        raw::check(unsafe {
            raw::syscall(
                raw::SETGROUPS,
                [self.groups.len(), self.groups.as_ptr() as usize, 0, 0, 0, 0],
            )
        })?;
        let group = self.group as usize;
        // SAFETY: integers only.
        raw::check(unsafe { raw::syscall(raw::SETRESGID, [group, group, group, 0, 0, 0]) })?;
        let user = self.user as usize;
        // SAFETY: integers only.
        raw::check(unsafe { raw::syscall(raw::SETRESUID, [user, user, user, 0, 0, 0]) })?;

        // Permitted, effective and inheritable: ours alone, which ambient
        // capabilities need in both permitted and inheritable.
        let mut data = [Data {
            effective: 0,
            permitted: 0,
            inheritable: 0,
        }; 2];
        for capability in &self.capabilities {
            let word = &mut data[(capability.0 / 32) as usize];
            let bit = 1 << (capability.0 % 32);
            word.effective |= bit;
            word.permitted |= bit;
            word.inheritable |= bit;
        }
        let header = Header {
            version: CAPABILITY_VERSION,
            pid: 0,
        };
        // SAFETY: both point at values that outlive the call; the kernel
        // reads them.
        raw::check(unsafe {
            raw::syscall(
                raw::CAPSET,
                [
                    &raw const header as usize,
                    data.as_ptr() as usize,
                    0,
                    0,
                    0,
                    0,
                ],
            )
        })?;
        for capability in &self.capabilities {
            // SAFETY: integers only.
            raw::check(unsafe {
                raw::syscall(
                    raw::PRCTL,
                    [
                        PR_CAP_AMBIENT,
                        PR_CAP_AMBIENT_RAISE,
                        capability.0 as usize,
                        0,
                        0,
                        0,
                    ],
                )
            })?;
        }
        prctl(PR_SET_NO_NEW_PRIVS, 1)?;
        if let Some(sandbox) = &self.sandbox {
            landlock(sandbox, self.bind.as_deref(), &self.reach, self.signals)?;
        }
        Ok(())
    }
}

/// Moves the calling process into the cgroup whose `cgroup.procs` is
/// `procs`: writing `0` there moves the writer. Only system calls.
fn join(procs: &CStr) -> Result<()> {
    // SAFETY: the path is NUL-terminated and outlives the call.
    let fd = raw::check(unsafe {
        raw::syscall(
            raw::OPENAT,
            [
                AT_FDCWD,
                procs.as_ptr() as usize,
                O_WRONLY | O_CLOEXEC,
                0,
                0,
                0,
            ],
        )
    })?;
    // SAFETY: one byte from a static string.
    let written =
        raw::check(unsafe { raw::syscall(raw::WRITE, [fd, b"0".as_ptr() as usize, 1, 0, 0, 0]) });
    // SAFETY: closing the descriptor just opened.
    unsafe { raw::syscall(raw::CLOSE, [fd, 0, 0, 0, 0, 0]) };
    written.map(drop)
}

/// Landlock's file accesses: reading and running, and every kind of
/// writing and making, by the ABI version that brought each.
const LANDLOCK_READ: u64 = 1 | 4 | 8; // execute, read file, read dir
const LANDLOCK_WRITE: [(u64, u64); 4] = [
    // write file; remove dir and file; make char, dir, reg, sock, fifo,
    // block, sym.
    (1, 2 | 16 | 32 | 64 | 128 | 256 | 512 | 1024 | 2048 | 4096),
    (2, 8192),  // refer: link or rename across directories
    (3, 16384), // truncate
    (5, 32768), // ioctl on devices
];
/// Landlock's network accesses, by the ABI version that brought each: bind
/// and connect for TCP, then bind and connect or send for UDP.
const LANDLOCK_NET_BIND_TCP: u64 = 1;
const LANDLOCK_NET_BIND_UDP: u64 = 4;
const LANDLOCK_NET: [(u64, u64); 2] = [(4, 1 | 2), (10, 4 | 8)];
/// Resolving a unix socket by its path (ABI 9): granted on the folders a
/// program reaches.
const LANDLOCK_RESOLVE_UNIX: u64 = 1 << 16;
/// The scopes (ABI 6): abstract unix sockets, and signals, outside its
/// domain.
const LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET: u64 = 1;
const LANDLOCK_SCOPE_SIGNAL: u64 = 2;
const LANDLOCK_CREATE_RULESET_VERSION: usize = 1;
const LANDLOCK_RULE_PATH_BENEATH: usize = 1;
const LANDLOCK_RULE_NET_PORT: usize = 2;
const LANDLOCK_RESTRICT_SELF_LOG_NEW_EXEC_ON: usize = 2;
const O_WRONLY: usize = 1;
const O_PATH: usize = 0o1000_0000;
const O_CLOEXEC: usize = 0o2_000_000;
const AT_FDCWD: usize = -100isize as usize;

/// The fences a sandbox needs that Landlock at `version` can't hold, by
/// name: every one a program's declaration asks for is held, or it doesn't
/// start; nothing is dropped. `udp` says it binds a UDP port.
pub fn fences_missing(version: u64, udp: bool) -> Vec<&'static str> {
    let needs: [(u64, &str, bool); 7] = [
        (2, "linking or renaming across folders", true),
        (3, "truncating", true),
        (4, "the TCP fence", true),
        (5, "ioctl on devices", true),
        (6, "the abstract-socket and signal scopes", true),
        (9, "the reach fence on unix sockets", true),
        (10, "the UDP fence", udp),
    ];
    needs
        .iter()
        .filter(|(since, _, wanted)| *wanted && version < *since)
        .map(|(_, name, _)| *name)
        .collect()
}

/// Landlock's ABI version on this kernel, 0 without it.
pub fn landlock_version() -> u64 {
    // SAFETY: a null attribute asks for the ABI version.
    raw::check(unsafe {
        raw::syscall(
            raw::LANDLOCK_CREATE_RULESET,
            [0, 0, LANDLOCK_CREATE_RULESET_VERSION, 0, 0, 0],
        )
    })
    .map_or(0, |version| version as u64)
}

/// The calling process sandboxed by Landlock: anything may be read and
/// run, and only what is under `writable` written, made, removed, renamed
/// or truncated. Its network is fenced too with `bind`: it may bind only
/// those ports, and connect to none, over TCP and UDP. It may connect to a
/// unix socket only under `writable` or `reach`, and to no abstract socket
/// outside its domain; with `signals` false, it may signal nothing outside
/// it. A kernel whose Landlock can't hold one of these refuses it
/// ([`fences_missing`]). Only system calls.
fn landlock(
    writable: &[CString],
    bind: Option<&[Port]>,
    reach: &[CString],
    signals: bool,
) -> Result<()> {
    let version = landlock_version();
    let udp = bind.is_some_and(|ports| ports.iter().any(|port| matches!(port, Port::Udp(_))));
    if !fences_missing(version, udp).is_empty() {
        return Err(Errno::OPNOTSUPP);
    }
    let write = LANDLOCK_WRITE
        .iter()
        .fold(0, |all, (_, access)| all | access);
    let handled: u64 = LANDLOCK_READ | write | LANDLOCK_RESOLVE_UNIX;
    let net = match bind {
        Some(_) => LANDLOCK_NET
            .iter()
            .filter(|(since, _)| *since <= version)
            .fold(0, |all, (_, access)| all | access),
        None => 0,
    };
    let scoped =
        LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET | if signals { 0 } else { LANDLOCK_SCOPE_SIGNAL };
    // `struct landlock_ruleset_attr`: the handled file accesses, the
    // network's, and the scopes.
    let attribute: [u64; 3] = [handled, net, scoped];
    let size = 24;
    // SAFETY: the attribute outlives the call, and is at least `size` long.
    let ruleset = raw::check(unsafe {
        raw::syscall(
            raw::LANDLOCK_CREATE_RULESET,
            [attribute.as_ptr() as usize, size, 0, 0, 0, 0],
        )
    })?;
    // Each port it may bind, with only the access that binds it.
    for port in bind.unwrap_or_default() {
        let (access, number) = match *port {
            Port::Tcp(number) => (LANDLOCK_NET_BIND_TCP, number),
            Port::Udp(number) => (LANDLOCK_NET_BIND_UDP, number),
        };
        // `struct landlock_net_port_attr`: the access, then the port.
        let rule: [u64; 2] = [access, u64::from(number)];
        // SAFETY: the rule outlives the call; the kernel copies it.
        raw::check(unsafe {
            raw::syscall(
                raw::LANDLOCK_ADD_RULE,
                [
                    ruleset,
                    LANDLOCK_RULE_NET_PORT,
                    rule.as_ptr() as usize,
                    0,
                    0,
                    0,
                ],
            )
        })?;
    }
    let allow = |path: &CStr, access: u64| -> Result<()> {
        // SAFETY: the path is NUL-terminated and outlives the call.
        let fd = match raw::check(unsafe {
            raw::syscall(
                raw::OPENAT,
                [
                    AT_FDCWD,
                    path.as_ptr() as usize,
                    O_PATH | O_CLOEXEC,
                    0,
                    0,
                    0,
                ],
            )
        }) {
            Ok(fd) => fd,
            // A path not there yet allows nothing.
            Err(Errno::NOENT) => return Ok(()),
            Err(err) => return Err(err),
        };
        // `struct landlock_path_beneath_attr`, packed: the access, then the
        // directory's descriptor.
        let mut attribute = [0u8; 12];
        attribute[..8].copy_from_slice(&access.to_ne_bytes());
        attribute[8..].copy_from_slice(&(fd as i32).to_ne_bytes());
        // SAFETY: the attribute outlives the call; the kernel copies it.
        let added = raw::check(unsafe {
            raw::syscall(
                raw::LANDLOCK_ADD_RULE,
                [
                    ruleset,
                    LANDLOCK_RULE_PATH_BENEATH,
                    attribute.as_ptr() as usize,
                    0,
                    0,
                    0,
                ],
            )
        });
        // SAFETY: closing the descriptor just opened.
        unsafe { raw::syscall(raw::CLOSE, [fd, 0, 0, 0, 0, 0]) };
        added.map(drop)
    };
    allow(c"/", LANDLOCK_READ)?;
    for path in writable {
        allow(path, handled)?;
    }
    // The socket folders of the programs it reaches: a rule on each
    // folder, never a socket file, since a server binds its socket anew.
    for folder in reach {
        allow(folder, LANDLOCK_RESOLVE_UNIX)?;
    }
    // Denials are audited for the program it then runs too, not only for
    // this process (ABI 7's LANDLOCK_RESTRICT_SELF_LOG_NEW_EXEC_ON), so a
    // refusal says what it refused in the kernel's log when audit is on.
    let flags = if version >= 7 {
        LANDLOCK_RESTRICT_SELF_LOG_NEW_EXEC_ON
    } else {
        0
    };
    // SAFETY: the ruleset's descriptor, then the flags.
    let restricted = raw::check(unsafe {
        raw::syscall(raw::LANDLOCK_RESTRICT_SELF, [ruleset, flags, 0, 0, 0, 0])
    });
    // SAFETY: closing the ruleset's descriptor.
    unsafe { raw::syscall(raw::CLOSE, [ruleset, 0, 0, 0, 0, 0]) };
    restricted.map(drop)
}

/// `CLONE_NEWNS`, and the mount flags a namespace's set-up needs.
const CLONE_NEWNS: usize = 0x2_0000;
const MS_RDONLY: usize = 1;
const MS_NOSUID: usize = 2;
const MS_NODEV: usize = 4;
const MS_NOEXEC: usize = 8;
const MS_REMOUNT: usize = 32;
const MS_BIND: usize = 4096;
const MS_REC: usize = 16384;
const MS_SLAVE: usize = 1 << 19;

/// Moves the calling process into a mount namespace of its own, which
/// still hears its parent's new mounts but sends none back, where `/run`
/// is read-only but for `writable`. Only system calls.
fn confine(writable: &[CString]) -> Result<()> {
    // SAFETY: integers only.
    raw::check(unsafe { raw::syscall(raw::UNSHARE, [CLONE_NEWNS, 0, 0, 0, 0, 0]) })?;
    mount(None, c"/", MS_REC | MS_SLAVE)?;
    for path in writable {
        mount(Some(path), path, MS_BIND)?;
    }
    // As init mounted it, but read-only, here alone: the binds keep theirs.
    mount(
        None,
        c"/run",
        MS_REMOUNT | MS_BIND | MS_RDONLY | MS_NOSUID | MS_NODEV | MS_NOEXEC,
    )
}

fn mount(source: Option<&CStr>, target: &CStr, flags: usize) -> Result<()> {
    let source = source.map_or(0, |source| source.as_ptr() as usize);
    // SAFETY: the strings are NUL-terminated and outlive the call; no type
    // or data.
    raw::check(unsafe {
        raw::syscall(
            raw::MOUNT,
            [source, target.as_ptr() as usize, 0, flags, 0, 0],
        )
    })
    .map(drop)
}

/// Sets the node's hostname (`sethostname`), which takes `CAP_SYS_ADMIN`.
pub fn set_hostname(name: &str) -> Result<()> {
    // SAFETY: the pointer and length describe `name`, which outlives the
    // call; the kernel copies it.
    raw::check(unsafe {
        raw::syscall(
            raw::SETHOSTNAME,
            [name.as_ptr() as usize, name.len(), 0, 0, 0, 0],
        )
    })
    .map(drop)
}

/// The node's users, one a program, each its own group too, and the groups
/// for devices: fixed numbers, so files keep their owners across boots.
/// See the Rootless plugins design.
pub mod users {
    pub const STATE: u32 = 1000;
    pub const API: u32 = 1001;
    pub const CONFIG: u32 = 1002;
    pub const DEVICES: u32 = 1003;
    pub const VOLUMES: u32 = 1004;
    pub const BOOT: u32 = 1005;
    pub const NETWORK: u32 = 1006;
    pub const TIME: u32 = 1007;
    pub const KERNEL: u32 = 1008;
    pub const INFERENCE: u32 = 1009;
    pub const CONSOLE: u32 = 1010;
    pub const NODE: u32 = 1011;
    pub const TRUST: u32 = 1014;
    /// The GPU helper, which runs from the CUDA extension.
    pub const CUDA: u32 = 1015;
    /// The TEE's supplicant, on boards whose fTPM keeps its state in the
    /// normal world.
    pub const TEE: u32 = 1016;
    /// The cluster's members program, which attests its cluster's members.
    pub const CLUSTER: u32 = 1018;
    /// init's module loader, a child that holds only `SYS_MODULE`, so a
    /// driver that crashes as it loads takes it down, never init.
    pub const MODULES: u32 = 1019;
    /// The install plugin, which writes a node in install mode's disk.
    pub const INSTALL: u32 = 1020;
    /// The cluster's holdings program, which fetches files from members.
    pub const HOLDINGS: u32 = 1021;
    /// The cluster's carrier, the node's one way out to its members.
    pub const CARRIER: u32 = 1023;
    /// The eBPF loader, which loads and attaches plugins' probes, and whose
    /// group reads tracefs.
    pub const LOADER: u32 = 1024;
    /// The test programs', from here, in the order init lists them.
    pub const FIXTURES: u32 = 1100;

    /// Who may use the TPM.
    pub const TPM: u32 = 900;
    /// Who may read and write whole disks.
    pub const DISK: u32 = 901;
    /// Who may use the GPU's devices.
    pub const GPU: u32 = 902;
}

#[cfg(test)]
mod tests {
    /// A kernel too old for a fence names it, and the start fails: here
    /// the version forced low, below the reach fence and the scopes.
    #[test]
    fn a_kernel_too_old_for_a_fence_names_it() {
        assert!(super::fences_missing(11, true).is_empty());
        assert_eq!(super::fences_missing(9, true), ["the UDP fence"]);
        assert!(super::fences_missing(9, false).is_empty());
        let missing = super::fences_missing(5, false);
        assert!(missing.contains(&"the reach fence on unix sockets"));
        assert!(missing.contains(&"the abstract-socket and signal scopes"));
    }
}
