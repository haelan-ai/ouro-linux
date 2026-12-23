// SPDX-License-Identifier: MPL-2.0

//! The Foundation. A definition can name an earlier definition. Neither
//! the name nor the relationship is a grant. The caller supplies the
//! authority for each admission and each read independently.
//!
//! The ordered catalog is the executable counterpart of Definitions.lean.
//! The standard library is one input to it. There is no privileged insert.

use std::collections::BTreeMap;

// Use the same definitions and calculations as any other system.
// The protocol translates its own addresses and observations at the edge.
pub use systems::foundation::counter;
pub use systems::foundation::{
    Behavior, Category, Definition as Entry, Key as TermKey, Vocabulary,
    declaration::{Definition, Key, address},
};
pub use systems::library;
mod field;
mod measurement;
pub use systems::foundation::{Comparison, contract, investigation};
pub mod standard;
pub use counter::per_second;
pub use measurement::{Count, window_rate};

/// Declare subjects once. The standard library supplies the vocabulary.
/// These constants are addresses only. The writer still takes each
/// collection through the store's normal schema and grant checks.
#[macro_export]
macro_rules! kind {
    ( $subject:literal { $( $facet:ident => $vis:vis $binding:ident ),+ $(,)? }) => {
        $(
            $vis const $binding: &str = {
                let ty = concat!($subject, ".", stringify!($facet));
                assert!($crate::names::is_type(ty), "expected namespace.Kind.vN");
                assert!($crate::foundation::standard::behavior(stringify!($facet)).is_some(),
                    "unknown standard facet");
                ty
            };
        )+
    };
}

/// The compiler keeps the author's static declarations for exact matching.
/// Its vocabulary is also the store's starting point at bootstrap.
#[derive(Default, Clone, Debug, PartialEq, Eq)]
pub struct Catalog {
    declarations: BTreeMap<Key, Definition>,
    vocabulary: Option<Vocabulary>,
}
pub type View<'a> = (&'a str, Vec<(Key, &'a str)>);

impl Catalog {
    pub fn vocabulary(&self) -> Option<&Vocabulary> {
        self.vocabulary.as_ref()
    }

    /// Return a new snapshot. A refused batch never leaves a partial library.
    pub fn extend(
        &self,
        definitions: &[Definition],
        granted: impl Fn(Key) -> bool,
    ) -> Result<Self, String> {
        if definitions.is_empty() {
            return Ok(self.clone());
        }
        // Evaluate the external grant once per proposed key. The set of
        // approved editions remains distinct from the submitted batch.
        let mut approved = std::collections::BTreeSet::new();
        let mut batch = Vec::with_capacity(definitions.len());
        for &item in definitions {
            if !granted(item.key) {
                return Err(format!("no grant to publish {}", item.key.address()));
            }
            approved.insert(TermKey::from(item.key));
            batch.push(
                item.candidate()
                    .ok_or_else(|| format!("invalid definition {}", item.key.address()))?,
            );
        }
        let authorized = |key: &TermKey| approved.contains(key);
        let vocabulary = match &self.vocabulary {
            None => Vocabulary::bootstrap(&batch, authorized),
            Some(current) => current.extend(&batch, authorized),
        }
        .ok_or("invalid, reordered or conflicting definition batch")?;
        let mut declarations = self.declarations.clone();
        declarations.extend(definitions.iter().map(|d| (d.key, *d)));
        Ok(Self {
            vocabulary: Some(vocabulary),
            declarations,
        })
    }

    /// Filter before projecting, including the references. No dangling
    /// placeholders or counts describe what this reader cannot see.
    pub fn view(&self, key: Key, read: impl Fn(Key) -> bool) -> Option<View<'static>> {
        if !read(key) {
            return None;
        }
        let item = self.declarations.get(&key)?;
        Some((
            item.description,
            item.dependencies()
                .iter()
                .filter(|k| read(**k))
                .map(|k| (*k, self.declarations[k].description))
                .collect(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Category::{Quantity, Unit};
    crate::library! { GARDEN in "garden" {
        NECTAR: "nectar", 1, Quantity, "Volume of nectar per flower", [];
        DROP: "drop", 1, Unit, "One calibrated drop", [NECTAR.key];
    }}
    #[test]
    fn only_the_supplied_grant_and_earlier_definitions_count() {
        let base = Catalog::default()
            .extend(standard::ALL, |k| k.namespace == "foundation")
            .unwrap();
        assert!(base.extend(GARDEN, |k| k == NECTAR.key).is_err());
        assert!(base.extend(&[DROP], |_| true).is_err());
        let after = base.extend(GARDEN, |k| k.namespace == "garden").unwrap();
        assert!(after.extend(GARDEN, |_| true).is_err());
        assert!(
            after
                .extend(
                    &[Definition {
                        description: "another meaning",
                        ..standard::ACTION
                    }],
                    |_| true
                )
                .is_err()
        );
        assert_eq!(
            after.view(DROP.key, |k| k == DROP.key),
            Some((DROP.description, vec![]))
        );
        assert_eq!(
            after.view(DROP.key, |_| true),
            Some((DROP.description, vec![(NECTAR.key, NECTAR.description)]))
        );
        assert_eq!(after.view(DROP.key, |k| k == NECTAR.key), None);
        assert_eq!(base.view(NECTAR.key, |_| true), None);
        for item in standard::ALL {
            assert_eq!(
                base.view(item.key, |_| true),
                after.view(item.key, |_| true)
            );
        }
    }
    #[test]
    fn the_standard_library_takes_the_same_path() {
        assert!(Catalog::default().extend(standard::ALL, |_| false).is_err());
        let wrong = Definition {
            category: Unit,
            ..NECTAR
        };
        assert!(Catalog::default().extend(&[wrong], |_| true).is_err());
        assert!(
            Catalog::default()
                .extend(
                    &[Definition {
                        uses: DROP.uses,
                        ..NECTAR
                    }],
                    |_| true
                )
                .is_err()
        );
    }
}
