// SPDX-License-Identifier: MPL-2.0

//! The expected set comes from the measured boot image. A directory scan
//! alone cannot tell the difference between a removed program and a missing
//! declaration. Every boot has two lists, even when the second is empty.
//!
//! A [Manifest] describes the bytes a builder puts in the image. It grants
//! nothing. An [Inventory] exists only after the running node has compared
//! all of those bytes with the declarations on its read-only root.

use super::{Declaration, named};
use protocol::{authority::inventory as policy, history::Hash};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};
use yaml::Value;

/// Paths relative to the root of the boot archive. The project approves
/// the base. The organization approves additions when it stamps the image.
pub const BASE: &str = "etc/node/programs.yaml";
pub const ADDITIONS: &str = "etc/node/additions.yaml";

/// A deterministic list of program names and the digest of each file.
/// Preserve the original bytes, including comments and whitespace.
#[derive(Default)]
pub struct Manifest(BTreeMap<String, Hash>);

impl Manifest {
    /// Record the exact bytes about to be written to the boot archive.
    pub fn record(&mut self, name: &str, bytes: &[u8]) -> Result<(), String> {
        valid_name(name)?;
        let std::collections::btree_map::Entry::Vacant(slot) = self.0.entry(name.to_owned()) else {
            return Err(format!("two declarations for program {name}"));
        };
        slot.insert(Hash(policy::digest(bytes)));
        Ok(())
    }

    /// The explicit count distinguishes a complete empty list from a
    /// missing or truncated file. Each remaining key names one file.
    pub fn encode(&self) -> String {
        let mut entries = vec![("count".into(), Value::Scalar(self.0.len().to_string()))];
        entries.extend(
            self.0
                .iter()
                .map(|(name, hash)| (format!("{name}.yaml"), Value::Scalar(hash.to_string()))),
        );
        yaml::render(&Value::Map(entries))
    }

    fn decode(text: &str) -> Result<Vec<(String, [u8; 32])>, String> {
        let documents = yaml::parse(text).map_err(|why| why.to_string())?;
        let [(_, Value::Map(fields))] = documents.as_slice() else {
            return Err("expected one inventory mapping".to_owned());
        };
        let Some(((label, count), declarations)) = fields.split_first() else {
            return Err("missing declaration count".to_owned());
        };
        if label != "count"
            || count.as_str().and_then(|s| s.parse().ok()) != Some(declarations.len())
        {
            return Err("declaration count differs from the inventory".to_owned());
        }
        declarations
            .iter()
            .map(|(file, hash)| {
                let name =
                    named(file).ok_or_else(|| format!("invalid declaration file {file:?}"))?;
                valid_name(name)?;
                let hash = hash
                    .as_str()
                    .and_then(Hash::parse)
                    .ok_or_else(|| format!("invalid digest of {file}"))?;
                Ok((name.to_owned(), hash.0))
            })
            .collect()
    }
}

fn valid_name(name: &str) -> Result<(), String> {
    if matches!(name, "" | "." | "..")
        || name.contains(['/', '\0'])
        || name.contains(char::is_whitespace)
    {
        return Err(format!("invalid program name {name:?}"));
    }
    Ok(())
}

/// One checked set of programs. There is no public constructor for a
/// caller-selected directory, a list of users or a set of grants.
pub struct Inventory(policy::Inventory<Declaration>);

impl Inventory {
    /// Every consumer starts from the same measured, read-only root.
    /// An unavailable extension still has a declaration here. Whether its
    /// program can start is a separate question for init.
    pub fn load() -> Result<Self, String> {
        Self::from_root(Path::new("/"))
    }

    fn from_root(root: &Path) -> Result<Self, String> {
        for folder in ["etc", "etc/node", super::DIR.trim_start_matches('/')] {
            let path = root.join(folder);
            let meta = path
                .symlink_metadata()
                .map_err(|why| format!("{}: {why}", path.display()))?;
            if !meta.is_dir() {
                return Err(format!("{} is no directory", path.display()));
            }
        }
        // 1. Require both authorities' lists. Never infer an empty list
        // from a read error, even when the directory looks complete.
        let expected = |file: &str| {
            let path = root.join(file);
            let bytes = read_file(&path)?;
            let text = std::str::from_utf8(&bytes).map_err(|why| format!("{file}: {why}"))?;
            Manifest::decode(text).map_err(|why| format!("{file}: {why}"))
        };
        let mut entries = expected(BASE)?;
        if entries.is_empty() {
            return Err("the base image declares no programs".to_owned());
        }
        entries.extend(expected(ADDITIONS)?);

        // 2. A single unreadable entry invalidates the snapshot. Hold the
        // bytes so the parser sees exactly what the Ring compared.
        let dir = root.join(super::DIR.trim_start_matches('/'));
        let read = fs::read_dir(&dir).map_err(|why| format!("{}: {why}", dir.display()))?;
        let mut files = Vec::new();
        for entry in read {
            let path = entry
                .map_err(|why| format!("{}: {why}", dir.display()))?
                .path();
            let name = path
                .file_name()
                .and_then(|file| file.to_str())
                .and_then(named)
                .ok_or_else(|| format!("{} is no declaration file", path.display()))?;
            files.push((name.to_owned(), read_file(&path)?));
        }

        // 3. Give the Ring the whole set. The checked names also give
        // init a stable launch order, independent of directory order.
        let checked = policy::Inventory::check(entries, files, |name, bytes| {
            let text = std::str::from_utf8(bytes).map_err(|why| why.to_string())?;
            let declaration = Declaration::parse(name, text)?;
            declaration.check_roles()?;
            Ok(declaration)
        })?;
        super::satisfied::check_program_namespaces(checked.entries())?;
        Ok(Self(checked))
    }

    /// Every declaration, in program name order.
    pub fn programs(&self) -> &[Declaration] {
        self.0.entries()
    }

    /// Retain users that hold no permissions. A user may have several
    /// declared roles, which all share that Unix identity.
    pub fn permissions(&self) -> BTreeMap<u32, Vec<String>> {
        let mut permissions = BTreeMap::<_, Vec<_>>::new();
        for program in self.programs() {
            permissions
                .entry(program.user)
                .or_default()
                .extend(program.permissions.iter().cloned());
        }
        permissions
    }

    /// The Unix identities explicitly allowed to act for a caller.
    pub fn delegates(&self) -> BTreeSet<u32> {
        self.programs()
            .iter()
            .filter(|program| program.delegate)
            .map(|program| program.user)
            .collect()
    }
}

/// The root is immutable before init loads the inventory. Reject indirect
/// references and special files so the source stays on that root.
fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    let failed = |why| format!("{}: {why}", path.display());
    if !path.symlink_metadata().map_err(failed)?.is_file() {
        return Err(format!("{} is no regular file", path.display()));
    }
    fs::read(path).map_err(failed)
}

#[cfg(test)]
mod tests;
