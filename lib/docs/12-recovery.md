# What should survive the night?

A gardener counts twelve sunflower seeds in a tray. A visitor on a tour asks how many there are. The gardener has permission to report the count. The visitor has permission to read it.

Overnight the greenhouse loses power. In the morning someone asks the same question.

It sounds like one question. We can decompose it.

- **What did we know?** The gardener counted twelve seeds yesterday.
- **What do we know now?** We have a record of that count. Nobody has counted again.
- **Who can speak for the tray today?** Someone the current system has authorized to report on it.
- **Who gets an answer?** Someone the current system allows to see the tray and inspect the count.

We'd like to keep the first answer without accidentally supplying the other three.

Run `make greenhouse`. At the end of the morning, the example starts a second Engine. A visitor arrives with the same name. The two lines at the end tell you what survived.

```text
After restart the visitor cannot see the tray.
With a new invitation the visitor sees all twelve sunflower seeds.
```

## A checkpoint remembers a collection

Imagine taking a photograph of the inventory book. A page can tell us what someone wrote. It can't tell us whether a newer page exists, who is responsible for the inventory today, or who should be allowed to open the book.

A **checkpoint** is the saved collection at a particular moment. A **host** is the code responsible for starting the Engine and protecting the checkpoint between runs. The **steward** is the participant entrusted with the choice of what to save and recover.

```text
              Yesterday                            Today

         declared inventory                  admitted declaration
                 │                            and current writer
          recorded counts                             │
                 │                                    │
                 ▼                                    ▼
             checkpoint ──► host chooses ──► Ring checks the collection
                              evidence                │
                                         ┌────────────┴───────────┐
                                         ▼                        ▼
                                    a refusal                saved counts
                                                                  │
                                                         current read grants
                                                                  │
                                                                  ▼
                                                          a reader's view
```

Start in [the greenhouse](../examples/greenhouse/recovery.rs). The author makes two decisions about the inventory in the declaration.

```rust
let counts = Schema::new("garden.Inventory.v1.state", "How many seeds the gardener counted.")
    .field("seeds", Shape::Count)
    .exclusive()
    .persistent();
```

`exclusive` means that one writer at a time is responsible for these reports. `persistent` says that keeping the reports across restarts is part of their contract. Anyone allowed to inspect the declaration can discover that choice. When the declaration is in a release, the release measurement covers it too.

The Engine accepts this combination for observations without a freshness deadline. A power failure shouldn't restart the clock on a moisture reading or issue yesterday's request to open a valve again. A host that needs to remember a timed reading can keep it as dated historical evidence.

## Why two people have to agree

The steward can select a checkpoint. The writer can report the count. Each has only part of what recovery requires. The same person can perform both jobs if they have both grants.

[The host](../src/engine/recovery/checkpoint.rs) saves the bytes and keeps a separate, trusted fingerprint of the checkpoint it selected. On the next launch it presents both, along with today's credentials and writer claim. An old writer handle fails even if the same name appears in both runs.

[The Ring](../src/ring/recovery.rs) checks the choice and the live claim. It compares the old and new meanings, down to the definitions used by the fields. A count of seeds and a count of bags could both fit in the same integer. Changing the definition without changing the spelling still changes what that integer means. A field may gain a privacy restriction. It may never lose one during recovery.

The writer needs permission for each report that will actually be installed. A versioned edit also requires permission to see and track the address. Links go through the ordinary checks. A referenced record that needs to exist must already be available. The portable Engine does not reconstruct cycles of missing records.

## The difference between an empty tray and an empty address

Suppose the checkpoint contains trays A and B. While the host is still loading it, the gardener reports a new count for A. Then the tray leaves the greenhouse and the gardener removes the record.

A lookup for A now returns nothing. A lookup for B also returns nothing. Should we bring back both records?

| What happened at the address in this run? | What the Engine does |
| --- | --- |
| Nobody has used it | Check the saved report |
| Someone has reported a value | Keep the current value |
| Someone has removed a value | Leave it absent |

The [revision clock](../src/engine/records.rs) remembers that A has been used even after its value leaves. Only B is eligible. The [shared recovery check](../src/engine/recovery.rs) checks every eligible report before allowing any of them to appear. One invalid report blocks the collection. Repeating the same recovery changes nothing.

That clock belongs to one run. An old checkpoint presented as the latest one on an entirely new machine can still tell the wrong story. The host must establish which checkpoint is current. Once the portable Engine accepts a checkpoint, even an empty one, it won't combine it with another checkpoint for that collection in the same run.

## What the reader learns

A restored count can answer “What was the last count?” A chart that plots it at the time of restart would claim somebody had just measured it. The Engine records the origin of the value. A reader with tracking permission can see `Status::recovered`. A counter supplies no new sample until a writer reports again. That first fresh observation starts a new series of comparisons.

The visitor's old credential and watch both belong to yesterday's Engine. Today's visitor needs today's grants. The [watch](11-disclosure.md) uses the same filtered view for a recovered count and a new one.

## Where the guarantee ends

The portable Engine provides checkpoint bytes and a recovery decision. The host supplies durable storage, confidentiality, an independently trusted choice of checkpoint and a way to survive an interrupted write. The bytes can include private values. A fingerprint neither hides them nor proves that they are the latest values.

This checkpoint holds one collection. It excludes credentials, grants, pending requests and the journal. The Engine refuses to export a collection with outstanding cleanup obligations and omits withdrawn reports once cleanup finishes. The journal records the participants, writer claim, expected and received fingerprints and outcome of a recovery attempt. Keeping that journal across a crash is a separate host responsibility.

[The Rust tests](../tests/recovery.rs) save a checkpoint to a file, start an independent Engine and try to reuse the old permissions. [The Lean model](../proofs/Engine/Recovery.lean) proves properties of the recovery decision given accurate evidence and exclusive access. Neither experiment establishes how a particular storage device behaves during a power failure.

Next, [did the vent open?](13-admission.md) follows a question from the gardener to the inspector and back.
