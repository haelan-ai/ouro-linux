# What else uses the shared valve?

You are about to water the sunflowers. You know which valve supplies them. Before you open it, you want to know what else will get water.

The sunflower room can tell you which valves belong to it. The valve has a setting called `open`. Nothing in that setting tells you that the orchids share it.

Do we have to teach the valve about every room that uses it? Each room already names its members. We can start at the valve and read those same relationships in reverse.

```text
Sunflower room ── member ───┐
                            │
Orchid room ───── member ───┼──► Shared valve
                            │
Watering note ─── about ────┘
```

There is a third record here. Someone wrote “Check both rooms before watering.” The author put the valve's address in the note's `about` field. That gives us a way to find the reminder without knowing its name. The distinction between *belongs to* and *is mentioned by* matters. The valve belongs to two rooms. It belongs to no note.

## Try it

Run `make greenhouse` and open [the gardener's investigation](../examples/greenhouse/navigation.rs). Look for **What else uses the shared valve?** The gardener starts from a room and follows one link to the valve. Here is the next question, with the valve's address in hand.

```rust
use std::num::NonZeroUsize;

let readers = [gardener];
let nav = engine.ring(&readers).navigation();
let mut incoming = nav.references(valve);
let two = NonZeroUsize::new(2).unwrap();

while incoming.has_more() {
    for link in incoming.page(two) {
        println!("{} uses {} in {}", link.source, link.target, link.field);
    }
}
```

A link retains its original direction. Start from the valve and `link.source` is still the room or note. Follow that address with `nav.get(&link.source)` to read it. A caller can stop after the first page or keep the iterator and pick up where it left off.

Now imagine the valve is visible to you and the orchid room is private. Even a count of three incoming links could give away the room. Ouro first asks what you may see. It then builds both directions from that answer. A hidden room occupies no place on the page and cannot turn on a **Next** button.

**An empty answer means the reader found no disclosed match.** Before watering, a gardener who needs a complete inventory still needs evidence that this view covers every room.

## Start with one address

| Question | Rust call | What comes back |
| --- | --- | --- |
| What is here now? | `nav.get(key)` | One live reading with the fields this reader can see. |
| What does this kind of record mean? | `nav.describe(&key.type_name)` | The visible schema record for this exact type. |
| Where can I go from here? | `nav.links(key)` | Outgoing membership and labeled references. |
| What points here? | `nav.references(key)` | The same links, found by their destination. |
| What belongs here? | `nav.members(key)` | Direct members only. |
| What changed here? | `nav.history(key)` | Accepted changes to this address, newest first. |
| Who supplied the value I see? | `nav.why(key)` | The decision behind the current value, when available. |

The Foundation gives a field its shape. A writer supplies addresses in `Value::Members` or labels and addresses in `Value::References`. A string that looks like an address remains text. Two labels pointing to the same address remain two relationships. No writer has to maintain a reverse list.

Each question follows one step. Cycles are harmless until a caller decides to keep walking. For a whole system, [`View::below`](../src/ring/disclosure.rs) walks membership recursively, visiting each address once. A reference to a valve in another room cannot bring that room into the system.

## What can the reader learn?

The [Ring](../src/ring/disclosure.rs) checks the reader and every delegate. A relationship requires visibility of both endpoints and `Link(source, target)` in the direction the writer declared. Reading backwards uses the same grant. A membership field can be visible on its own. A labeled reference also needs `Inspect` on the source. A sensitive field requires its own grant in either case. The schema has a separate address with its own permissions.

Knowing what a valve affects gives the gardener no permission to operate it. The [greenhouse](../examples/greenhouse/main.rs) tries the change before and after the gardener receives that permission. The Engine judges each proposal independently.

### What happened to this setting?

A gardener opens the valve. Someone else tries to close it and receives a refusal. Which decision explains the setting? Now suppose a worker registers an obligation to clean up the valve when it is retired. That decision succeeds. Does it explain why the valve is open?

`history` includes the opening and the cleanup obligation. `why` finds the opening. It identifies the participants or the release responsible for the value. Intentions need evidence of their own. The setting alone cannot tell us why the gardener wanted water, or whether water flowed.

- **Grant history deliberately.** `See` and `History` together disclose the kinds of accepted changes and participant names for this address, including earlier occupants and removed records. Tracking the current revision is a separate permission.
- **Read past values under today's grants.** The Ring projects a recorded write with the same field rules as a current read. Historical links require a currently visible destination. An answer can identify its request only when the reader can follow that link and inspect and track both live endpoints.
- **Keep the scope of the evidence clear.** A batch contributes just this address's part. The private journal retains refusals. A restored record leads to its recovery, with no invented account of the preceding run. Generated records and recoveries can have a known cause without a value in the proposal. Expiry can end visibility without another write. A missing live value has no current `why`.

## Where the work happens

Start at [`Ring::navigation`](../src/ring/history.rs). One immutable borrow keeps the readings and the history decisions together. The Engine prepares a disclosed view in memory. The first relationship query builds [an index](../src/client/navigation/index.rs) over that view. Pages bound the number of rows handed to the caller. Preparing the view still takes work proportional to the records considered. [The Engine](../src/engine/mod.rs) separately indexes installed changes by address as it records decisions.

A saved [`View` or local client](../src/client/navigation.rs) can navigate the information it already received. Rust makes the two journal questions available only on a live investigation. After a change, open a fresh investigation to see the new state and permissions. These calls run in the same process as the Engine.

## Which valve did we change?

A greenhouse starts with one valve. The gardener supplies a document for
`garden.Valve.v1.configuration` and leaves out the name. Later, another
gardener adds a valve named `east`. When we ask what happened to the first
valve, should we include changes to the second one?

Ask for the unnamed record to see just the first valve. The type already
includes its namespace. A name selects one sibling and a wildcard selects
the collection.

| Address | Selection |
| --- | --- |
| `garden.Valve.v1.configuration` | The unnamed valve |
| `garden.Valve.v1.configuration/east` | The valve named `east` |
| `garden.Valve.v1.configuration/*` | Every valve, including the unnamed one |

The [document](../src/foundation/record/document.rs) and the stored
[record](../src/foundation/record/name.rs) have the same address.
The storage key reserves `default` for the unnamed instance. Writers
cannot give a second valve that name.

## What changes across a connection?

Imagine a gardener visiting from a different machine. The gardener can pause between pages. In the meantime someone could remove the valve or withdraw a grant. The [shared client](../src/client/navigation/hosted.rs) can keep a question open or give the caller a position to resume later. Each page must continue the same ordered answer.

Suppose a second gardener takes that position to a different connection.
The host reads the evidence again under the second gardener's permissions.
If the visible answer differs, the gardener must start again. Two people
can exchange a place in a list without exchanging their grants. A position
identifies the question and the visible relationships. Opening a record
later reads its value at that time.

The host can publish evidence of its own. It can say that a judgment cites a whole collection, or that a particular change affected a setting. The remote `why` and `history` follow those published statements. The private decisions you can investigate inside the Engine stay there. A client can ask what a host disclosed without receiving a copy of its journal.

The [client tests](../tests/routes.rs) try changing the question, repeating rows, switching the answer between pages and passing an ordinary reference off as membership.

Knowing who recorded a low reading still leaves a question. [Why is the tray dry?](26-evidence.md) follows the reading into a gardener's investigation.

## How to check it

[The Lean model](../proofs/Client/Navigation.lean) proves that looking backwards preserves a disclosed relationship, that hidden links cannot affect a page or its continuation, and that a reference cannot create a route for an operation. It also proves which accepted write wins when newer entries are unrelated, refused or concern cleanup. The model assumes correctly classified effects in newest-first order and takes field filtering as an input.

Run `make check` to replay the proofs, compare [Lean](../proofs/Cases/Navigation.lean) and [Rust](../examples/compare/navigation.rs) across 4,160 combinations of grants, and run the greenhouse. [Navigation tests](../tests/navigation.rs) cover cycles, revocation, removal and batches. Separate tests cover [sensitive readings](../tests/rate.rs), [answers](../tests/intake.rs) and [recovery](../tests/recovery.rs).

## The six rules

1. **Keeps self-description.** Schemas describe the fields that carry relationships.
2. **Keeps limited authority.** Every participant needs the grants for the answer.
3. **Keeps one way in.** Navigation offers no way to submit a change.
4. **Keeps everything a record.** The index can be rebuilt from disclosed records.
5. **Keeps measurement.** The release distinguishes a history grant from permission to track a revision.
6. **Strengthens traceability.** A reader can trace one setting to the accepted decision that supplied it without opening the entire journal.
