# protocol

Open [gateway.rs](gateway.rs) to see what programs on a node agree on. A writer and a reader need the same address for a record, the same understanding of its fields and a way to check what changed.

## The Foundation

[Ouro](../../../lib/docs/08-bootstrap.md) supplies the record model, the standard library and the checks on a proposed schema. The [protocol](foundation/README.md) lets a program declare its fields at compile time. The state service uses the same vocabulary when it receives a schema over a socket. The service checks the caller's permissions separately.

## Who may use a record?

A schema describes what a report means. The reader still needs a grant and the writer still needs a turn. The gateway exposes the [Ring’s shared decisions](../../../lib/src/ring/authority/mod.rs) for recognizing credentials, interpreting permissions, limiting delegation and assigning a collection to one writer. [Who can speak for the greenhouse?](../../../lib/docs/09-authority.md) explains why each decision requires different evidence.

Linux supplies that evidence. A Unix socket identifies a peer. The signed release declares what that program can claim. A program can represent a caller only within the applicable restrictions. Follow the [Linux service](../state/store/src/server/authority.rs) and [writer sessions](../state/store/src/writer.rs) to see how they meet.

## What does the reader learn?

A private note changes. Can a reader tell by watching the report? By counting the bytes in it? By following its sources? Start with [the greenhouse](../../../lib/docs/11-disclosure.md) for the reasoning. Then follow one Linux read.

1. [The listener](../state/store/src/server.rs) identifies the caller and any participants represented by the caller. [Evidence](../state/store/src/server/disclosure/evidence.rs) binds a delegation to the revisions that justified it. A replacement requires a new request.
2. [The reader](../state/store/src/server/disclosure.rs) selects records and checks grants under the same lock as mutation. [The Ring](../../../lib/src/ring/disclosure/policy.rs) separates discovery, inspection, tracking and links. Linux includes the revision in an ordinary read so the reader can use that revision in a conditional edit. A write or execute grant alone can allow discovery without disclosing the contents or counts.
3. The reader masks sensitive values and filters declared source links before pagination and counting bytes. A signed configuration or request includes the names in the submitted document. Permission to read it includes those names. Reading the named records requires their own grants. Ordinary watches never deliver secret bodies. An exact watch can receive an empty deletion receipt.
4. [The subscription](../state/store/src/server/disclosure/watch.rs) remembers what the reader has already seen. [Delivery](../state/store/src/observing.rs) compares the next view with that one before queuing an event. The same rule covers setting and clearing a condition. A lost claim can withdraw a retained record from the reader’s screen without erasing it from the store.

The permission lines forwarded at request time belong to that request. The store rechecks its own claims and the local records supporting delegation. A live request cannot discover a change in an external credential source unless the host communicates it. A queue may still deliver what the reader was allowed to see when the event was accepted. Trusted in-process callers of the raw store remain responsible for protecting what they read.

## Where does the decision happen?

Follow the [state service](../state/service/README.md) from an authenticated caller through a configuration review. The gateway exposes the [hosted Engine](../../../lib/src/engine/hosted.rs) for encoded records and typed judgments. That Engine and the [greenhouse](../../../lib/docs/14-live.md) use the same [ordered submission](../../../lib/src/engine/live.rs) and [record rules](../../../lib/src/ring/mutation.rs). The store holds the lock that keeps host evidence stable during a decision.

## Did the owner accept the change?

A person asks to change two settings. Two programs are responsible for them. The first program agrees and disconnects. Can the next program to claim its name inherit that decision?

Start with [the greenhouse inspection](../../../lib/docs/13-admission.md) for the distinction between a setting and a request. Then follow one apply through Linux.

```text
                       Intake::decide
                             │
                 declared role and lifetime
                   ┌─────────┴──────────┐
              configuration          one request
                   │                    │
            review the whole       reserve a result
                 proposal              address
                   │                    │
          recheck under lock       read the answer
                   │                    │
             all or nothing        follow the same ID
```

