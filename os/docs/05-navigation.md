# What did the node see?

A name stops resolving. Someone changed the name server a minute ago. Should
you undo that change?

Before you decide, ask how the node knows that names stopped resolving. Ask
what changed separately. A failed lookup tells you what happened when the
node tried to reach a name server. A change tells you what somebody asked
the node to do. You may need both to explain the failure.

```text
network/resolvable                        history.Change.v1.state/17
        │                                          │
        │ cites                                    │ changed
        ▼                                          ▼
network.Lookup.v1.telemetry/*             network.Route.v1.configuration/lab
```

The left side is how the [network controller](../src/systems/network/src/main.rs)
reports its evidence. The right side is an example of a change the
[configuration service](../src/state/config/src/bin/config/history.rs)
might publish. There is no arrow between the two. You still have to check
which route the machine would use to reach the name server.

## Take one step

Suppose you already have a connection to the node. Start with the judgment
named `resolvable` and ask for the evidence it cites. In the Rust client a
`Point` is an address you can start from or follow. It can name one record,
a whole collection of records, or a judgment about a condition.

```rust
use std::num::NonZeroU32;
use store::client::{Client, Result, navigation::Point};

fn inspect_dns(connection: &mut Client) -> Result<()> {
    let mut reader = connection.reader();
    let condition = Point::Condition {
        namespace: "network".into(),
        name: "resolvable".into(),
    };

    // Ask for a few citations. A collection counts as one citation.
    let limit = NonZeroU32::new(8).unwrap();
    let mut evidence = reader.why(condition);
    let first = evidence.page(limit)?;
    if !evidence.finished() {
        println!("There are more citations.");
    }

    // With the first question set aside, choose what to open next.
    for link in first {
        if let Point::Collection(collection) = link.target {
            let lookups = reader.page(&collection, None, limit.get())?;
            for lookup in lookups.rows {
                println!("{}", lookup.key);
            }
        }
    }
    Ok(())
}
```

The `*` in the diagram means the controller cited the collection. One
lookup might be enough for your investigation. You can also continue
through the collection using `lookups.next`. If you want every citation,
keep the first question open and call `evidence.page(limit)` until
`evidence.finished()` before asking the reader another question.

## Choose the next question

| What do you want to learn? | Call on the reader | What you receive |
| --- | --- | --- |
| What does this record say now? | `get(&key)` | The disclosed record, if available. |
| What do its fields mean? | `describe(&key.collection())` | The schema, subject to its own read permissions. |
| What does this record name? | `links(&key)` | Outgoing links through declared fields. |
| What names this record? | `references(&key)` | Incoming links, including citations of its whole collection. |
| What belongs to this system? | `members(&key)` | Direct members. You decide whether to descend further. |
| Which published changes affected this address? | `history(&key)` | Change links, with numbered changes in descending order. |
| What evidence did the writer cite? | `why(&key)` or `why(condition)` | The writer's explicit citations. |

The last five calls return a walk. Each row keeps the original source,
field, role and destination, even when you find it by looking backwards.
A citation can also identify a field on the destination. To read a change
you found through `history`, open the row's **source**. To inspect the
evidence you found through `why`, follow its **target**.

A change can outlive a deleted document. You still need access to the
document's collection and to the published change. These links tell you
what the publisher reported. A reader gets no access to the Engine's private
journal. The absence of a citation leaves the question open.

## One investigation, several readers

A person at a terminal can follow the same evidence as someone looking at
the records screen. An agent can request one of these steps as a tool call.
The [shared reader](../src/state/store/src/client/navigation.rs) takes the
connection each caller already holds. A different grant can give a
different answer.

```sh
ouro navigate why network/resolvable
ouro navigate describe network.Lookup.v1.telemetry
ouro navigate history network.Route.v1.configuration/lab --limit 4
```

The first call shows what the condition cites. The second explains the
fields in a lookup. The third asks about a particular route. None of these
reads establishes that the route broke DNS. To test that explanation,
inspect the lookup, the route that matches its destination and the evidence
about its gateway.

An address in the third answer establishes that a change was published.
Reading that change takes another call. Reading a record mentioned by that
change takes another. This distinction matters when you want to know
which evidence an investigator actually requested.

