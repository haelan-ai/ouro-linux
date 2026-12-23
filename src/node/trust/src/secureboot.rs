// SPDX-License-Identifier: MPL-2.0

//! A Secure Boot variable changed with no new disk keys, across two
//! reboots: rotating db, revoking in dbx, or a new KEK or PK.
//!
//! The disk keys are sealed to PCR 7, Secure Boot's state, so changing a
//! variable the firmware measures there would leave them sealed to a state
//! that's gone. So the change goes ahead of itself: the boot plugin stages
//! the authenticated write (an `.auth`), which trust keeps on the pki
//! volume, encrypted with the node's keys, so nobody with the disk alone
//! can stage one. On the next boot, before the lock, the volume plugin has
//! trust seal each disk's passphrase ahead, to PCR 7 as it will be once
//! the variable holds what the write sets (`attest::predict_pcr7`, from
//! the firmware's log of this boot), and keeps it beside the token it
//! opened with. Once locked, the boot plugin has trust write the variable
//! and reboots; on the boot after, the disks open with what was sealed
//! ahead, the old token goes, and trust forgets the update.
//!
//! What's kept, past recovery's object on the pki volume:
//!
//! ```text
//! magic     8 bytes  "NODESBU1"
//! phase     1 byte   1 staged, 2 written
//! name      1 byte length, then the variable's name
//! update    4 bytes length, little-endian, then the .auth
//! ```

use std::{
    fs::{File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
};

use platform::Volume;
use store::{Key, SOCKET, client::Client};

/// Where the staged update is kept on the pki volume, past recovery's.
const OFFSET: u64 = 128 << 10;
const MAGIC: &[u8; 8] = b"NODESBU1";
/// The most an update may be: a dbx, the largest, is tens of KiB.
const MOST: usize = 256 << 10;
const STAGED: u8 = 1;
const WRITTEN: u8 = 2;
/// An authenticated variable's attributes: non-volatile, boot and runtime
/// access, time-based authenticated writes.
const ATTRIBUTES: u32 = 0x27;
/// The firmware's event log, from which PCR 7 is predicted.
const LOG: &str = "/sys/kernel/security/tpm0/binary_bios_measurements";

/// Whether this boot sealed a disk's passphrase ahead, which writing the
/// variable waits for.
static SEALED_AHEAD: AtomicBool = AtomicBool::new(false);

/// The variables it changes, and the vendor each is under.
fn vendor(variable: &str) -> Option<&'static str> {
    match variable {
        "db" | "dbx" => Some("d719b2cb-3d3a-4596-a3bc-dad00e67656f"),
        "KEK" | "PK" => Some("8be4df61-93ca-11d2-aa0d-00e098032b8c"),
        _ => None,
    }
}

/// A staged update.
struct Staged {
    phase: u8,
    variable: String,
    update: Vec<u8>,
}

impl Staged {
    /// The contents the update sets.
    fn contents(&self) -> Result<&[u8], String> {
        attest::authenticated_contents(&self.update)
            .ok_or_else(|| "the staged update isn't an authenticated write".to_owned())
    }
}

/// The pki volume, once it's open.
fn volume() -> Result<PathBuf, String> {
    let mut store = Client::connect(SOCKET).map_err(|err| format!("reaching the store: {err}"))?;
    let record = store
        .get(&Key::new(Volume::TYPE.0, Volume::TYPE.1, "pki"))
        .map_err(|err| format!("reading the pki volume: {err}"))?
        .ok_or("the pki volume isn't open")?;
    Volume::read(&record.spec)
        .map(|volume| PathBuf::from(volume.path))
        .ok_or_else(|| "the pki volume has no path".to_owned())
}

fn read() -> Result<Option<Staged>, String> {
    let mut file = File::open(volume()?).map_err(|err| err.to_string())?;
    file.seek(SeekFrom::Start(OFFSET))
        .map_err(|err| err.to_string())?;
    let mut head = [0u8; 10];
    file.read_exact(&mut head).map_err(|err| err.to_string())?;
    if &head[..8] != MAGIC {
        return Ok(None);
    }
    let mut name = vec![0u8; usize::from(head[9])];
    let mut length = [0u8; 4];
    file.read_exact(&mut name)
        .and_then(|()| file.read_exact(&mut length))
        .map_err(|err| err.to_string())?;
    let length = u32::from_le_bytes(length) as usize;
    if length > MOST {
        return Err("the staged update is too large".to_owned());
    }
    let mut update = vec![0u8; length];
    file.read_exact(&mut update)
        .map_err(|err| err.to_string())?;
    Ok(Some(Staged {
        phase: head[8],
        variable: String::from_utf8_lossy(&name).into_owned(),
        update,
    }))
}

