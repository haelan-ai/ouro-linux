// SPDX-License-Identifier: MPL-2.0

//! A gardener can ask for the label on one tray or walk a whole bench.
//! Either way, a visitor's tour should reveal only the trays they can see.
//! Even a hint to turn the page would reveal something about the next tray.
//!
//! The system decides what it may disclose before it counts or divides up
//! the answer. [Client] checks that the reply belongs to the question. It
//! has no way to ask for someone else's view or issue a write.
//!
//! Start at [Client::list]. Follow [Source::scan] through [the local
//! implementation](crate::Ring::client) and back to [Page].
pub mod archive;
pub mod connection;
mod local;
pub mod navigation;
mod page;
pub mod recall;
pub mod review;
pub mod search;
pub mod submission;
pub mod watch;

use crate::Address;
pub use crate::foundation::record::{Collection, ScopedAddress};
pub use page::{Located, Page};
use std::collections::BTreeSet;
use std::fmt;

/// One discoverable collection. A system can describe a collection even
/// when the viewer has no permission to list a single instance.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Summary {
    /// The full namespace and type, including version and facet.
    pub collection: Collection,
    /// Count disclosed to this reader. Zero does not imply an empty store.
    pub records: u64,
    /// Bytes disclosed by a source with an encoded representation.
    /// A set of named values need not have a serialized size.
    pub bytes: Option<u64>,
}

/// A source supplied an inconsistent answer. The error deliberately
/// omits the unexpected address and any contents it carried.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Invalid {
    /// An exact read, page or catalog crossed the requested boundary.
    Scope,
    /// A page repeated a row, went backwards or failed to pass its cursor.
    Order,
    /// The next cursor did not name the last returned row.
    Cursor,
    /// A page passed its requested count limit.
    Limit,
    /// A catalog listed the same collection twice.
    Duplicate,
}

impl fmt::Display for Invalid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Scope => "the reply falls outside the requested scope",
            Self::Order => "the page did not advance in address order",
            Self::Cursor => "the continuation must name the last row of a nonempty page",
            Self::Limit => "the page exceeded its requested row limit",
            Self::Duplicate => "the catalog repeats a collection",
        })
    }
}

impl std::error::Error for Invalid {}

/// The three questions a system must answer for a reader. An adapter
/// supplies already disclosed data and keeps its own errors. In particular
/// a lost connection must never look like a successful empty answer.
pub trait Source {
    /// The representation the reader may see. An encoded record and a
    /// filtered set of fields can share an address and differ in content.
    type Item: Located;
    /// The original error type, including malformed replies.
    type Error: From<Invalid>;

    /// Find this exact instance. A derived reading can exist only on demand.
    fn lookup(&mut self, key: &ScopedAddress) -> Result<Option<Self::Item>, Self::Error>;

    /// Return one ordered page after an exclusive cursor. A limit of zero
    /// removes only the count bound. Transport size bounds can still apply.
    fn scan(
        &mut self,
        collection: &Collection,
        after: Option<&str>,
        limit: u32,
    ) -> Result<Page<Self::Item>, Self::Error>;

    /// List the discoverable collections of one exact namespace or all.
    fn discover(&mut self, namespace: Option<&str>) -> Result<Vec<Summary>, Self::Error>;
}

/// A read-only interface to one source. Its private field keeps the
/// underlying connection and any additional powers out of reach.
///
/// ```compile_fail
/// fn remove<S: ouro::client::Source>(reader: &mut ouro::Client<S>, key: &ouro::Address) {
///     reader.delete(key);
/// }
/// ```
pub struct Client<S> {
    source: S,
}

impl<S: Source> Client<S> {
    /// Bind this reader to a single source. Every page of a list uses it.
    pub fn new(source: S) -> Self {
        Self { source }
    }

    /// Ask by the public address. The type already names its namespace.
    pub fn read(&mut self, address: &Address) -> Result<Option<S::Item>, S::Error> {
        self.get(&ScopedAddress::of(&address.type_name, &address.id))
    }

    /// Ask by the complete storage key. Check all three parts of the reply,
    /// including the ID, even if the server found a single record.
    pub fn get(&mut self, key: &ScopedAddress) -> Result<Option<S::Item>, S::Error> {
        let row = self.source.lookup(key)?;
        if row.as_ref().is_some_and(|r| r.location().as_ref() != key) {
            return Err(Invalid::Scope.into());
        }
        Ok(row)
    }

    /// Discover descriptions, preserving the counts the source disclosed.
    pub fn catalog(&mut self, namespace: Option<&str>) -> Result<Vec<Summary>, S::Error> {
        let entries = self.source.discover(namespace)?;
        let mut seen = BTreeSet::new();
        for item in &entries {
            if item.collection.r#type.is_empty()
                || !item.collection.matches_namespace()
                || namespace.is_some_and(|ns| ns != item.collection.namespace())
            {
                return Err(Invalid::Scope.into());
            }
            if !seen.insert(&item.collection) {
                return Err(Invalid::Duplicate.into());
            }
        }
        Ok(entries)
    }

    /// Continue with the cursor from the previous page of this collection.
    pub fn page(
        &mut self,
        collection: &Collection,
        after: Option<&str>,
        limit: u32,
    ) -> Result<Page<S::Item>, S::Error> {
        let page = self.source.scan(collection, after, limit)?;
        page.check(collection, after, limit)?;
        Ok(page)
    }

    /// Drain every page. A failure drops the unfinished listing. Two
    /// pages of a changing source may reflect different instants.
    pub fn list(&mut self, collection: &Collection) -> Result<Vec<S::Item>, S::Error> {
        let mut rows = Vec::new();
        let mut cursor = None;
        loop {
            let page = self.page(collection, cursor.as_deref(), 0)?;
            rows.extend(page.rows);
            cursor = page.next;
            if cursor.is_none() {
                return Ok(rows);
            }
        }
    }
}
