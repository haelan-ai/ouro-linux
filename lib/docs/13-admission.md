# Did the vent open?

The greenhouse has a vent in each room. The gardener wants the sunflower room open and the orchid room closed. Someone at the desk says, “Both changes were accepted.”

Would you tell the gardener the sunflower room is getting fresh air?

We know what the desk agreed to. The vent could still be stuck. To find out, the gardener asks somebody to walk over and look. Now there are two decisions to keep straight.

- **Configuration** records what should be true until somebody changes it.
- **A request** asks somebody to do something once. It can go unanswered.

The inspector’s **result** describes what happened on that particular visit. “I couldn’t get into the room” tells us something about the inspection. The position of the vent is still an open question.

## Try it

Run `make greenhouse` and open [the inspection](../examples/greenhouse/orders.rs). The program simulates both people and their instruments in memory. Follow the gardener’s first attempt before looking at the printed result.

```text
    Open the sunflower vent       Close the orchid vent
                │                           │
         allowed today                missing grant
                └─────────────┬─────────────┘
                              ▼
                      one decision
                              │
                   leave both as they were
```

The gardener proposed the pair together. Applying just the first half would create a situation the gardener never asked for. Ouro calls the check that precedes a change **admission**. The Engine checks every setting against the same starting point. Once the steward grants access to the second room, the exact same pair succeeds.

What if two people need to review the settings? While we wait for the second person, the first person might leave the job. A replacement might even have the same name. A **claim** says who is responsible for a collection of records. Its **generation** counts how many times that responsibility has been taken up. The same person returning tomorrow starts a different turn.

The [review](../src/engine/admission.rs) remembers which decisions are required and what they depend on. An Engine checking everything in one call can keep exclusive access to that starting point. A host waiting for answers must save enough evidence to compare the owners and the relevant revisions again. If any of them changed, the old review can no longer approve the work.

## Which visit did you mean?

The gardener can ask twice about the same room. The inspector might finish the second visit first. The room name tells us where the inspector went. We need a separate ID to tell us which question they answered.

```text
garden.Vent.v1.configuration/sunflowers    desired position
garden.Vent.v1.check/first                 inspect the sunflower room
                     │
                     └── garden.Vent.v1.result/first
```

The [declarations](../src/foundation/schema.rs) tell the Engine where to put the answer. The result collection reserves its records for answers. The question names that collection and sets a lifetime of two ticks. A tick is one step of the clock supplied by the host.

```rust
let answer = Schema::new("garden.Vent.v1.result", "What the inspector reported.")
    .for_answers()
    .field("note", Shape::Text);

let question = Schema::new("garden.Vent.v1.check", "Inspect the vent in one room.")
    .request("garden.Vent.v1.result", 2)
    .field("room", Shape::Text);
```

The inspector needs the current writer claim, permission to see the request and permission to write that result. Reading the room name also requires permission to inspect the request. A reader following the outcome must be able to see, inspect and track both records. The relationship itself grants none of these rights.

## What can we conclude?

| Evidence | What we know |
| --- | --- |
| The Engine accepted the request | There is a question awaiting a report. |
| The inspector reports `Running` | Work has started. Only this stage can support acting for the requester, subject to further checks. |
| The inspector reports a separate acknowledgment | The owner has responded. This stage carries no delegation. |
| The inspector reports `Done` | The inspector says the visit succeeded. Read the report to learn what they saw. |
| The inspector reports `Failed` | The inspector says the visit failed. The reason may explain why. |
| The writer changes or the evidence is withdrawn | The old reservation can no longer authorize an answer. |
| The deadline arrives | The reservation has ended, even if someone reported progress a moment ago. |

The example prints a successful visit, a locked door and a third visit that never gets an answer. The Engine can verify the writer and the request. It cannot tell whether the inspector actually visited the room. Even an honest observation describes the vent at the time of that visit.

## Follow the decision

1. [The Ring](../src/ring/mod.rs) receives `Configure`, `Ask` or `Answer`. [Configuration](../src/ring/admission.rs) checks grants and prepares each write. [A request](../src/ring/request.rs) reserves the answer and fixes its deadline.
2. [The Engine](../src/engine/mod.rs) installs the admitted change and records the decision. A refusal also appears in the journal. The [request rules](../src/engine/request.rs) prevent a later report from reopening a finished delegation.
3. [The tests](../tests/intake.rs) try replacing the writer, removing permissions and answering the wrong question. [The proofs](05-proofs.md) explain which guarantees survive an arbitrary sequence of later reports.

The portable Engine keeps expired records and their revisions in memory. An expired record disappears from current views. An inspection uses a fresh ID each time. The [checkpoint](12-recovery.md) carries no in-flight authority through a restart. A host that needs durable audit history or physical control must supply those mechanisms.


Next, [Which change took effect?](14-live.md) follows two approved proposals that compete for the same settings.
