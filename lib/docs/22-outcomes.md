# Did the gardener need to ask twice?

The greenhouse has a journal by the door. When a gardener changes the target position of a vent, the new setting reaches the greenhouse first. Someone then writes down what changed and who asked for it.

Imagine the journal is full. The gardener has a positive answer, the new setting is in force, and a person reading the journal sees yesterday's entry.

Which of them is wrong?

Neither. They have evidence about different events. The gardener knows the setting was accepted. The reader knows what reached the journal. To find out whether the vent actually opened, someone still has to look.

## Three questions to keep apart

```text
                         Gardener asks once
                                 │
                        Was it accepted?   
                         ╱               ╲
                 Refused                 Accepted
                                            │
                         ┌──────────────────┴─────────────────┐
                         │                                    │
               Has the entry reached readers?       What did the owner find?
                     Publication                          Observation
                         │                                    │
               A record reaches readers             An inspector reports back
```

Publication makes evidence available to a reader with permission. It can finish before or after an inspector answers. A reader can have permission to see an answer while the original question remains private.

A lost reply leaves another possibility. The gardener might have lost the connection just before the greenhouse accepted the request or just afterward. Those two experiences look identical at the door. Asking again could dispatch a second inspector.

## Why reserve a place?

Suppose a reader has reached entry 7. Entry 8 is waiting for paper. If 9 goes into the journal immediately, the reader can mark 9 as the last entry seen. When 8 finally appears, that reader may never look back.

The [publication stream](../src/engine/publication.rs) gives the host one place to hold evidence. Follow it in the [greenhouse example](../examples/greenhouse/orders.rs). Run `make greenhouse` from the project root.

1. The host calls `begin` before asking the Engine to decide. Rust lends it one position exclusively. A refusal can leave an unused number.
2. On acceptance, `record` consumes that position. It holds the evidence and any work that must wait for publication.
3. The journal write fails. A new `begin` returns `Blocked::Pending`. The settings have already changed.
4. The host calls `publish` again. The writer borrows the original evidence. After a successful write, the stream releases any waiting work once. Asking an empty stream to publish does nothing.

The [client decision](../src/client/submission/mod.rs) carries the same acceptance evidence in both positive cases. `AwaitingPublication` tells you what was still outstanding when the system replied. It says nothing about the journal's current state.

## Whose answer is this?

An address lets you find the record there today. Someone may have reused the address since yesterday. A [receipt](19-connection.md) lets you ask whether the record belongs to the particular request the system accepted. The Ring checks what you may learn each time. A receipt gives you no additional rights.

For an inspection, keep the receipt, then read the answer. An acknowledgment tells you someone took the job. A report of a locked door explains why the inspection failed. Silence alone establishes neither.

## What the proof covers

The [model](../proofs/Engine/Publication.lean) keeps a list of all accepted entries so we can ask a question after any number of decisions and delivery attempts.

```text
accepted entries = entries already delivered ++ the one waiting entry, if any
```

Here `++` joins two lists in order. Each entry includes the evidence as well as its number. The theorem `from_start` proves this equality for every finite sequence in the model. Theorems `exactRelease` and `spent` give the conditions for releasing deferred work once. The [submission proof](../proofs/Client/Submission.lean) establishes that publication status cannot change the receipt or the disclosure of an outcome. The [comparison](../examples/compare/publication.rs) exercises 64 schedules against [Lean](../proofs/Cases/Publication.lean).

The host must put the decision and its evidence through the same stream, keep it alive and acknowledge a write only when it succeeds. Rust prevents using a position twice. It cannot force the host to record every accepted change. The model assumes a successful write publishes exactly the supplied entry. If a writer can persist an entry and lose its acknowledgment, it needs a way to recognize the same write on retry.

An unavailable journal can hold up later changes indefinitely. A stopped process can lose an entry held only in memory. Durable recovery requires a separate guarantee. [What survives a restart?](12-recovery.md) explains how to reason about that boundary.

Next, [Which program took over?](23-upgrades.md) follows the same question across a restart.
