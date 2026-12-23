// SPDX-License-Identifier: MPL-2.0

//! Boards: what one kind of machine needs of an image and of its disk,
//! written as data, so a new board is a new file, not new code.
//!
//! Each board is a file in `src/machine/boards/`, named for it (`src/machine/boards/qemu`,
//! `src/machine/boards/jetson`). xtask builds a board's image from it, and copies it
//! into the image's initramfs as `/etc/board`, where the image's signature
//! and the firmware's measurement cover it like every other byte. `ouro
//! node install` reads it back out of the image it installs, so the disk
//! is laid out for the board the image was built for, and the node can
//! read it at `/etc/board`.
//!
//! A board file is one YAML document; a comment says why. A key that can
//! be given more than once takes a list, and `partition` a map from each
//! label to its size.
//!
//! ```text
//! cmdline: console=ttyAMA0
//! devicetree: <a path in NVIDIA's t23x tree>
//! modules: nvgpu
//! firmware:
//!   - path: rtl_nic/rtl8168h-2.fw
//!     sha256: <hex>
//!     license: LICENSE.r8169
//!     license-sha256: <hex>
//! extension:
//!   - cuda
//! partition:
//!   boot: 256MiB
//!   extensions-a: 128MiB
//!   extensions-b: 128MiB
//! tee: ree
//! ```
//!
//! - `cmdline`: what the board adds to the kernel command line every image
//!   has, such as its console.
//! - `devicetree`: the device tree its images are built with, for a board
//!   without ACPI. The image's UEFI stub (`src/boot/stub`) carries it, under
//!   the image's signature, and hands it to the kernel in place of the
//!   firmware's. A `dtb=` on the command line, which has the kernel's own
//!   EFI stub load a tree from the disk, unsigned, is refused: that stub
//!   ignores it under Secure Boot anyway.
//! - `modules`: out-of-tree modules its images carry: `nvgpu`, NVIDIA's
//!   Jetson GPU driver and what it stands on.
//! - `firmware`: a firmware file its drivers load, one a line, from
//!   linux-firmware at the tag xtask pins: its path there and SHA-256, then
//!   the license file that covers it and that file's SHA-256. xtask fetches
//!   both, checks them, and packs them into the image's initramfs under
//!   `/lib/firmware`, the file at its path and the license beside it, where
//!   the kernel's firmware loader finds the file.
//! - `extension`: an extension its images carry and pin, one a line.
//! - `partition`: how large each partition whose size differs between
//!   boards is, by its label, in MiB or GiB: `boot`, the two extensions
//!   halves, which are the same size, and `state`, 256 MiB unless given
//!   (at least 128 MiB), which an install can make larger or smaller. Every
//!   other partition is the same on every board (the `layout` library).
//! - `tee`: where OP-TEE, on a board whose TPM runs in it, keeps its
//!   files, named as OP-TEE's build names them (`CFG_REE_FS`,
//!   `CFG_RPMB_FS`): `ree`, through Linux, on a raw `tee` partition of
//!   4 MiB that install makes, not under LUKS, since OP-TEE encrypts its
//!   own files; or `rpmb`, in the eMMC's replay-protected area, with no
//!   partition. A board without OP-TEE has no `tee` line.

use crate::Layout;

/// A board, as its file says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Board {
    /// What it adds to the kernel command line.
    pub cmdline: String,
    /// The device tree its images are built with, if it has one.
    pub devicetree: Option<String>,
    /// The out-of-tree modules its images carry, if any.
    pub modules: Option<String>,
    /// Kernel options its kernel sets over `src/machine/kernel/config`'s, each
    /// `CONFIG_<NAME>=<y, n, m or a value>` (its `kconfig` list), such as one
    /// its hardware can't take.
    pub kconfig: Vec<String>,
    /// The firmware files its images carry.
    pub firmware: Vec<Firmware>,
    /// The extensions its images carry.
    pub extensions: Vec<String>,
    /// Where OP-TEE keeps its files, if the board runs it.
    pub tee: Option<Tee>,
    /// Its disk's partitions.
    pub layout: Layout,
    /// What a person does in its firmware's setup to boot an install
    /// stick, a step an item, in order (its `setup` list), which `ouro
    /// media write` shows and puts on the stick.
    pub setup: Vec<String>,
}