fn write(staged: Option<&Staged>) -> Result<(), String> {
    let mut bytes = Vec::new();
    match staged {
        Some(staged) => {
            bytes.extend_from_slice(MAGIC);
            bytes.push(staged.phase);
            bytes.push(staged.variable.len() as u8);
            bytes.extend_from_slice(staged.variable.as_bytes());
            bytes.extend_from_slice(&(staged.update.len() as u32).to_le_bytes());
            bytes.extend_from_slice(&staged.update);
        }
        None => bytes.extend_from_slice(&[0; 8]),
    }
    let mut file = OpenOptions::new()
        .write(true)
        .open(volume()?)
        .map_err(|err| err.to_string())?;
    file.seek(SeekFrom::Start(OFFSET))
        .and_then(|_| file.write_all(&bytes))
        .and_then(|()| file.sync_all())
        .map_err(|err| err.to_string())
}

/// What the firmware's variable holds now, as efivarfs gives it.
fn in_force(variable: &str) -> Option<Vec<u8>> {
    let path = crate::variable_path(variable, vendor(variable)?).ok()?;
    std::fs::read(path)
        .ok()
        .map(|bytes| bytes.get(4..).unwrap_or_default().to_vec())
}

/// Stages `update`, an authenticated write of `variable`, over any staged.
pub fn stage(variable: &str, update: &[u8]) -> Result<(), String> {
    if vendor(variable).is_none() {
        return Err(format!("{variable} isn't db, dbx, KEK or PK"));
    }
    if update.len() > MOST {
        return Err("the update is too large".to_owned());
    }
    attest::authenticated_contents(update)
        .ok_or("the update isn't an authenticated write (EFI_VARIABLE_AUTHENTICATION_2)")?;
    write(Some(&Staged {
        phase: STAGED,
        variable: variable.to_owned(),
        update: update.to_vec(),
    }))?;
    println!("trust: staged a write of {variable}; it's sealed ahead on the next boot");
    Ok(())
}

/// `secret` sealed to PCR 7 as the staged update leaves it, and to the
/// lock at zeros, if one is staged and the firmware doesn't hold it yet.
pub fn seal_ahead(
    tpm: &mut tpm::Tpm<tpm::Device>,
    secret: &[u8],
) -> Result<Option<Vec<u8>>, String> {
    let Some(staged) = read()? else {
        return Ok(None);
    };
    let contents = staged.contents()?;
    if in_force(&staged.variable).as_deref() == Some(contents) {
        return Ok(None);
    }
    let log = std::fs::read(LOG).map_err(|err| format!("reading the firmware's log: {err}"))?;
    let predicted = attest::predict_pcr7(&log, &staged.variable, contents).ok_or_else(|| {
        format!(
            "the firmware's log measures no {} to predict PCR 7 from",
            staged.variable
        )
    })?;
    let sealed = tpm
        .seal_expecting(secret, &[], &[(7, predicted), (tpm::LOCK_PCR, [0; 32])])
        .map_err(|err| err.to_string())?;
    SEALED_AHEAD.store(true, Ordering::SeqCst);
    Ok(Some(sealed.encode()))
}

