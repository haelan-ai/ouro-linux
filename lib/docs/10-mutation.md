# Which tray did you mean?

A gardener notices a mistake in the note for the tray on the east bench. She brings a correction back after lunch. The note still says “east bench.” The handwriting is hers. She still has permission to change it.

During lunch, someone moved the tray and put a new one in its place.

Should the correction go through?

The address tells us **where to look**. A grant tells us **who can make a correction**. We still need to know **which note the gardener read**. That last piece of evidence is a revision.

## Try it on paper

Write down the number beside the first note. Cover the rest of this table. When you uncover each row, decide whether your correction still applies.

| What happened at the east bench | What remains at the address |
| --- | --- |
| The gardener placed a note there. | Revision 1 |
| An assistant agreed to return the tray’s tag. | Revision 2, one obligation |
| The gardener withdrew the note. | Revision 3, frozen |
| The assistant reported the tag returned. | Revision 4, frozen, no obligations |
| The gardener removed the note. | No note. The last number was 4. |
| Someone put a new tray there. | Revision 5 |

Even the second row matters. The words on the note may be unchanged, but somebody now depends on it staying there. A decision made from revision 1 would miss that fact. Ouro refuses the delayed correction. The gardener can read again and decide whether a correction still makes sense.

The number in a type such as `garden.Light.v1.state` answers a different question. It identifies the definition of a reading. Thousands of readings can use that same definition. The revision changes as one particular record changes. A writer’s turn at an instrument has its own identity too. Replacing the meter can break continuity between readings even if the address and definition stay the same.

## What does cleanup buy us?

Imagine a second program makes a copy of every note for a display. Removing the original first could leave a stale copy on the display. The program needs the original to stay around while it takes down the copy.

A **hold** records that obligation. It gives the program no right to edit the note. Someone who can read the label on the hold cannot simply announce that the work is done. The host must identify the participant, check its permission and supply the revision it saw. The Engine checks who registered that particular hold.

There are two useful ways to ask for removal.

- **Explicit removal.** The gardener wants to check the tray again. Returning the last tag leaves the note frozen. A separate authorized request removes it. Try this in [the greenhouse](../examples/greenhouse/tray.rs).
- **Remove when clear.** The writer has already asked for removal as soon as everyone finishes. Returning the last tag completes that request. Without a hold, removal is immediate. The person returning a tag never gets to choose the writer’s policy.

Both paths freeze edits and new holds on withdrawal. A participant who disappears can leave work outstanding indefinitely. A completed hold is a report from the responsible party. Checking whether a physical tag actually came back takes a separate observation.

## Follow one change

A **mutation** is a proposed change to the contents or lifetime of a record. The host is the program running Ouro. It supplies evidence from its environment, such as the identity attached to a connection. A host with a separate transport can use the same transition rules as the greenhouse.

```text
  Greenhouse                              Ouro Linux
  credential and grant                    peer, session and signed grant
            │                                        │
            └──────────────────┬─────────────────────┘
                               ▼
                   Engine record table
                   compare the revision
                   check phase and holder
                         │         │
                   refused         admitted
                         │         │
                  no change        install once
                         └────┬────┘
                              ▼
                   The host records the decision.
                   Observers see permitted changes.
```

1. Start with [the greenhouse](../examples/greenhouse/tray.rs). Follow `Engine::apply` into [the Engine](../src/engine/mod.rs). A caller presents a `Version` tied to this Engine, address and revision.
2. The [Ring](../src/ring/lifecycle.rs) checks the participant, grants and evidence. Knowing the revision alone gives no permission to edit or remove anything.
3. Follow [`admit` in the Ring](../src/ring/mutation.rs) and then [`install` in the Engine](../src/engine/records.rs). The first prepares a private candidate. Even a failed increment leaves the original intact. The second consumes the accepted change. Readers can borrow the records. They cannot take a mutable reference to the map.
4. Follow [the installed revision](../src/engine/lifecycle.rs) to the history of its writer. [Observation](06-lifecycle.md) asks a separate question about what a particular reader can see.

The table holds the last number for every address used during its lifetime. Removing a note frees the live body. Reusing that address never resets the number in this table. This costs memory as distinct addresses accumulate. A new process needs separate evidence to establish continuity with the previous one.

## Check the claim

Run `make check`. Open `target/proofs/mutation.rust.tsv` and `target/proofs/mutation.lean.tsv`. Look at rows 0 and 1. Both ask to remove the original and reuse its address. Only one has to wait for an assistant. Compare their final revisions.

[Lean](../proofs/Engine/Mutation.lean) proves that after retirement, an edit conditional on that old revision cannot succeed through any finite sequence of modeled operations. It also checks that completing work requires a matching holder and that withdrawal preserves outstanding obligations.

[The Rust experiment](../examples/compare/mutation.rs) and [the Lean experiment](../proofs/Cases/Mutation.lean) independently run 512 combinations using removal when clear. The [explicit path](../proofs/Engine/Lifecycle.lean) has its own model. These comparisons exercise particular inputs. The proofs assume ordered decisions, authenticated participants and an intact table. They do not prove the transport, persistence, the physical outcome or the Rust compiler.

Next, [who can tell that a note changed?](11-disclosure.md)
