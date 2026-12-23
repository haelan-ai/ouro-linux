// SPDX-License-Identifier: MPL-2.0

//! Secure Boot on the test machine: our own keys, every UKI signed with
//! them, and firmware that boots nothing else.
//!
//! The firmware is EDK2 built with Secure Boot (`tools/firmware/Dockerfile`),
//! since QEMU's own is built without. The keys are the ceremony's
//! (`ceremony.rs`, `target/ceremony`): PK, which owns the machine's Secure
//! Boot settings; KEK, which may change its lists; and db, which signs what
//! may boot. Each disk's firmware variables are made with all three
//! enrolled and Secure Boot on. The tools run in the image
//! `tools/firmware/Dockerfile` builds; the firmware's code is copied out of it
//! to `target/secureboot`.

use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use crate::{Result, ceremony, root};

/// The firmware's code, which every machine runs: the lab's build.
pub fn code() -> Result<PathBuf> {
    lab::firmware::code(root())
}

/// The certificate that signs what may boot, so a new one signs again.
pub fn certificate() -> Result<Vec<u8>> {
    ceremony::ready()?;
    Ok(fs::read(ceremony::certificate("db"))?)
}

/// When the keys were made.
pub fn made() -> Result<std::time::SystemTime> {
    ceremony::ready()?;
    Ok(fs::metadata(ceremony::certificate("db"))?.modified()?)
}

/// Makes `vars`, a machine's firmware variables, with the ceremony's keys
/// enrolled and Secure Boot on, cli's way (`host::firmware`).
pub fn enroll(vars: &Path) -> Result {
    ceremony::ready()?;
    enroll_with(vars, &ceremony::certificate)
}

/// Makes `vars` with the keys of another organization's ceremony, `of`,
/// enrolled: a machine of that organization's.
pub fn enroll_from(vars: &Path, of: &host::ceremony::Ceremony) -> Result {
    enroll_with(vars, &|name| of.certificate(name))
}

fn enroll_with(vars: &Path, certificate: &dyn Fn(&str) -> PathBuf) -> Result {
    lab::firmware::enroll(
        root(),
        vars,
        &certificate("PK"),
        &certificate("KEK"),
        &certificate("db"),
    )
}

/// Makes `vars`, a machine's firmware variables, blank: no keys enrolled,
/// so Secure Boot is off.
pub fn blank(vars: &Path) -> Result {
    fs::copy(lab::firmware::blank(root())?, vars)?;
    Ok(())
}

/// Runs `command` in the firmware tools' image, privileged, with the
/// workspace at `/work`: for tests that need loop devices and the device
/// mapper.
pub fn container(command: &str) -> Result {
    lab::firmware::container(root(), command)
}

/// The Authenticode SHA-256 of `pe`, a PE file such as a UKI, as hex: the
/// hash its signature covers, and what UEFI firmware measures into the
/// TPM before starting it. Everything but the checksum, the certificate
/// table's entry and the certificates themselves, sections in file order.
pub fn authenticode(pe: &[u8]) -> Result<String> {
    let u16_at = |at: usize| pe.get(at..at + 2).map(|b| u16::from_le_bytes([b[0], b[1]]));
    let u32_at = |at: usize| {
        pe.get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    let bad = || "not a PE file".to_owned();
    let header = u32_at(0x3c).ok_or_else(bad)?;
    let sections = u16_at(header + 6).ok_or_else(bad)? as usize;
    let optional = header + 24;
    let optional_size = u16_at(header + 20).ok_or_else(bad)? as usize;
    // PE32+: the checksum at 64, the headers' size at 60, the certificate
    // table's entry, data directory 4, at 144.
    let checksum = optional + 64;
    let certificates = optional + 144;
    let headers = u32_at(optional + 60).ok_or_else(bad)?;
    let certificates_size = u32_at(certificates + 4).ok_or_else(bad)?;

    let mut hashed = Vec::with_capacity(pe.len());
    hashed.extend_from_slice(&pe[..checksum]);
    hashed.extend_from_slice(&pe[checksum + 4..certificates]);
    hashed.extend_from_slice(pe.get(certificates + 8..headers).ok_or_else(bad)?);

    let table = optional + optional_size;
    let mut raw: Vec<(usize, usize)> = (0..sections)
        .filter_map(|n| {
            let section = table + n * 40;
            Some((u32_at(section + 20)?, u32_at(section + 16)?))
        })
        .filter(|&(_, size)| size > 0)
        .collect();
    raw.sort_unstable();
    let mut end = headers;
    for (at, size) in raw {
        hashed.extend_from_slice(pe.get(at..at + size).ok_or_else(bad)?);
        end = end.max(at + size);
    }
    // Anything after the sections, but before the certificates.
    let trailing = pe.len() - certificates_size;
    if trailing > end {
        hashed.extend_from_slice(&pe[end..trailing]);
    }

    let mut shasum = Command::new("shasum")
        .args(["-a", "256"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()?;
    std::io::Write::write_all(&mut shasum.stdin.take().expect("piped"), &hashed)?;
    let output = shasum.wait_with_output()?;
    let text = String::from_utf8_lossy(&output.stdout);
    Ok(text
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_owned())
}
