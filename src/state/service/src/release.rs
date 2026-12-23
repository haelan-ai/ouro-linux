// SPDX-License-Identifier: MPL-2.0

//! A release arrives as metadata, a boot image and optional extensions.
//! Both installation and upgrade need the same files. They differ in
//! what makes those files visible and what counts as a completed request.
//!
//! Only the two receivers below can start an incoming transfer. They
//! consume it on completion, so no more chunks can follow publication.

mod install;
mod upgrade;

use std::{fs, path::Path};

pub(super) use install::Installing;
pub(super) use upgrade::Staging;

const STAGED: &str = "staged.efi";
const MANIFEST: &str = "staged.manifest";
const SIGNATURE: &str = "staged.sig";
/// The release key's certificate, when the release carries it.
const CERTIFICATE: &str = "staged.pem";
/// Boot and install keep the stamp and its signature beside the slot.
const STAMP: &str = "staged.stamp";
const STAMP_SIGNATURE: &str = "staged.stamp.sig";

/// Each image or extension lands in RAM under `/run`.
const MAX: u64 = 512 << 20;

/// Write the image first and then one extension at a time. The image
/// receives its final name last, after every extension is in place.
struct Incoming {
    /// The directory it's staged in.
    dir: std::path::PathBuf,
    /// The part being written now.
    file: fs::File,
    /// The image's file, until it's whole.
    partial: std::path::PathBuf,
    /// Each extension's name and file, until they're whole.
    extensions: Vec<(String, std::path::PathBuf)>,
}

impl Incoming {
    /// A retry can find files left by an interrupted transfer. Remove
    /// partial files and replace the metadata before accepting the image.
    fn begin(dir: &Path, release: store::server::Release) -> Result<Self, String> {
        let size = release.size;
        // Bound the image before creating or replacing any files.
        if size == 0 || size > MAX {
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
        })
    }

    fn write(&mut self, chunk: &[u8]) -> Result<(), String> {
        std::io::Write::write_all(&mut self.file, chunk).map_err(|err| err.to_string())
    }

    fn extension(&mut self, name: &str, size: u64) -> Result<(), String> {
        if size == 0 || size > MAX {
            return Err(format!(
                "an extension of {size} bytes is not one this node takes"
            ));
        }
        if self.extensions.iter().any(|(staged, _)| staged == name) {
            return Err(format!("the extension {name} came twice"));
        }
        self.file.sync_all().map_err(|err| err.to_string())?;
        let partial = self.dir.join(format!(".incoming-{name}"));
        self.file = fs::File::create(&partial).map_err(|err| err.to_string())?;
        self.extensions.push((name.to_owned(), partial));
        println!("state: receiving the extension {name}, {size} bytes");
        Ok(())
    }

    fn finish(self) -> Result<(), String> {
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
