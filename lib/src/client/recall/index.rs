// SPDX-License-Identifier: MPL-2.0

//! Disposable work for one reader, one source and one embedding space.
//! There is deliberately no iterator over the cache. Each lookup starts
//! from the fields the caller is allowed to read now.

use super::{
    Embedding, Encoder, Error, Field, Lookup, MAX_BYTES, MAX_FIELDS, MAX_PASSAGES, MAX_POSTINGS,
    Ranking, Rerank, ScopedAddress, collect, digest, passages, score,
};
use std::collections::BTreeMap;

pub(super) struct Chunk {
    pub words: score::Counts,
    pub embedding: Option<Embedding>,
}

// In addition to the normal recall limits, allow 64 MiB of f32 vectors.
#[derive(Clone, Copy, Default)]
struct Size {
    fields: usize,
    bytes: usize,
    passages: usize,
    postings: usize,
    values: usize,
}

impl Size {
    fn charge(&mut self, extra: Self) -> Result<(), Error> {
        if extra.fields > MAX_FIELDS - self.fields
            || extra.bytes > MAX_BYTES - self.bytes
            || extra.passages > MAX_PASSAGES - self.passages
            || extra.postings > MAX_POSTINGS - self.postings
            || extra.values > (16 << 20) - self.values
        {
            return Err(Error::Capacity);
        }
        self.fields += extra.fields;
        self.bytes += extra.bytes;
        self.passages += extra.passages;
        self.postings += extra.postings;
        self.values += extra.values;
        Ok(())
    }

    fn release(&mut self, old: Self) {
        self.fields -= old.fields;
        self.bytes -= old.bytes;
        self.passages -= old.passages;
        self.postings -= old.postings;
        self.values -= old.values;
    }
}

struct Scalar {
    hash: [u8; 32],
    chunks: Vec<Chunk>,
    size: Size,
}

/// One field prepared outside the reader's lock. Keep this as private as
/// its input. Only the original address and revision can receive the work.
pub struct Prepared {
    key: ScopedAddress,
    field: String,
    version: Option<u64>,
    space: Option<[u8; 32]>,
    scalar: Scalar,
}

impl Prepared {
    /// Index a disclosed scalar. A provider may leave a passage pending.
    /// Its identity includes any preprocessing done outside the model file.
    pub fn new(
        row: Field<'_>,
        space: Option<[u8; 32]>,
        mut encoder: Option<&mut dyn Encoder>,
    ) -> Result<Self, Error> {
        row.check()?;
        if encoder.is_some() && space.is_none() {
            return Err(Error::Model);
        }
        let mut size = Size::default();
        size.charge(Size {
            fields: 1,
            bytes: row.text.len()
                + row.field.len()
                + row.key.namespace().len()
                + row.key.r#type.len()
                + row.key.id.len(),
            ..Size::default()
        })?;
        let mut chunks = Vec::new();
        for span in passages(row.text) {
            let text = &row.text[span];
            let words = score::Counts::new(text);
            let embedding = match encoder.as_mut() {
                Some(model) => model.passage(text)?,
                None => None,
            };
            if let Some(v) = &embedding {
                score::validate(v)?;
                if Some(v.model) != space {
                    return Err(Error::Model);
                }
            }
            size.charge(Size {
                passages: 1,
                postings: words.postings(),
                values: embedding.as_ref().map_or(0, |v| v.values.len()),
                ..Size::default()
            })?;
            chunks.push(Chunk { words, embedding });
        }
        Ok(Self {
            key: row.key.clone(),
            field: row.field.to_owned(),
            version: row.version,
            space,
            scalar: Scalar {
                hash: digest(row.text.as_bytes()),
                chunks,
                size,
            },
        })
    }
}

type Occurrences = BTreeMap<(String, Option<u64>), Scalar>;

/// A bounded in-memory index. Never share it across readers. Supply a
/// complete projection on opening or reconnect and forget losses of access.
#[derive(Default)]
pub struct Index {
    source: Option<String>,
    space: Option<[u8; 32]>,
    records: BTreeMap<ScopedAddress, Occurrences>,
    used: Size,
}

impl Index {
    /// Use `None` for word indexing alone.
    pub fn new(space: Option<[u8; 32]>) -> Self {
        Self {
            space,
            ..Self::default()
        }
    }

