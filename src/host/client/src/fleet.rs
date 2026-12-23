// SPDX-License-Identifier: MPL-2.0

//! The organization's nodes: one file each in its folder's `nodes/`,
//! named by the serial of the certificate the node CA issued the node at
//! install, which outlives any address it's given. `key=value` lines:
//! `address` (the last it was reached at), `disk` (where it was
//! installed), `release`, `installed` (Unix seconds), and `key` (its
//! TPM's attestation key, once pinned). What walks every node, such as
//! rotating a key, reads them here.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::organization;

/// The folder in an organization's that holds its nodes.
pub const NODES: &str = "nodes";

/// One node, as the organization knows it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Node {
    /// Its certificate's serial, lowercase hex: its name for good.
    pub serial: String,
    /// What's known of it, by field.
    pub fields: BTreeMap<String, String>,
}

impl Node {
    /// A field's value.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.fields.get(name).map(String::as_str)
    }

    fn encode(&self) -> String {
        self.fields
            .iter()
            .map(|(name, value)| format!("{name}={value}\n"))
            .collect()
    }

    fn decode(serial: &str, text: &str) -> Self {
        Node {
            serial: serial.to_owned(),
            fields: text
                .lines()
                .filter_map(|line| line.split_once('='))
                .map(|(name, value)| (name.to_owned(), value.to_owned()))
                .collect(),
        }
    }
}

/// Where `organization` keeps node `serial`.
fn path(organization: &Path, serial: &str) -> PathBuf {
    organization.join(NODES).join(serial)
}

/// Records what's new of node `serial` in `organization`'s folder, keeping
/// what was known before that `fields` don't change.
pub(crate) fn record(
    organization: &Path,
    serial: &str,
    fields: &[(&str, &str)],
) -> Result<(), String> {
    // Updating an address or a display name cannot also establish trust.
    if fields
        .iter()
        .any(|(field, _)| matches!(*field, "key" | "image"))
    {
        return Err("a pin requires the saved installation".into());
    }
    std::fs::create_dir_all(organization).map_err(|e| e.to_string())?;
    update(organization, serial, fields, None)
}

/// Serialize read, comparison and replacement with every other fleet
/// writer, including a person forgetting this installation.
pub(crate) fn lock(organization: &Path) -> Result<std::fs::File, String> {
    let directory = std::fs::File::open(organization).map_err(|e| e.to_string())?;
    directory.lock().map_err(|e| e.to_string())?;
    Ok(directory)
}

pub(crate) fn record_pin(
    organization: &Path,
    expected: &Node,
    fields: &[(&str, &str)],
) -> Result<(), String> {
    update(organization, &expected.serial, fields, Some(expected))
}

fn update(
    organization: &Path,
    serial: &str,
    fields: &[(&str, &str)],
    expected: Option<&Node>,
) -> Result<(), String> {
    if serial.is_empty() || !serial.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("{serial:?} isn't a certificate serial"));
    }
    let path = path(organization, serial);
    // One field occupies exactly one line in a fleet file.
    if fields.iter().any(|(name, value)| {
        name.is_empty() || name.contains(['=', '\n', '\r']) || value.contains(['\n', '\r'])
    }) {
        return Err("invalid field in the node file".into());
    }
    let _writer = lock(organization)?;
    let mut node = match organization::read_to_string(&path) {
        Ok(text) => Node::decode(serial, &text),
        Err(err) if expected.is_none() && err.kind() == std::io::ErrorKind::NotFound => Node {
            serial: serial.to_owned(),
            ..Node::default()
        },
        Err(err) => return Err(format!("{}: {err}", path.display())),
    };
    if let Some(previous) = expected {
        // A background status check may refresh the verification time.
        // Only identity and trust fields are relevant to this decision.
        if ["key", "image", "installed"]
            .iter()
            .any(|key| previous.get(key) != node.get(key))
        {
            return Err("the saved installation or pin changed during verification".into());
        }
    }
    for (name, value) in fields {
        node.fields.insert((*name).to_owned(), (*value).to_owned());
    }
    organization::replace(&path, node.encode().as_bytes())
        .map_err(|err| format!("{}: {err}", path.display()))
}