1. [The intake](../state/config/src/intake.rs) authenticates the caller, handles signatures and checks its permissions. The [Engine](../../../lib/src/engine/admission.rs) separates a set of settings from one bounded request. A program acting for a requester cannot use that route to replace configuration.
2. [Configuration](../state/config/src/intake/configuration.rs) merges edits with existing documents and sends the full affected configuration to each owner. [The store](../state/store/src/review.rs) fixes the generations of the verdict and setting claims, the previous setting revisions, the proposed replacements and the required verdict keys. It checks that each answer address is vacant when the corresponding proposal is published. When the last answer arrives, the store checks all the evidence again under one lock. A new owner, an edited proposal, a missing acceptance or a changed setting stops the entire installation. Clearing a namespace also needs a verdict.
3. [A request](../state/config/src/intake/request.rs) gets an ID and carries the authenticated requester and permissions. [The store](../state/store/src/request.rs) reserves the declared answer with that ID and the current request writer’s generation. The [Engine](../../../lib/src/engine/request.rs) judges which reports belong to the work. Only a live `running` report can support acting for that requester. The caller still needs both endpoint permissions.

An owner can move directly from `running` to a declared phase such as `rebooting` before the intake reads the first report. That acknowledges the request. Only `done` reports success. A `failed` answer carries the owner’s reason. An expired reservation or a different writer cannot supply the answer, even at the right address.

An empty YAML mapping field is unset, whether bare or quoted. An empty list item retains its position. The [parser](../state/yaml/src/lib.rs) checks repeated names before omitting unset fields so that the document judged and the document saved agree. A validator that needs to explain an empty field can use `parse_for_validation` to see explicit empty strings before that step.

Linux owns YAML, signatures, the wait for verdicts and the durable history service. The Engine publishes a complete replacement in one turn. Crash consistency of those separate services requires its own evidence.

## What should survive a restart?

A node can find last night's inventory on disk before the program responsible for it starts. It can also hear from that program before the history service arrives. In either order, a saved value has to pass today's checks. [The greenhouse](../../../lib/docs/12-recovery.md) illustrates why an old value, an old permission and a new measurement need different treatment.

```text
       history on disk                    current release
              │                                 │
      trusted history root             writer and declaration
              │                                 │
              └─────────► store ◄───────────────┘
                            │
                   Engine checks the batch
                            │
                   live revision clocks
                            │
                   current reader grants
```

1. [The history service](../state/config/src/bin/config/history.rs) collects reports from types whose current declaration asks for persistence. Both the watch and the final listing use [the retention decision](../../../lib/src/engine/recovery.rs). A report waiting for cleanup has already been withdrawn. A missing report only indicates deletion when the listing includes a compatible persistence declaration. This matters on reconnect and during startup.
2. After restart, the service chooses the snapshot at the history root it could verify. [The listener](../state/store/src/server.rs) authenticates the caller. [The receiving store](../state/store/src/recovery.rs) groups evidence by collection. An old schema can't claim a collection, and a new writer must opt in even if its predecessor did.
3. [Continuity](../state/store/src/continuity.rs) compares the saved declaration with the live one and permits stricter field masks. [The Engine](../../../lib/src/engine/recovery.rs) checks the entire collection under the store lock. A duplicate or invalid candidate blocks that collection. Addresses already reported or retired this boot stay as they are.
4. [The revision clock](../../../lib/src/engine/records.rs) distinguishes restored values from fresh reports. [Delivery](../state/store/src/observing.rs) applies the same reader permissions as for new reports. A restored value cannot answer a pending request or start a graph. An actual write can start the graph even if it reports the same number.

The store's trusted in-process `restore` helper still accepts older snapshots without a schema. The socket path requires the saved declaration. When the writer has yet to arrive, the waiting values remain private. The host is responsible for selecting a single trusted history root and protecting the stored bytes. The portable Engine's checkpoint encoding and the Linux history objects serve different storage formats. Both use the same decision about which values can enter the live collection.

## What belongs here

Code belongs here only if it would be true on any machine, on any platform, for any controllers. It is pure: it reads nothing, writes nothing, and names no machine. Its one dependency is the portable Ouro library, which uses only Rust’s standard library.

