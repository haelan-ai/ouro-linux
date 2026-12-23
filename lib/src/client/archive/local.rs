// SPDX-License-Identifier: MPL-2.0

//! A private directory belongs to exactly one source. The host owns its
//! ancestors. Writers cooperate on the directory lock across atomic renames.
use super::{Archive, format::MAX_BYTES, invalid};
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

const CURRENT: &str = "records";

fn private(dir: &Path) -> io::Result<()> {
    let meta = dir.symlink_metadata()?;
    if !meta.is_dir() || meta.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            ErrorKind::PermissionDenied,
            "expected a private archive directory",
        ));
    }
    Ok(())
}

impl Archive {
    /// Open the published snapshot read-only. Requires a private directory
    /// under a host-controlled path. Does not create any files.
    pub fn open(dir: &Path, expected: &str) -> io::Result<Self> {
        private(dir)?;
        let path = dir.join(CURRENT);
        let meta = path.symlink_metadata()?;
        if !meta.is_file() || meta.mode() & 0o077 != 0 || meta.nlink() != 1 {
            return Err(invalid());
        }
        let mut bytes = Vec::new();
        File::open(path)?
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        Self::decode(expected, &bytes)
    }

    /// Publish a first snapshot or an exact extension. Returns the number of
    /// new entries. A reimport of the same source is a no-op. On a sync error
    /// after rename, reopen to determine what is visible before retrying.
    pub fn publish(&self, dir: &Path) -> io::Result<usize> {
        private(dir)?;
        let lock = File::open(dir)?;
        lock.try_lock()?;
        let previous = match Self::open(dir, &self.source) {
            Ok(old) if self.rows.starts_with(&old.rows) => {
                if old.rows.len() == self.rows.len() {
                    return Ok(0);
                }
                old.rows.len()
            }
            Ok(_) => {
                return Err(io::Error::new(
                    ErrorKind::InvalidInput,
                    "source changed or shortened",
                ));
            }
            Err(e) if e.kind() == ErrorKind::NotFound => 0,
            Err(e) => return Err(e),
        };
        // Never adopt a scratch file left by an interrupted writer.
        let (path, mut file) = (0..1024)
            .find_map(|n| {
                let p = dir.join(format!(".writing-{}-{n}", std::process::id()));
                match OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .open(&p)
                {
                    Ok(f) => Some(Ok((p, f))),
                    Err(e) if e.kind() == ErrorKind::AlreadyExists => None,
                    Err(e) => Some(Err(e)),
                }
            })
            .ok_or_else(invalid)??;
        let publish = file
            .write_all(&self.encode())
            .and_then(|_| file.sync_all())
            .and_then(|_| fs::rename(&path, dir.join(CURRENT)));
        if let Err(error) = publish {
            let _ = fs::remove_file(path);
            return Err(error);
        }
        lock.sync_all()?;
        Ok(self.rows.len() - previous)
    }
}
