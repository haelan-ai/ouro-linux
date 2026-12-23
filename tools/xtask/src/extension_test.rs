// SPDX-License-Identifier: MPL-2.0

use crate::{
    Result, bench, credentials,
    image::Image,
    scenarios::{fixture, machines_lock, prepare},
    stamp, work,
};
use lab::clone_node;
use std::{path::Path, process::Command};

/// Give an extension's own checks the same test machine as a public
/// scenario. Each gets a fresh copy of the first boot, with the fixture
/// first and the extra extension measured and pinned beside it. The driver
/// gets only the test directory and the disk, never the developer's home
/// credentials.
pub(super) fn run(args: &[String]) -> Result {
    let [directory, driver, names @ ..] = args else {
        return Err(
            "extension-test needs an extension directory, driver and scenario names".into(),
        );
    };
    if names.is_empty() {
        return Err("name at least one extension scenario".into());
    }
    crate::shipping::lab_keys()?;
    let _lock = machines_lock("waiting for the other test machines to stop")?;
    let first = work().join("run-disk.img");
    if !first.is_file() {
        return Err("run the first boot with cargo xtask run before testing an extension".into());
    }
    let fixture = fixture(Image::Reboot.variant("fixture"))?;
    let extra = bench::pack(Path::new(directory))?;
    let name = extra.name.clone();
    let stamped = stamp::with_stranger(
        &Image::Reboot.release(false),
        &work().join("releases/extension/stamped.tar"),
        fixture,
        Some(extra),
    )?;
    if !release::pins(&stamped.boot)?
        .iter()
        .any(|pin| pin.name == name)
    {
        return Err("the stamped image doesn't pin the extension".into());
    }
    credentials::admin()?;
    credentials::signer()?;
    for (index, scenario) in names.iter().enumerate() {
        eprintln!("xtask: {name} scenario {scenario}");
        let disk = clone_node(&first, &format!("extension-{index}"))?;
        prepare(&disk, &stamped)?;
        let status = Command::new(driver)
            .arg(scenario)
            .arg(&disk)
            .arg(work())
            .status()?;
        if !status.success() {
            return Err(format!("{name} scenario {scenario} exited with {status}").into());
        }
    }
    Ok(())
}
