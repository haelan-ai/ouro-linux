// SPDX-License-Identifier: MPL-2.0

//! Literal search of already disclosed fields. A hit is a location, with
//! no authority to fetch the source and no conversion to a reading.
use super::ScopedAddress;

/// The populations a caller can ask to inspect.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Scope {
    /// Only the current snapshot.
    #[default]
    Live,
    /// Only the journal retained by this system.
    History,
    /// Current snapshot first, then retained values.
    Both,
}

/// Every supplied condition must hold on the same field of one record.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Query {
    /// Which populations to visit.
    pub scope: Scope,
    /// Exact, complete namespace.
    pub namespace: Option<String>,
    /// Full type name including version and facet.
    pub kind: Option<String>,
    /// Exact record identifier.
    pub id: Option<String>,
    /// Field name or absolute path with JSON Pointer escaping.
    pub field: Option<String>,
    /// Exact scalar, including an explicitly empty string.
    pub value: Option<String>,
    /// A literal, case-sensitive phrase within a single scalar.
    pub text: Option<String>,
}

/// A revision can only be reported if the reader may track it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Source {
    /// The address-local revision, if available.
    Live(Option<u64>),
    /// One-based position in this address's disclosed history, newest first.
    Entry(u64),
    /// Retained node change, content identity, disposition and section.
    Change(u64, String, bool, &'static str),
}

/// A locator. Obtain the original from its reader before citing evidence.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Match {
    /// The disclosed record.
    pub key: ScopedAddress,
    /// Where the record appeared.
    pub source: Source,
    /// Full path within the disclosed value.
    pub path: String,
    /// Byte offset of the first occurrence in the scalar, zero for equality.
    pub offset: usize,
}

/// A page in source order. The offset counts only visible matches.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Page {
    /// At most the requested number of hits.
    pub hits: Vec<Match>,
    /// Present only after observing another matching field.
    pub next: Option<usize>,
}

/// A scalar path, with no ambiguity between a slash in a name and a new level.
pub fn child(parent: &str, name: &str) -> String {
    format!("{parent}/{}", name.replace('~', "~0").replace('/', "~1"))
}

/// One disclosed body. It holds no record identity or authority. Index
/// trigrams for long fields to reject impossible candidates on repeated
/// searches. Collisions cost a comparison and never establish a match.
#[derive(Default)]
pub struct Document {
    values: Vec<(String, String, [u64; 4])>,
}

fn bit(bytes: &[u8]) -> (usize, u64) {
    let n = bytes[0]
        .wrapping_mul(31)
        .wrapping_add(bytes[1])
        .wrapping_mul(31)
        .wrapping_add(bytes[2]);
    (usize::from(n >> 6), 1 << (n & 63))
}

impl Document {
    /// Append a scalar in source order. A path can occur more than once.
    pub fn push(&mut self, path: String, value: String) {
        let mut bits = [0; 4];
        for triple in value.as_bytes().windows(3) {
            let (i, mask) = bit(triple);
            bits[i] |= mask;
        }
        self.values.push((path, value, bits));
    }

    /// Allocation charged to a disposable cache.
    pub fn bytes(&self) -> usize {
        std::mem::size_of_val(self.values.as_slice())
            + self
                .values
                .iter()
                .map(|(p, v, _)| p.capacity() + v.capacity())
                .sum::<usize>()
    }
}

impl Query {
    /// Check input size before traversing any data. A field need not have a value filter.
    pub fn valid(&self) -> bool {
        [
            &self.namespace,
            &self.kind,
            &self.id,
            &self.field,
            &self.text,
        ]
        .into_iter()
        .flatten()
        .all(|s| !s.is_empty() && s.len() <= 4096)
            && self.value.as_ref().is_none_or(|s| s.len() <= 4096)
    }

