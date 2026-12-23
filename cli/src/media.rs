// SPDX-License-Identifier: MPL-2.0

//! `cli media write <release> [disk]`: an install stick, a USB disk a
//! node boots in install mode from, made from an organization's stamped
//! release.
//!
//! The stick is one FAT32 partition on an MBR (with a GUID map, macOS adds
//! an empty EFI partition first, which some firmware boots a removable disk
//! from instead), holding the signed image as `EFI/BOOT/BOOTAA64.EFI`, the
//! path firmware boots a removable disk from; `keys/`, the ceremony's
//! Secure Boot keys, public halves only, to enroll before installing; and `README.txt`,
//! what to do in the board's firmware setup (its board file's `setup=`
//! lines), which is also printed. The image is read back and checked
//! before the stick is ejected.
//!
//! It erases the whole disk, so it refuses anything but a whole external
//! disk that isn't the computer's own, isn't the disk it booted from and
//! holds no APFS, shows what it found, and asks for the disk's name typed
//! before it writes anything. On macOS, through `diskutil`, which needs no
//! administrator for an external disk.

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::Command,
    thread,
    time::Duration,
};

use host::{ceremony::Ceremony, install::Stick};

/// The stick's volume name.
const VOLUME: &str = "INSTALL";

/// Writes an install stick of the stamped release at `release`, from
/// `ceremony`, to `disk` (such as `disk4`), or to one picked from the
/// external disks listed when none is given.
pub fn write(ceremony: &Ceremony, release: &Path, disk: Option<&str>) -> Result<(), String> {
    if !cfg!(target_os = "macos") {
        return Err(
            "media write uses macOS's diskutil so far; on Linux, write the stick by hand for now"
                .to_owned(),
        );
    }
    let stick = host::install::stick(ceremony, release)?;
    let disk = match disk {
        Some(disk) => disk.trim_start_matches("/dev/").to_owned(),
        None => pick()?,
    };
    let info = checked(&disk)?;
    println!("About to ERASE this disk, everything on it:");
    println!(
        "  {disk}  {}  {}",
        field(&info, "Device / Media Name"),
        field(&info, "Disk Size")
    );
    print!(
        "Type {disk} to erase it and write the install stick for {}: ",
        stick.release
    );
    let _ = io::stdout().flush();
    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|err| err.to_string())?;
    if answer.trim() != disk {
        return Err("not erased: nothing was written".to_owned());
    }

    run(
        "diskutil",
        &["eraseDisk", "FAT32", VOLUME, "MBRFormat", &disk],
    )?;
    let volume = mounted(&disk)?;
    put(&volume, &stick)?;
    // Read back what firmware boots, before the stick goes.
    let written = fs::read(volume.join("EFI/BOOT/BOOTAA64.EFI"))
        .map_err(|err| format!("reading the image back: {err}"))?;
    if platform::attest::sha256(&written) != platform::attest::sha256(&stick.image) {
        return Err("the image read back from the stick isn't the one written".to_owned());
    }
    run("sync", &[])?;
    eject(&disk)?;
    println!(
        "The stick holds {}'s image, read back and checked, and is ejected.",
        stick.release
    );
    println!("\n{}", guide(&stick));
    Ok(())
}

/// The external disks, listed, and the one the person names.
fn pick() -> Result<String, String> {
    let listed = output("diskutil", &["list", "external", "physical"])?;
    println!("{listed}");
    print!("Which disk is the stick? Its name, such as disk4, or Enter to stop: ");
    let _ = io::stdout().flush();
    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|err| err.to_string())?;
    match answer.trim() {
        "" => Err("no disk named: nothing was written".to_owned()),
        disk => Ok(disk.trim_start_matches("/dev/").to_owned()),
    }
}

/// What `diskutil` says of `disk`, once it's found to be one a stick may
/// be made on: a whole, external disk, not the one this computer booted
/// from, holding no APFS.
fn checked(disk: &str) -> Result<String, String> {
    if !whole(disk) {
        return Err(format!(
            "{disk}: give a whole disk, such as disk4, not a volume (disk4s1)"
        ));
    }
    let info = output("diskutil", &["info", disk])?;
    let refuse = |why: &str| Err(format!("{disk}: {why}; refusing to erase it"));
    if field(&info, "Whole") != "Yes" {
        return refuse("not a whole disk");
    }
    // Some macOS versions give no Internal line for a USB disk: its
    // location says.
    if field(&info, "Internal") == "Yes" || field(&info, "Device Location") == "Internal" {
        return refuse("an internal disk");
    }
    if field(&info, "Device Location") != "External"
        && field(&info, "Removable Media") != "Removable"
    {
        return refuse("neither external nor removable");
    }
    let root = output("diskutil", &["info", "/"])?;
    if field(&root, "Part of Whole") == disk {
        return refuse("the disk this computer booted from");
    }
    // A Mac's own disk, or a backup, is APFS; a stick never is.
    if output("diskutil", &["list", disk])?.contains("APFS") {
        return refuse("it holds APFS");
    }
    Ok(info)
}

/// Whether `disk` names a whole disk, `disk` and a number.
fn whole(disk: &str) -> bool {
    disk.strip_prefix("disk")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// A field's value in what `diskutil info` printed.
fn field<'a>(info: &'a str, name: &str) -> &'a str {
    info.lines()
        .find_map(|line| {
            line.trim()
                .strip_prefix(name)?
                .trim_start()
                .strip_prefix(':')
        })
        .map(str::trim)
        .unwrap_or_default()
}

