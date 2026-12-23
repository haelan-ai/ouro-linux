# Can I come back to this record?

A gardener keeps a notebook of tray inspections. Some inspections have
identical notes. They still happened separately, and the observation
immediately before a note can matter as much as the note itself.

An [archive](../src/client/archive.rs) holds one ordered source. Every
occurrence has a stable scoped address. Its values are named UTF-8 scalars.
Use a different address for each observation, even when the text repeats.
Source order supplies context without relying on a wall clock.

## Retain a projection

A host first decides what it may keep. With an Ouro source,
`Entry::project(reading, &["tray", "note"])` copies selected text, flag and
count fields from a disclosed `Reading`. Missing, duplicate, hidden and
non-scalar selections fail together. For another source, an adapter can
supply entries directly. A projected scalar preserves the rendered value.
It cannot reconstruct the original type, links or authority.

```rust
use ouro::client::{ScopedAddress, archive::{Archive, Entry}, search::Query};

let key = ScopedAddress::new("garden", "garden.Inspection.v1.state", "inspection-17");
let observation = Entry {
    key: key.clone(),
    fields: [
        ("tray".into(), "lower".into()),
        ("note".into(), "first shoot".into()),
    ].into(),
};
let book = Archive::new("north", vec![observation])?;
let reader = book.reader(|address| address == &key);
let query = Query {
    field: Some("note".into()),
    text: Some("shoot".into()),
    ..Query::default()
};
let page = reader.search(&query, &[("tray", "lower")], false, 0, 5).unwrap();
let hit = &page.hits[0];
assert_eq!(hit.offset, 6);
let original = reader.get(&hit.key).unwrap();
assert_eq!(original.fields["note"], "first shoot");
# Ok::<(), std::io::Error>(())
```

## Find an occurrence

[Search](38-search.md) runs over the current archive with `Scope::Live`.
There is one immutable observation per address. There are no Ring revisions
inside this snapshot. Every additional exact filter must hold on the same
entry as the selected scalar. A page contains at most 128 field locations
and at most one hit per field. Choose source order or its reverse. A
continuation counts disclosed matches in that snapshot and order.

The host supplies the reader's whole-entry predicate. It must stay stable
during each operation. `get` and `neighbors` call it again, so a saved hit
cannot confer access. A denied anchor looks absent. A hidden neighbor is
skipped in either direction. A new snapshot or a change in disclosure
requires restarting pagination. For word matches across multiple passages,
use [recall](40-recall.md) with the same reader.

## Reopen safely

The [Unix host](../src/client/archive/local.rs) requires a private directory
under trusted parents. Call `book.publish(dir)` with the complete projection.
Cooperating writers lock that directory. Only an exact extension of the
same named source is admitted. Repeating the same import writes nothing.
A changed or shorter prefix requires a separate archive. Publication syncs
a private temporary file, renames it over `records` and syncs the directory.
After an ambiguous sync failure, reopen before retrying. A crash may leave
a private temporary file. Readers only open `records`.

`Archive::open(dir, "north")` checks the [format](../src/client/archive/format.rs)
and rebuilds the search index. Another host can use `encode` and `decode`
and supply its own storage protocol. The format starts with the versioned
magic, a source string and row count. Each row carries namespace, type, ID
and a count of name/value pairs in strictly increasing name order. Counts
and UTF-8 byte lengths are big-endian 32-bit integers. A SHA-256 digest
covers all preceding bytes. The reader rejects trailing bytes, duplicate
addresses and incomplete or damaged input.

This first format bounds the complete snapshot at 32 MiB, 65,536 entries,
262,144 scalar fields and 4,096 bytes per name or source identifier.
The limits bound decoding and the cost of rewriting a growing snapshot.
The host should bound its input independently. Reopening rebuilds the
derived index in memory. Publication rewrites the snapshot on growth.

## Trust and checks

The file owner can read the entire archive. A checksum detects accidental
damage. It cannot establish authorship, prevent replacement by the owner
or establish freshness. The filesystem must provide privacy and atomic
rename. A detached copy requires separate permission to retain and serve.
A later revocation at the original source cannot erase a copy. Live grants,
historical admission and signed changes remain with the originating host.

The [Lean specification](../proofs/Client/Archive.lean) proves prefix
preservation and idempotence, extension acceptance, same-record filtering,
denied reads and the effect of hidden insertions on visible records,
neighbors and pages. It assumes the host's disclosure decision and complete
entries. It does not verify the filesystem, encoding or Rust compiler.
[Rust tests](../tests/archive.rs) exercise Ring projection, reimport,
restart, concurrent writer refusal, truncation, corruption and revocation.
Run `make test` and `make proofs`.