    /// Address selection is independent of content and population.
    pub fn selects(&self, key: &ScopedAddress) -> bool {
        self.namespace.as_ref().is_none_or(|n| n == key.namespace())
            && self.kind.as_ref().is_none_or(|t| t == &key.r#type)
            && self.id.as_ref().is_none_or(|i| i == &key.id)
    }

    /// Begin a bounded page. A new call must start with a fresh disclosure.
    pub fn page(&self, skip: usize, limit: usize) -> Option<Collector<'_>> {
        (self.valid() && (1..=128).contains(&limit) && skip.checked_add(limit).is_some()).then(
            || Collector {
                query: self,
                skip,
                end: skip + limit,
                limit,
                page: Page::default(),
            },
        )
    }
}

/// State for one query, never shared across readers or reused after a grant changes.
pub struct Collector<'a> {
    query: &'a Query,
    skip: usize,
    end: usize,
    limit: usize,
    page: Page,
}

impl Collector<'_> {
    /// Visit one disclosed document. Returns false once the page and lookahead are full.
    pub fn visit(&mut self, key: &ScopedAddress, source: Source, doc: &Document) -> bool {
        let q = self.query;
        if !q.selects(key)
            || matches!(
                (&source, q.scope),
                (Source::Live(_), Scope::History)
                    | (Source::Entry(_) | Source::Change(..), Scope::Live)
            )
        {
            return true;
        }
        for (path, value, bits) in &doc.values {
            if let Some(field) = &q.field {
                let exact = if field.starts_with('/') {
                    field.clone()
                } else {
                    child("", field)
                };
                let leaf = path
                    .rsplit('/')
                    .find(|s| !s.is_empty() && !s.bytes().all(|b| b.is_ascii_digit()));
                if *path != exact && (field.starts_with('/') || leaf != Some(&exact[1..])) {
                    continue;
                }
            }
            if q.value.as_ref().is_some_and(|s| s != value) {
                continue;
            }
            let offset = if let Some(text) = &q.text {
                if text.as_bytes().windows(3).any(|triple| {
                    let (i, mask) = bit(triple);
                    bits[i] & mask == 0
                }) {
                    continue;
                }
                let Some(at) = value.find(text) else { continue };
                at
            } else {
                0
            };
            if self.skip > 0 {
                self.skip -= 1;
                continue;
            }
            if self.page.hits.len() == self.limit {
                self.page.next = Some(self.end);
                return false;
            }
            self.page.hits.push(Match {
                key: key.clone(),
                source: source.clone(),
                path: path.clone(),
                offset,
            });
        }
        true
    }

    /// End the page after lookahead or exhaustion.
    pub fn finish(self) -> Page {
        self.page
    }
}

impl From<&crate::Reading> for Document {
    fn from(row: &crate::Reading) -> Self {
        use crate::Value;
        let mut doc = Self::default();
        for (name, value) in row.fields() {
            let p = child("", name);
            match value {
                Value::Text(v) => doc.push(p, v.clone()),
                Value::Flag(v) => doc.push(p, v.to_string()),
                Value::Count(v) => doc.push(p, v.to_string()),
                Value::Members(v) => {
                    for (i, a) in v.iter().enumerate() {
                        doc.push(child(&p, &i.to_string()), a.to_string());
                    }
                }
                Value::References(v) => {
                    for (k, a) in v {
                        doc.push(child(&p, k), a.to_string());
                    }
                }
                Value::Layout(v) => {
                    for (k, s) in v {
                        doc.push(child(&p, k), format!("{s:?}"));
                    }
                }
                Value::Counters(v) => {
                    for (k, c) in v {
                        let path = child(&p, k);
                        doc.push(child(&path, "min"), c.min.to_string());
                        doc.push(child(&path, "max"), c.max.to_string());
                        doc.push(child(&path, "optional"), c.optional.to_string());
                        doc.push(child(&path, "sensitive"), c.sensitive.to_string());
                        if let Some(rate) = &c.rate {
                            doc.push(child(&path, "rate"), rate.clone());
                        }
                    }
                }
            }
        }
        doc
    }
}
