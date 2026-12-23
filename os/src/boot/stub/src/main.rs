// SPDX-License-Identifier: MPL-2.0

//! The stub: the UEFI program the firmware starts, `\EFI\NODE\A.EFI` and
//! the rest. It carries the kernel, our own build of Linux as its EFI stub
//! makes it (command line and initramfs inside), and the board's device
//! tree, if it has one, so one signature covers all three and the firmware
//! measures them together into PCR 4. It hands the firmware the tree, in
//! place of any the firmware had, and starts the kernel, whose own EFI
//! stub takes the tree from there.
//!
//! Secure Boot checks the kernel's load too, and the kernel isn't signed
//! on its own: the stub's signature covers it. So for that one load the
//! stub answers the firmware's check itself, for exactly the bytes it
//! carries (`firmware::Firmware::start`), as systemd's stub does.
//!
//! xtask builds it for each image with the kernel and tree it carries
//! (`build.rs`); built alone, it carries neither, and refuses to start.

#![cfg_attr(target_os = "uefi", no_std, no_main)]
#![deny(unsafe_code)]

#[cfg(target_os = "uefi")]
#[allow(unsafe_code)]
mod firmware;

/// Bytes the stub carries, aligned to a page, as an image is.
#[cfg(target_os = "uefi")]
#[repr(C, align(4096))]
struct Aligned<T: ?Sized>(T);

/// The kernel, a UEFI image.
#[cfg(target_os = "uefi")]
static KERNEL: &Aligned<[u8]> = &Aligned(*include_bytes!(concat!(env!("OUT_DIR"), "/kernel")));

/// The board's device tree, or nothing for a board with ACPI.
#[cfg(target_os = "uefi")]
static DEVICETREE: &Aligned<[u8]> =
    &Aligned(*include_bytes!(concat!(env!("OUT_DIR"), "/devicetree")));

/// Hands the firmware the device tree, if there is one, and starts the
/// kernel. Returns, with why, only if that fails, so the firmware goes on
/// to its next boot option.
#[cfg(target_os = "uefi")]
fn boot(firmware: &firmware::Firmware) -> firmware::Status {
    use firmware::Status;

    let (kernel, tree) = (&KERNEL.0, &DEVICETREE.0);
    if kernel.is_empty() {
        firmware.say("stub: this image carries no kernel");
        return Status::LOAD_ERROR;
    }
    if !tree.is_empty() {
        if stub::tree_size(tree) != Some(tree.len()) {
            firmware.say("stub: the device tree this image carries isn't one");
            return Status::LOAD_ERROR;
        }
        // A copy in memory the kernel keeps, as its device tree must be.
        let copy = match firmware.allocate(tree.len()) {
            Ok(copy) => copy,
            Err(status) => {
                firmware.say("stub: no memory for the device tree");
                return status;
            }
        };
        copy.copy_from_slice(tree);
        if let Err(status) = firmware.install_tree(copy) {
            firmware.say("stub: the firmware refused the device tree");
            return status;
        }
    }
    // Which partition it booted from, for the node to find its boot disk.
    match firmware
        .boot_partition()
        .as_ref()
        .and_then(|node| stub::partition(node))
    {
        Some(partition) => {
            let mut place = [0u8; 64];
            let length = partition.place(&mut place);
            if firmware
                .record_boot_partition(&partition.guid_text(), &place[..length])
                .is_err()
            {
                firmware.say("stub: the firmware didn't keep which partition this booted from");
            }
        }
        // Only a GPT partition is one a node's disk can be: booted over the
        // network, or from an MBR stick, the node takes no disk as its own,
        // which is right, so this says what happened, not that it's wrong.
        None => firmware.say(
            "stub: this image wasn't started from a GPT partition (a network boot, or an MBR disk), so the node takes no disk as its own",
        ),
    }
    let status = firmware.start(kernel);
    if status == Status::SECURITY_VIOLATION {
        firmware.say("stub: Secure Boot refused the kernel this image carries");
    } else {
        firmware.say("stub: the kernel didn't start");
    }
    status
}

#[cfg(target_os = "uefi")]
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    // Nothing panics on purpose; the firmware's watchdog restarts the
    // machine, which goes on to its next boot option.
    loop {
        core::hint::spin_loop();
    }
}

#[cfg(not(target_os = "uefi"))]
fn main() {
    eprintln!("the stub runs under UEFI alone: build it for aarch64-unknown-uefi");
    std::process::exit(2);
}
