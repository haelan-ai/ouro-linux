// SPDX-License-Identifier: MPL-2.0

//! What nodes hand out once, kept: each secret cli fetches (a node's
//! recovery phrase) goes into the organization's `secrets/<node>/<type>/<id>`,
//! sealed with the rest when the organization is, so a cleared screen
//! never loses it. Written before it's shown; the newest replaces an older
//! one of the same record, which no longer opens anything. A node is named
//! by its certificate's serial where the organization knows it, else by
//! the address it was reached at.

use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use store::Key;

use crate::{fleet, organization};

/// The folder in an organization's that holds what nodes handed out.
pub const SECRETS: &str = "secrets";

/// What names the node at `address` among the organization's.
pub fn node_name(organization: &Path, address: &str) -> String {
    fleet::all(organization)
        .into_iter()
        .find(|node| node.get("address") == Some(address))
        .map(|node| node.serial)
        .unwrap_or_else(|| address.replace('/', "_"))
}

/// Keeps `spec`, the secret `key` that `node`, reached at `address`,
/// handed out.
pub fn keep(
    organization: &Path,
    node: &str,
    address: &str,
    key: &Key,
    spec: &[u8],
) -> Result<(), String> {
    let path = organization
        .join(SECRETS)
        .join(node)
        .join(&key.r#type)
        .join(&key.id);
    let when = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs())
        .unwrap_or_default();
    let mut text = format!("fetched={when}\nfrom={address}\n").into_bytes();
    text.extend(spec);
    organization::write(&path, &text, true).map_err(|err| format!("{}: {err}", path.display()))
}

/// Every secret kept, as `(node, type/id, text)`.
pub fn all(organization: &Path) -> Vec<(String, String, String)> {
    let root = organization.join(SECRETS);
    let mut kept = Vec::new();
    for node in organization::list(&root) {
        for r#type in organization::list(&root.join(&node)) {
            for id in organization::list(&root.join(&node).join(&r#type)) {
                let path = root.join(&node).join(&r#type).join(&id);
                if let Ok(text) = organization::read_to_string(&path) {
                    kept.push((node.clone(), format!("{type}/{id}"), text));
                }
            }
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_is_kept_by_node_and_record_and_replaced_by_a_newer() {
        let organization = std::env::temp_dir().join(format!("secrets-{}", std::process::id()));
        let key = Key::new("trust", "trust.Recovery.v1.secret", "default");
        keep(
            &organization,
            "0a1b",
            "10.0.0.2:50000",
            &key,
            b"phrase=ABCD\n",
        )
        .unwrap();
        keep(
            &organization,
            "0a1b",
            "10.0.0.2:50000",
            &key,
            b"phrase=EFGH\n",
        )
        .unwrap();
        let kept = all(&organization);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].0, "0a1b");
        assert_eq!(kept[0].1, "trust.Recovery.v1.secret/default");
        assert!(kept[0].2.ends_with("from=10.0.0.2:50000\nphrase=EFGH\n"));
        assert_eq!(node_name(&organization, "10.0.0.9:50000"), "10.0.0.9:50000");
        std::fs::remove_dir_all(&organization).unwrap();
    }
}
