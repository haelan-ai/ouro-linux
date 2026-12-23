// SPDX-License-Identifier: MPL-2.0

//! An address selects one record. Its type includes a namespace, kind, version and
//! facet. Its ID selects a particular instance. A record pairs that address with
//! named values. Constructing one creates a proposal. Only admission can put it in
//! the Engine.
mod document;
mod name;
pub use document::{DEFAULT_ID, DocumentId};
pub use name::RecordName;
use name::write_name;
pub mod names;
mod storage;
pub(super) use names::{is_namespace as namespace, word};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
pub use storage::{Collection, ScopedAddress, Stored};

/// Names select data. A name alone can never authorize a change.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Address {
    /// Namespace, kind, version and facet, such as `garden.Valve.v1.configuration`.
    pub type_name: String,
    /// Identifies one record of this type.
    pub id: String,
}

impl Address {
    /// Build an address. Admission checks its spelling before accepting it.
    pub fn new(type_name: &str, id: &str) -> Self {
        Self {
            type_name: type_name.into(),
            id: id.into(),
        }
    }

    pub(crate) fn valid(&self) -> bool {
        valid_type(&self.type_name) && identifier(&self.id)
    }
}

pub(crate) fn identifier(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphanumeric())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

// A record needs an explicit facet and a canonical positive edition.
// A subject without a facet remains useful for browsing the collection.
pub(super) fn valid_type(s: &str) -> bool {
    names::is_type(s) && names::facet(s).is_some()
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_name(f, &self.type_name, &self.id)
    }
}

/// The interpreter's finite vocabulary. A layout describes a schema's own fields.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Shape {
    /// An owned string.
    Text,
    /// A yes or no value.
    Flag,
    /// A whole number greater than or equal to zero.
    Count,
    /// A set of directed links, each disclosed separately.
    Members,
    /// Labeled relationships to other records, independent of membership.
    References,
    /// The names and required shapes of a record's fields.
    Layout,
    /// Per-field restrictions on cumulative counts and their derived names.
    Counters,
}

/// Data supplied in one field of a record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Value {
    /// A string, such as the purpose of a room.
    Text(String),
    /// A Boolean, such as whether the valve should be open.
    Flag(bool),
    /// A nonnegative number. Its meaning comes from the schema.
    Count(u64),
    /// Addresses that a caller may traverse with the appropriate grants.
    Members(BTreeSet<Address>),
    /// Each reference is disclosed only with both endpoints and a link grant.
    References(BTreeMap<String, Address>),
    /// The complete field declaration of a schema.
    Layout(BTreeMap<String, Shape>),
    /// Each key identifies a source field in the corresponding layout.
    Counters(BTreeMap<String, super::Counter>),
}

impl Value {
    /// Return the shape that admission checks against the schema.
    pub fn shape(&self) -> Shape {
        match self {
            Self::Text(_) => Shape::Text,
            Self::Flag(_) => Shape::Flag,
            Self::Count(_) => Shape::Count,
            Self::Members(_) => Shape::Members,
            Self::References(_) => Shape::References,
            Self::Layout(_) => Shape::Layout,
            Self::Counters(_) => Shape::Counters,
        }
    }
}

/// An immutable description once admitted. Build a fresh value for each proposal.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Record<Fields = BTreeMap<String, Value>> {
    /// The exact destination of a proposed replacement.
    pub address: Address,
    /// All fields of the proposed record, including its membership links.
    pub fields: Fields,
}

impl Record {
    /// Begin a proposal with no field values.
    pub fn new(address: Address) -> Self {
        Self {
            address,
            fields: BTreeMap::new(),
        }
    }

    /// Set a field, replacing any earlier value for this name in the proposal.
    pub fn with(mut self, name: &str, value: Value) -> Self {
        self.fields.insert(name.into(), value);
        self
    }

    /// The complete set of addresses a writer must be allowed to link.
    pub fn links(&self) -> impl Iterator<Item = &Address> {
        // Both forms of relationship require checks when publishing. Only
        // membership contributes to navigation through a system. A reference to a
        // unit, for instance, does not make the unit part of the instrument.
        self.members().chain(
            self.fields
                .values()
                .filter_map(|value| match value {
                    Value::References(refs) => Some(refs.values()),
                    _ => None,
                })
                .flatten(),
        )
    }

    /// Visit the record's memberships, regardless of the field's name.
    pub fn members(&self) -> impl Iterator<Item = &Address> {
        self.fields
            .values()
            .filter_map(|v| match v {
                Value::Members(keys) => Some(keys),
                _ => None,
            })
            .flatten()
    }
}