### Follow a delayed change

Suppose a program reads revision 1 of a network interface. The interface disappears. Another interface appears under the same name. The program finally sends its edit. The old address still exists and the program may still be the writer. Should that be enough?

1. The [service](../state/store/src/server/authority.rs) binds a writer session to a connection and a peer. [The store](../state/store/src/lib.rs) checks the current claim and description under the store lock.
2. The [Linux adapter](../state/store/src/lifecycle.rs) submits the proposed change to the Engine. Even an empty address has a last revision if it was used in this table. The replacement has a higher revision. The delayed edit is refused.
3. A successful change produces one event for the adapter to deliver. A refusal has no record update to deliver. [Conditions](../state/store/src/lifecycle/conditions.rs) keep a separate typed body so their readers still get a judgment with its source and time.
4. The Engine issues ordered receipts before returning events to the adapter. A local caller can use `Store::decisions` to inspect the most recent 1,024 entries. Each entry names the operation, cause, address and outcome without the body. This window covers proposals that reach the mutation boundary. Earlier transport refusals and durable history have separate records.

### Why keep a record after withdrawal?

[The mirror](../../tests/fixtures/mirror/src/main.rs) maintains a copy of every input. It must remove that copy before the input disappears. In its [signed declaration](../../tests/fixtures/mirror/declaration.yaml), `permission` lets it read the input and `cleanup` lets it register that obligation on an exact type. Neither allows it to write the input.

The program uses `hold_at` on the revision it read. The writer's deletion request freezes the input. After removing its copy, the mirror uses `finish_at` on the frozen revision. The store checks the live session, the program's Unix user, its declared name and the full type. A returning program can finish its own work under the same assignment. On a test service with no signed assignments the original session alone can finish. A missing holder can keep removal waiting indefinitely.

[The greenhouse](../../../lib/docs/10-mutation.md) uses the same rule with a separate request for final removal. The difference is when the writer gives that instruction.

Run `make layers` to check both boundaries.

The test: could this code run unchanged where there is no kernel, no TPM and no disk? If it could not, it belongs in a layer above.

Security's word for the platform is the trusted computing base. Strictly, the protocol's rules are part of that base too. They sit apart because they are pure and would be right on any machine.

## What is here, and why

[`foundation::investigation`](foundation/mod.rs) exposes the portable
[prediction of a selection](../../../lib/docs/37-predictions.md).
Readers supply the current winner and one addition. The calculation
cannot read records or invoke a Linux instrument.

- [`names`](names.rs) exposes the [common address grammar](../../../lib/src/foundation/record/names.rs) and the virtual query for conditions. In `lab.tools.Reading.v1.state`, `lab.tools` is the namespace, `Reading` is the kind, `v1` is its version and `state` is a facet. Each namespace segment starts with a lowercase letter. The kind starts with an uppercase letter. A grant for `lab` reaches only `lab`. A grant for `lab.tools` reaches only `lab.tools`. A grant for `lab.tools.Reading` reaches that kind across its versions and facets.
- `history`: the hash-chained record of accepted changes. It is here because a history that anyone can check must not depend on the machine that wrote it. What it needs of whatever it runs on is a trait, `history::Platform` (extend the history, extend the checkpoint, reset the history), which the platform provides: trust implements it on the TPM.
- `sha256`: the hash the history chains with. The history uses it to identify the contents of each entry.

## Where does the live record go?

The [record model](../../../lib/src/foundation/record.rs) pairs an address with its contents. The [store](../state/store/src/lib.rs) supplies an encoded body and checks the writer. The [Ring](../../../lib/src/ring/mutation.rs) checks the revision, phase and outstanding obligations. The [Engine](../../../lib/src/engine/records.rs) installs the accepted decision. [Admission](../state/store/src/admission.rs) checks who can speak for a type and which definitions they can use. A valid description alone gives nobody a claim.

Run `make layers` to check that this crate imports only Ouro and that Ouro has no crate dependencies. Run `make fields` to compare live store decisions with the Lean model.