The type gives the full namespace. The route named `lab` has the address
`network.Route.v1.configuration/lab`. The [record name](../../lib/src/foundation/record/name.rs)
keeps everything after the first slash together, including a prefix
length in a route ID. A condition keeps its own `namespace/name` form.
For example, `time/synchronized` cites `time.Sync.v1.state#synced`.

The namespace description explains what its owner judges, even if
the owner never reads back the applied documents. This is how a
reader can discover the trust service's revocation settings.

A program that writes no types still has a `satisfied` condition. For
example, the test role `reach-caller` publishes that condition under
`reach.caller`. Follow its source to the program record whose ID is
still `reach-caller`. The [inventory](../src/machine/security/plugin/src/inventory.rs)
checks for collisions before the node uses the declarations. A role's
status gives it no authority to write records in that namespace.

## How do I select an unnamed record?

For the hostname, give the type alone. To name a whole collection,
append `/*`. Quote the wildcard so the shell passes it to the command.

```sh
ouro navigate history network.Hostname.v1.configuration
ouro navigate references 'network.Route.v1.configuration/*'
```

The [document identity](../../lib/src/foundation/record/document.rs)
reserves `default` for the unnamed slot inside the store. An explicit
document name cannot use that ID. The `document:` prefix asks the
reader to validate the address as a setting.

## Where does a link come from?

The [node controller](../src/systems/node/src/programs.rs) lists the
programs that belong to each system. Here is the relevant part of the
schema for `node.System.v1.state`.

```yaml
fields:
  - name: programs
    description: the programs that belong to this system, as init names them
    type: list
    items:
      type: text
    link: node.Program.v1.state
    relation: member
```

`link` says how to read a value as an address. Each program name is the ID
of a program record. `relation` says what the publisher means by naming it.
An ordinary link can omit the role. `member` identifies a direct member,
`cause` cites evidence and `change` names an affected document. A mention
in a paragraph stays text. The writer maintains just the forward list.

A change uses `link: document` to refer to a setting. A route named
`lab` has the address `network.Route.v1.configuration/lab`. The hostname
setting needs no name. Both its document and its record use
`network.Hostname.v1.configuration`. The configuration service publishes at most the
[newest 64 changes](../src/state/config/src/bin/config/history.rs).

## What survives an upgrade?

Suppose the node accepted an upgrade on Monday. On Tuesday the new
release has to recover that request before it can commit. Each saved
record carries the declaration that explained its contents to the writer.
If the next writer publishes a different declaration at the same address,
the store can refuse to hand it those contents. Even adding a line of
metadata to a field shared by all observations can affect that decision.
Only the words that say how a client shows a record, such as `tab`,
`label` and `good`, stay out of it. The [vocabulary](../src/state/store/src/described.rs)
marks each of them, since they say nothing of what the record holds.

Consider a tray with seven seeds. A new writer can read the count even
if it now records an optional text label. It must leave an absent label
absent. Changing the count to mean seven *missing* seeds would require a
different contract. A reader cannot infer that distinction from the
number alone.

For a transition, the writer can identify exact earlier publications in
`predecessors`. Each entry is the lowercase SHA-256 of the complete
published declaration, including fields supplied by the store and the
persistence mark. A single space separates entries. The store separately
checks that only optional top-level text facts were added or explanatory
text on plain text facts changed. Existing choices, units, types, links,
ordering, retention and protections still have to agree. The writer is
responsible for checking that any wording change preserves the meaning.
The store validates the saved rows as a collection before publishing
them. A fresh observation or deletion at an address still wins.

The [history writer](../src/state/config/src/bin/config/history.rs)
keeps the original record bytes and the new declaration, omitting the
live reader's predecessor list. A future writer can therefore read this
checkpoint by exact equality. Older checkpoints remain as they were.
After a refusal, history keeps the affected collection's saved evidence.
An empty live listing during recovery cannot establish a deletion.

