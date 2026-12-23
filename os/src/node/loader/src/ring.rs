// SPDX-License-Identifier: MPL-2.0

//! Which ring buffer a `wait` is for: one of the asking plugin's own, by
//! name, or none, said in words. Apart from the kernel's calls, so it is
//! tested on the host.

use std::collections::BTreeMap;

/// The ring `asked` names among `rings`, the asking plugin's own ring
/// buffers, or why not.
pub fn its<'a, T>(rings: &'a BTreeMap<String, T>, asked: &str) -> Result<&'a T, String> {
    rings.get(asked.trim()).ok_or_else(|| refused(asked))
}

/// Why a wait on `asked` is refused.
pub fn refused(asked: &str) -> String {
    format!(
        "{} isn't one of its ring buffers: a wait is only on its own probes' rings",
        asked.trim()
    )
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    /// A wait is only on one of the asking plugin's own rings: another
    /// map, another plugin's ring, or no name is refused, in words.
    #[test]
    fn a_wait_is_only_on_its_own_rings() {
        let rings: BTreeMap<String, u32> = [("EVENTS".to_owned(), 1)].into();
        assert_eq!(super::its(&rings, "EVENTS"), Ok(&1));
        for other in ["COUNTS", "OTHERS_EVENTS", ""] {
            let refused = super::its(&rings, other).unwrap_err();
            assert!(
                refused.contains("isn't one of its ring buffers"),
                "{refused}"
            );
        }
    }
}
