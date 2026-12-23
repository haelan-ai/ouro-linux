// SPDX-License-Identifier: MPL-2.0

//! The same declaration path for a library shipped in the release and
//! one supplied by another component. The store verifies the writer's
//! right to the entire declared collection before accepting any rows.

use crate::schema::{About, Described, Nature, Observed, Shape};
pub use protocol::{foundation::*, kind, library};
use store::{Collection, client::Client};

// A platform can add vocabulary without changing the portable library.
library! { pub UNITS in "foundation" {
    PACKETS: "packets", 1, Category::Unit, "Packets counted by an interface.", [standard::COUNT.key];
    INTERRUPTS: "interrupts", 1, Category::Unit, "Interrupts counted by a device.", [standard::COUNT.key];
    RESTARTS: "restarts", 1, Category::Unit, "Restarts counted since the current boot.", [standard::COUNT.key];
}}

pub fn distribution() -> Vec<Definition> {
    [standard::ALL, UNITS].concat()
}

/// Compile the distribution once per process. The publisher and the state
/// service must agree even before either can reach the other.
fn distribution_catalog() -> Result<&'static Catalog, &'static str> {
    static CATALOG: std::sync::OnceLock<Result<Catalog, String>> = std::sync::OnceLock::new();
    CATALOG
        .get_or_init(|| {
            Catalog::default().extend(&distribution(), |key| {
                key.namespace == standard::COUNT.key.namespace
            })
        })
        .as_ref()
        .map_err(String::as_str)
}

/// Only a complete, admitted language can start the state service.
pub fn bootstrap() -> Result<&'static Vocabulary, &'static str> {
    distribution_catalog()?
        .vocabulary()
        .ok_or("the distribution supplied no vocabulary")
}

pub fn catalog() -> &'static Catalog {
    distribution_catalog().expect("valid distribution vocabulary")
}

const FIELDS: &[Observed] = &[
    Observed {
        name: "category",
        shape: Shape::Text,
        nature: Nature::Defined(standard::IDENTIFIER, Comparison::Change),
        description: "the role of this definition",
    },
    Observed {
        name: "description",
        shape: Shape::Text,
        nature: Nature::Defined(standard::EXPLANATION, Comparison::Change),
        description: "what this definition means",
    },
    Observed {
        name: "behavior",
        shape: Shape::Text,
        nature: Nature::Fact,
        description: "the contract a term describes, independent of any caller's grants",
    },
    Observed {
        name: "uses",
        shape: Shape::List(&Shape::Text),
        nature: Nature::Fact,
        description: "earlier definitions this one uses",
    },
];

fn described(ty: &'static str) -> Described {
    Described::new(ty, "a versioned definition in the writer's library", FIELDS)
        .linked(&[("uses", "record")])
}

fn row(schema: &Described, item: &Definition, source: &str) -> store::Written {
    let mut values = vec![
        (schema.field("category"), item.category.name().to_owned()),
        (schema.field("description"), item.description.to_owned()),
    ];
    if !item.category.contract().is_empty() {
        values.push((
            schema.field("behavior"),
            item.category.contract().to_owned(),
        ));
    }
    for key in item.dependencies() {
        values.push((schema.field("uses"), key.address()));
    }
    schema.write(&values, source)
}

/// Preflight all records before claiming the collection. A library can
/// reuse a previously admitted vocabulary. Do not publish a private
/// dependency in a more widely readable collection.
pub fn publish(
    writer: &mut Client,
    ty: &'static str,
    source: &str,
    base: &Catalog,
    definitions: &[Definition],
) -> Result<Catalog, String> {
    let namespace = store::names::namespace(ty);
    let checked = base.extend(definitions, |key| key.collection() == ty)?;
    let schema = described(ty);
    let collection = Collection::new(namespace, ty);
    writer
        .claim_described(
            &[collection],
            &schema.published(&[(About::Library, "yes")], &[]),
        )
        .map_err(|e| e.to_string())?;
    for item in definitions {
        let key = store::Key::new(namespace, ty, &item.key.id());
        let spec = row(&schema, item, source);
        match writer.get(&key).map_err(|e| e.to_string())? {
            Some(old) if old.spec != spec.to_bytes() => {
                return Err(format!("definition {key} already exists"));
            }
            Some(_) => {}
            None => {
                writer.create(key, spec).map_err(|e| e.to_string())?;
            }
        }
    }
    Ok(checked)
}

#[cfg(test)]
mod tests {
    use super::*;
    library! { GARDEN in "garden" {
        LABEL: "label", 1, Category::Nature, "A stem label.", [standard::IDENTIFIER.key];
    }}
    library! { FLORIST in "florist" {
        TAG: "tag", 1, Category::Nature, "The stem identifying a bouquet.", [LABEL.key];
    }}
    library! { UNITS_FOR_TEST in "garden.units" {
        DROPS: "drops", 1, Category::Unit, "Drops counted.", [standard::COUNT.key];
    }}

