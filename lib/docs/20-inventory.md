# Who belongs in the greenhouse?

A greenhouse has two light meters and two displays. The gardener wants
one display in the window. The second is a spare. She wants to turn it
on and check its wiring before she lets it show any readings.

The spare can be in two quite different situations.

* The gardener included the spare and gave it no rights. We know exactly
  what it may do.
* Its declaration went missing. We have no way to tell what the gardener
  intended, or what other information we lost.

Both situations can leave a dark screen. Only the first gives us enough
information to start the system the gardener approved.

## Where does that knowledge come from?

Imagine getting a box of plants with a packing list. Counting the plants
and writing down the count tells you what arrived. To know whether anything
is missing you need the list the sender made before shipping.

For a program we need a little more. Suppose someone replaced the spare's
declaration with a copy of the window display's permissions. The names
still match. The release therefore identifies each declaration by name
and by a digest of its exact contents. The party responsible for the
release authenticates that list. The machine checks the bytes it received
and interprets those same bytes.

```text
approved names and digests       declarations that arrived
             │                              │
             └──────────────┬───────────────┘
                            ▼
                   Inventory::check
                            │
          missing, extra,   ├──► refuse the whole set
          repeated, changed │
          or unreadable     ▼
                    checked declarations
                            │
                  assign each user's rights
                            │
                   listen for requests
```

The [Ring's inventory check](../src/ring/authority/inventory.rs) is
independent of how a host packages its declarations. Its result has a
private constructor. The host supplies the expected list and a decoder.
It is responsible for authenticating the list, reporting every file error
and preserving the identities to which it assigns rights.

In the [greenhouse](../examples/greenhouse/light.rs), follow `plan` to see
what happens when a declaration disappears. Then follow `handoff`. Both
displays try to claim the collection **while it is still available**. Both
fail. After the meter publishes a reading, only the window display can
see it. Reading a measurement and owning its source are independent.

If two programs use one identity, that identity can exercise the rights
of both. Use distinct identities whenever two participants must be kept
apart. A second program name alone creates no such boundary.

## Does permission last while a request waits?

The gardener lends a visitor permission to inspect the orchids. The
visitor asks for an inspection while the gardener is busy. She withdraws
the invitation before the request reaches the front of the queue.

A copy of yesterday's invitation explains why the visitor asked. To
decide whether the inspection may begin, the Engine also needs to know
whether that particular invitation is still in force. A replacement with
the same name might belong to someone else.

```text
identify caller ──► preserve the evidence ──► wait
                                              │
                         compare with the current sources
                              and reserve the action
                               in one decision
```

A host that queues delegated work keeps each source's identity and
revision with the request. A change, withdrawal or expiration requires
a fresh decision. The host also has to preserve the limits imposed by
each party. Being permitted to ask on a visitor's behalf gives the
program no power to broaden that invitation.

## What can we establish?

Run `make check` to try the greenhouse and compare the
[Rust cases](../examples/compare/inventory.rs) with the
[Lean cases](../proofs/Cases/Inventory.lean). They vary missing, changed,
extra, invalid and repeated declarations, user identity, reading and
delegation independently.

A second experiment varies the gardener's permission and the assistant's
scope. Try the [Rust example](../examples/compare/reservation.rs) next to
[the Lean cases](../proofs/Cases/Reservation.lean). Both the pending
request and a fresh one see the same current grants. Only the fresh one
can use a replacement. The comparison checks approvals and refusals.

In [the model](../proofs/Ring/Inventory.lean), `complete` accounts for every
approved declaration and excludes every unapproved one. `exact_rights`
works in both directions. Every right survives and every right has a
source. `stale` rules out exercising a changed source, and `narrow` shows
that adding another required source cannot turn a refusal into permission.

Those theorems assume faithful evidence. Establishing that a device booted
the approved code, that a caller really is the visitor and that the host
preserves the check through the moment of use requires evidence from the
implementation. Even a successful reservation tells us only that someone
may begin an inspection. We still need a report to learn what happened
to the orchids.
