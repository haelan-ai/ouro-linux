// SPDX-License-Identifier: MPL-2.0

//! A schema answers two different questions. Can this representation
//! carry the fields? Do the meanings they cite actually agree? A codec
//! answers the first question. Both the Engine and an outside publisher
//! submit the same record here for the second.
//!
//! An accepted contract is evidence about a description. It contains
//! no credential and cannot claim a collection.
use super::{
    Address, Behavior, Catalog, Category, Comparison, Key, Record, Vocabulary,
    definitions::description, record::names, standard,
};
use std::collections::BTreeSet;

/// What a field says about a value. A host can also have unclassified
/// fields. An unclassified field cannot cite an arbitrary definition.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Meaning {
    /// No claim about the meaning of this field.
    Unspecified,
    /// A fact or one of its refinements.
    Fact(Key),
    /// An observation, assertion or hypothesis, including a refinement.
    Statement(Key),
    /// A quantity. Its record's behavior distinguishes a reported
    /// measurement from a configured target in the same unit.
    Measurement {
        /// The exact measurement or a refinement.
        nature: Key,
        /// An admitted unit, if one was supplied.
        unit: Option<Key>,
        /// Require a unit whose quantity is the standard event count.
        counter: bool,
    },
}

impl Meaning {
    pub(super) fn nature(&self) -> Option<&Key> {
        match self {
            Self::Unspecified => None,
            Self::Fact(key) | Self::Statement(key) | Self::Measurement { nature: key, .. } => {
                Some(key)
            }
        }
    }

    pub(super) fn unit(&self) -> Option<&Key> {
        match self {
            Self::Measurement { unit, .. } => unit.as_ref(),
            _ => None,
        }
    }
}

/// The semantic part of a field, independent of its encoding.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Binding {
    /// The name within this layout.
    pub name: String,
    /// The role of the value in the description.
    pub meaning: Meaning,
    /// Whether a difference signals a change.
    pub comparison: Option<Comparison>,
}

/// The common part of a schema. The enclosing [Record] gives it the
/// address of the schema and fixes the exact type it describes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Contract {
    /// The purpose supplied by its author.
    pub description: String,
    /// The behavior supplied by the writer's operation.
    pub behavior: Behavior,
    /// The exact facet supplied by the declaration. An unbound record
    /// asserts no facet. Its name alone cannot supply that assertion.
    pub facet: Option<Key>,
    /// Preserve declaration order and duplicates until validation.
    pub fields: Vec<Binding>,
}

/// A checked description. The constructor is private. A writer must
/// still acquire the exact collection before publishing this record.
///
/// ```compile_fail
/// fn bypass(r: ouro::Record<ouro::foundation::contract::Contract>) {
///     let _ = ouro::foundation::contract::Resolved(r);
/// }
/// ```
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Resolved(Record<Contract>);

impl Resolved {
    /// The description and the exact type checked with it.
    pub fn record(&self) -> &Record<Contract> {
        &self.0
    }
}

/// A refusal describes a requirement without distinguishing an invisible
/// definition from a nonexistent one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Invalid {
    /// The proposed description is missing or ambiguous.
    Description,
    /// The behavior and the facet's declared contract disagree.
    Facet,
    /// An unknown, inaccessible or incompatible meaning.
    Meaning,
    /// A missing, incompatible or inaccessible unit.
    Unit,
    /// A missing, incompatible or inaccessible comparison.
    Comparison,
}

impl Contract {
    /// Describe a type. An explicit standard facet selects a contract
    /// to check against the independent behavior supplied by the host.
    pub fn describe(self, ty: &str) -> Record<Self> {
        Record {
            address: Address::new(standard::SCHEMA, ty),
            fields: self,
        }
    }
}

impl Vocabulary {
    /// Resolve every reference under current visibility. The host keeps
    /// the resulting evidence together with the original encoded layout.
    pub fn resolve(
        &self,
        proposed: Record<Contract>,
        visible: impl Fn(&Key) -> bool,
    ) -> Result<Resolved, Invalid> {
        self.catalog()
            .resolve(proposed, |key| self.available(key, &visible))
    }
}

impl Catalog {
    // Every relation tested here describes a meaning. In particular,
    // satisfying a facet never implies the author may write a record.
    pub(super) fn resolve(
        &self,
        proposed: Record<Contract>,
        visible: impl Fn(&Key) -> bool,
    ) -> Result<Resolved, Invalid> {
        let ty = proposed.address.id.as_str();
        let body = &proposed.fields;
        if proposed.address.type_name != standard::SCHEMA || !description(&body.description) {
            return Err(Invalid::Description);
        }
        let suffix = names::versioned(ty).and_then(|parts| parts.3);
        if let Some(key) = &body.facet
            && (!super::record::valid_type(ty)
                || suffix != Some(key.name.as_str())
                || !visible(key)
                || !self
                    .get(key)
                    .is_some_and(|term| term.category == Category::Facet(body.behavior)))
        {
            return Err(Invalid::Facet);
        }
        let mut names = BTreeSet::new();
        for field in &body.fields {
            if field.name.trim().is_empty() || !names.insert(&field.name) {
                return Err(Invalid::Description);
            }
            let (nature, expected) = match &field.meaning {
                Meaning::Unspecified if field.comparison.is_none() => continue,
                Meaning::Unspecified => return Err(Invalid::Meaning),
                Meaning::Fact(key) => (key, standard::fact()),
                Meaning::Statement(key) => {
                    let root = self.nature(key).ok_or(Invalid::Meaning)?;
                    let form = super::Form::from_root(&root).ok_or(Invalid::Meaning)?;
                    if form == super::Form::Observation && body.behavior != Behavior::Observation {
                        return Err(Invalid::Meaning);
                    }
                    (key, root)
                }
                Meaning::Measurement {
                    nature,
                    unit,
                    counter,
                } => {
                    let valid = match unit {
                        Some(key) if visible(key) => {
                            if *counter {
                                self.counts_events(key)
                            } else {
                                self.quantity(key).is_some()
                            }
                        }
                        None => !*counter,
                        _ => false,
                    };
                    if !valid {
                        return Err(Invalid::Unit);
                    }
                    (nature, standard::measurement())
                }
            };
            if !visible(nature) || self.nature(nature) != Some(expected) {
                return Err(Invalid::Meaning);
            }
            let policy = field.comparison.ok_or(Invalid::Comparison)?;
            let key = policy.key();
            if !visible(&key)
                || !self
                    .get(&key)
                    .is_some_and(|term| term.category == Category::Comparison(policy))
            {
                return Err(Invalid::Comparison);
            }
        }
        Ok(Resolved(proposed))
    }
}
