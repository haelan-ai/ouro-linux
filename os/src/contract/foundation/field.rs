// SPDX-License-Identifier: MPL-2.0

//! A meaning can refine an earlier meaning. Comparison is a separate
//! contract. Neither the field name nor its representation decides it.

use super::{Catalog, Definition, Key, standard};

use super::Comparison;

impl Catalog {
    pub fn comparison(&self, comparison: Comparison) -> Result<Definition, String> {
        let definition = comparison.definition();
        if self.declarations.get(&definition.key) == Some(&definition)
            && matches!(definition.dependencies(), [root] if self.declarations.get(root).is_some_and(|d| self.nature(*d) == Ok(*d)))
        {
            Ok(definition)
        } else {
            Err(format!("missing comparison {}", definition.key.address()))
        }
    }

    /// Visible prefix of a chain of definitions. Stop at an unreadable
    /// entry or a branch. Never bypass a hidden step to show its parent.
    pub fn lineage(&self, mut key: Key, read: impl Fn(Key) -> bool) -> Vec<Key> {
        let mut path = Vec::new();
        while read(key) {
            let Some(item) = self.declarations.get(&key) else {
                break;
            };
            path.push(key);
            let [parent] = item.dependencies() else { break };
            key = *parent;
        }
        path
    }

    /// Resolve a chain of refinements using the admitted versions only.
    /// Each step points strictly backward in the catalog's insertion order.
    pub fn nature(&self, supplied: Definition) -> Result<Definition, String> {
        let invalid = || {
            format!(
                "{} needs a declared fact or measurement",
                supplied.key.address()
            )
        };
        if self.declarations.get(&supplied.key) != Some(&supplied) {
            return Err(invalid());
        }
        let root = self
            .vocabulary()
            .and_then(|v| v.nature(&supplied.key.into()))
            .ok_or_else(invalid)?;
        [standard::FACT, standard::READING]
            .into_iter()
            .find(|d| super::TermKey::from(d.key) == root)
            .ok_or_else(invalid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::foundation::Category;

    crate::library! { GARDEN in "garden" {
        STEM: "stem", 1, Category::Nature, "A stem label.", [standard::IDENTIFIER.key];
        FLOWER: "flower", 1, Category::Nature, "A label for a flowering stem.", [STEM.key];
        HEIGHT: "height", 1, Category::Nature, "The height above the soil.", [standard::READING.key];
    }}

    crate::library! { FLORIST in "florist" {
        BOUQUET: "bouquet", 1, Category::Nature, "The stem used as a label for a bouquet.", [STEM.key];
    }}

    #[test]
    fn lineage_across_libraries() {
        let garden = standard::catalog()
            .extend(GARDEN, |k| k.namespace == "garden")
            .unwrap();
        let old = garden
            .extend(FLORIST, |k| k.namespace == "florist")
            .unwrap();
        assert!(
            old.extend(
                &[Definition {
                    uses: HEIGHT.uses,
                    ..STEM
                }],
                |_| true
            )
            .is_err()
        );
        let next = Definition {
            key: Key::new("garden", "stem", 2),
            uses: &[standard::FACT.key],
            ..STEM
        };
        let later = old.extend(&[next], |k| k.namespace == "garden").unwrap();
        let path = [
            BOUQUET.key,
            STEM.key,
            standard::IDENTIFIER.key,
            standard::FACT.key,
        ];
        let mut report = String::from("grants\tbefore\tafter\n");
        let mut restrictions = 0;
        for mask in 0..16 {
            let visible = |grants: usize, k: Key| {
                path.iter()
                    .position(|&v| v == k)
                    .is_some_and(|i| grants & (1 << i) != 0)
            };
            let before = old.lineage(BOUQUET.key, |k| visible(mask, k));
            for reduced in (0..16).filter(|m| m & mask == *m) {
                let after = later.lineage(BOUQUET.key, |k| visible(reduced, k));
                assert!(before.starts_with(&after));
                restrictions += 1;
            }
            let lineage = |catalog: &Catalog| {
                let chain = catalog.lineage(BOUQUET.key, |k| visible(mask, k));
                assert_eq!(chain, path[..(mask as u32).trailing_ones() as usize]);
                chain
                    .iter()
                    .map(|k| format!("{}.{}", k.namespace, k.id()))
                    .collect::<Vec<_>>()
                    .join(",")
            };
            report.push_str(&format!("{mask}\t{}\t{}\n", lineage(&old), lineage(&later)));
        }
        assert_eq!(restrictions, 81);
        if let Some(out) = std::env::var_os("LINEAGE_OUT") {
            std::fs::write(out, report).unwrap();
        }
    }

    #[test]
    fn only_admitted_definitions_can_refine_an_observation() {
        let base = Catalog::default().extend(standard::ALL, |_| true).unwrap();
        assert!(base.nature(FLOWER).is_err());
        assert!(base.extend(GARDEN, |k| k != STEM.key).is_err());
        let garden = base.extend(GARDEN, |k| k.namespace == "garden").unwrap();
        assert_eq!(garden.nature(FLOWER).unwrap(), standard::FACT);
        assert_eq!(garden.nature(HEIGHT).unwrap(), standard::READING);
        assert!(
            garden
                .nature(Definition {
                    uses: HEIGHT.uses,
                    ..FLOWER
                })
                .is_err()
        );
        for uses in [
            &[standard::GRANT.key][..],
            &[standard::READING.key, standard::FACT.key][..],
            &[STEM.key][..],
        ] {
            assert!(
                base.extend(&[Definition { uses, ..STEM }], |_| true)
                    .is_err()
            );
        }
        assert_eq!(garden.nature(standard::IDENTIFIER).unwrap(), standard::FACT);
        let path = [
            FLOWER.key,
            STEM.key,
            standard::IDENTIFIER.key,
            standard::FACT.key,
        ];
        for (i, hidden) in path.iter().enumerate() {
            assert_eq!(garden.lineage(FLOWER.key, |k| k != *hidden), path[..i]);
        }
        assert!(
            garden
                .extend(
                    &[Definition {
                        uses: HEIGHT.uses,
                        ..STEM
                    }],
                    |_| true
                )
                .is_err()
        );
        assert_eq!(garden.lineage(FLOWER.key, |_| true), path);
    }
}
