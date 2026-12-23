// SPDX-License-Identifier: MPL-2.0

//! Rank passages from one already disclosed source. The caller chooses the
//! source, its readers and any model providers. A hit has no authority.
//! Ask the source again before presenting any bytes from it.

use super::ScopedAddress;
use crate::ring::authority::inventory::digest;
use std::{collections::BTreeMap, fmt, ops::Range};

mod index;
mod score;
pub use index::{Index, Prepared};

/// One disclosed scalar in the reader's snapshot. The host supplies the
/// same source on re-read and must authorize retaining or embedding text.
#[derive(Clone, Copy)]
pub struct Field<'a> {
    /// Disclosed occurrence.
    pub key: &'a ScopedAddress,
    /// Scalar name or canonical field path.
    pub field: &'a str,
    /// Revision if available to this reader.
    pub version: Option<u64>,
    /// Original UTF-8, including whitespace.
    pub text: &'a str,
}

impl Field<'_> {
    fn check(&self) -> Result<(), Error> {
        if [
            self.field,
            self.key.namespace(),
            &self.key.r#type,
            &self.key.id,
        ]
        .iter()
        .any(|s| s.is_empty() || s.len() > 4096)
        {
            return Err(Error::Query);
        }
        Ok(())
    }
}

/// A passage locator and the scores that ordered it. Scores express retrieval
/// order only. They cannot certify the source or evaluate a claim.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    /// Disclosed record.
    pub key: ScopedAddress,
    /// Name or path in that record.
    pub field: String,
    /// Disclosed revision.
    pub version: Option<u64>,
    /// First byte in the scalar.
    pub start: usize,
    /// Exclusive end in bytes.
    pub end: usize,
    /// BM25 score of the query words in the passage.
    pub bm25: f64,
    /// Cosine similarity if both sides supplied compatible vectors.
    pub cosine: Option<f64>,
    /// Host score if the shortlist was reranked.
    pub reranked: Option<f64>,
    /// Final score. Higher scores come first.
    pub score: f64,
    binding: [u8; 32],
}

// Bind a result to the original projection, including bytes outside its
// passage. Encode component lengths so the host need not escape delimiters.
fn bind(source: Option<&str>, row: Field<'_>, span: Range<usize>, hash: [u8; 32]) -> [u8; 32] {
    let mut bytes = Vec::new();
    for s in [
        source.unwrap_or_default(),
        row.key.namespace(),
        &row.key.r#type,
        &row.key.id,
        row.field,
    ] {
        bytes.extend((s.len() as u64).to_be_bytes());
        bytes.extend(s.as_bytes());
    }
    bytes.push(u8::from(row.version.is_some()));
    bytes.extend(row.version.unwrap_or_default().to_be_bytes());
    bytes.extend((span.start as u64).to_be_bytes());
    bytes.extend((span.end as u64).to_be_bytes());
    bytes.extend(hash);
    digest(&bytes)
}

impl Hit {
    /// Pass a newly disclosed field from the same host. Any change to the
    /// address, revision, scalar or range invalidates the hit. Archive readers
    /// use [their own lookup](super::archive::Reader::excerpt) instead.
    pub fn excerpt<'a>(&self, row: Field<'a>) -> Option<&'a str> {
        self.read(row, None)
    }

    pub(super) fn read<'a>(&self, row: Field<'a>, source: Option<&str>) -> Option<&'a str> {
        if self.key != *row.key || self.field != row.field || self.version != row.version {
            return None;
        }
        let span = self.start..self.end;
        let text = row.text.get(span.clone())?;
        (self.binding == bind(source, row, span, digest(row.text.as_bytes()))).then_some(text)
    }
}

/// A model fingerprint covers its weights, tokenizer, pooling and preprocessing.
/// Queries and passages must use the same embedding space.
pub struct Embedding {
    /// Host-supplied fingerprint of the approved embedding space.
    pub model: [u8; 32],
    /// Nonzero vector of finite coordinates.
    pub values: Vec<f32>,
}

/// Optional host-supplied encoder or exact-text cache. No provider is
/// installed automatically. Use only providers authorized for this reader.
pub trait Encoder {
    /// Encode the submitted query.
    fn query(&mut self, text: &str) -> Result<Embedding, Error>;
    /// Encode one disclosed passage. A pending vector leaves it searchable by word.
    fn passage(&mut self, text: &str) -> Result<Option<Embedding>, Error>;
}

/// A host may score each shortlisted query/passage pair. It cannot add hits.
pub type Rerank<'a> = dyn FnMut(&str, &str) -> Result<f64, Error> + 'a;

/// A complete ranking for this projection, including coverage of the vector pass.
pub struct Ranking {
    /// At most the requested number of passage locations.
    pub hits: Vec<Hit>,
    /// Passages pending embedding. Zero when the vector pass was disabled.
    pub pending: usize,
}

/// Invalid input or incomplete computation. No error includes source material.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    /// Bad selectors, query, field or result count.
    Query,
    /// A bound was exceeded. Narrow the source before retrying.
    Capacity,
    /// Encodings are incompatible, malformed or unavailable.
    Model,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Query => "invalid recall input",
            Self::Capacity => "recall capacity exceeded",
            Self::Model => "incompatible or unavailable model output",
        })
    }
}
impl std::error::Error for Error {}

// One query never materializes unbounded posts or vectors. The text budget
// matches the archive. Empty fields count toward the field budget.
const MAX_FIELDS: usize = 262_144;
const MAX_BYTES: usize = 32 << 20;
const MAX_PASSAGES: usize = 327_680;
const MAX_POSTINGS: usize = 1 << 20;

