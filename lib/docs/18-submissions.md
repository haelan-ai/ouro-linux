# Did anyone check the vent?

The gardener asks for an inspection of the orchid room. The inspector takes the job and walks across the greenhouse. At the door they discover that someone has taken the key.

Did the gardener get an answer? Twice. First the inspector said they were on their way. Then they said they couldn't get in.

Is the vent open? We still don't know.

A system needs room for all three of those facts. Someone accepted responsibility for the work. The attempt failed. The condition that prompted it remains unknown.

## Two kinds of change

The gardener can also set a target for each room. Both settings need to change together. If the gardener has permission for just one room, accepting half the edit would leave a configuration nobody proposed.

The [greenhouse](../examples/greenhouse/orders.rs) lets you try both kinds of change. Run `make greenhouse` and look for the two vent settings and the three inspections.

```text
                         Gardener
                             │
                    submits one change
                             │
                      Ring decides
                     ╱            ╲
             Both settings       One inspection
                   │                    │
             Targets stored      Question accepted
                                        │
                              Inspector reports
                                 ╱          ╲
                          Vent open       Door locked
```

A stored target answers **what ought to be**. An inspection can tell us **what is**. Either observation might lead someone to consider **what could be**. At each step, the Ring decides **what may be done**. Knowing the door is locked gives the gardener a reason to ask for a key. It gives them no new permission.

## Follow one question in the code

The host can lend someone a [submitter](../src/client/submission/local.rs) without lending them the Engine. A reader can continue to read without acquiring a way to submit changes.

```rust
let receipt = engine.submitter(&[gardener])
    .ask(question)
    .into_result()?;

let stage = engine.ring(&[gardener]).follow(&receipt);
```

1. `ask` consumes the submitter. A second inspection requires a fresh submission. The Engine records the decision through its [ordinary intake](../src/engine/live.rs).
2. On acceptance the receipt names the exact question. The [declaration](13-admission.md) specifies where its answer belongs. The Engine reserves that address for this question and records who holds the writer claim and when the reservation expires.
3. [Reading the outcome](../src/ring/request.rs) checks the reader's current permission to inspect and track both records. A person might be allowed to read an inspection report without being allowed to see who requested it. Linking the two discloses something extra.
4. The [reservation](../src/engine/request.rs) keeps an answer from a replacement writer from settling the first inspector's work.

| What the reader sees | What the reader can conclude |
| --- | --- |
| Waiting | The question is open. |
| Running | The owner reported work in progress. |
| Acknowledged | The owner supplied a response specific to its work. Completion is still unconfirmed. |
| Done | The owner reported success. Read the answer to find out what it observed. |
| Failed | The owner reported failure. |
| Closed | The evidence needed to continue following this reservation no longer holds. |
| Expired | The observation reached the reservation's deadline. |
| No visible observation | The reader cannot conclude whether the reservation exists or how the work ended. |

A receipt belongs to the system that issued it. Reusing the same address in another greenhouse says nothing about the first inspection.

## What if the gardener hears nothing?

Imagine slipping a note under the door. Perhaps the inspector never sees it. Perhaps they accept the job and slide an answer back, just as a draft carries the answer away. Both histories leave the gardener standing there empty-handed. Sending a second note could start a second inspection.

The [client](../src/client/submission/mod.rs) keeps four answers distinct.

| Evidence | Answer |
| --- | --- |
| Preparing the message failed | `NotSent` |
| A complete negative decision came back | `Refused` |
| A complete affirmative decision came back | `Accepted` |
| Delivery began and the answer was lost or contradictory | `Unknown` |

An inspection may fail after work begins. A negative answer alone cannot establish that nothing happened. When delivery is uncertain, the client leaves the decision to send again with the caller. If a receipt survived, the caller can follow that work. If the reply was the only place the new ID appeared, there may be no way to recover it from current readings.

## Check the claim

[Lean](../proofs/Client/Submission.lean) proves that the modeled sender is called at most once and that a missing reply cannot distinguish the two histories. It also proves when a particular reader may learn a stage. [The experiment](../examples/compare/submission.rs) and [the model](../proofs/Cases/Submission.lean) compare 1,024 combinations of delivery, publication, identity, permissions and progress. Run `make compare`.

The proof assumes a trustworthy sender, correct evidence of identity and permissions, and a host that preserves the identity of a reservation. It counts calls to the sender. A forwarding service or a person could still submit a second request. No theorem here establishes that a physical vent moved.

Continue to [Is this still my inspection?](19-connection.md) to see what happens when a second greenhouse uses the same address.