/// Says where the staged update stands, its variable, phase (none,
/// staged, written, done or failed) and why, writing it if `write`, which
/// says every disk was sealed ahead this boot, and this boot sealed one.
pub fn write_staged(write_it: bool) -> (String, String, String) {
    let state = |variable: &str, phase: &str, reason: String| {
        (variable.to_owned(), phase.to_owned(), reason)
    };
    let staged = match read() {
        Ok(Some(staged)) => staged,
        Ok(None) => return state("", "none", String::new()),
        Err(why) => return state("", "failed", why),
    };
    let variable = staged.variable.clone();
    let contents = match staged.contents() {
        Ok(contents) => contents.to_vec(),
        Err(why) => return state(&variable, "failed", why),
    };
    // Taken: forgotten, done.
    if in_force(&variable).as_deref() == Some(contents.as_slice()) {
        return match write(None) {
            Ok(()) => {
                println!("trust: the firmware holds the new {variable}");
                state(&variable, "done", String::new())
            }
            Err(why) => state(&variable, "failed", why),
        };
    }
    // Written last boot and not taken: the firmware refused it.
    if staged.phase == WRITTEN {
        let _ = write(None);
        return state(
            &variable,
            "failed",
            "the firmware didn't take the write: its signature isn't by a key the variable's own needs".to_owned(),
        );
    }
    if !write_it || !SEALED_AHEAD.load(Ordering::SeqCst) {
        return state(
            &variable,
            "staged",
            "the disks weren't sealed ahead this boot".to_owned(),
        );
    }
    let written = (|| {
        let path = crate::variable_path(&variable, vendor(&variable).ok_or("no vendor")?)?;
        let mut bytes = ATTRIBUTES.to_le_bytes().to_vec();
        bytes.extend_from_slice(&staged.update);
        if let Ok(file) = File::open(&path) {
            syscall::fs::clear_immutable(&file)
                .map_err(|err| format!("making {} writable: {err}", path.display()))?;
        }
        write(Some(&Staged {
            phase: WRITTEN,
            ..staged
        }))?;
        std::fs::write(&path, bytes).map_err(|err| format!("writing {}: {err}", path.display()))
    })();
    match written {
        Ok(()) => {
            println!("trust: wrote {variable}; the firmware takes it on the next boot");
            state(&variable, "written", String::new())
        }
        Err(why) => {
            let _ = write(None);
            state(&variable, "failed", why)
        }
    }
}

/// A candidate cannot introduce a signer by naming it. If its key
/// differs, the organization must already have enrolled this exact
/// succession in authenticated firmware with Secure Boot enforced.
pub(super) fn stamp_key(anchors: &pki::Anchors, image: &[u8]) -> Result<String, String> {
    let current = anchors
        .db
        .as_deref()
        .ok_or("the running image pins no db")?;
    let at = release::anchors(image).ok_or("the proposed image has no unique trust anchors")?;
    let proposed = pki::Anchors::read(&image[at])?;
    let next = proposed
        .db
        .as_deref()
        .ok_or("the proposed image pins no db")?;
    if next == current {
        return Ok(current.to_owned());
    }

    // Resolving an image signer cannot also replace the organization
    // or the project root. A project may rotate a leaf within that root.
    if proposed.access != anchors.access
        || proposed.node != anchors.node
        || proposed.config != anchors.config
        || proposed.release_root != anchors.release_root
    {
        return Err("a db rotation cannot change the other trust roots".into());
    }
    let read = |name| {
        std::fs::read(crate::variable_path(name, crate::GLOBAL)?).map_err(|err| err.to_string())
    };
    let enabled = read("SecureBoot")?;
    let setup = read("SetupMode")?;
    let database = std::fs::read(crate::variable_path(
        "db",
        vendor("db").ok_or("no firmware db vendor")?,
    )?)
    .map_err(|err| err.to_string())?;
    let old = release::der(current).ok_or("the current db certificate is malformed")?;
    let new = release::der(next).ok_or("the proposed db certificate is malformed")?;
    if !enrolled(&old, &new, &enabled, &setup, &database) {
        return Err("firmware has not enrolled this db rotation".into());
    }
    Ok(next.to_owned())
}

fn enrolled(old: &[u8], new: &[u8], enabled: &[u8], setup: &[u8], db: &[u8]) -> bool {
    // efivarfs prefixes each value with four bytes of attributes.
    enabled.get(4..) == Some(&[1][..])
        && setup.get(4..) == Some(&[0][..])
        && db.starts_with(&ATTRIBUTES.to_le_bytes())
        && db[4..] == release::secureboot::rotation(old, new)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_exact_enrolled_successor_can_sign_the_first_boot_after_rotation() {
        let old = b"original";
        let new = b"successor";
        let enabled = [6, 0, 0, 0, 1];
        let disabled = [6, 0, 0, 0, 0];
        let mut db = ATTRIBUTES.to_le_bytes().to_vec();
        db.extend(release::secureboot::rotation(old, new));
        assert!(enrolled(old, new, &enabled, &disabled, &db));
        assert!(!enrolled(new, old, &enabled, &disabled, &db));
        assert!(!enrolled(old, b"other", &enabled, &disabled, &db));
        assert!(!enrolled(old, new, &disabled, &disabled, &db));
        assert!(!enrolled(old, new, &enabled, &enabled, &db));
        assert!(!enrolled(old, new, &enabled, &disabled, &[]));
        db[0] = 7;
        assert!(!enrolled(old, new, &enabled, &disabled, &db));
        db[0] = ATTRIBUTES as u8;
        db.push(0);
        assert!(!enrolled(old, new, &enabled, &disabled, &db));
    }
}
