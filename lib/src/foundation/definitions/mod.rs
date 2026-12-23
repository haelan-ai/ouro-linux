// SPDX-License-Identifier: MPL-2.0

//! Definitions give names to meanings. A key identifies one exact edition.
//! A catalog checks their relationships before a schema can rely on them.
mod catalog;
mod library;
use super::{Address, Record, Schema, Shape, Value, standard};
pub(super) use catalog::{Catalog, description};
use std::collections::BTreeSet;

/// A publisher, a local name and a positive revision. A new revision
/// gets a different key, even when its description stays the same.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Key {
    /// The exact publishing namespace, which may be nested.
    pub namespace: String,
    /// A single lower-initial name.
    pub name: String,
    /// Revision of the meaning, independent of the record format.
    pub version: u32,
}

impl Key {
    /// Construct a candidate. Admission checks all three components.
    pub fn new(namespace: &str, name: &str, version: u32) -> Self {
        Self {
            namespace: namespace.into(),
            name: name.into(),
            version,
        }
    }

    /// The canonical record for this edition.
    // The version before the slash describes the record format. The one after it
    // selects the definition. These evolve independently.
    pub fn address(&self) -> Address {
        Address::new(
            &collection(&self.namespace),
            &format!("{}.v{}", self.name, self.version),
        )
    }

    /// Decode a canonical term address. The version in the record type
    /// describes the layout. The last version identifies the term.
    pub fn parse(text: &str) -> Option<Self> {
        let (namespace, name, version) = super::declaration::address(text)?;
        Some(Self::new(namespace, name, version))
    }

    pub(crate) fn valid(&self) -> bool {
        super::record::namespace(&self.namespace)
            && super::record::word(&self.name, false)
            && self.version > 0
    }
}

fn collection(namespace: &str) -> String {
    format!("{namespace}.Definition.v1.definition")
}

// The schema for definitions uses definitions of its own. In particular, the
// description of "explanation" is itself an explanation. Admission checks
// prerequisites in the catalog before checking these field bindings, so reading
// this loop never requires a circular approval.
pub(super) fn declaration(namespace: &str) -> Schema {
    Schema::new(
        &collection(namespace),
        "The meaning and prerequisites of one versioned term.",
    )
    .managed()
    .fact("category", Shape::Text, standard::key("identifier"))
    .fact("description", Shape::Text, standard::key("explanation"))
    .fact("contract", Shape::Text, standard::fact())
    .field("uses", Shape::References)
}

/// The minimum contract of a facet. It never grants a writer or a reader.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Behavior {
    /// A desired setting that stays in effect.
    Configuration,
    /// A request to ask or do something.
    Request,
    /// A report. Each field declares separately what its value means.
    Observation,
    /// A value that requires a separate disclosure mechanism.
    Secret,
}

impl Behavior {
    /// Stable spelling used by published definitions.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Configuration => "configuration",
            Self::Request => "request",
            Self::Observation => "observation",
            Self::Secret => "secret",
        }
    }
}

/// Whether a difference should independently signal a change.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Comparison {
    /// Report a difference when the observed values differ.
    Change,
    /// Keep a reading without treating each sample as a change.
    Sample,
}

/// The role of a term. The references in [Definition::uses] complete its meaning.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Category<Text = String> {
    /// An aspect of a subject with a minimum behavioral contract.
    Facet(Behavior),
    /// A stated law and a description of its enforcement.
    Rule(Text),
    /// A way to organize information already disclosed to a reader.
    View,
    /// A question that guides interpretation of evidence.
    Question,
    /// A fact, measurement, form of statement or refinement of one of these.
    Nature,
    /// A way to interpret differences between values.
    Comparison(Comparison),
    /// What the measurement quantifies.
    Quantity,
    /// A unit belonging to one quantity.
    Unit,
}

impl<Text: AsRef<str>> Category<Text> {
    /// Stable category name in the published record.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Facet(_) => "facet",
            Self::Rule(_) => "rule",
            Self::View => "view",
            Self::Question => "question",
            Self::Nature => "nature",
            Self::Comparison(_) => "comparison",
            Self::Quantity => "quantity",
            Self::Unit => "unit",
        }
    }

    /// The extra meaning that travels with a facet, rule or comparison.
    pub fn contract(&self) -> &str {
        match self {
            Self::Facet(b) => b.name(),
            Self::Rule(enforcement) => enforcement.as_ref(),
            Self::Comparison(Comparison::Change) => "change",
            Self::Comparison(Comparison::Sample) => "sample",
            _ => "",
        }
    }
}

/// An authored declaration. A batch may depend on earlier declarations in
/// that batch. It cannot refer to its own future or replace a published key.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Definition {
    /// Identity and publisher of the term.
    pub key: Key,
    /// How the interpreter checks the references.
    pub category: Category,
    /// The meaning to show a reader.
    pub description: String,
    /// Exact prerequisites. Relationships never confer permission.
    pub uses: BTreeSet<Key>,
}

impl Definition {
    /// Begin a declaration without references.
    pub fn new(key: Key, category: Category, description: &str) -> Self {
        Self {
            key,
            category,
            description: description.into(),
            uses: BTreeSet::new(),
        }
    }

    /// Require this particular edition of another term.
    pub fn using(mut self, key: Key) -> Self {
        self.uses.insert(key);
        self
    }

    /// Render the record checked and published by the Engine.
    pub fn record(&self) -> Record {
        // Keep prerequisites as individually protected edges. Joining them into a
        // single string would force a reader to learn all of them or none.
        let uses = self
            .uses
            .iter()
            .map(|key| {
                let address = key.address();
                (address.to_string(), address)
            })
            .collect();
        Record::new(self.key.address())
            .with("category", Value::Text(self.category.name().into()))
            .with("description", Value::Text(self.description.clone()))
            .with("contract", Value::Text(self.category.contract().into()))
            .with("uses", Value::References(uses))
    }
}
