# Which passages match these words?

A greenhouse manager remembers “cold trays”. Some inspection notes mention
the trays, others the temperature. [Literal search](38-search.md) answers
where a particular string appears. [Recall](../src/client/recall.rs) can
bring back matching passages even when the words appear separately.
A score determines reading order. The reader decides which observations
matter and what they mean.

## Read the source

An [archive](39-archive.md) already has scoped addresses, a disclosure
predicate and exact selectors. Use them before ranking. This example
looks for either word within notes from the lower tray.

```rust
use ouro::client::{ScopedAddress, archive::{Archive, Entry}, search::Query};

let key = ScopedAddress::new("garden", "garden.Sample.v1.state", "sample-17");
let sample = Entry {
    key: key.clone(),
    fields: [
        ("tray".into(), "lower".into()),
        ("note".into(), "Cold near the vent.".into()),
    ].into(),
};
let book = Archive::new("north", vec![sample])?;
let reader = book.reader(|k| k == &key);
let query = Query {
    text: Some("cold trays".into()),
    field: Some("note".into()),
    ..Query::default()
};
let hits = reader.recall(&query, &[("tray", "lower")], 5)?;
let hit = &hits[0];
assert_eq!(reader.excerpt(hit), Some("Cold near the vent."));
# Ok::<(), Box<dyn std::error::Error>>(())
```

The address selectors, additional exact filters, scalar name and value
apply together. Only `Query.text` changes meaning for recall. Omitted
fields allow all scalars of a selected entry. The grant must stay stable
during a call. Each subsequent `entries` iteration, lookup or excerpt
checks disclosure again. A denied entry contributes no model input,
word counts, rank, pending count or hit.

For a live source, the host passes `recall::rank` or `recall::hybrid` an
iterator of `Field` values. Supply only disclosed fields for one source,
in stable order, with a revision when the reader may see one. Apply all
selectors before passing the iterator. Use a unique address, field and
revision per occurrence. To cite a passage, read its field again through
that source's current permissions and pass it to `hit.excerpt(field)`.
Archive hits require `reader.excerpt(hit)`.

Each hit identifies a field and a half-open UTF-8 byte range in it.
An internal digest binds the source name for an archive, address, field,
revision, range and full scalar. A change even outside the selected
range invalidates the old hit. A digest cannot authenticate the host or
grant permission to read, copy or retain data. Discard old results when
the source or reader changes.

## How ranking works

Each nonempty scalar becomes consecutive passages of up to 1,024 bytes.
A full window prefers the last whitespace in its second half, keeping
the separator. Otherwise it cuts at a character boundary. A long word
can span passages. Concatenating all passage slices recovers the scalar.

[BM25](../src/client/recall/score.rs) splits passages and queries into
Unicode alphanumeric runs and lowercases each run. Each distinct query
word contributes once. For a term appearing in `df` of `n` passages, the
weight is `ln(1 + (n - df + 0.5) / (df + 0.5))`. Multiply by
`tf × 2.2 / (tf + 1.2 × (0.25 + 0.75 × length / mean))`, where `tf` is
the passage count of this word. Lengths count words. Sum across matched
terms. Nonmatching passages count toward the mean and corpus size.
Lexical hits contain at least one query term. For punctuation, exact
spellings or phrases that may cross a cut, use literal search.

`hybrid` accepts two optional host callbacks. Ouro installs no model,
persists no vectors and initiates no network requests here. The host
must authorize each provider to see the query and selected content.

* `Encoder` supplies a query vector and optionally one vector per
  passage. Bind its 32-byte identity to the embedding space, including
  weights, tokenizer, preprocessing and pooling. A model change requires
  re-encoding. Cosine requires identical identities and dimensions,
  finite coordinates, a nonzero norm and 1 through 16,384 coordinates.
  An incompatible response fails the request. A pending vector increments
  `Ranking.pending` and leaves the passage eligible by word.
* With any vectors available, each matching list contributes
  `1 / (60 + rank)`. Ranks start at one. Equal scores receive the same
  rank. The lexical list includes word matches and the vector list
  includes every encoded passage. With no vectors, scores stay BM25.
