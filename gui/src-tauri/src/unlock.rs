// SPDX-License-Identifier: MPL-2.0

//! Opening a sealed organization from the app: by an enrolled YubiKey,
//! its PIN and a touch, or else by the passphrase or the recovery key, as
//! `ouro unlock` opens it. The app then holds it open itself, serving its
//! files on the same socket `ouro` uses, until `ouro lock`, the idle time
//! passes, or the app quits.

use std::{
    path::{Path, PathBuf},
    sync::mpsc,
    time::Duration,
};

use host::{organization, piv, seal};
use serde::Serialize;

use crate::read::apart;

/// One organization that's sealed and locked, and what opens it here.
#[derive(Serialize)]
pub struct Sealed {
    name: String,
    /// The enrolled YubiKey plugged in, by its serial: its PIN opens it.
    /// `None`: the passphrase or the recovery key does.
    yubikey: Option<u32>,
}

/// Every organization that's sealed and locked now.
#[tauri::command]
pub async fn sealed() -> Result<Vec<Sealed>, String> {
    apart(|| {
        Ok(host::home::all_organizations()
            .into_iter()
            .filter(|folder| organization::locked(folder))
            .map(|folder| Sealed {
                name: name(&folder),
                yubikey: card(&folder).map(|(serial, _)| serial),
            })
            .collect())
    })
    .await
}

/// Opens the organization `name` with `secret`, the YubiKey's PIN when one
/// enrolled is plugged in, else the passphrase or the recovery key, and
/// holds it open. The YubiKey waits for a touch before it answers.
#[tauri::command]
pub async fn unlock(name: String, secret: String) -> Result<(), String> {
    apart(move || {
        let folder = host::home::all_organizations()
            .into_iter()
            .find(|folder| self::name(folder) == name)
            .ok_or_else(|| format!("no organization is named {name}"))?;
        if organization::unlocked(&folder) {
            return Ok(());
        }
        let key = match card(&folder) {
            Some((serial, slot)) => {
                let (mut reader, _) = piv::Reader::open(Some(serial))?;
                piv::verify(&mut reader, &secret)?;
                piv::open(&mut reader, &slot)?
            }
            None => organization::open_with_phrase(&folder, &secret)?,
        };
        let (said, heard) = mpsc::channel();
        let failed = said.clone();
        std::thread::spawn(move || {
            let held = organization::hold(&folder, key, organization::IDLE, || true, move || {
                let _ = said.send(Ok(()));
            });
            if let Err(why) = held {
                let _ = failed.send(Err(why));
            }
        });
        heard
            .recv_timeout(Duration::from_secs(10))
            .unwrap_or_else(|_| Err("the organization didn't open in time".to_owned()))
    })
    .await
}

/// An organization's name: its folder's.
fn name(folder: &Path) -> String {
    folder
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// The YubiKey enrolled to open `folder` that is plugged in now, with its
/// slot in the sealed file.
fn card(folder: &Path) -> Option<(u32, seal::Slot)> {
    let path: PathBuf = folder.join(organization::SEALED);
    let sealed = std::fs::read(path).ok()?;
    seal::slots(&sealed)
        .ok()?
        .into_iter()
        .find_map(|slot| {
            let serial = piv::serial_of(&slot)?;
            piv::Reader::open(Some(serial)).ok()?;
            Some((serial, slot))
        })
}
