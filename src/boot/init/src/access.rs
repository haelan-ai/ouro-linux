// SPDX-License-Identifier: MPL-2.0

//! Prepare the directories and devices that unprivileged programs will need. Each grant here changes what a process can reach.

use crate::admission::device_group;
use crate::logging::plain;
use crate::program::STATUS;
use plugin::Declaration;
use std::path::Path;
use std::time::Duration;
use syscall::Errno;
use syscall::fs;
use syscall::identity::users;

/// Where every program's socket folder is: `/run/node/run/<name>`.
const RUN: &str = "/run/node/run";

/// The socket folder of the program `name`, its own alone, where every
/// socket it binds is.
pub(super) fn socket_folder(name: &str) -> String {
    format!("{RUN}/{name}")
}

/// Makes each declared program's socket folder, owned by its user and
/// writable by it alone, before any starts: one reaching another finds its
/// folder there, as Landlock's rule on it needs.
pub(super) fn socket_folders<'a>(declarations: impl Iterator<Item = &'a Declaration>) {
    use std::os::unix::fs::{PermissionsExt, chown};
    for declaration in declarations {
        let path = socket_folder(&declaration.name);
        let made = std::fs::create_dir_all(&path)
            .and_then(|()| chown(&path, Some(declaration.user), Some(declaration.user)))
            .and_then(|()| std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)));
        if let Err(err) = made {
            say!("init: making {path} failed: {err}");
        }
    }
}

/// Makes what the programs, no longer root, can't make themselves: the
/// directories they write, each its owner's, and the devices they use,
/// each its group's. And quiets the console for the console program.
pub(super) fn prepare() {
    use std::os::unix::fs::{PermissionsExt, chown};
    let make = |path: &str, owner: u32, group: u32, mode: u32| {
        let made = std::fs::create_dir_all(path)
            .and_then(|()| chown(path, Some(owner), Some(group)))
            .and_then(|()| std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)));
        if let Err(err) = made {
            say!("init: making {path} failed: {err}");
        }
    };
    // Each program's socket folder, `/run/node/run/<name>`, is its own
    // alone (`socket_folders`); no program writes here itself.
    make(RUN, 0, 0, 0o755);
    make(STATUS, 0, 0, 0o755);
    // Which disk the node booted from, before any program starts, for
    // every program after: by the stub's record and the disk's GPT,
    // written once, by root. The EFI variables are read here, once, and by
    // no program before the lock: on the Jetson they're served by the same
    // secure world as the fTPM, and the two overlapping has wedged it.
    let boot_disk = boot_disk();
    let text = boot_disk.clone().unwrap_or_else(|| "none".to_owned());
    // Whole or not at all: written beside it, then moved into place.
    let partial = format!("{}.new", disk::RESOLVED);
    let written =
        std::fs::write(&partial, &text).and_then(|()| std::fs::rename(&partial, disk::RESOLVED));
    if let Err(err) = written {
        say!("init: writing {} failed: {err}", disk::RESOLVED);
    }
    // Upgrades and installs: state stages them, the boot and install
    // plugins take them, outside any program's socket folder, so no second
    // writer is ever in one.
    make("/run/node/stage", 0, 0, 0o755);
    make("/run/node/stage/boot", users::STATE, users::BOOT, 0o2770);
    make(
        "/run/node/stage/install",
        users::STATE,
        users::INSTALL,
        0o2770,
    );
    make("/run/node/etc", users::NETWORK, users::NETWORK, 0o755);
    // The client's own, outside its socket folder, which its namespace
    // lets it write and Landlock doesn't.
    make(
        "/run/node/unguarded/client",
        users::FIXTURES + 5,
        users::FIXTURES + 5,
        0o755,
    );
    make("/run/node/efi", users::BOOT, users::BOOT, 0o755);
    make("/dev/disk", users::DEVICES, users::DEVICES, 0o755);
    // pstore's dumps: the kernel plugin's alone, to read, keep and erase
    // (`kernel.Crash.v1.telemetry`). pstore takes no owner as it mounts, so
    // its directory and each dump in it are given here.
    if let Ok(dumps) = std::fs::read_dir(PSTORE) {
        let given = chown(PSTORE, Some(users::KERNEL), Some(users::KERNEL))
            .and_then(|()| std::fs::set_permissions(PSTORE, std::fs::Permissions::from_mode(0o700)))
            .and_then(|()| {
                dumps.flatten().try_for_each(|dump| {
                    chown(dump.path(), Some(users::KERNEL), Some(users::KERNEL))
                })
            });
        if let Err(err) = given {
            say!("init: giving {PSTORE} to the kernel plugin failed: {err}");
        }
    }

    let give = |path: &str, group: u32| {
        let given = chown(path, Some(0), Some(group))
            .and_then(|()| std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o660)));
        if let Err(err) = given
            && err.kind() != std::io::ErrorKind::NotFound
        {
            say!("init: giving {path} to its group failed: {err}");
        }
    };
    give("/dev/tpmrm0", users::TPM);
    give("/dev/tpm0", users::TPM);
    give_devices();
    // Every disk and partition there is now, for its group to read, not
    // write: the storage plugin only reads them, and volumes writes the
    // ones it opens with its own capability, then gives them to their
    // programs. The partitions the boot plugin writes, its EFI partition and
    // the extensions halves, are its own, but only on the disk the node
    // booted from, as the firmware and the kernel say (`disk`), so
    // nothing can steer it onto another disk.
    let block = Path::new(disk::BLOCK);
    if let Ok(blocks) = std::fs::read_dir(block) {
        for entry in blocks.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("dm-") || name.starts_with("loop") {
                continue;
            }
            let boots = boot_disk.is_some()
                && disk::disk_of(block, &name) == boot_disk
                && disk::name(block, &name).is_some_and(|label| {
                    ["boot", "extensions-a", "extensions-b"].contains(&label.as_str())
                });
            let owner = if boots { users::BOOT } else { 0 };
            let path = format!("/dev/{name}");
            let given = chown(&path, Some(owner), Some(users::DISK)).and_then(|()| {
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640))
            });
            if let Err(err) = given
                && err.kind() != std::io::ErrorKind::NotFound
            {
                say!("init: giving {path} to the disk group failed: {err}");
            }
        }
    }
    // After the disks: the tee partition is the supplicant's alone. OP-TEE's
    // device can come late, so init looks again for 30 s, as long as the
    // supplicant waits for it.
    std::thread::spawn(|| {
        // Looked at again each time the kernel makes a node in /dev.
        syscall::inotify::until(c"/dev", Duration::from_secs(30), || {
            give_tee().then_some(())
        });
    });
    // The kernel's messages go to the console program's Kernel tab; on the
    // console itself, only emergencies.
    if !plain() {
        let _ = std::fs::write("/proc/sys/kernel/printk", "1");
    }
}