* `Rerank` scores each query and candidate passage in the shortlist.
  The shortlist takes four times the requested count, clamped to 32
  through 128, or all candidates if fewer. Only finite scores are
  accepted. The callback has no way to add an address or edit a passage.
  A tie preserves the previous order, starting with source order.

The host can inspect each component score and the final score. Comparing
numbers across different readers, queries or ranking modes is unreliable.
A host without approved providers can use word recall immediately.

## Index records as they change

The portable [`Index`](../src/client/recall/index.rs) holds record
addresses, word counts and optional vectors in memory. A local reader can
own one. A service can maintain one per source, field and embedding space
for many readers. Every use must supply the complete current disclosure
for that reader. Never rank a shared population and filter its winners.

[Ouro Linux](../../os/src/inference/models/encoder.md#maintain-a-shared-index)
keeps the expensive passage vectors across restarts. A new process has
to recover the records, check its grants and reconstruct the associations.
The disk cache alone supplies no searchable records. Protect every copy
of the index as derived private data.

1. Start with `Index::new(None)` for words or supply the approved encoder's
   identity. Call `refresh` on a complete, disclosed view. Only a new,
   changed or incomplete field needs the encoder. A failed refresh clears
   the view. A successful one drops fields the source no longer discloses.
2. For a live collection with one selected field, reread each changed
   address through the reader's permissions. Use `Prepared::new` and
   `replace` for an active field. Use `forget` for a removal or loss of
   access. Clear the index on a broken stream and reopen from a snapshot.
3. For each query, obtain the currently permitted fields again and apply
   the selectors. Pass these fields, the query and its optional vector to
   `Index::rank`. Only those fields contribute to word statistics, pending
   counts and scores. The index never supplies a list of candidates.
4. Read each returned field again before quoting it. A mismatch invalidates
   the excerpt. Searching the cache alone cannot authorize disclosure.

For an archive, `Reader::index` accepts a selection without query text.
`Reader::indexed` applies the current disclosure predicate and selectors
again. A word-only version of the example above is

```rust
let mut index = ouro::client::recall::Index::default();
reader.index(&mut index, &Query::default(), &[], None)?;
let result = reader.indexed(&index, &query, &[("tray", "lower")], 3, None)?;
```

Cache hits require the same address, field, revision and digest of the
**entire** scalar. An archive also checks the stored source name. An
edit can arrive before its watch event. In that case the new words
are searchable immediately and the old vector cannot score the edit.
A query with an encoder reports how many selected passages lack vectors.
This work saves repeated tokenization and inference. Each query still
scans the permitted fields and recomputes their aggregate statistics.

## Limits and checks

One request takes 1 through 128 hits, up to 4,096 query bytes and 128
distinct terms. The input budget is 32 MiB of scalar text, 262,144
fields, 327,680 passages and 1,048,576 distinct term-passage pairs for
this query. Oversize input fails the request. Every call scans its
selected projection. The index counts address and field bytes against
its 32 MiB input budget, counts every distinct word per passage against
the postings limit and allows up to 64 MiB of vector coordinates.
These budgets exclude allocator and data structure overhead.

The [Lean model](../proofs/Client/Recall.lean) proves lossless character
cuts, disclosure and bound preservation under two arbitrary index
selections, independence from a hidden insertion, re-read requirements,
revocation and compatible embedding spaces. The `Recall.Index` proofs
cover exact reuse, erasure, replacement and equality of ranking inputs
when caches differ only outside the selected view. They assume a faithful
binding check, stable grants and scoring functions determined by their
disclosed inputs. Additional lemmas cover reuse after restart, withdrawal of read or execution authority and separation of cache bytes from committed history. The model leaves digest implementation, UTF-8 indexing,
floating-point arithmetic and model quality to other checks.
[Rust tests](../tests/recall.rs) exercise those retrieval boundaries
with synthetic records and vectors. Run `make test` and `make proofs`.