/// A firmware file from linux-firmware, and the license that covers it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Firmware {
    /// Its path in linux-firmware, and under `/lib/firmware`.
    pub path: String,
    /// Its SHA-256, lowercase hex.
    pub sha256: String,
    /// The license file's path in linux-firmware; it goes beside the file.
    pub license: String,
    /// The license file's SHA-256.
    pub license_sha256: String,
}

impl Firmware {
    /// Where the license goes: beside the file, in its directory.
    pub fn license_path(&self) -> String {
        let name = self.license.rsplit('/').next().unwrap_or(&self.license);
        match self.path.rsplit_once('/') {
            Some((dir, _)) => format!("{dir}/{name}"),
            None => name.to_owned(),
        }
    }

    fn parse(value: &str) -> Option<Firmware> {
        let [path, sha256, license, license_sha256] =
            value.split_whitespace().collect::<Vec<_>>()[..]
        else {
            return None;
        };
        let hash = |text: &str| {
            text.strip_prefix("sha256:")
                .filter(|hex| {
                    hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
                })
                .map(str::to_owned)
        };
        // A path in linux-firmware, and so under /lib/firmware: plain
        // names, never out of it.
        let plain = |text: &str| {
            text.split('/')
                .all(|part| !part.is_empty() && part != "." && part != "..")
        };
        (plain(path) && plain(license)).then_some(())?;
        Some(Firmware {
            path: path.to_owned(),
            sha256: hash(sha256)?,
            license: license.to_owned(),
            license_sha256: hash(license_sha256)?,
        })
    }
}

/// Where OP-TEE keeps its files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tee {
    /// Through Linux, on the disk's `tee` partition (`CFG_REE_FS`).
    Ree,
    /// In the eMMC's replay-protected memory block (`CFG_RPMB_FS`).
    Rpmb,
}

/// Where an image holds its board's file, in its initramfs.
pub const FILE: &str = "etc/board";

impl Board {
    /// Reads a board file.
    pub fn parse(text: &str) -> Result<Board, String> {
        let (mut cmdline, mut devicetree, mut modules) = (None, None, None);
        let mut tee = None;
        let mut extensions = Vec::new();
        let mut setup = Vec::new();
        let mut kconfig: Vec<String> = Vec::new();
        let mut firmware: Vec<Firmware> = Vec::new();
        let (mut boot, mut a, mut b, mut state) = (None, None, None, None);
        let once = |slot: &mut Option<String>, key: &str, value: &str| {
            if slot.replace(value.to_owned()).is_some() {
                return Err(format!("{key} is given twice"));
            }
            Ok(())
        };
        for (key, value) in entries(text)? {
            let (key, value) = (key.as_str(), value.as_str());
            match key {
                "cmdline"
                    if value
                        .split_whitespace()
                        .any(|word| word.starts_with("dtb=")) =>
                {
                    return Err(
                        "cmdline has dtb=: a device tree goes in the image, by devicetree"
                            .to_owned(),
                    );
                }
                "cmdline" => once(&mut cmdline, key, value)?,
                "devicetree" => once(&mut devicetree, key, value)?,
                "modules" => once(&mut modules, key, value)?,
                "tee" => {
                    let value = match value {
                        "ree" => Tee::Ree,
                        "rpmb" => Tee::Rpmb,
                        _ => return Err(format!("tee: {value} isn't ree or rpmb")),
                    };
                    if tee.replace(value).is_some() {
                        return Err("tee= is given twice".to_owned());
                    }
                }
                "firmware" => {
                    let file = Firmware::parse(value).ok_or_else(|| {
                        format!("the firmware file {value} isn't a path, its SHA-256, a license and its SHA-256")
                    })?;
                    if firmware.iter().any(|known| known.path == file.path) {
                        return Err(format!("the firmware {} is given twice", file.path));
                    }
                    firmware.push(file);
                }
                "setup" => setup.push(value.trim().to_owned()),
                "kconfig" => {
                    let Some((name, setting)) = value.split_once('=') else {
                        return Err(format!(
                            "the kernel option {value} isn't CONFIG_<NAME>=<setting>"
                        ));
                    };
                    let named = name.strip_prefix("CONFIG_").is_some_and(|rest| {
                        !rest.is_empty()
                            && rest
                                .chars()
                                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
                    });
                    if !named || setting.is_empty() || setting.chars().any(char::is_whitespace) {
                        return Err(format!(
                            "the kernel option {value} isn't CONFIG_<NAME>=<setting>"
                        ));
                    }
                    if kconfig
                        .iter()
                        .any(|known| known.split_once('=').map(|k| k.0) == Some(name))
                    {
                        return Err(format!("the kernel option {name} is given twice"));
                    }
                    kconfig.push(value.to_owned());
                }
                "extension" => {
                    if extensions.iter().any(|name| name == value) {
                        return Err(format!("the extension {value} is given twice"));
                    }
                    extensions.push(value.to_owned());
                }
                "partition" => {
                    let Some((label, size)) = value.split_once(' ') else {
                        return Err(format!("the partition {value} isn't a label and a size"));
                    };
                    let size = self::size(size.trim())?;
                    let slot = match label {
                        "boot" => &mut boot,
                        "extensions-a" => &mut a,
                        "extensions-b" => &mut b,
                        "state" => &mut state,
                        _ => {
                            return Err(format!(
                                concat!(
                                    "this ",
                                    env!("CLI"),
                                    " knows no partition {label} a board can size"
                                ),
                                label = label
                            ));
                        }
                    };
                    if slot.replace(size).is_some() {
                        return Err(format!("the partition {label} is given twice"));
                    }
                }
                _ => return Err(format!("{key} isn't a key a board file has")),
            }
        }
        let missing = |label: &str| format!("there's no partition {label}");
        let (boot, a, b) = (
            boot.ok_or_else(|| missing("boot"))?,
            a.ok_or_else(|| missing("extensions-a"))?,
            b.ok_or_else(|| missing("extensions-b"))?,
        );
        if a != b {
            return Err("extensions-a and extensions-b aren't the same size".to_owned());
        }
        let state = state.unwrap_or(crate::STATE);
        if state < crate::STATE_LEAST {
            return Err(format!(
                "the partition state is {} MiB; it needs at least {} MiB",
                state >> 20,
                crate::STATE_LEAST >> 20
            ));
        }
        Ok(Board {
            cmdline: cmdline.ok_or("there's no cmdline")?,
            devicetree,
            modules,
            kconfig,
            firmware,
            extensions,
            tee,
            layout: Layout {
                boot,
                extensions: a,
                tee: tee == Some(Tee::Ree),
                state,
            },
            setup,
        })
    }
}

