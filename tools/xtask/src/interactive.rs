// SPDX-License-Identifier: MPL-2.0

//! Run the local development machine and send it an
//! upgrade.

use crate::image::{Image, board, initramfs};
use crate::kernel::{kernel, signed, variables};
use crate::scenarios::test_disk;
use crate::{Result, bench, credentials, secureboot, work};
use lab::{machine, monitor};
use std::io::Write as _;
use std::net::TcpListener;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;
use std::{fs, thread};

/// Boots without the test programs and keeps the machine running, its
/// console on this terminal, with apid forwarded to `127.0.0.1:50000` for
/// clients such as `cli`. Ctrl-A X stops QEMU; Ctrl-C goes to the machine.
pub(super) fn boot() -> Result {
    let initramfs = initramfs(Image::Boot)?;
    kernel(Image::Boot, &initramfs)?;
    let efi = signed(Image::Boot)?;
    // The disk stays between boots, as a machine's would, so config saved on
    // it comes back; only the boot partition gets the new kernel. A disk laid
    // out by an older xtask is made again, saved config and all, since its
    // partitions are not where this one writes.
    let disk = work().join("boot-disk.img");
    // Before the disks were named for what they are, this one was
    // initramfs-boot.img, beside its firmware variables.
    let old = initramfs.with_extension("img");
    if old.exists() && !disk.exists() {
        fs::rename(&old, &disk)?;
        let _ = fs::rename(old.with_extension("vars"), disk.with_extension("vars"));
        println!("xtask: renamed {} to {}", old.display(), disk.display());
    }
    if layout::is_current(&disk, &board(Image::Boot.board())?.1.layout) {
        layout::write_boot(&disk, &efi)?;
    } else {
        if disk.exists() {
            println!(
                "xtask: {} is laid out the old way; making it again, without its saved config",
                disk.display()
            );
        }
        test_disk(&disk, Image::Boot)?;
    }
    credentials::admin()?;
    println!(
        concat!(
            "xtask: the admin's credentials are in {}, for ",
            env!("CLI")
        ),
        credentials::admin_path().display()
    );
    println!(
        "xtask: apid will be at 127.0.0.1:{}; Ctrl-A X stops the machine",
        store::API_PORT
    );
    interactive(&mut qemu(&disk, store::API_PORT)?)
}

/// Boots `disk`, as `cli node install` wrote it, as it is: its machine
/// is the developer's QEMU (`machine`), with apid at 127.0.0.1:50000, its
/// firmware's flash enrolled with the ceremony's keys.
pub(super) fn boot_installed(disk: &Path) -> Result {
    // A disk cli node install made comes with its keys as `.auth` files, for
    // real firmware in setup mode; this machine's flash has them enrolled
    // already, as if loaded so. A disk without its flash yet is a new
    // machine: a blank TPM and data disk too.
    if !disk.with_extension("vars").exists() {
        let _ = fs::remove_dir_all(disk.with_extension("tpm"));
        let _ = fs::remove_file(disk.with_extension("nvme"));
    }
    variables(disk)?;
    println!(
        "xtask: apid will be at 127.0.0.1:{}; Ctrl-A X stops the machine",
        store::API_PORT
    );
    Ok(machine::interactive(&machine::qemu(
        disk,
        &secureboot::code()?,
        store::API_PORT,
    )?)?)
}

/// Boots `boot`'s image on a new disk of its own, `target/try-disk.img`,
/// with apid on a free port, to try a change without touching `boot`'s
/// disk or its port.
pub(super) fn try_image() -> Result {
    kernel(Image::Boot, &initramfs(Image::Boot)?)?;
    let disk = test_disk(&work().join("try-disk.img"), Image::Boot)?;
    let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
    println!(
        "xtask: apid will be at 127.0.0.1:{port}, for the credentials in {}; Ctrl-A X stops the machine",
        credentials::admin_path().display()
    );
    interactive(&mut qemu(&disk, port)?)
}

/// Upgrades the machine `boot` runs, through apid on 127.0.0.1:50000, to
/// `file`, a stamped release, or without one, to `boot`'s release built
/// from the code as it is now, through cli's upgrade, as `cli
/// upgrade` does. The machine installs it to its idle slot and reboots into
/// it once; it commits it when its programs have all run for 10 s and the
/// extensions it pins are mounted.
pub(super) fn upgrade(file: Option<PathBuf>) -> Result {
    let file = match file {
        Some(file) => file,
        None => {
            kernel(Image::Boot, &initramfs(Image::Boot)?)?;
            Image::Boot.release(true)
        }
    };
    bench::upgrade(store::API_PORT, &file.canonicalize()?)
}

/// QEMU, ready to boot from `disk` through UEFI firmware, as a machine
/// does, with a network card and apid's port forwarded to `host_port` on
/// the host's loopback. Its monitor's socket sits beside the disk.
pub(super) fn qemu(disk: &Path, host_port: u16) -> Result<Command> {
    variables(disk)?;
    Ok(machine::qemu(disk, &secureboot::code()?, host_port)?)
}

/// Runs `qemu` on this terminal for a person, cli's way.
fn interactive(qemu: &mut Command) -> Result {
    Ok(machine::interactive(qemu)?)
}

/// Sends `commands` to the monitor of the machine booting from `disk`, one
/// line each.
pub(super) fn tell_monitor(disk: &Path, commands: &[&str]) -> Result {
    let mut monitor = UnixStream::connect(monitor(disk))?;
    for command in commands {
        writeln!(monitor, "{command}")?;
    }
    // Give QEMU the commands before the connection closes.
    thread::sleep(Duration::from_millis(50));
    Ok(())
}
