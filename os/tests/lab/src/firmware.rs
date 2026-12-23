// SPDX-License-Identifier: MPL-2.0

//! The test machine's UEFI firmware: EDK2 built with Secure Boot, since
//! QEMU's own is built without, in the image the tree's
//! `tools/firmware/Dockerfile` builds, its code and blank variable store
//! copied out to `target/secureboot`; and a machine's variables with an
//! organization's keys enrolled. The keys are the person's, made with the
//! built cli; putting them in a virtual machine's firmware is the bench's.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::OnceLock,
};

use crate::Result;

/// The tools' image.
const IMAGE: &str = "node-firmware-tools";

/// Where the firmware's build goes, under `target/`.
const DIR: &str = "secureboot";

/// Builds the tools' image from the tree at `root`, once per run, and
/// copies the firmware's build out of it: its code and its blank variable
/// store. Once per run means the first `root` a run gives is the one
/// built: a second root in the same run gets the first one's firmware.
fn ready(root: &Path) -> Result {
    static READY: OnceLock<std::result::Result<(), String>> = OnceLock::new();
    READY
        .get_or_init(|| {
            exec(
                Command::new("docker")
                    .args(["build", "-q", "-t", IMAGE])
                    .arg(root.join("tools/firmware")),
            )
            .map_err(|err| err.to_string())?;
            fs::create_dir_all(root.join("target").join(DIR)).map_err(|err| err.to_string())?;
            run(
                root,
                &format!("cp /firmware/code.fd /firmware/vars.fd {DIR}/"),
            )
            .map_err(|err| err.to_string())
        })
        .clone()
        .map_err(Into::into)
}

/// The firmware's code, which every machine runs, built from the tree at
/// `root`.
pub fn code(root: &Path) -> Result<PathBuf> {
    ready(root)?;
    Ok(root.join("target").join(DIR).join("code.fd"))
}

/// The firmware's blank variable store: no keys enrolled, so Secure Boot is
/// off until someone enrolls theirs.
pub fn blank(root: &Path) -> Result<PathBuf> {
    ready(root)?;
    Ok(root.join("target").join(DIR).join("vars.fd"))
}

/// Makes `vars`, a machine's firmware variables, from the blank store the
/// tree at `root` builds, with the certificates in the PEM files `pk`,
/// `kek` and `db` (the organization's, as its ceremony keeps them)
/// enrolled and Secure Boot on.
pub fn enroll(root: &Path, vars: &Path, pk: &Path, kek: &Path, db: &Path) -> Result {
    enroll_with_entry(root, vars, pk, kek, db, None)
}

/// As in `enroll`, optionally include a leftover firmware entry from
/// an earlier installation. Leave it out of the initial boot order.
pub fn enroll_with_entry(
    root: &Path,
    vars: &Path,
    pk: &Path,
    kek: &Path,
    db: &Path,
    entry: Option<Vec<u8>>,
) -> Result {
    let der = |path: &Path| -> Result<Vec<u8>> {
        release::der(&fs::read_to_string(path)?)
            .ok_or_else(|| format!("{} isn't a certificate", path.display()).into())
    };
    let enrolled = crate::variables::enroll(
        &fs::read(blank(root)?)?,
        &der(pk)?,
        &der(kek)?,
        &der(db)?,
        entry,
    )?;
    Ok(fs::write(vars, enrolled)?)
}

/// Runs `command` in the tools' image, privileged, with the tree at `root`
/// at `/work`: for tests that need loop devices and the device mapper.
pub fn container(root: &Path, command: &str) -> Result {
    ready(root)?;
    let mount = format!("{}:/work", root.display());
    exec(Command::new("docker").args([
        "run",
        "--rm",
        "--privileged",
        "-v",
        &mount,
        "-w",
        "/work",
        IMAGE,
        "sh",
        "-ec",
        command,
    ]))
}

/// Runs `script` in the tools' image, in the tree's `target/`.
fn run(root: &Path, script: &str) -> Result {
    let mount = format!("{}:/work", root.join("target").display());
    exec(Command::new("docker").args(["run", "--rm", "-v", &mount, IMAGE, "sh", "-ec", script]))
}

/// Runs `command`, failing, naming the program, if it does.
fn exec(command: &mut Command) -> Result {
    let program = command.get_program().to_string_lossy().into_owned();
    let status = command
        .status()
        .map_err(|err| format!("{program}: {err}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{program} exited with {status}").into())
    }
}
