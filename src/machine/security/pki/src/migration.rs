// SPDX-License-Identifier: MPL-2.0

//! SCHEDULED FOR REMOVAL: the migration window from the nine permission
//! words to letters and a reach (decided by the designer, 2026-12-15).
//!
//! A certificate issued before the access model carries the old words
//! (`read`, `apply`, `apply:<scope>`, `power`, `upgrade`, `generate`,
//! `recovery`, `probe`, `reset`, `purge`). While the window lasts, a node
//! reads each as what it meant in the new spelling, so the nodes and
//! credentials of before can be upgraded and issued again; nothing else
//! accepts them, and ouro issues none.
//!
//! A signer certificate without the permissions extension holds no
//! permission; that part of the window is closed.
//!
//! To close the window: delete this file, its `mod` line in `lib.rs` and
//! the one call in `permissions`. Nothing else names it.

/// What the old word `permission` meant, in the new spelling; `None` for
/// anything else, which is read as it is.
pub fn translate(permission: &str) -> Option<Vec<String>> {
    let new: &[&str] = match permission {
        "read" => &["r"],
        "apply" => &["w"],
        "power" => &["x:node.Reboot", "x:node.Shutdown"],
        "upgrade" => &["x:boot.Upgrade"],
        "generate" => &["x:inference.Generation"],
        "recovery" => &["r:trust.Recovery", "x:trust.Rotation"],
        "probe" => &["x:network.Offer"],
        "reset" => &["x:network.Reset"],
        "purge" => &["x:inference.Purge"],
        _ => {
            let scope = permission.strip_prefix("apply:")?;
            return Some(vec![format!("w:{scope}")]);
        }
    };
    Some(new.iter().map(|p| (*p).to_owned()).collect())
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_old_word_reads_as_it_meant() {
        assert_eq!(super::translate("read"), Some(vec!["r".to_owned()]));
        assert_eq!(
            super::translate("apply:network"),
            Some(vec!["w:network".to_owned()])
        );
        assert_eq!(
            super::translate("power"),
            Some(vec![
                "x:node.Reboot".to_owned(),
                "x:node.Shutdown".to_owned()
            ])
        );
        assert_eq!(super::translate("rw:network"), None);
        let certificate_words = ["read", "apply:inference.Model", "upgrade"];
        let read: Vec<String> = certificate_words
            .iter()
            .flat_map(|word| super::translate(word).unwrap())
            .collect();
        assert!(crate::may(
            &read,
            'w',
            "inference.Model.v1.configuration",
            crate::Class::Config
        ));
        assert!(crate::may(
            &read,
            'x',
            "boot.Upgrade.v1.action",
            crate::Class::Intent
        ));
        assert!(!crate::may(
            &read,
            'w',
            "network.Link.v1.configuration",
            crate::Class::Config
        ));
    }
}