/// A board file's keys and values, a list's items each its own, in order:
/// a partition's as `<label> <size>`, a firmware file's as `<path>
/// sha256:<hex> <license> sha256:<hex>`.
fn entries(text: &str) -> Result<Vec<(String, String)>, String> {
    use config::yaml::Value;
    let not = |why: String| format!("it is not YAML: {why}");
    let mut documents = config::yaml::parse(text).map_err(not)?;
    let fields = match documents.pop() {
        Some((_, Value::Map(fields))) if documents.is_empty() => fields,
        _ => return Err(not("a board file is one map".to_owned())),
    };
    let mut entries = Vec::new();
    for (key, value) in fields {
        match (key.as_str(), value) {
            (_, Value::Scalar(text)) => entries.push((key, text)),
            ("partition", Value::Map(sizes)) => {
                for (label, size) in sizes {
                    let Value::Scalar(size) = size else {
                        return Err(format!("the partition {label}'s size isn't a size"));
                    };
                    entries.push((key.clone(), format!("{label} {size}")));
                }
            }
            ("firmware", Value::List(files)) => {
                for file in files {
                    let field = |name: &str| file.get(name).and_then(Value::as_str);
                    let (Some(path), Some(sha256), Some(license), Some(license_sha256)) = (
                        field("path"),
                        field("sha256"),
                        field("license"),
                        field("license-sha256"),
                    ) else {
                        return Err(
                            "a firmware file has a path, sha256, license and license-sha256"
                                .to_owned(),
                        );
                    };
                    entries.push((
                        key.clone(),
                        format!("{path} sha256:{sha256} {license} sha256:{license_sha256}"),
                    ));
                }
            }
            (_, Value::List(items)) => {
                for item in items {
                    let Value::Scalar(item) = item else {
                        return Err(format!("{key} lists something that isn't text"));
                    };
                    entries.push((key.clone(), item));
                }
            }
            (_, Value::Map(_)) => return Err(format!("{key} isn't text or a list")),
        }
    }
    Ok(entries)
}

