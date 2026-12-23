// SPDX-License-Identifier: MPL-2.0

//! Record type names. A namespace is a path of lowercase-initial words.
//! The first uppercase-initial word names the kind. Its version and
//! facets follow. A namespace path decides identity, never inheritance.

/// The virtual read target reserved for a namespace's conditions.
pub const CONDITIONS: &str = "Condition.v1.state";

// Both readers and writers use the language's parser. Virtual condition
// queries above belong to the protocol.
pub use systems::foundation::record::names::*;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_kind_and_its_facets_are_in_one_exact_namespace() {
        for ns in ["lab", "lab.tools", "lab.tools.remote"] {
            let name = format!("{ns}.Reading.v12.state.schema");
            assert_eq!(namespace(&name), ns);
            assert_eq!(kind(&name), "Reading");
            assert_eq!(qualified_kind(&name), format!("{ns}.Reading"));
            assert_eq!(family(&name), format!("{ns}.Reading.v12"));
            assert_eq!(scope(qualified_kind(&name)), ns);
            assert_eq!(scope(ns), ns);
            assert_eq!(namespace(&format!("{ns}.schema")), ns);
            assert_eq!(namespace(&format!("{ns}.*.v0")), ns);
            assert!(is_reach(ns));
            assert!(is_reach(qualified_kind(&name)));
            assert!(!is_reach(&name));
        }
    }
}
