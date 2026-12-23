// SPDX-License-Identifier: MPL-2.0

//! Files for one bounded release transfer, private until complete.

use std::{fs, path::Path};

const STAGED: &str = "staged.efi";
const MANIFEST: &str = "staged.manifest";
const SIGNATURE: &str = "staged.sig";
/// The release key's certificate, when the release carries it.
const CERTIFICATE: &str = "staged.pem";
/// Boot and install keep the stamp and its signature beside the slot.
const STAMP: &str = "staged.stamp";
const STAMP_SIGNATURE: &str = "staged.stamp.sig";

/// Separate bounds for staging in RAM under `/run`. The disk writer
/// still checks the actual slot on the destination board.
const MAX_BOOT: u64 = 512 << 20;
const MAX_EXTENSIONS: u64 = 1 << 30;

/// Write the image first and then one extension at a time. The image
/// receives its final name last, after every extension is in place.
pub(super) struct Incoming {
    /// The directory it's staged in.
    dir: std::path::PathBuf,
    /// The part being written now.
    file: fs::File,
    /// The image's file, until it's whole.
    partial: std::path::PathBuf,
    /// Each extension's name and file, until they're whole.
    extensions: Vec<(String, std::path::PathBuf)>,
    /// Includes the padding and verity tree of each declared part.
    remaining: u64,
}

impl Incoming {
    /// A retry can find files left by an interrupted transfer. Remove
    /// partial files and replace the metadata before accepting the image.
    pub(super) fn begin(dir: &Path, release: store::server::Release) -> Result<Self, String> {
        let size = release.size;
        // Bound the image before creating or replacing any files.
        if size == 0 || size > MAX_BOOT {
            return Err(format!(
                "an image of {size} bytes is not one this node takes"
            ));
        }
        fs::create_dir_all(dir).map_err(|err| err.to_string())?;
        for entry in fs::read_dir(dir).map_err(|err| err.to_string())?.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with(".incoming") || name.ends_with(".extension") {
                let _ = fs::remove_file(entry.path());
            }
        }
        fs::write(dir.join(MANIFEST), release.manifest)
            .and_then(|()| fs::write(dir.join(SIGNATURE), release.signature))
            .and_then(|()| match release.certificate {
                Some(certificate) => fs::write(dir.join(CERTIFICATE), certificate),
                None => fs::remove_file(dir.join(CERTIFICATE)).or(Ok(())),
            })
            .and_then(|()| match release.stamp {
                Some((stamp, signature)) => fs::write(dir.join(STAMP), stamp)
                    .and_then(|()| fs::write(dir.join(STAMP_SIGNATURE), signature)),
                None => fs::remove_file(dir.join(STAMP))
                    .or(Ok(()))
                    .and_then(|()| fs::remove_file(dir.join(STAMP_SIGNATURE)).or(Ok(()))),
            })
            .map_err(|err| err.to_string())?;
        let partial = dir.join(".incoming");
        let file = fs::File::create(&partial).map_err(|err| err.to_string())?;
        Ok(Incoming {
            dir: dir.to_owned(),
            file,
            partial,
            extensions: Vec::new(),
            remaining: MAX_EXTENSIONS,
        })
    }

    pub(super) fn write(&mut self, chunk: &[u8]) -> Result<(), String> {
        std::io::Write::write_all(&mut self.file, chunk).map_err(|err| err.to_string())
    }

    pub(super) fn extension(&mut self, name: &str, size: u64) -> Result<(), String> {
        // The stream checks exact lengths before advancing or finishing.
        if size == 0 || size > self.remaining {
            return Err(format!(
                "extension {name} needs a positive size within the {} remaining bytes, got {size}",
                self.remaining
            ));
        }
        if self.extensions.iter().any(|(staged, _)| staged == name) {
            return Err(format!("the extension {name} came twice"));
        }
        self.file.sync_all().map_err(|err| err.to_string())?;
        let partial = self.dir.join(format!(".incoming-{name}"));
        self.file = fs::File::create(&partial).map_err(|err| err.to_string())?;
        self.extensions.push((name.to_owned(), partial));
        self.remaining -= size;
        println!("state: receiving the extension {name}, {size} bytes");
        Ok(())
    }

    pub(super) fn finish(self) -> Result<(), String> {
        self.file.sync_all().map_err(|err| err.to_string())?;
        // The installer watches the image's name. For upgrades these
        // files stay private until the transfer itself is published.
        for (name, partial) in &self.extensions {
            fs::rename(partial, self.dir.join(format!("{name}.extension")))
                .map_err(|err| err.to_string())?;
        }
        fs::rename(&self.partial, self.dir.join(STAGED)).map_err(|err| err.to_string())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(size: u64) -> store::server::Release<'static> {
        store::server::Release {
            size,
            manifest: b"manifest",
            signature: b"signature",
            certificate: None,
            stamp: None,
        }
    }

    #[test]
    fn staging_bounds_are_independent_and_charged_once() -> Result<(), String> {
        let root = std::env::temp_dir().join(format!("release-budget-{}", std::process::id()));
        let upload = store::upload::Incoming::begin(&root)?;
        let dir = upload.dir();
        for size in [0, MAX_BOOT + 1, u64::MAX] {
            assert!(Incoming::begin(dir, release(size)).is_err());
        }
        assert!(!dir.join(MANIFEST).exists());
        let mut incoming = Incoming::begin(dir, release(MAX_BOOT))?;
        // Sparse files exercise staging and rename without allocating a GiB.
        incoming.write(b"boot")?;
        incoming.file.set_len(MAX_BOOT).unwrap();
        for size in [0, MAX_EXTENSIONS + 1, u64::MAX] {
            assert!(incoming.extension("large", size).is_err());
        }
        assert!(!dir.join(".incoming-large").exists());
        let large = 1_038_168_064;
        let small = 7_315_456;
        incoming.extension("large", large)?;
        incoming.file.set_len(large).unwrap();
        assert!(incoming.extension("large", 1).is_err());
        incoming.extension("small", small)?;
        incoming.file.set_len(small).unwrap();
        let rest = MAX_EXTENSIONS - large - small;
        assert!(incoming.extension("last", rest + 1).is_err());
        assert!(incoming.extension("last", u64::MAX).is_err());
        incoming.extension("last", rest)?;
        incoming.file.set_len(rest).unwrap();
        assert!(incoming.extension("extra", 1).is_err());
        assert!(!dir.join(STAGED).exists());
        incoming.finish()?;
        assert_eq!(fs::metadata(dir.join(STAGED)).unwrap().len(), MAX_BOOT);
        assert_eq!(
            fs::metadata(dir.join("large.extension")).unwrap().len(),
            large
        );
        drop(upload);
        fs::remove_dir(root).map_err(|why| why.to_string())
    }
}
