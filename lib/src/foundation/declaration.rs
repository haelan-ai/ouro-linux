// SPDX-License-Identifier: MPL-2.0

//! A declaration can live in a constant, before an Engine exists.
//! Turn it into a candidate [crate::Definition] at the boundary. Only
//! checked candidates can become part of a system's vocabulary.
use super::{Category, record};

/// A borrowed name suitable for use in a constant.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub struct Key {
    /// The publisher, including every namespace segment.
    pub namespace: &'static str,
    /// A local name.
    pub name: &'static str,
    /// The exact edition.
    pub version: u32,
}

impl Key {
    /// Describe a proposed name. The catalog checks its spelling.
    pub const fn new(namespace: &'static str, name: &'static str, version: u32) -> Self {
        Self {
            namespace,
            name,
            version,
        }
    }
    /// The instance within the publisher's collection.
    pub fn id(self) -> String {
        super::Key::from(self).address().id
    }
    /// The type that contains this publisher's definitions.
    pub fn collection(self) -> String {
        super::Key::from(self).address().type_name
    }
    /// The address an author can put into another declaration.
    pub fn address(self) -> String {
        super::Key::from(self).address().to_string()
    }
}

impl From<Key> for super::Key {
    fn from(key: Key) -> Self {
        Self::new(key.namespace, key.name, key.version)
    }
}

/// Decode the exact spelling produced by [Key::address] without allocating.
pub fn address(text: &str) -> Option<(&str, &str, u32)> {
    let (ty, id) = text.split_once('/')?;
    let ns = ty.strip_suffix(".Definition.v1.definition")?;
    let (name, version) = id.rsplit_once(".v")?;
    let n = version.parse().ok()?;
    (record::namespace(ns)
        && record::word(name, false)
        && n > 0
        && version.as_bytes().first().is_some_and(u8::is_ascii_digit)
        && !version.starts_with('0'))
    .then_some((ns, name, n))
}

/// A borrowed proposal. Resolving these references confers no authority.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Definition {
    /// The name and edition under consideration.
    pub key: Key,
    /// What role this term plays.
    pub category: Category<&'static str>,
    /// A human-readable explanation.
    pub description: &'static str,
    /// Terms that must already be available when this one is admitted.
    pub uses: &'static [Key],
}

impl Definition {
    /// Expand the shorthand for a quantity before publishing its links.
    /// A reader must see the same measurement root the compiler checked.
    pub fn dependencies(self) -> &'static [Key] {
        if self.category == Category::Quantity && self.uses.is_empty() {
            &[super::standard::terms::READING.key]
        } else {
            self.uses
        }
    }

    /// Copy a declaration into the same form a reader submits as data.
    /// Reject a repeated edge before collecting the references into a set.
    pub fn candidate(self) -> Option<super::Definition> {
        let mut item = super::Definition::new(
            self.key.into(),
            Category::parse(self.category.name(), self.category.contract())?,
            self.description,
        );
        for &key in self.dependencies() {
            if !item.uses.insert(key.into()) {
                return None;
            }
        }
        Some(item)
    }
}

impl Category {
    /// Decode both the role and its contract. Unknown or contradictory
    /// attributes fail before the definition can enter a catalog.
    pub fn parse(role: &str, contract: &str) -> Option<Self> {
        use super::{Behavior::*, Comparison};
        Some(match (role, contract) {
            ("facet", "configuration") => Self::Facet(Configuration),
            ("facet", "observation") => Self::Facet(Observation),
            ("facet", "request") => Self::Facet(Request),
            ("facet", "secret") => Self::Facet(Secret),
            ("rule", text) if !text.is_empty() => Self::Rule(text.into()),
            ("comparison", "change") => Self::Comparison(Comparison::Change),
            ("comparison", "sample") => Self::Comparison(Comparison::Sample),
            ("question", "") => Self::Question,
            ("view", "") => Self::View,
            ("nature", "") => Self::Nature,
            ("quantity", "") => Self::Quantity,
            ("unit", "") => Self::Unit,
            _ => return None,
        })
    }
}