/// Split one scalar into nonoverlapping UTF-8 byte ranges up to 1,024
/// bytes. Prefer a whole word in the latter half of a full window.
/// Concatenation gives the exact original, including every separator.
pub fn passages(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut start = 0;
    std::iter::from_fn(move || {
        if start == text.len() {
            return None;
        }
        let mut end = text.floor_char_boundary(start + 1024);
        if end < text.len() {
            let tail = text.ceil_char_boundary(start + 512);
            if let Some((i, c)) = text[tail..end]
                .char_indices()
                .rev()
                .find(|(_, c)| c.is_whitespace())
            {
                end = tail + i + c.len_utf8();
            }
        }
        let span = start..end;
        start = end;
        Some(span)
    })
}

/// Word retrieval from disclosed fields. The score is BM25. Ties follow
/// source order. Use [hybrid] when the host has approved model providers.
pub fn rank<'a>(
    fields: impl IntoIterator<Item = Field<'a>>,
    query: &str,
    limit: usize,
) -> Result<Vec<Hit>, Error> {
    Ok(hybrid(fields, query, limit, None, None)?.hits)
}

/// Fuse BM25 and compatible cosine ranks by reciprocal rank, then optionally
/// rerank up to 128 candidates. Missing embeddings are reported explicitly.
pub fn hybrid<'a>(
    fields: impl IntoIterator<Item = Field<'a>>,
    query: &str,
    limit: usize,
    encoder: Option<&mut dyn Encoder>,
    rerank: Option<&mut Rerank<'_>>,
) -> Result<Ranking, Error> {
    collect(fields, query, limit, Lookup::Direct(encoder), rerank, None)
}

pub(super) enum Lookup<'a> {
    Direct(Option<&'a mut dyn Encoder>),
    Indexed(&'a Index, Option<Embedding>),
}

struct Candidate<'a> {
    row: Field<'a>,
    index: usize,
    span: Range<usize>,
    words: usize,
    frequencies: Vec<(usize, usize)>,
    bm25: f64,
    cosine: Option<f64>,
    reranked: Option<f64>,
    score: f64,
}
impl Candidate<'_> {
    fn passage(&self) -> &str {
        &self.row.text[self.span.clone()]
    }
    fn locate(self, source: Option<&str>, hash: [u8; 32]) -> Hit {
        Hit {
            key: self.row.key.clone(),
            field: self.row.field.into(),
            version: self.row.version,
            start: self.span.start,
            end: self.span.end,
            bm25: self.bm25,
            cosine: self.cosine,
            reranked: self.reranked,
            score: self.score,
            binding: bind(source, self.row, self.span, hash),
        }
    }
}

pub(super) fn collect<'a>(
    fields: impl IntoIterator<Item = Field<'a>>,
    query: &str,
    limit: usize,
    lookup: Lookup<'_>,
    rerank: Option<&mut Rerank<'_>>,
    source: Option<&str>,
) -> Result<Ranking, Error> {
    if !(1..=128).contains(&limit) || query.len() > 4096 || query.trim().is_empty() {
        return Err(Error::Query);
    }
    let mut terms = score::Terms::new(query)?;
    let (cache, vector, mut encoder) = match lookup {
        Lookup::Direct(mut model) => {
            let vector = model.as_mut().map(|m| m.query(query)).transpose()?;
            (None, vector, model)
        }
        Lookup::Indexed(index, vector) => {
            if vector
                .as_ref()
                .is_some_and(|q| Some(q.model) != index.space())
            {
                return Err(Error::Model);
            }
            (Some(index), vector, None)
        }
    };
    if let Some(q) = &vector {
        score::validate(q)?;
    }
    let mut pool = Vec::new();
    let mut bytes = 0;
    let mut pending = 0;
    let mut postings = 0;
    for (index, row) in fields.into_iter().enumerate() {
        if index >= MAX_FIELDS || row.text.len() > MAX_BYTES - bytes {
            return Err(Error::Capacity);
        }
        row.check()?;
        bytes += row.text.len();
        let cached = cache.and_then(|i| i.find(row, source));
        for (part, span) in passages(row.text).enumerate() {
            if terms.count() >= MAX_PASSAGES {
                return Err(Error::Capacity);
            }
            let text = &row.text[span.clone()];
            let chunk = cached.and_then(|parts| parts.get(part));
            let (words, frequencies) = match chunk {
                Some(p) => terms.indexed(&p.words),
                None => terms.observe(text),
            };
            postings += frequencies.len();
            if postings > MAX_POSTINGS {
                return Err(Error::Capacity);
            }
            let cosine = if let Some(q) = &vector {
                let computed;
                let embedding = if let Some(model) = encoder.as_mut() {
                    computed = model.passage(text)?;
                    computed.as_ref()
                } else {
                    chunk.and_then(|p| p.embedding.as_ref())
                };
                match embedding {
                    Some(v) => Some(score::cosine(q, v)?),
                    None => {
                        pending += 1;
                        None
                    }
                }
            } else {
                None
            };
            if !frequencies.is_empty() || cosine.is_some() {
                pool.push(Candidate {
                    row,
                    index,
                    span,
                    words,
                    frequencies,
                    bm25: 0.0,
                    cosine,
                    reranked: None,
                    score: 0.0,
                });
            }
        }
    }
    score::order(&mut pool, &terms, query, limit, rerank)?;
    let mut hashes = BTreeMap::new();
    let hits = pool
        .into_iter()
        .map(|p| {
            let hash = *hashes
                .entry(p.index)
                .or_insert_with(|| digest(p.row.text.as_bytes()));
            p.locate(source, hash)
        })
        .collect();
    Ok(Ranking { hits, pending })
}
