// SPDX-License-Identifier: MPL-2.0

//! A store can keep an explicit partition beside an address. Check the two
//! together before discarding that extra information. A version and cleanup
//! obligations describe storage, independently of what the fields mean.
use super::{Address, Record, names};
use std::fmt;

/// A record in a collection. Only a collection can supply the namespace.
/// The collection cannot be replaced or mutated through the key.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ScopedAddress {
    collection: Collection,
    /// The instance selected by the writer.
    pub id: String,
}

impl std::ops::Deref for ScopedAddress {
    type Target = Collection;
    fn deref(&self) -> &Collection {
        &self.collection
    }
}

impl ScopedAddress {
    /// Decode a partition supplied separately by a transport or claim.
    /// Contradictory input stays distinct until admission refuses it.
    pub fn new(namespace: &str, ty: &str, id: &str) -> Self {
        Collection::new(namespace, ty).instance(id)
    }

    /// The type already identifies the complete namespace.
    pub fn of(ty: &str, id: &str) -> Self {
        Collection::of(ty).instance(id)
    }

    /// The unnamed instance. Its storage ID is independent of its spelling.
    pub fn only(ty: &str) -> Self {
        Self::of(ty, super::DEFAULT_ID)
    }

    /// Cite a field on this particular instance.
    pub fn field(&self, field: &str) -> String {
        format!("{self}#{field}")
    }

    /// The namespace and type this key is in.
    pub fn collection(&self) -> Collection {
        self.collection.clone()
    }

    /// Test the entire partition, including nested namespaces.
    pub fn is_in(&self, collection: &Collection) -> bool {
        &self.collection == collection
    }
}

/// A claim on a type, or on a namespace alone. A well-formed typed
/// collection stores its namespace exactly once, inside the type.
/// Only namespace-only selectors and conflicting external input need a
/// separate partition. The latter can never alias a valid collection.
#[derive(Clone, Debug, Default)]
pub struct Collection {
    partition: Option<Box<str>>,
    /// The full type, empty for a namespace selector.
    pub r#type: String,
}

impl Collection {
    /// Decode a partition supplied independently of its type.
    pub fn new(namespace: &str, ty: &str) -> Self {
        Self {
            partition: (names::namespace(ty) != namespace).then(|| namespace.into()),
            r#type: ty.into(),
        }
    }

    /// A grant or query scoped to a namespace has no record type.
    pub fn in_namespace(namespace: &str) -> Self {
        Self::new(namespace, "")
    }

    /// Select a type without repeating its namespace.
    pub fn of(ty: &str) -> Self {
        Self {
            partition: None,
            r#type: ty.into(),
        }
    }

    /// The complete namespace, including any enclosing namespaces.
    pub fn namespace(&self) -> &str {
        self.partition
            .as_deref()
            .unwrap_or_else(|| names::namespace(&self.r#type))
    }

    /// Select a record without spelling its collection again.
    pub fn instance(self, id: &str) -> ScopedAddress {
        ScopedAddress {
            collection: self,
            id: id.into(),
        }
    }

    /// A link to every instance is distinct from the unnamed record.
    pub fn every(&self) -> String {
        format!("{self}/*")
    }

    fn parts(&self) -> (&str, &str) {
        (self.namespace(), &self.r#type)
    }
}

// Preserve the ordering in archives, watches and pagination.
impl Ord for Collection {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.parts().cmp(&other.parts())
    }
}
impl PartialOrd for Collection {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl PartialEq for Collection {
    fn eq(&self, other: &Self) -> bool {
        self.parts() == other.parts()
    }
}
impl Eq for Collection {}
impl std::hash::Hash for Collection {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.parts().hash(state)
    }
}

impl fmt::Display for Collection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.r#type.is_empty() {
            f.write_str(self.namespace())
        } else if self.matches_namespace() {
            f.write_str(&self.r#type)
        } else {
            write!(f, "{}/{}", self.namespace(), self.r#type)
        }
    }
}

impl fmt::Display for ScopedAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.matches_namespace() {
            return write!(f, "{}/{}", self.collection, self.id);
        }
        super::write_name(f, &self.r#type, &self.id)
    }
}

/// One record, as it stood at one version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stored<Body, Phase> {
    /// Partition and record identity at the storage boundary.
    pub key: ScopedAddress,
    /// Starts at one. Each new revision advances the number at this address,
    /// including a replacement after removal within one running table.
    pub version: u64,
    /// The system's chosen representation of the fields.
    pub spec: Body,
    /// Lifetime information attached to this version.
    pub phase: Phase,
    /// Who still needs the record, in name order. While any remain, a
    /// delete only moves it to cleanup.
    pub finalizers: Vec<String>,
}

impl Collection {
    /// A partition must identify the entire namespace. An empty type is
    /// the namespace itself and cannot name an individual record.
    pub fn matches_namespace(&self) -> bool {
        self.r#type.is_empty()
            || (self
                .r#type
                .strip_prefix(self.namespace())
                .is_some_and(|s| s.starts_with('.'))
                && names::namespace(&self.r#type) == self.namespace())
    }
}

impl ScopedAddress {
    /// Convert a raw transport key into a name suitable for publication.
    /// Selectors and conflicting partitions cannot name a stored record.
    pub fn name(&self) -> Option<super::RecordName<'_>> {
        if !self.matches_namespace() {
            return None;
        }
        super::RecordName::new(&self.r#type, &self.id)
    }

    /// Recover a record address while refusing a mismatched partition.
    pub fn address(&self) -> Option<Address> {
        if !self.matches_namespace() || self.r#type.is_empty() {
            return None;
        }
        Some(Address::new(&self.r#type, &self.id))
    }
}

impl<Body, Phase> Stored<Body, Phase> {
    /// Borrow the contents without exposing the store's mutable metadata.
    pub fn record(&self) -> Option<Record<&Body>> {
        Some(Record {
            address: self.key.address()?,
            fields: &self.spec,
        })
    }
}