    fn install(store: &store::Store, ty: &'static str, item: Definition) -> store::Writer {
        let writer = store.writer();
        let schema = described(ty);
        let namespace = item.key.namespace;
        store
            .claim_described(
                writer,
                &[Collection::new(namespace, ty)],
                &schema.published(&[(About::Library, "yes")], &[]),
            )
            .unwrap();
        store
            .create(
                writer,
                store::Key::new(namespace, ty, &item.key.id()),
                row(&schema, &item, "program"),
            )
            .unwrap();
        writer
    }

    #[test]
    fn schema_admission() {
        use std::fmt::Write;
        // Build raw claims independently of the schema compiler. A custom
        // writer can supply a name and version its own catalog never held.
        let meaning = |key: Key, nature: &str| {
            format!(
                "  - name: stem\n    type: text\n    description: stem label\n    value: {nature}\n    meaning: {}\n",
                key.address()
            )
        };
        let unit = |key: Key| {
            format!(
                "  - name: total\n    type: integer\n    description: total observed\n    value: measurement\n    unit: {}\n    unit-definition: {}\n",
                key.name,
                key.address()
            )
        };
        let chain = meaning(TAG.key, "fact");
        let count = unit(DROPS.key);
        let cases = [
            ("bootstrap", meaning(standard::IDENTIFIER.key, "fact")),
            ("chain", chain.clone()),
            ("wrong-root", meaning(TAG.key, "measurement")),
            (
                "next-meaning",
                meaning(
                    Key {
                        version: 2,
                        ..TAG.key
                    },
                    "fact",
                ),
            ),
            ("unit", count.clone()),
            (
                "next-unit",
                unit(Key {
                    version: 2,
                    ..DROPS.key
                }),
            ),
            ("wrong-category", unit(LABEL.key)),
            ("distribution", unit(PACKETS.key)),
            ("together", format!("{chain}{count}")),
        ];
        let mut table = String::from("distribution\tactive\twriter\tcase\tadmitted\n");
        let mut accepted = 0;
        for distribution in [false, true] {
            for mask in 0..8 {
                let db = if distribution {
                    store::Store::with_bootstrap([], catalog())
                } else {
                    store::Store::new()
                };
                let writers = [
                    install(&db, "garden.Definition.v1.definition", LABEL),
                    install(&db, "florist.Definition.v1.definition", TAG),
                    install(&db, "garden.units.Definition.v1.definition", DROPS),
                ];
                for (bit, owner) in writers.into_iter().enumerate() {
                    if mask & (1 << bit) == 0 {
                        db.release(owner);
                    }
                }
                let collection = [Collection::new("flowers", "flowers.Vase.v1.state")];
                for writer in [false, true] {
                    let other = db.writer();
                    if !writer {
                        db.claim_described(other, &collection, "description: already held\n")
                            .unwrap();
                    }
                    for (name, fields) in &cases {
                        let author = db.writer();
                        let schema = format!("description: vase\nfields:\n{fields}");
                        let ok = db.claim_described(author, &collection, &schema).is_ok();
                        accepted += usize::from(ok);
                        writeln!(table, "{distribution}\t{mask}\t{writer}\t{name}\t{ok}").unwrap();
                        db.release(author);
                    }
                    db.release(other);
                }
            }
        }
        assert_eq!(accepted, 38);
        if let Some(file) = std::env::var_os("ADMISSION_OUT") {
            std::fs::write(file, table).unwrap();
        }
    }

