# Searching the node

Suppose you saw a valve name in a report and want its original source.
Ask the same authenticated store connection that supplies records and
navigation. Search takes no writer identity, gives no sensitive reveal and
cannot approve a change.

```sh
ouro search "lower tray" --field note --scope both
ouro search --scope history --change 17 --type garden.Light.v1.state --id bed
ouro search --namespace garden --field /parts/0/note --value "lower tray"
```

The [wire contract](../src/state/store/proto/store.proto) has three scopes.
Live is the default. History covers retained change snapshots. Both visits
live records first. An exact change filter requires history. A page contains
locations and a byte offset within each decoded scalar. A record that
stayed the same across several snapshots can legitimately match once in
each snapshot. There is no relevance score.

## Follow a match

Use `Client::search` with a limit from 1 through 128. If the page carries
`next`, pass it as `skip` with the same filters. Each call checks today's
grants, so concurrent changes can move a page boundary. Restart paging
if the view changed. An incomplete page cannot establish absence. The
terminal prints a warning and returns failure in that case.

For a live match, read the key again and compare its version. For a
historical match pass the hit to `Client::read_retained`. This is a separate
authenticated lookup. It checks the key, change number, hash, section and
set-aside flag, then returns the currently disclosed body. Missing and
inaccessible bodies give the same empty answer. Search strings and offsets
grant no read authority. Recheck the field in the returned body. A
set-aside change remains historical material with its disposition intact.

The [reader](../src/state/store/src/server/disclosure/search.rs) uses
the ordinary detached catalog and the reader's current masks. History
requires inspection of Change, Blob and Tree in the history namespace.
A configuration, saved record or observed state must also belong to a
currently visible, inspectable collection. Saved protection markers and
the current record's own masks and link rules apply before matching.
The historical sections are the configuration tree, persisted records,
marked observations, retained memory bodies and selected change metadata
(hash, time, requester, tree, parent, observed, memory and signer when
present). A hash without a retained body supplies no searchable text.
The search does not reconstruct missing records or make earlier documents
current. Reading a source does not independently attest a checkpoint.

## Why a search can see beyond the latest 64 changes

The recent window remains unchanged. The
[history owner](../src/state/config/src/bin/config/history/archive.rs)
publishes each committed segment end using atomic stores. It marks an
in-progress write before touching a segment. A separate worker reads
committed prefixes on demand from the same device. It checks the sequence,
frame integrity and final offset. A write overlapping the read invalidates
the result. There is no search work to await on a checkpoint.

Only the local recovery writer may register the reverse stream. Public
and member relays reject registration. A demand contains at most a cache
generation. No user query or arbitrary path goes to the device owner.
[The store](../src/state/store/src/server/archive.rs) reuses an unchanged
generation. An append can send just the new frames. Rotation, reconnection
or an outstanding reader can require a fresh snapshot. Objects remain
outside the live record inventory. Each query still traverses candidate
snapshots. The derived field index is keyed by the complete projected
body so changes in disclosure take effect even with the same version.

The archive queue has one waiting slot. The owner limits committed input to
128 MiB and single objects to 32 MiB. An archive demand waits at most 30
seconds. The field cache charges up to 16 MiB of body and index data and
rebuilds on eviction. A single indexed document is limited to 2 MiB of
UTF-8. Total process memory also includes decoded objects and temporary allocations. A busy index returns a retryable resource error. Lost coverage or
an unavailable archive leaves ordinary reads and writes operating.

The [disk tests](../src/state/config/src/bin/config/history/archive.rs)
exercise append, rotation and corruption. [Socket tests](../src/state/store/src/tests.rs)
follow a hit beyond the live window and reject a changed hash. The
[projection tests](../src/state/store/src/server/disclosure/tests/search.rs)
cover previously saved sensitive fields, nested lists and changing grants.
