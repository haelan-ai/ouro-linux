// SPDX-License-Identifier: MPL-2.0

//! Measure executable files and check the complete program inventory before choosing any identity.

use crate::access::socket_folder;
use crate::access::socket_folders;
use crate::groups::cgroup;
use crate::shutdown::power_off;
use plugin::{Declaration, Mounts};
use std::path::Path;
use syscall::identity::{Capability, Identity, Port, users};

/// What IMA does from now on: measures into PCR 10 every file run as a
/// program, and every file mapped to run as code, wherever it is; and
/// refuses to run any that isn't the signed image's, on its rootfs, or a
/// verified extension's, EROFS over dm-verity, which only volumes mounts,
/// once the image's pin matched: anything else would need an IMA
/// signature, and none is trusted. Written once; the kernel takes no other.
const IMA_POLICY: &str = "measure func=BPRM_CHECK mask=MAY_EXEC\n\
measure func=MMAP_CHECK mask=MAY_EXEC\n\
dont_appraise fsname=rootfs\n\
dont_appraise fsname=erofs\n\
appraise func=BPRM_CHECK appraise_type=imasig\n\
appraise func=MMAP_CHECK mask=MAY_EXEC appraise_type=imasig\n";

/// Turns IMA's measuring on, before any program starts, so every one is in
/// its list. init itself is in the UKI, which the firmware measured.
pub(super) fn measure() {
    match std::fs::write("/sys/kernel/security/ima/policy", IMA_POLICY) {
        Ok(()) => say!(
            "init: IMA measures every program from here on, and runs only the image's and verified extensions'"
        ),
        Err(err) => say!("init: setting IMA's policy failed: {err}"),
    }
}

/// Check the complete declaration set before starting any program.
/// A declared extension may still be waiting for its storage to mount.
pub(super) fn declarations() -> Vec<(Declaration, Identity)> {
    let inventory = plugin::Inventory::load().unwrap_or_else(|why| {
        // No console program can start when its own policy is missing.
        println!("init: refusing the program inventory: {why}");
        say!("init: refusing the program inventory: {why}");
        power_off()
    });
    let read = inventory.programs();
    let users: Vec<(String, u32)> = read.iter().map(|d| (d.name.clone(), d.user)).collect();
    // Every program's socket folder first: each identity's namespace and
    // Landlock rules name its own and those it reaches, which must be
    // there to be named.
    socket_folders(read.iter());
    read.iter()
        .filter_map(|declaration| match identity(declaration, &users) {
            Ok(identity) => Some((declaration.clone(), identity)),
            Err(why) => {
                say!(
                    "init: {}'s declaration doesn't hold: {why}; it doesn't start",
                    declaration.name
                );
                None
            }
        })
        .collect()
}

/// The group a device's name gives, as declarations and driver sets name
/// them: the TPM's, the disks' and the GPU's.
pub(super) fn device_group(name: &str) -> Option<u32> {
    match name {
        "tpm" => Some(users::TPM),
        "disk" => Some(users::DISK),
        "gpu" => Some(users::GPU),
        _ => None,
    }
}

/// Who `declaration`'s plugin runs as: its user, which is its group too,
/// other groups by name (a device's, or a plugin's of `users`), its
/// capabilities, and, unless it mounts what all use, a mount namespace of
/// its own where `/run` is read-only but for its paths, and, unless it
/// mounts, Landlock behind it, which also lets it write the devices, whose
/// groups say whose they are.
fn identity(declaration: &Declaration, users: &[(String, u32)]) -> Result<Identity, String> {
    let groups = declaration
        .groups
        .iter()
        .map(|group| {
            device_group(group)
                .or_else(|| {
                    users
                        .iter()
                        .find(|(name, _)| name == group)
                        .map(|(_, user)| *user)
                })
                .ok_or_else(|| format!("there's no group {group}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let capabilities = declaration
        .capabilities
        .iter()
        .map(|name| Capability::named(name).ok_or_else(|| format!("there's no capability {name}")))
        .collect::<Result<Vec<_>, _>>()?;
    // A path the machine hasn't got, such as UEFI's variables on one UEFI
    // didn't start, can't be made writable, and is left out.
    let paths = |paths: &[String]| -> Vec<std::ffi::CString> {
        paths
            .iter()
            .filter(|path| Path::new(path).exists())
            .filter_map(|path| std::ffi::CString::new(path.as_str()).ok())
            .collect()
    };
    // Its own socket folder, always writable to it.
    let own = socket_folder(&declaration.name);
    let namespace: Vec<String> = declaration
        .writable
        .iter()
        .chain(&declaration.unguarded)
        .cloned()
        .chain([own.clone()])
        .collect();
    let sandbox: Vec<String> = declaration
        .writable
        .iter()
        .chain(&declaration.sandbox)
        .cloned()
        .chain(["/dev".to_owned(), own])
        .collect();
    // Each program it reaches: one this image doesn't carry, or whose
    // folder couldn't be made, gets no rule, and is said once, here.
    for name in &declaration.reach {
        if !users.iter().any(|(user, _)| user == name) {
            say!(
                "init: {} reaches {name}, which this image doesn't carry: nothing to reach",
                declaration.name
            );
        } else if !Path::new(&socket_folder(name)).is_dir() {
            say!(
                "init: {} reaches {name}, whose socket folder couldn't be made: it can't connect to it",
                declaration.name
            );
        }
    }
    let reach: Vec<String> = declaration
        .reach
        .iter()
        .map(|name| socket_folder(name))
        .collect();
    // Fail closed: a fence the kernel's Landlock can't hold stops the start,
    // naming it; nothing is dropped.
    if declaration.mounts == Mounts::No {
        let udp = declaration
            .bind
            .iter()
            .any(|port| matches!(port, plugin::Port::Udp(_)));
        let version = syscall::identity::landlock_version();
        let missing = syscall::identity::fences_missing(version, udp);
        if !missing.is_empty() {
            return Err(format!(
                "Landlock on this kernel (ABI {version}) can't hold {}",
                missing.join(", ")
            ));
        }
    }
    Ok(Identity {
        user: declaration.user,
        group: declaration.user,
        groups,
        capabilities,
        writable: (declaration.mounts != Mounts::Shared).then(|| paths(&namespace)),
        sandbox: (declaration.mounts == Mounts::No).then(|| paths(&sandbox)),
        reach: paths(&reach),
        signals: declaration.capabilities.iter().any(|name| name == "KILL"),
        bind: (!declaration.bind.is_empty()).then(|| {
            declaration
                .bind
                .iter()
                .map(|port| match *port {
                    plugin::Port::Tcp(number) => Port::Tcp(number),
                    plugin::Port::Udp(number) => Port::Udp(number),
                })
                .collect()
        }),
        cgroup: Some(cgroup(declaration)?),
    })
}
