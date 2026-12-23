// SPDX-License-Identifier: MPL-2.0

//! An ordered source of immutable, already disclosed scalar records.
//!
//! The host chooses one source and one whole-record disclosure policy.
//! This is a client archive. It cannot construct a Ring reading or a grant.
//! The search index is disposable. Reconstruct it from the checked records
//! whenever the archive is opened.
use super::{
    ScopedAddress,
    recall::{self, Embedding, Encoder, Error, Field, Hit, Index, Lookup, Ranking, Rerank},
    search::{Document, Page, Query, Scope, Source, child},
};
use crate::foundation::record::names;
use std::collections::BTreeMap;
use std::io::{self, ErrorKind};

mod format;
#[cfg(unix)]
mod local;

/// A projected observation in source order. The source assigns a different
/// address to each occurrence, including repeated observations of one value.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Entry {
    /// The full address, unique within this archive.
    pub key: ScopedAddress,
    /// Only scalar fields the source allows the host to retain as a unit.
    pub fields: BTreeMap<String, String>,
}

impl Entry {
    /// Copy only the named, already disclosed scalars from an Ouro reading.
    /// A hidden, missing, duplicate or non-scalar selection fails as a unit.
    /// The host must independently authorize retaining this projection.
    pub fn project(reading: &crate::Reading, names: &[&str]) -> Option<Self> {
        use crate::Value;
        let address = reading.address();
        let kind = &address.type_name;
        let key = ScopedAddress::of(kind, &address.id);
        let mut fields = BTreeMap::new();
        for &name in names {
            let value = match reading.fields().get(name)? {
                Value::Text(text) => text.clone(),
                Value::Count(n) => n.to_string(),
                Value::Flag(flag) => flag.to_string(),
                _ => return None,
            };
            if fields.insert(name.to_owned(), value).is_some() {
                return None;
            }
        }
        (!fields.is_empty()).then_some(Self { key, fields })
    }
}

fn invalid() -> io::Error {
    io::Error::new(ErrorKind::InvalidData, "invalid record archive")
}

/// An immutable local snapshot. No cursor survives a change of disclosure.
pub struct Archive {
    source: String,
    rows: Vec<Entry>,
    documents: Vec<Document>,
    positions: BTreeMap<ScopedAddress, usize>,
}

impl Archive {
    /// Check identifiers, field names, sizes and uniqueness before indexing.
    pub fn new(source: &str, rows: Vec<Entry>) -> io::Result<Self> {
        format::check(source, &rows)?;
        let mut positions = BTreeMap::new();
        let mut documents = Vec::with_capacity(rows.len());
        for (i, row) in rows.iter().enumerate() {
            if !row.key.address().is_some_and(|a| a.valid())
                || positions.insert(row.key.clone(), i).is_some()
            {
                return Err(invalid());
            }
            let mut doc = Document::default();
            for (name, value) in &row.fields {
                if !names::word(name, false) {
                    return Err(invalid());
                }
                doc.push(child("", name), value.clone());
            }
            documents.push(doc);
        }
        Ok(Self {
            source: source.to_owned(),
            rows,
            documents,
            positions,
        })
    }

    /// Stable identity supplied by the local host, independent of path.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Bind every lookup, including neighbors and page lookahead, to the
    /// host's current disclosure decision. Never accept it from a query.
    pub fn reader(
        &self,
        allows: impl Fn(&ScopedAddress) -> bool,
    ) -> Reader<'_, impl Fn(&ScopedAddress) -> bool> {
        Reader {
            archive: self,
            allows,
        }
    }
}

/// Read access only. The caller must keep the policy stable during a call.
pub struct Reader<'a, F> {
    archive: &'a Archive,
    allows: F,
}

