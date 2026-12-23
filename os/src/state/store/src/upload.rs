// SPDX-License-Identifier: MPL-2.0

//! Hand an entire upload to one consumer.
//!
//! The store and the member fetcher can receive identical releases at the
//! same time. Neither may edit a directory the boot program is reading.
//! A private directory becomes visible as `ready` in one rename. Its
//! transfer ID identifies this handoff even if every other byte is old.
//! The consumer still has to verify the contents and report the outcome.
//!
//! The host supplies a local staging directory writable only by these
//! participants. Its group is inherited by new directories so the boot
//! program can remove the bundle after use. This is temporary storage.

use std::{
    fs::{self, File, Permissions},
    io::{Read, Write},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};

const READY: &str = "ready";
const ID: &str = "transfer";

fn fresh() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut bytes))
        .map_err(|why| format!("cannot identify the transfer: {why}"))?;
    let id = format!("{:032x}", u128::from_be_bytes(bytes));
    if !valid(&id) {
        return Err("the transfer has no identity".into());
    }
    Ok(id)
}

/// The ID is a nonzero 128-bit value in canonical lowercase hex.
pub fn valid(id: &str) -> bool {
    id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        && id.bytes().any(|b| b != b'0')
}

/// The receiving process alone owns the partial files. Dropping its
/// handle before publication abandons them without notifying boot.
pub struct Incoming {
    root: PathBuf,
    dir: PathBuf,
    transfer: String,
    _writer: File,
}

impl Incoming {
    pub fn begin(root: &Path) -> Result<Self, String> {
        fs::create_dir_all(root).map_err(|err| err.to_string())?;
        let writer = File::open(root).map_err(|err| err.to_string())?;
        // Limit simultaneous uploads even before publication. A lost
        // connection releases this lock when its receiver goes away.
        writer
            .try_lock()
            .map_err(|why| format!("cannot take another transfer: {why}"))?;
        if root
            .join(READY)
            .try_exists()
            .map_err(|err| err.to_string())?
        {
            return Err("boot has yet to finish the previous transfer".to_owned());
        }
        let transfer = fresh()?;
        let dir = root.join(format!(".incoming-{transfer}"));
        fs::create_dir(&dir).map_err(|err| err.to_string())?;
        let incoming = Self {
            root: root.to_owned(),
            dir,
            transfer,
            _writer: writer,
        };
        fs::set_permissions(&incoming.dir, Permissions::from_mode(0o770))
            .map_err(|err| err.to_string())?;
        Ok(incoming)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn transfer(&self) -> &str {
        &self.transfer
    }

    /// Only publication can issue a receipt. The boot program will
    /// decide separately whether it can stage the contents on a slot.
    pub fn publish(self) -> Result<Published, String> {
        let path = self.dir.join(ID);
        File::create_new(&path)
            .and_then(|mut file| file.write_all(self.transfer.as_bytes()))
            .map_err(|err| err.to_string())?;
        fs::rename(&self.dir, self.root.join(READY)).map_err(|err| err.to_string())?;
        Ok(Published(self.transfer.clone()))
    }
}

impl Drop for Incoming {
    fn drop(&mut self) {
        // After publication the temporary name is gone. Never remove
        // the consumer's directory on a lost reply.
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// The receiver handed this exact transfer to boot. There is no public
/// constructor from an ID or a prior report.
pub struct Published(String);

impl Published {
    pub fn transfer(&self) -> &str {
        &self.0
    }
}

/// Own the visible bundle for the entire time boot uses any of its
/// paths. Closing it makes space for another transfer.
pub struct Consumer {
    root: PathBuf,
    transfer: String,
    _reader: File,
}

impl Consumer {
    pub fn open(root: &Path) -> Result<Self, String> {
        let path = root.join(READY).join(ID);
        let mut reader = File::open(&path).map_err(|err| err.to_string())?;
        reader
            .try_lock()
            .map_err(|err| format!("boot is already reading this transfer: {err}"))?;
        // A previous reader could have removed the old directory between
        // open and lock. Never hold the old file and read new contents.
        let held = reader.metadata().map_err(|err| err.to_string())?;
        let current = fs::metadata(&path).map_err(|err| err.to_string())?;
        if (held.dev(), held.ino()) != (current.dev(), current.ino()) {
            return Err("the transfer changed before boot could read it".into());
        }
        let mut transfer = String::new();
        reader
            .read_to_string(&mut transfer)
            .map_err(|err| err.to_string())?;
        if !valid(&transfer) {
            return Err("missing or invalid transfer identity".into());
        }
        Ok(Self {
            root: root.to_owned(),
            transfer,
            _reader: reader,
        })
    }

    pub fn transfer(&self) -> &str {
        &self.transfer
    }
}

impl Drop for Consumer {
    fn drop(&mut self) {
        // Detach the entire directory first. A new receiver may publish
        // while the retired bundle is being cleaned up.
        let retired = self.root.join(format!(".consumed-{}", self.transfer));
        if fs::rename(self.root.join(READY), &retired).is_ok() {
            let _ = fs::remove_dir_all(retired);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publication_keeps_every_part_together_until_one_consumer_finishes() {
        let root = std::env::temp_dir().join(format!("upload-{}", fresh().unwrap()));
        let first = Incoming::begin(&root).unwrap();
        fs::write(first.dir().join("manifest"), "partial").unwrap();
        assert!(Incoming::begin(&root).is_err());
        assert!(Consumer::open(&root).is_err());
        drop(first);
        assert_eq!(fs::read_dir(&root).unwrap().count(), 0);

        let mut previous = None;
        for _ in 0..2 {
            let upload = Incoming::begin(&root).unwrap();
            fs::write(upload.dir().join("manifest"), "complete").unwrap();
            fs::write(upload.dir().join("image"), "approved").unwrap();
            assert!(!root.join(READY).exists());
            let receipt = upload.publish().unwrap();
            assert!(valid(receipt.transfer()));
            assert_ne!(previous.as_deref(), Some(receipt.transfer()));
            assert!(Incoming::begin(&root).is_err());
            let reading = Consumer::open(&root).unwrap();
            assert_eq!(reading.transfer(), receipt.transfer());
            assert!(Consumer::open(&root).is_err());
            assert!(Incoming::begin(&root).is_err());
            assert_eq!(
                fs::read_to_string(root.join(READY).join("manifest")).unwrap(),
                "complete"
            );
            assert_eq!(
                fs::read_to_string(root.join(READY).join("image")).unwrap(),
                "approved"
            );
            previous = Some(receipt.transfer().to_owned());
            drop(reading);
            assert_eq!(fs::read_dir(&root).unwrap().count(), 0);
        }
        fs::remove_dir(&root).unwrap();
    }
}