/// A size such as `512MiB` or `8GiB`, in bytes: a whole number of MiB.
pub fn size(text: &str) -> Result<u64, String> {
    let (number, unit) = if let Some(number) = text.strip_suffix("GiB") {
        (number, 30)
    } else if let Some(number) = text.strip_suffix("MiB") {
        (number, 20)
    } else {
        return Err(format!(
            "{text:?} isn't a size in MiB or GiB, such as 512MiB"
        ));
    };
    number
        .parse::<u64>()
        .ok()
        .filter(|&number| number > 0)
        .and_then(|number| number.checked_mul(1 << unit))
        .ok_or_else(|| format!("{text:?} isn't a size in MiB or GiB, such as 512MiB"))
}

#[cfg(test)]
mod tests {
    use super::{Board, Firmware, Tee, size};
    use crate::Layout;

    const JETSON: &str = "\
# Why each line is there.
cmdline: console=ttyTCU0 maxcpus=6
devicetree: nv-platform/tegra234-p3768-0000+p3767-0005-nv-super.dts
modules: nvgpu
firmware:
  - path: rtl_nic/rtl8168h-2.fw
    sha256: 0b4beab008e308f28296c13188ee23edfeff7d865e398a7ade170495c8cec7e6
    license: LICENSE.r8169
    license-sha256: f9689ba2640d61e7b4527ad84cbfa6a9f0ec11484e2c9f6b5500197e22c27ecd
extension:
  - cuda
partition:
  boot: 512MiB
  extensions-a: 512MiB
  extensions-b: 512MiB
tee: ree
kconfig:
  - CONFIG_IMA_INIT_LATE_SYNC=n
";

    /// The Jetson's firmware file, as its list holds it.
    const FIRMWARE: &str = "  - path: rtl_nic/rtl8168h-2.fw
    sha256: 0b4beab008e308f28296c13188ee23edfeff7d865e398a7ade170495c8cec7e6
    license: LICENSE.r8169
    license-sha256: f9689ba2640d61e7b4527ad84cbfa6a9f0ec11484e2c9f6b5500197e22c27ecd
";

    /// A firmware file, as a list holds it.
    fn firmware(path: &str, sha256: &str, license: &str, license_sha256: &str) -> String {
        format!(
            "  - path: {path}\n    sha256: {sha256}\n    license: {license}\n    license-sha256: {license_sha256}\n"
        )
    }

    /// QEMU's, with `extra` partitions.
    fn qemu_board(extra: &str) -> String {
        format!(
            "cmdline: console=ttyAMA0\npartition:\n  boot: 256MiB\n  extensions-a: 128MiB\n  extensions-b: 128MiB\n{extra}"
        )
    }

    /// A SHA-256 of the right shape.
    const ZERO: &str = "0000000000000000000000000000000000000000000000000000000000000000";

    #[test]
    fn a_board_file_reads_as_its_board() {
        let board = Board::parse(JETSON).unwrap();
        assert_eq!(
            board,
            Board {
                cmdline: "console=ttyTCU0 maxcpus=6".to_owned(),
                devicetree: Some(
                    "nv-platform/tegra234-p3768-0000+p3767-0005-nv-super.dts".to_owned()
                ),
                modules: Some("nvgpu".to_owned()),
                kconfig: vec!["CONFIG_IMA_INIT_LATE_SYNC=n".to_owned()],
                firmware: vec![Firmware {
                    path: "rtl_nic/rtl8168h-2.fw".to_owned(),
                    sha256: "0b4beab008e308f28296c13188ee23edfeff7d865e398a7ade170495c8cec7e6"
                        .to_owned(),
                    license: "LICENSE.r8169".to_owned(),
                    license_sha256:
                        "f9689ba2640d61e7b4527ad84cbfa6a9f0ec11484e2c9f6b5500197e22c27ecd"
                            .to_owned(),
                }],
                extensions: vec!["cuda".to_owned()],
                tee: Some(Tee::Ree),
                layout: Layout {
                    boot: 512 << 20,
                    extensions: 512 << 20,
                    tee: true,
                    state: crate::STATE,
                },
                setup: Vec::new(),
            }
        );

        let qemu = Board::parse(&qemu_board("")).unwrap();
        assert_eq!(qemu.layout.state, crate::STATE);
        let roomy = Board::parse(&qemu_board("  state: 1GiB\n")).unwrap();
        assert_eq!(roomy.layout.state, 1 << 30);
        assert!(Board::parse(&qemu_board("  state: 64MiB\n")).is_err());
        assert_eq!(
            (qemu.devicetree.as_deref(), qemu.modules.as_deref()),
            (None, None)
        );
        assert!(qemu.extensions.is_empty());
        assert!(qemu.firmware.is_empty());
        // The license goes beside the file it covers.
        let jetson = Board::parse(JETSON).unwrap();
        assert_eq!(jetson.firmware[0].license_path(), "rtl_nic/LICENSE.r8169");
        assert_eq!((qemu.tee, qemu.layout.tee), (None, false));

        // In the eMMC's RPMB, OP-TEE needs no partition.
        let rpmb = Board::parse(&JETSON.replace("tee: ree", "tee: rpmb")).unwrap();
        assert_eq!((rpmb.tee, rpmb.layout.tee), (Some(Tee::Rpmb), false));
    }