/// Gives the TEE's supplicant its devices, 0600: OP-TEE's supplicant
/// device, `/dev/teepriv0`, and the partition labeled `tee`, where the
/// fTPM's state is kept, found by its label in the kernel's own list, since
/// the links under `/dev/disk` aren't made yet. What isn't there, as on
/// QEMU, is passed over. Returns whether both were there.
fn give_tee() -> bool {
    use std::os::unix::fs::{PermissionsExt, chown};
    let mut nodes = vec!["/dev/teepriv0".to_owned()];
    if let Ok(blocks) = std::fs::read_dir("/sys/class/block") {
        for block in blocks.flatten() {
            let uevent = std::fs::read_to_string(block.path().join("uevent")).unwrap_or_default();
            if uevent.lines().any(|line| line == "PARTNAME=tee") {
                nodes.push(format!("/dev/{}", block.file_name().to_string_lossy()));
            }
        }
    }
    let both = nodes.len() == 2 && std::path::Path::new(&nodes[0]).exists();
    for path in nodes {
        let given = chown(&path, Some(users::TEE), Some(users::TEE))
            .and_then(|()| std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)));
        if let Err(err) = given
            && err.kind() != std::io::ErrorKind::NotFound
        {
            say!("init: giving {path} to the TEE's supplicant failed: {err}");
        }
    }
    both
}

/// The driver set's devices, as the image says (`drivers::PATH`); `None`
/// for an image that carries none, as QEMU's, or one whose file doesn't
/// read, which is said.
pub(super) fn driver_devices() -> Option<drivers::Devices> {
    let text = std::fs::read_to_string(drivers::PATH).ok()?;
    drivers::parse(&text)
        .inspect_err(|err| say!("init: {}: {err}", drivers::PATH))
        .ok()
}

/// Makes the nodes the image's driver set says to, and gives them and the
/// ones its driver made to the set's group, 0660, owned by root, as
/// `drivers::PATH` says. What isn't there yet, as before the modules are
/// loaded, is passed over. Run before the modules are loaded, and again
/// once they are, when the driver has made its nodes.
pub(super) fn give_devices() {
    use std::os::unix::fs::{PermissionsExt, chown};
    let Some(devices) = driver_devices() else {
        return;
    };
    let Some(group) = device_group(&devices.group) else {
        say!(
            "init: {}: there's no group {}",
            drivers::PATH,
            devices.group
        );
        return;
    };
    let mut nodes = Vec::new();
    let registered = std::fs::read_to_string("/proc/devices").unwrap_or_default();
    for node in &devices.nodes {
        // A major the driver registers at load isn't there before it is.
        let Some(major) = node.major.resolve(&registered) else {
            continue;
        };
        let Ok(path) = std::ffi::CString::new(node.path.as_str()) else {
            continue;
        };
        match fs::make_char_device(&path, major, node.minor, 0o660) {
            Ok(()) | Err(Errno::EXIST) => nodes.push(node.path.clone()),
            Err(err) => say!("init: making {} failed: {err}", node.path),
        }
    }
    for grant in &devices.grants {
        if let Ok(entries) = std::fs::read_dir(&grant.dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if grant.matches(&name) {
                    nodes.push(format!("{}/{name}", grant.dir));
                }
            }
        }
    }
    for path in nodes {
        let given = chown(&path, Some(0), Some(group))
            .and_then(|()| std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o660)));
        if let Err(err) = given
            && err.kind() != std::io::ErrorKind::NotFound
        {
            say!("init: giving {path} to its group failed: {err}");
        }
    }
}

/// The disk the node booted from, by the stub's record (both EFI
/// variables, read once, here) and the disk's GPT, waiting as its node
/// appears, 30 s at most; `None` on a network boot or when no disk holds
/// the recorded partition.
fn boot_disk() -> Option<String> {
    let recorded = std::fs::read(disk::VARIABLE)
        .ok()
        .and_then(|bytes| disk::recorded(&bytes))?;
    let guid = std::fs::read(disk::LOADER_VARIABLE)
        .ok()
        .and_then(|bytes| disk::recorded_guid(&bytes));
    let block = Path::new(disk::BLOCK);
    let found = syscall::inotify::until(c"/dev", Duration::from_secs(30), || {
        disk::holding(block, recorded, guid.as_deref(), Path::new("/dev"))
    });
    if found.is_none() {
        say!("init: no disk holds the partition the firmware booted from");
    }
    found
}

/// Where pstore's dumps are, which init mounts.
const PSTORE: &str = "/sys/fs/pstore";
