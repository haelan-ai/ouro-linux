# What can a visitor see?

A visitor asks to see the trays in a greenhouse. You show them the one tray they have permission to inspect. At the bottom of the page is a button labeled **Next**. They click it. The page is empty.

You just told them something about the rest of the greenhouse.

The same problem arises when a reader follows a link. [What else uses the shared valve?](25-navigation.md) shows how to look in both directions without disclosing a hidden room.

The mistake happened before anyone drew the button. Someone counted all the trays, divided them into pages and then removed the trays the visitor couldn’t see. Even a correct decision about each individual tray can leave the visitor with information about the others.

## Start with the reader

Imagine three trays named `a`, `b` and `c`. The visitor can inspect `a` and `c`. A gardener can inspect all three. Each asks for two trays at a time.

```text
                         a   b   c
                             │
                 What may this person see?
                       ╱           ╲
                visitor             gardener
                  a c                 a b c
                   │                    │
             first page            first page
                  a c                  a b
                 done              more after b
```

The visitor gets the same answer they would have received if tray `b` had never existed. That includes the absence of a link to another page. The gardener gets a continuation, a value that tells the system where to resume.

The **Ring** governs what each reader may see. The **client** asks questions about the answer the system has permission to give. A reader can inspect a meter without owning it. The meter can report without seeing the rest of the greenhouse. The person who can see an address might still lack permission to inspect its fields.

## Try a read

Run `make greenhouse` and look for the gardener’s two readings. In [the example](../examples/greenhouse/light.rs), the gardener asks the Ring for a snapshot while the first light meter is responsible for the sunflower room.

```rust
let mut morning = engine.ring(&[gardener]).client();
```

The first meter reports 40 pulses. Its replacement reports 47. Reading the morning snapshot again still gives 40. Asking for a new snapshot gives 47. An answer needs a time as well as an address. The two numbers also came from different meters, so subtracting them would tell us very little about the change in light.

## Follow the question through the code

A **collection** groups instances of one type in one exact namespace. The type `garden.beds.Tray.v1.state` belongs to `garden.beds`. A pot with the same ID as a tray is a different record. A reader should never have to guess which one it received.

| Question | Method on [Client](../src/client/mod.rs) | What to look for |
| --- | --- | --- |
| What collections are discoverable? | `catalog` | Counts apply to the reader. A discoverable collection can have zero disclosed records. An absent encoded size is different from zero bytes. |
| Is this the tray I asked for? | `read` or `get` | The public address supplies the namespace through its type. A storage key also carries the partition explicitly. Every part of the returned key must match. |
| What comes after this tray? | `page` | Rows belong to the requested collection and advance strictly beyond the cursor. A continuation names the last returned address. Pass it back unchanged. |
| Can I have all the rows? | `list` | Follow the pages to the end. A failure on a later page returns an error and discards the unfinished list. |

[Source](../src/client/mod.rs) is the small interface a system implements to answer those questions. It supplies its own record and error types. The [local source](../src/client/local.rs) uses a view that the Ring has already filtered. It only counts visible readings. A remote source may also publish descriptions of empty collections or compute a value only when asked for its exact address. Discoverability, readability and enumeration are separate promises.

[Page selection](../src/client/page.rs) takes disclosed rows in order. A count of zero removes the count limit. A source can still bound the number of bytes in a response. If a single permitted record exceeds that budget, it travels alone so the reader can advance. A source with a hard maximum record size must enforce it separately.

The client checks replies before returning them. It cannot reconstruct a missing row or recognize every disclosure mistake made by a source. A source that returns records the reader should never have received has already crossed that boundary. Filtering must happen where the source still knows the reader’s permissions.

## What the proof covers

[The Lean model](../proofs/Client/Query.lean) represents a collection, ordered identifiers and a disclosure decision for each row. `hidden` shows why adding an invisible row cannot change a lookup or a page, including its continuation. `complete` shows that following pages with enough steps recovers the visible suffix of a fixed, strictly ordered snapshot.

A connection to a changing system might answer the next request after a tray was moved or a grant was withdrawn. The cursor says where to resume. It gives no guarantee that time stood still. A live watch also needs rules about changes, deletions and gaps. [Did the tray move?](17-watches.md) follows a reader through a change and an interruption.

Run `make compare` to compare [256 Lean cases](../proofs/Cases/Query.lean) with [the Engine](../examples/compare/query.rs). The cases vary which trays are visible, whether a pot with the same ID is visible, the starting address and the count limit. [Rust tests](../tests/client.rs) separately exercise malformed replies, byte limits and interruptions. The model assumes disclosure decisions as inputs. It makes no claim about timing, network failures or a particular transport.