    /// The embedding identity pinned when the reader opened the index.
    pub fn space(&self) -> Option<[u8; 32]> {
        self.space
    }

    /// Discard all work, including entries no longer disclosed.
    pub fn clear(&mut self) {
        self.records.clear();
        self.used = Size::default();
        self.source = None;
    }

    /// Forget an address, including every cached revision and field.
    pub fn forget(&mut self, key: &ScopedAddress) {
        if let Some(old) = self.records.remove(key) {
            for value in old.into_values() {
                self.used.release(value.size);
            }
        }
    }

    /// A delayed watch event can name a revision already prepared by an
    /// earlier reread. Only skip work for the very same disclosed scalar.
    pub fn is_current(&self, row: Field<'_>) -> bool {
        self.find(row, None).is_some_and(|chunks| {
            self.space.is_none() || chunks.iter().all(|c| c.embedding.is_some())
        })
    }

    /// Apply a watch update for a live source selecting one field per record.
    /// A refused replacement also retires the previous value.
    pub fn replace(&mut self, next: Prepared) -> Result<(), Error> {
        if self.source.is_some() {
            return Err(Error::Query);
        }
        self.forget(&next.key);
        self.insert(next)
    }

    fn insert(&mut self, next: Prepared) -> Result<(), Error> {
        if next.space != self.space {
            return Err(Error::Model);
        }
        self.used.charge(next.scalar.size)?;
        if self
            .records
            .entry(next.key)
            .or_default()
            .insert((next.field, next.version), next.scalar)
            .is_some()
        {
            return Err(Error::Query);
        }
        Ok(())
    }

    /// Reconcile a complete disclosed snapshot in source order. Only new,
    /// changed or pending scalars reach the encoder. Errors discard both
    /// projections, so a failed opening cannot revive a former grant.
    pub fn refresh<'a>(
        &mut self,
        fields: impl IntoIterator<Item = Field<'a>>,
        encoder: Option<&mut dyn Encoder>,
    ) -> Result<(), Error> {
        self.rebuild(fields, encoder, None)
    }

    pub(in crate::client) fn rebuild<'a>(
        &mut self,
        fields: impl IntoIterator<Item = Field<'a>>,
        mut encoder: Option<&mut dyn Encoder>,
        source: Option<&str>,
    ) -> Result<(), Error> {
        let mut old = std::mem::replace(self, Self::new(self.space));
        let mut next = Self::new(self.space);
        next.source = source.map(str::to_owned);
        for row in fields {
            row.check()?;
            if row.text.len() > MAX_BYTES {
                return Err(Error::Capacity);
            }
            let loc = (row.field.to_owned(), row.version);
            let previous = old.records.get_mut(row.key).and_then(|r| r.remove(&loc));
            let item = match previous {
                Some(scalar)
                    if old.source == next.source
                        && scalar.hash == digest(row.text.as_bytes())
                        && (encoder.is_none()
                            || scalar.chunks.iter().all(|c| c.embedding.is_some())) =>
                {
                    Prepared {
                        key: row.key.clone(),
                        field: loc.0,
                        version: row.version,
                        space: self.space,
                        scalar,
                    }
                }
                _ => match encoder.as_mut() {
                    Some(model) => Prepared::new(row, self.space, Some(*model))?,
                    None => Prepared::new(row, self.space, None)?,
                },
            };
            next.insert(item)?;
        }
        *self = next;
        Ok(())
    }

    pub(super) fn find(&self, row: Field<'_>, source: Option<&str>) -> Option<&[Chunk]> {
        if source != self.source.as_deref() {
            return None;
        }
        let value = self
            .records
            .get(row.key)?
            .get(&(row.field.to_owned(), row.version))?;
        (value.hash == digest(row.text.as_bytes())).then_some(&value.chunks)
    }

    /// Score only fresh, permitted fields, including on a cache miss. Pass
    /// the query embedding once. No passage text is sent during this read.
    pub fn rank<'a>(
        &self,
        fields: impl IntoIterator<Item = Field<'a>>,
        query: &str,
        limit: usize,
        vector: Option<Embedding>,
        rerank: Option<&mut Rerank<'_>>,
    ) -> Result<Ranking, Error> {
        collect(
            fields,
            query,
            limit,
            Lookup::Indexed(self, vector),
            rerank,
            None,
        )
    }
}