The store already supplies a top-level `source` link on observations.
It identifies the nearest cause. The [reader](../src/state/store/src/server/disclosure/navigation.rs)
can therefore answer `why` without adding `relation: cause` to the
[published field](../src/state/store/src/described.rs). A nested field
or a configuration field named `source` has no such meaning by default.
An explicit role takes precedence. Following the link still requires
access to both ends.

This distinction lets a reader learn a new way to follow old evidence
while the [recovery checks](../src/state/store/src/continuity.rs) stay
in force. A writer changing the actual meaning of saved data still
needs a new version or an explicit conversion. Run `make continuity`
to check the [model](../proofs/Continuity.lean) against the [store](../src/state/store/src/tests.rs),
then [upgrade between two releases](02-building.md#can-an-installed-node-upgrade)
to test the handoff on a running machine.

## What can a reader learn?

If a private program is the only other member of a system, even a button
offering a second page could reveal it. The [store](../src/state/store/src/server/disclosure/navigation.rs)
checks the reader and any delegation, masks fields, and selects visible
links before it decides whether another page exists. A role grants no
authority. An empty result means there was no disclosed match.

The [client](../src/state/store/src/client/query.rs) sends one question
through the [read service](../src/state/api/src/main.rs). Each page takes
a fresh reading under one store lock. A continuation carries a position
and a fingerprint of the question and its ordered, disclosed links. If
that answer changes, the service returns `Aborted`. Discard the incomplete
answer and ask again. An unrelated private change leaves the position
usable. Following a link later is a new read. Its value may have changed.

A reply carries at most 128 links and fits the store's 4 MiB page limit.
A reverse lookup still scans records on the node on each page. The bound
limits the reply size. It gives no guarantee about lookup time.

## What stays in the live history?

The [publisher](../src/state/config/src/bin/config/history/window.rs)
keeps the newest 64 changes available in the store. Each change needs
its own object, its configuration and persisted-record trees, the blobs
they name, and any saved memory and observations. The store also serves
the configuration tree and relevant blobs in readable form. A hash in
two collections gives two addresses.

When the window moves, the publisher supplies the incoming objects first.
It updates the new oldest change in place with the index needed to verify
the chain. It retires a live address only after its last visible change
leaves. Even a blob shared only by the outgoing and incoming changes
remains available. The durable segments and TPM checkpoints follow their
own retention and verification rules. This bounds the number of snapshots
being served. Their sizes depend on the records they contain.

The window counts the snapshots that need each (collection, hash)
pair. A rotation adds the incoming references first, then subtracts
the outgoing ones. Deciding whether to retire a body takes one index
lookup per outgoing address. The number of older snapshots no longer
multiplies that work.

The [history](../src/contract/history/mod.rs) indexes change numbers and
memory digests during both append and replay. A memory lookup scoped
to a record still verifies the complete requester address. Replaying
an overlapping segment keeps the first occurrence of each change.
Checkpoint selection walks backwards from the head until it finds
an eligible entry.

When a body at the same address equals the previous body's full text,
the writer reuses its hash. Missing bodies go through ordinary encoding.
Salting and handoff inspection borrow the retained bodies. Recovery still
requires the complete tree. These changes avoid repeated copies and
hashing while keeping the existing disk format, retention policy and
checkpoint identities. They do not bound the size of one large snapshot.
A full catalog and a whole-store watch can be deferred during an
[active handoff](02-building.md#lifecycle-during-an-upgrade).

When a program exits, the store rechecks each watch. Large history
bodies can make that expensive while the shutdown writer needs the same
store for its final snapshot. The [watch](../src/state/store/src/server/disclosure/watch.rs)
records whether it disclosed a row verbatim without consulting a target
when the watch opened or the row changed. On a later review the store
can skip parsing that same body if the mask and link rules still match.
It checks the reader's authority and secrecy again. A reference to a
visible target still counts as a dependency. Losing access to the
target can change the answer without a new source revision.

For a baseline comparison the client asks for one
[marked opening](../src/state/store/src/client/watch.rs). The store
reads the caller's visible observation schemas first and copies only
the values included in marks. Both passes use the same lock. The reply
has no ongoing subscription. An older server can return its full opening,
so the caller still selects by the disclosed schemas. A full watch remains
available when the consumer needs every visible change.

A [catalog](../src/state/store/src/server/disclosure/catalog.rs) counts
the bytes a reader can list. It captures the permitted rows, schema and
access decisions at one instant, including the claims needed to check
links outside the requested namespace. It releases the lock before
masking and parsing the copied bodies. A concurrent writer can proceed
while the catalog still reflects the earlier view. Copying those rows
and opening a full watch still cost time proportional to the data.

## What happens when writers leave?

At shutdown, history asks for one opening containing the visible
persistent state declarations and their rows. An empty declared
collection matters. It can establish a deletion, while a missing writer
may simply have yet to recover its data. History still checks declaration
compatibility, retention and the final checkpoint. This read skips the
live history objects and creates no subscription.

Each departure also makes the store [recheck existing
watches](../src/state/store/src/server/disclosure/watch.rs). It rechecks
the grant and secrecy on every pass. A previously disclosed record can
skip repeated parsing only if it was returned unchanged, the projection
consulted no link target, and the bytes, revision, mask rules and link
shape still match. A link to a readable target still counts as a
dependency. If access to that target changes, the link may disappear
even with no edit to the source.

Run `make proofs` for the [window, opening and refresh models](../proofs/Continuity.lean).
They check reachability after rotation and selection under a fixed
disclosure. They also show why a previously visible link requires a
fresh check. Equality of deferred counts assumes the projection at each
key is preserved. `make unit-test` checks that assumption against Rust
readers with different grants, masks, links and a retiring writer.
Neither check gives a deadline guarantee. A reboot still requires the
[ordinary checkpoint confirmation](../src/state/config/src/handoff/transition.rs).

## Follow a saved view

The [snapshot reader](../src/state/store/src/client/navigation/snapshot.rs)
takes canonical record addresses, their disclosed contents and the
citations of disclosed conditions. Supply one reader's view after the
store has checked permissions and masked fields. Mixing views could
create a path that neither reader could follow. A snapshot has no
connection to the node and cannot recheck a grant.

Both readers use the [same code](../src/state/store/src/navigation.rs)
to interpret declared field roles, select direct links and construct
relationship pages. A continuation works across the two readers when
the question and the ordered, disclosed answer are the same.

An ordinary link to an instance needs the saved record and its declaration.
A published change can still name a removed instance if the collection's
declaration survived. Signed intent can retain names in its original text.
A name and a schema alone grant no access to those values. If the view
lacks the requested subject or a matching publication for its history,
the reader reports that the view has no recorded answer. An empty page
for a known subject means no match was disclosed in this view.

## Check the boundary

Run `make fields` to compare the [Linux reader](../src/state/store/src/server/disclosure/tests/navigation.rs)
with the [Lean cases](../../lib/proofs/Cases/Routes.lean). Four collections
give a reader 16 possible sets of permissions. A delegate has the same 16
possibilities. The comparison checks the five relationship counts and
whether a second page exists in all 256 combinations.

The store unit tests also save a watch under each pair of grants and
compare the first page of each relationship query with the live reply,
including the continuation when one exists.

The [proofs](../../lib/proofs/Client/Routes.lean) assume the host supplied
correctly masked citations and model answer identity by exact equality.
The transport uses a fingerprint to recognize the same answer. The
[socket test](../src/state/store/src/tests.rs) exercises that distinction
by changing membership between pages.

Run `make smoke-test` to [follow the links on a booted node](../tools/xtask/src/scenarios/records.rs).
The test reads the system that contains `init`, follows the program back to
that system, checks the resolver's citations and finds a published change
to the clock setting over the node's API. It then exercises all seven
questions through the terminal binary against the same disposable node.

## The six rules

1. **Strengthens self-description.** Publishers can describe why they name another record.
2. **Keeps limited authority.** Reading a relationship requires access at both ends.
3. **Keeps one way in.** The existing read service checks each call. A walk has no write operation.
4. **Keeps everything a record.** A reverse link comes from the same published field as the forward link.
5. **Keeps measurement.** The reader and the service ship as part of the programs that use them.
6. **Strengthens traceability.** A reader can follow explicit evidence and published changes separately.