    #[test]
    fn a_board_file_that_isnt_whole_or_says_too_much_is_refused() {
        let without = |line: &str| JETSON.replace(line, "");
        let instead = |file: String| JETSON.replace(FIRMWARE, &file);
        for text in [
            without("cmdline: console=ttyTCU0 maxcpus=6\n"),
            without("  boot: 512MiB\n"),
            without("  extensions-b: 512MiB\n"),
            JETSON.replace("extensions-b: 512MiB", "extensions-b: 256MiB"),
            JETSON.replace("boot: 512MiB", "boot: 512MB"),
            JETSON.replace("boot: 512MiB", "boot: 0MiB"),
            JETSON.replace("boot: 512MiB", "tee: 4MiB"),
            format!("{JETSON}modules: nvgpu\n"),
            // A firmware file given twice, or not as path, hash, license
            // and hash, or reaching out of /lib/firmware.
            JETSON.replace(FIRMWARE, &format!("{FIRMWARE}{FIRMWARE}")),
            instead("  - path: rtl_nic/a.fw\n".to_owned()),
            instead(firmware("rtl_nic/a.fw", "00", "LICENSE.r8169", "00")),
            instead(firmware("../a.fw", ZERO, "LICENSE", ZERO)),
            instead(firmware("/etc/a.fw", ZERO, "LICENSE", ZERO)),
            instead(firmware("a.fw", ZERO, "../LICENSE", ZERO)),
            instead(firmware(
                "a.fw",
                &ZERO.to_uppercase().replace('0', "A"),
                "LICENSE",
                ZERO,
            )),
            JETSON.replace("  - cuda\n", "  - cuda\n  - cuda\n"),
            JETSON.replace("  boot: 512MiB\n", "  boot: 512MiB\n  boot: 512MiB\n"),
            format!("{JETSON}console: ttyTCU0\n"),
            format!("{JETSON}tee: rpmb\n"),
            JETSON.replace("tee: ree", "tee: disk"),
            format!("{JETSON}cmdline\n"),
            JETSON.replace("maxcpus=6", "dtb=EFI/NODE/MACHINE.DTB maxcpus=6"),
            // The old form, which no board file has now.
            "cmdline=console=ttyAMA0\npartition=boot 256MiB\n".to_owned(),
            // A kernel option given twice, or not as CONFIG_<NAME>=<setting>.
            format!("{JETSON}  - CONFIG_IMA_INIT_LATE_SYNC=y\n"),
            format!("{JETSON}  - IMA_INIT_LATE_SYNC=n\n"),
            format!("{JETSON}  - CONFIG_IMA\n"),
            format!("{JETSON}  - CONFIG_IMA=\n"),
            format!("{JETSON}  - CONFIG_ima=y\n"),
            format!("{JETSON}  - CONFIG_IMA=y n\n"),
        ] {
            assert!(Board::parse(&text).is_err(), "{text}");
        }
    }

    /// Every machine's board file reads as a board.
    #[test]
    fn every_board_file_reads() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../..");
        let mut read = 0;
        for folder in ["src/machine/boards"] {
            for entry in std::fs::read_dir(root.join(folder)).unwrap().flatten() {
                let text = std::fs::read_to_string(entry.path()).unwrap();
                Board::parse(&text)
                    .unwrap_or_else(|why| panic!("{}: {why}", entry.path().display()));
                read += 1;
            }
        }
        assert!(read >= 3, "{read}");
    }

    #[test]
    fn sizes_are_whole_mib_or_gib() {
        assert_eq!(size("512MiB"), Ok(512 << 20));
        assert_eq!(size("8GiB"), Ok(8 << 30));
        for text in ["8G", "1.5GiB", "-1MiB", "MiB", "0GiB", ""] {
            assert!(size(text).is_err(), "{text}");
        }
    }
}
