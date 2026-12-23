// SPDX-License-Identifier: MPL-2.0

//! A host knows which declarations its release approved. Checking each
//! declaration independently cannot tell it that one went missing. Check
//! the complete set before making any participant available to the host.
//!
//! The approving party must authenticate the expected names and digests.
//! A list reconstructed from the files under inspection proves nothing
//! about missing files. The host must also propagate directory and file
//! errors and use a decoder that describes the supplied bytes.
use std::collections::btree_map::{BTreeMap, Entry};

/// Identity of a single declaration, over the exact bytes the decoder reads.
pub use crate::ring::sha256::sha256 as digest;

/// The complete set in name order. Callers cannot install a partially
/// decoded set or add entries after admission.
///
/// ```compile_fail
/// use ouro::ring::authority::inventory::Inventory;
/// let missing = Inventory::<String> { entries: Vec::new() };
/// ```
#[derive(Debug)]
pub struct Inventory<T> {
    entries: Vec<T>,
}

impl<T> Inventory<T> {
    /// Assemble a nonempty release. A participant with no rights is
    /// an ordinary entry. An absent participant is an error.
    pub fn check(
        expected: impl IntoIterator<Item = (String, [u8; 32])>,
        actual: impl IntoIterator<Item = (String, Vec<u8>)>,
        mut decode: impl FnMut(&str, &[u8]) -> Result<T, String>,
    ) -> Result<Self, String> {
        // Index by name before examining the supplied files. In particular,
        // two publishers cannot hide a duplicate by agreeing on its value.
        let mut pending = BTreeMap::new();
        for (name, hash) in expected {
            if name.is_empty() {
                return Err("an approved declaration has no name".into());
            }
            match pending.entry(name) {
                Entry::Vacant(slot) => {
                    slot.insert(hash);
                }
                Entry::Occupied(slot) => return Err(format!("{} was approved twice", slot.key())),
            }
        }
        if pending.is_empty() {
            return Err("the release declares no participants".into());
        }

        // Consume each expectation once. Retain the checked bytes until
        // every name is accounted for, even if decoding would be expensive.
        let mut checked = BTreeMap::new();
        for (name, bytes) in actual {
            let Some(hash) = pending.remove(&name) else {
                return Err(format!("unexpected or repeated declaration {name}"));
            };
            if digest(&bytes) != hash {
                return Err(format!("{name} differs from its approved declaration"));
            }
            checked.insert(name, bytes);
        }
        if let Some(name) = pending.keys().next() {
            return Err(format!("missing approved declaration {name}"));
        }

        // Decode the bytes we actually checked. Nothing reads the source
        // again between validation and deriving permissions.
        let entries = checked
            .into_iter()
            .map(|(name, bytes)| decode(&name, &bytes).map_err(|why| format!("{name}: {why}")))
            .collect::<Result<_, _>>()?;
        Ok(Self { entries })
    }

    /// Derive every assignment from this same snapshot.
    pub fn entries(&self) -> &[T] {
        &self.entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn admit(expected: &[&str], files: &[(&str, &[u8])]) -> Result<Inventory<String>, String> {
        Inventory::check(
            expected.iter().map(|name| (name.to_string(), digest(b""))),
            files
                .iter()
                .map(|(name, body)| (name.to_string(), body.to_vec())),
            |name, _| Ok(name.to_owned()),
        )
    }

    #[test]
    fn an_empty_grant_is_a_present_declaration() {
        let ok = admit(&["bed", "sky"], &[("sky", b""), ("bed", b"")]).unwrap();
        assert_eq!(ok.entries(), ["bed", "sky"]);
        assert!(admit(&["bed", "sky"], &[("sky", b"")]).is_err());
        assert!(admit(&["bed"], &[("bed", b"r")]).is_err());
        assert!(admit(&["bed"], &[("sky", b"")]).is_err());
        assert!(admit(&[], &[]).is_err());
        assert!(admit(&[""], &[("", b"")]).is_err());
    }

    #[test]
    fn neither_side_can_overwrite_a_duplicate() {
        assert!(admit(&["bed", "bed"], &[("bed", b"")]).is_err());
        assert!(admit(&["bed"], &[("bed", b""), ("bed", b"")]).is_err());
    }

    #[test]
    fn incomplete_input_never_reaches_the_decoder() {
        let expected = [("a".into(), digest(b"a")), ("b".into(), digest(b"b"))];
        let files = [("a".into(), vec![b'a'])];
        let result = Inventory::<()>::check(expected, files, |_, _| panic!("incomplete"));
        assert_eq!(result.unwrap_err(), "missing approved declaration b");
    }

    #[test]
    fn a_matching_digest_does_not_excuse_a_malformed_declaration() {
        let result = Inventory::<()>::check(
            [("a".into(), digest(b"?"))],
            [("a".into(), vec![b'?'])],
            |_, _| Err("unknown grant".into()),
        );
        assert_eq!(result.unwrap_err(), "a: unknown grant");
    }
}