    #[test]
    fn a_contributor_uses_the_same_field_compiler_and_store_as_the_distribution() {
        const FIELDS: &[Observed] = &[Observed {
            name: "stem",
            shape: Shape::Text,
            nature: Nature::Defined(TAG, Comparison::Sample),
            description: "the label on this stem",
        }];
        let ty = "florist.Bouquet.v1.state";
        let schema = Described::new(ty, "a bouquet", FIELDS);
        let base = catalog();
        assert!(schema.published_in(base, &[], &[]).is_err());
        assert!(base.extend(FLORIST, |_| true).is_err());
        let garden = base.extend(GARDEN, |k| k.namespace == "garden").unwrap();
        assert!(garden.extend(FLORIST, |k| k.namespace == "garden").is_err());
        let both = garden
            .extend(FLORIST, |k| k.namespace == "florist")
            .unwrap();
        let fields = schema.published_in(&both, &[], &[]).unwrap();
        assert!(fields.contains(&TAG.key.address()));
        let parsed = store::Read::declaration(fields.as_bytes()).unwrap();
        assert!(store::described::samples(&parsed).contains("stem"));
        assert!(store::described::measured(&parsed).is_empty());
        let store = store::Store::new();
        let collection = [Collection::new("florist", ty)];
        let writer = store.writer();
        for invalid in [
            fields.replace("compare: sample", "compare: ignore"),
            fields.replace(&TAG.key.address(), &standard::READING.key.address()),
            fields.replace(
                &TAG.key.address(),
                "florist.Definition.v1.definition/tag.v0",
            ),
            fields.replace("value: fact", "value: measurement\n    value: fact"),
            format!("{}{}", fields, &fields[fields.find("  - name:").unwrap()..]),
        ] {
            assert!(
                store
                    .claim_described(writer, &collection, &invalid)
                    .is_err(),
                "{invalid}"
            );
        }
        // A caller can hand the store raw YAML. Local compilation alone
        // cannot satisfy a reference the store has never admitted.
        assert!(store.claim_described(writer, &collection, &fields).is_err());
        install(&store, "garden.Definition.v1.definition", LABEL);
        install(&store, "florist.Definition.v1.definition", TAG);
        store.claim_described(writer, &collection, &fields).unwrap();
        assert!(
            store
                .claim_described(store.writer(), &collection, &fields)
                .is_err()
        );
    }

    #[test]
    fn every_standard_definition_passes_the_store_and_links_to_earlier_records() {
        let store = store::Store::new();
        let writer = store.writer();
        let ty = "foundation.Definition.v1.definition";
        let schema = described(ty);
        let col = Collection::new("foundation", ty);
        store
            .claim_described(
                writer,
                std::slice::from_ref(&col),
                &schema.published(&[(About::Library, "yes")], &[]),
            )
            .unwrap();
        let definitions = distribution();
        Catalog::default()
            .extend(&definitions, |key| key.collection() == ty)
            .unwrap();
        for item in &definitions {
            for dependency in item.dependencies() {
                let key = store::Key::new(
                    dependency.namespace,
                    &dependency.collection(),
                    &dependency.id(),
                );
                assert!(store.get(&key).is_some());
            }
            let key = store::Key::new(item.key.namespace, ty, &item.key.id());
            store
                .create(writer, key.clone(), row(&schema, item, "program"))
                .unwrap();
            let spec = store.get(&key).unwrap().spec;
            assert_eq!(
                store::Read::of(&spec).get("description"),
                Some(item.description)
            );
        }
        assert_eq!(store.list(&col).len(), definitions.len());
    }
}

#[cfg(test)]
mod release_tests {
    use super::*;
    use store::{Key as RecordKey, Read, Store};

    #[test]
    fn bootstrap_and_the_later_publisher_must_agree_on_every_contract_and_link() {
        // Start the way a node does. The checked meanings exist here, but
        // the process that will publish them has yet to claim anything.
        let ty = "foundation.Definition.v1.definition";
        let collection = Collection::new("foundation", ty);
        let language = bootstrap().unwrap();
        let db = Store::from_vocabulary([], [collection.clone()], language).unwrap();
        assert!(!db.is_claimed(&collection));
        let schema = described(ty);
        let writer = db.writer();
        db.claim_described(
            writer,
            &[collection],
            &schema.published(&[(About::Library, "yes")], &[]),
        )
        .unwrap();
        for term in distribution() {
            let candidate = term.candidate().unwrap();
            assert_eq!(language.get(&candidate.key), Some(&candidate));
            let key = RecordKey::new(term.key.namespace, ty, &term.key.id());
            assert!(db.get(&key).is_none());
            let changed = Definition {
                description: "A different meaning.",
                ..term
            };
            assert!(
                db.create(writer, key.clone(), row(&schema, &changed, "publisher"))
                    .is_err()
            );
            db.create(writer, key.clone(), row(&schema, &term, "publisher"))
                .unwrap();
            let stored = db.get(&key).unwrap();
            let record = stored.record().unwrap();
            assert_eq!(record.address, candidate.key.address());
            let fields = Read::of(record.fields);
            let contract = candidate.category.contract();
            assert_eq!(
                fields.get("behavior"),
                (!contract.is_empty()).then_some(contract)
            );
            assert!(
                fields
                    .all("uses")
                    .eq(term.dependencies().iter().map(|key| key.address()))
            );
        }
    }

    #[test]
    fn a_quantity_written_in_shorthand_publishes_its_measurement_link() {
        let term = Definition {
            key: Key::new("garden", "volume", 1),
            category: Category::Quantity,
            uses: &[],
            description: "Amount of water.",
        };
        let ty = "garden.Definition.v1.definition";
        let result = row(&described(ty), &term, "publisher").to_bytes();
        assert!(
            Read::of(&result)
                .all("uses")
                .eq([standard::READING.key.address()])
        );
    }
}