impl<F: Fn(&ScopedAddress) -> bool> Reader<'_, F> {
    fn position(&self, key: &ScopedAddress) -> Option<usize> {
        if !(self.allows)(key) {
            return None;
        }
        self.archive.positions.get(key).copied()
    }

    /// Look up an occurrence. A missing and an undisclosed key look alike.
    pub fn get(&self, key: &ScopedAddress) -> Option<&Entry> {
        Some(&self.archive.rows[self.position(key)?])
    }

    /// Iterate in source order, applying the current grant to each entry.
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.archive
            .rows
            .iter()
            .filter(|row| (self.allows)(&row.key))
    }

    /// Nearest disclosed predecessor and successor in this source.
    /// A hidden anchor cannot be used to probe its surroundings.
    pub fn neighbors(
        &self,
        key: &ScopedAddress,
    ) -> Option<(Option<&ScopedAddress>, Option<&ScopedAddress>)> {
        let i = self.position(key)?;
        let rows = &self.archive.rows;
        let before = rows[..i].iter().rev().find(|r| (self.allows)(&r.key));
        let after = rows[i + 1..].iter().find(|r| (self.allows)(&r.key));
        Some((before.map(|r| &r.key), after.map(|r| &r.key)))
    }

    fn valid(query: &Query, exact: &[(&str, &str)]) -> bool {
        query.scope == Scope::Live
            && query.valid()
            && exact.len() <= 64
            && exact
                .iter()
                .all(|(k, v)| k.len() <= 4096 && v.len() <= 4096 && names::word(k, false))
    }

    fn matches(&self, row: &Entry, exact: &[(&str, &str)]) -> bool {
        (self.allows)(&row.key)
            && exact
                .iter()
                .all(|(k, v)| row.fields.get(*k).map(String::as_str) == Some(*v))
    }

    /// Rank disclosed passages by BM25. The text selector supplies search
    /// words. The address, field and equality selectors remain exact.
    pub fn recall(
        &self,
        query: &Query,
        exact: &[(&str, &str)],
        limit: usize,
    ) -> Result<Vec<Hit>, Error> {
        Ok(self.hybrid(query, exact, limit, None, None)?.hits)
    }

    /// Optionally score by vector similarity and rerank shortlisted passages.
    /// Only disclosed and selected fields contribute words or reach the models.
    pub fn hybrid(
        &self,
        query: &Query,
        exact: &[(&str, &str)],
        limit: usize,
        encoder: Option<&mut dyn Encoder>,
        rerank: Option<&mut Rerank<'_>>,
    ) -> Result<Ranking, Error> {
        self.ranked(query, exact, limit, Lookup::Direct(encoder), rerank)
    }

    /// Refresh work for this reader's selected fields. Selection also
    /// limits what the host's approved encoder is allowed to see here.
    /// A text query selects no additional rows during indexing.
    pub fn index(
        &self,
        index: &mut Index,
        selection: &Query,
        exact: &[(&str, &str)],
        encoder: Option<&mut dyn Encoder>,
    ) -> Result<(), Error> {
        if !Self::valid(selection, exact) || selection.text.is_some() {
            index.clear();
            return Err(Error::Query);
        }
        index.rebuild(
            self.fields(selection, exact),
            encoder,
            Some(self.archive.source()),
        )
    }

    /// Rank from this reader's current projection, with independently
    /// checked citations even when the index predates a grant change.
    pub fn indexed(
        &self,
        index: &Index,
        query: &Query,
        exact: &[(&str, &str)],
        limit: usize,
        vector: Option<Embedding>,
    ) -> Result<Ranking, Error> {
        self.ranked(query, exact, limit, Lookup::Indexed(index, vector), None)
    }

    fn ranked(
        &self,
        query: &Query,
        exact: &[(&str, &str)],
        limit: usize,
        lookup: Lookup<'_>,
        rerank: Option<&mut Rerank<'_>>,
    ) -> Result<Ranking, Error> {
        if !Self::valid(query, exact) {
            return Err(Error::Query);
        }
        let words = query.text.as_deref().ok_or(Error::Query)?;
        recall::collect(
            self.fields(query, exact),
            words,
            limit,
            lookup,
            rerank,
            Some(self.archive.source()),
        )
    }

    fn fields<'a>(
        &'a self,
        query: &'a Query,
        exact: &'a [(&str, &str)],
    ) -> impl Iterator<Item = Field<'a>> {
        let name = query
            .field
            .as_deref()
            .map(|s| s.strip_prefix('/').unwrap_or(s));
        self.archive
            .rows
            .iter()
            .filter(|row| self.matches(row, exact) && query.selects(&row.key))
            .flat_map(move |row| {
                row.fields.iter().filter_map(move |(field, value)| {
                    if name.is_some_and(|n| n != field)
                        || query.value.as_ref().is_some_and(|v| v != value)
                    {
                        return None;
                    }
                    Some(Field {
                        key: &row.key,
                        field,
                        text: value,
                        version: None,
                    })
                })
            })
    }

    /// Recheck disclosure and location before returning the original passage.
    pub fn excerpt(&self, hit: &Hit) -> Option<&str> {
        let row = self.get(&hit.key)?;
        let (field, text) = row.fields.get_key_value(&hit.field)?;
        hit.read(
            Field {
                key: &row.key,
                field,
                text,
                version: None,
            },
            Some(self.archive.source()),
        )
    }

    /// Search the current archive in source order or its reverse. Require
    /// every additional equality on the same entry as the matching scalar.
    /// A hit is a locator. Call get again before using its source.
    pub fn search(
        &self,
        query: &Query,
        exact: &[(&str, &str)],
        reverse: bool,
        skip: usize,
        limit: usize,
    ) -> Option<Page> {
        if !Self::valid(query, exact) {
            return None;
        }
        let mut page = query.page(skip, limit)?;
        let n = self.archive.rows.len();
        for at in 0..n {
            let i = if reverse { n - 1 - at } else { at };
            let row = &self.archive.rows[i];
            if self.matches(row, exact)
                && !page.visit(&row.key, Source::Live(None), &self.archive.documents[i])
            {
                break;
            }
        }
        Some(page.finish())
    }
}
