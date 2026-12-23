// SPDX-License-Identifier: MPL-2.0

//! A packed extension's manifest: the extension, by its dm-verity root
//! hash and its EROFS image's length, as the image that accepts it will
//! pin it, and each file in it by its SHA-256, as a release manifest names
//! a release's, so a verifier can check every file a node ran from it.
//!
//! ```text
//! format: extension manifest v1
//! extension:
//!   name: <name>
//!   sha256: <hex>
//!   size: <bytes>
//! file:
//!   - path: /extensions/<name>/<path>
//!     sha256: <hex>
//! ```

use crate::{
    Extension, File, each, file_of, given, hex, map, named, signed_fields, signed_text, text,
};

/// What a packed extension's manifest says it is, its `format`.
const FORMAT: &str = "extension manifest v1";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub extension: Extension,
    /// Its EROFS image's length, in bytes.
    pub size: u64,
    /// Each file in it, at its path on the node, in path order.
    pub files: Vec<File>,
}

impl Manifest {
    pub fn encode(&self) -> String {
        let mut files = self.files.clone();
        files.sort();
        signed_text(
            FORMAT,
            vec![
                (
                    "extension",
                    map(vec![
                        ("name", text(&self.extension.name)),
                        ("sha256", text(&hex(&self.extension.hash))),
                        ("size", text(&self.size.to_string())),
                    ]),
                ),
                (
                    "file",
                    yaml::Value::List(files.iter().map(File::value).collect()),
                ),
            ],
        )
    }

    /// `text` as a packed extension's manifest: every file under its
    /// extension's `/extensions/<name>/`, none twice. A key it doesn't know
    /// is passed over; a restriction in its `critical` map it doesn't
    /// understand is refused.
    pub fn decode(text: &str) -> Option<Self> {
        let fields = signed_fields(text, FORMAT).ok()?;
        let extension = given(&fields, "extension")?;
        let (name, hash) = named(extension, "extension").ok()?;
        let size: u64 = extension
            .get("size")
            .and_then(yaml::Value::as_str)?
            .parse()
            .ok()
            .filter(|&size| size > 0)?;
        let under = format!("/extensions/{name}/");
        let mut files = each(given(&fields, "file"), "file", file_of).ok()?;
        files.sort();
        let fits = files.iter().all(|file| {
            file.path
                .strip_prefix(&under)
                .is_some_and(|path| path.split('/').all(|part| !matches!(part, "" | "." | "..")))
        });
        let once = files.windows(2).all(|pair| pair[0].path != pair[1].path);
        (fits && once && !name.contains('/')).then_some(Self {
            extension: Extension { name, hash },
            size,
            files,
        })
    }
}