/// Records a node just installed: where, with what, and when.
pub fn installed(
    organization: &Path,
    serial: &str,
    disk: &str,
    release: &str,
    address: Option<&str>,
) -> Result<(), String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs())
        .unwrap_or_default()
        .to_string();
    let mut fields = vec![("disk", disk), ("release", release), ("installed", &now)];
    if let Some(address) = address {
        fields.push(("address", address));
    }
    record(organization, serial, &fields)
}

/// Every node `organization` knows, by serial.
pub fn all(organization: &Path) -> Vec<Node> {
    let dir = organization.join(NODES);
    let mut nodes: Vec<Node> = organization::list(&dir)
        .into_iter()
        .filter(|serial| !serial.contains('.'))
        .filter_map(|serial| {
            let text = organization::read_to_string(&dir.join(&serial)).ok()?;
            Some(Node::decode(&serial, &text))
        })
        .collect();
    nodes.sort_by(|a, b| a.serial.cmp(&b.serial));
    nodes
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn competing_trials_cannot_replace_one_anothers_pins_or_restore_a_forgotten_node() {
        let dir = std::env::temp_dir().join(format!("fleet-trials-{}", std::process::id()));
        record(&dir, "0a", &[("installed", "1")]).unwrap();
        assert!(record(&dir, "0a", &[("image", "unapproved")]).is_err());
        assert!(record(&dir, "0a", &[("name", "name\nkey=unapproved")]).is_err());
        record_pin(
            &dir,
            &all(&dir)[0],
            &[("image", "old"), ("key", "original")],
        )
        .unwrap();
        let saved = &all(&dir)[0];
        record(&dir, "0a", &[("verified", "later")]).unwrap();
        std::thread::scope(|threads| {
            let attempt = |image: &str| record_pin(&dir, saved, &[("image", image)]).is_ok();
            let first = threads.spawn(move || attempt("first"));
            let second = threads.spawn(move || attempt("second"));
            assert_ne!(first.join().unwrap(), second.join().unwrap());
        });
        let current = &all(&dir)[0];
        assert!(matches!(current.get("image"), Some("first" | "second")));
        for (field, value) in [("key", "another"), ("installed", "2")] {
            let before = &all(&dir)[0];
            record_pin(&dir, before, &[(field, value)]).unwrap();
            assert!(record_pin(&dir, before, &[("image", "late")]).is_err());
            assert_eq!(all(&dir)[0].get("image"), current.get("image"));
        }
        let old = &all(&dir)[0];
        fs::remove_file(path(&dir, "0a")).unwrap();
        assert!(record_pin(&dir, old, &[("image", "late")]).is_err());
        assert!(all(&dir).is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_node_is_kept_by_its_serial_and_learns_what_comes_later() {
        let organization = std::env::temp_dir().join(format!("fleet-{}", std::process::id()));
        installed(&organization, "0a1b", "/dev/nvme0n1", "boot", None).unwrap();
        record(&organization, "0a1b", &[("address", "192.168.1.75:50000")]).unwrap();
        installed(
            &organization,
            "ff",
            "disk.img",
            "boot",
            Some("10.0.0.2:50000"),
        )
        .unwrap();
        assert!(record(&organization, "../x", &[]).is_err());
        let nodes = all(&organization);
        assert_eq!(
            nodes
                .iter()
                .map(|node| node.serial.as_str())
                .collect::<Vec<_>>(),
            ["0a1b", "ff"]
        );
        assert_eq!(nodes[0].get("address"), Some("192.168.1.75:50000"));
        assert_eq!(nodes[0].get("disk"), Some("/dev/nvme0n1"));
        assert!(nodes[0].get("installed").is_some());
        fs::remove_dir_all(&organization).unwrap();
    }
}