/// Where the stick's one partition is mounted.
fn mounted(disk: &str) -> Result<PathBuf, String> {
    let info = output("diskutil", &["info", &format!("{disk}s1")])?;
    match field(&info, "Mount Point") {
        "" => Err(format!("{disk}s1 isn't mounted after erasing it")),
        point => Ok(PathBuf::from(point)),
    }
}

/// The stick's files, under `volume`.
fn put(volume: &Path, stick: &Stick) -> Result<(), String> {
    let write = |path: &str, bytes: &[u8]| {
        let path = volume.join(path);
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
        }
        fs::write(&path, bytes).map_err(|err| format!("{}: {err}", path.display()))
    };
    write("EFI/BOOT/BOOTAA64.EFI", &stick.image)?;
    for (name, bytes) in &stick.keys {
        write(&format!("keys/{name}"), bytes)?;
    }
    write("keys/fingerprints", stick.fingerprints.as_bytes())?;
    write("README.txt", readme(stick).as_bytes())
}

/// What to do with the stick: the board's firmware steps, then the keys.
fn guide(stick: &Stick) -> String {
    let mut text = String::from("To boot it:\n");
    if stick.setup.is_empty() {
        text.push_str(
            "  Plug it in and boot from it: its firmware starts EFI/BOOT/BOOTAA64.EFI from a removable disk.\n",
        );
    }
    for (n, step) in stick.setup.iter().enumerate() {
        text.push_str(&format!("  {}. {step}\n", n + 1));
    }
    text
}

/// The stick's README: what it holds, the board's steps, and the keys.
fn readme(stick: &Stick) -> String {
    format!(
        "An install stick for {}\n\n\
         EFI/BOOT/BOOTAA64.EFI is the release's signed image, which firmware starts from a removable\n\
         disk. The node boots from it in install mode, and writes no disk until it's installed from\n\
         a computer, with the command and code its screen shows.\n\n\
         {}\n\
         keys/ holds the organization's Secure Boot keys, public halves only: each as a signed UEFI\n\
         variable (.auth) and a certificate (.crt), and keys/fingerprints, each certificate's SHA-256,\n\
         to compare with what the firmware shows when you enroll them. Enroll them before you\n\
         install: boot the stick once with Secure Boot off to check the machine, enroll db, KEK and\n\
         PK in that order, turn Secure Boot on, and boot the stick again to install. A node seals\n\
         its disk keys to Secure Boot's state on its first boot, so turning it on after installing\n\
         means installing again. Then only images the organization signed boot.\n",
        stick.release,
        guide(stick)
    )
}

/// Ejects `disk`; the volume may be held a moment by the system, so it
/// tries again.
fn eject(disk: &str) -> Result<(), String> {
    for _ in 0..5 {
        if run("diskutil", &["eject", disk]).is_ok() {
            return Ok(());
        }
        thread::sleep(Duration::from_secs(2));
    }
    Err(format!("eject it in Finder, or: diskutil eject {disk}"))
}

/// Runs `program` with `args`, quietly; why not, if it fails.
fn run(program: &str, args: &[&str]) -> Result<(), String> {
    output(program, args).map(drop)
}

/// What `program` with `args` printed; why not, if it fails.
fn output(program: &str, args: &[&str]) -> Result<String, String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|err| format!("{program}: {err}"))?;
    if !output.status.success() {
        return Err(format!(
            "{program} {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_disk_is_named() {
        assert!(whole("disk4"));
        assert!(!whole("disk4s1"));
        assert!(!whole("disk"));
        assert!(!whole("sda"));
    }

    #[test]
    fn diskutil_fields_read_by_name() {
        let info = "   Device Identifier:         disk4\n   Device / Media Name:       USB DISK 3.0\n   Whole:                     Yes\n   Device Location:           External\n";
        assert_eq!(field(info, "Device / Media Name"), "USB DISK 3.0");
        assert_eq!(field(info, "Whole"), "Yes");
        assert_eq!(field(info, "Internal"), "");
    }

    #[test]
    fn the_guide_is_the_boards_steps() {
        let stick = Stick {
            release: "spark".to_owned(),
            image: Vec::new(),
            setup: vec![
                "Press Del.".to_owned(),
                "Boot Override: the stick.".to_owned(),
            ],
            keys: Vec::new(),
            fingerprints: String::new(),
        };
        assert_eq!(
            guide(&stick),
            "To boot it:\n  1. Press Del.\n  2. Boot Override: the stick.\n"
        );
        assert!(readme(&stick).starts_with("An install stick for spark\n"));
    }

    #[test]
    fn the_stick_holds_the_image_its_keys_and_its_guide() {
        let volume = std::env::temp_dir().join(format!("media-{}", std::process::id()));
        let stick = Stick {
            release: "boot".to_owned(),
            image: b"MZ image".to_vec(),
            setup: Vec::new(),
            keys: vec![("db.auth".to_owned(), b"auth".to_vec())],
            fingerprints: "db sha256".to_owned(),
        };
        put(&volume, &stick).unwrap();
        let read = |path: &str| fs::read(volume.join(path)).unwrap();
        assert_eq!(read("EFI/BOOT/BOOTAA64.EFI"), b"MZ image");
        assert_eq!(read("keys/db.auth"), b"auth");
        assert_eq!(read("keys/fingerprints"), b"db sha256");
        assert!(
            String::from_utf8(read("README.txt"))
                .unwrap()
                .contains("Plug it in")
        );
        fs::remove_dir_all(&volume).unwrap();
    }
}
