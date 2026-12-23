// SPDX-License-Identifier: MPL-2.0

//! Mount the kernel filesystems in startup order. Shutdown needs the same list if the live mount table is unavailable.

use crate::shutdown::power_off;
use std::ffi::CStr;
use syscall::fs;
use syscall::fs::MountFlags;

/// What init mounts, in order. Shutdown unmounts them in reverse.
const MOUNTS: [Mount; 9] = [
    Mount {
        fstype: c"proc",
        target: c"/proc",
        flags: MountFlags::NOSUID
            .union(MountFlags::NODEV)
            .union(MountFlags::NOEXEC),
        options: None,
    },
    Mount {
        fstype: c"sysfs",
        target: c"/sys",
        flags: MountFlags::NOSUID
            .union(MountFlags::NODEV)
            .union(MountFlags::NOEXEC),
        options: None,
    },
    // Security modules' files, such as the TPM's measurement log.
    Mount {
        fstype: c"securityfs",
        target: c"/sys/kernel/security",
        flags: MountFlags::NOSUID
            .union(MountFlags::NODEV)
            .union(MountFlags::NOEXEC),
        options: None,
    },
    // tracefs, where tracepoints' ids and formats are, which eBPF probes
    // attach by: the loader's group's to read (`users::LOADER`), since it
    // attaches every plugin's, and a plugin's that declares that group to
    // read their formats; no one else's.
    Mount {
        fstype: c"tracefs",
        target: c"/sys/kernel/tracing",
        flags: MountFlags::NOSUID
            .union(MountFlags::NODEV)
            .union(MountFlags::NOEXEC),
        options: Some(c"gid=1024,mode=0750"),
    },
    // cgroup v2, the one hierarchy that limits and accounts for groups of
    // processes, such as a workload's.
    Mount {
        fstype: c"cgroup2",
        target: c"/sys/fs/cgroup",
        flags: MountFlags::NOSUID
            .union(MountFlags::NODEV)
            .union(MountFlags::NOEXEC),
        options: None,
    },
    // The kernel's last words from a boot that crashed (pstore), which
    // `prepare` gives the kernel plugin alone; on a kernel without it this
    // fails, and that's all.
    Mount {
        fstype: c"pstore",
        target: c"/sys/fs/pstore",
        flags: MountFlags::NOSUID
            .union(MountFlags::NODEV)
            .union(MountFlags::NOEXEC),
        options: None,
    },
    // Device nodes appear here on their own. No NODEV, for obvious reasons.
    // UEFI's variables, on a machine UEFI started; elsewhere this fails,
    // and that's all.
    Mount {
        fstype: c"efivarfs",
        target: c"/sys/firmware/efi/efivars",
        flags: MountFlags::NOSUID
            .union(MountFlags::NODEV)
            .union(MountFlags::NOEXEC),
        // trust's, which reads and writes them one at a time with the TPM,
        // for the boot plugin and the rest.
        options: Some(c"uid=1014,gid=1014"),
    },
    Mount {
        fstype: c"devtmpfs",
        target: c"/dev",
        flags: MountFlags::NOSUID.union(MountFlags::NOEXEC),
        options: None,
    },
    // Runtime state, such as sockets. Gone at every boot.
    Mount {
        fstype: c"tmpfs",
        target: c"/run",
        flags: MountFlags::NOSUID
            .union(MountFlags::NODEV)
            .union(MountFlags::NOEXEC),
        options: Some(c"mode=0755"),
    },
];

struct Mount {
    fstype: &'static CStr,
    target: &'static CStr,
    flags: MountFlags,
    options: Option<&'static CStr>,
}

pub(super) fn mount_all() {
    for m in &MOUNTS {
        if let Err(err) = fs::mount(m.fstype, m.target, m.flags, m.options) {
            say!("init: mounting {} failed: {err}", text(m.target));
        }
    }

    // Each program checks the same declarations at startup. Make their
    // source immutable before anyone sees it, including init itself.
    match fs::remount_read_only(c"/") {
        Ok(()) => say!("init: / is read-only"),
        Err(err) => {
            println!("init: making / read-only failed: {err}");
            say!("init: making / read-only failed: {err}");
            power_off()
        }
    }
    // Every mount shared, so what init and volumes mount later reaches the
    // programs, each in a mount namespace of its own that hears them.
    if let Err(err) = fs::share_all(c"/") {
        say!("init: sharing the mounts failed: {err}");
    }
}

/// Prints /proc/mounts, so the console shows what is mounted.
pub(super) fn show_mounts() {
    match std::fs::read_to_string("/proc/mounts") {
        Ok(mounts) => print!("{mounts}"),
        Err(err) => say!("init: reading /proc/mounts failed: {err}"),
    }
}

/// A path for printing. Every path here is a literal, so always UTF-8.
/// The original mount order, used only when the live list is unavailable.
pub(super) fn targets() -> Vec<String> {
    MOUNTS.iter().map(|m| text(m.target).to_owned()).collect()
}

fn text(path: &CStr) -> &str {
    path.to_str().unwrap_or("<non-UTF-8 path>")
}
