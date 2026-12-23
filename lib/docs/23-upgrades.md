# Which program took over?

The greenhouse has one program for looking after the water valve. On one shift the attendant may check the valve. On another the attendant may open it.

If I tell you the program is exactly the one you approved, have I told you who can turn on the water?

We need to know what came with the program. The same instructions can run with different grants. A **composition** is the program together with the definitions, participants and rights chosen for it. The [release](../src/engine/release.rs) gives us a way to measure that whole choice. We can change one grant, leave the program alone and see the difference.

## Try it

Run `make greenhouse`. Look for **Greenhouse handoff** and open [the example](../examples/greenhouse/upgrade.rs). Both plans borrow the same measured executable. The first gives the attendant permission to see the valve. The second gives permission to operate it.

Imagine you chose the observer. The spare controller starts that plan successfully. Before you return to check on it, someone starts the operating plan. You ask the controller what it runs and get an accurate answer.

Two things are true at once. Your trial succeeded. The plan you chose is no longer running.

A **pin** is an expectation you save for the next visit. Saving the operating plan now would turn a truthful observation into approval of a change you never chose. Keep the previous pin and report both facts.

## Follow the evidence

Suppose the delivery van returns twice carrying the same equipment. The labels on the boxes tell you what arrived. A delivery receipt tells you which trip brought it. You need that distinction when the first delivery went well and the second stopped halfway.

```text
What did I choose?       base program + approved measurement
                                         │
Which delivery arrived?  transfer ────────┤
Where did it land?       location ────────┘
                                         │
                                     selection
                                         │
Who accepted the work?   installation + request
                                         │
What happened?                  matching trial result
                                  │              │
                              committed       rolled back
                                  │              │
What runs now?             fresh observation     │
                             │           │       │
                           matches    different or missing
                             │                   │
                        eligible to pin    keep existing pin
```

The [Engine](../src/engine/upgrade.rs) gives each step a different Rust type. That lets you see where the evidence comes from and where it runs out.

| Start here | What you have learned | What you can do next |
| --- | --- | --- |
| `Expected` | Which installation and composition you chose | Compare a staging report with the acknowledged delivery |
| `Staged` | The destination received that delivery at a particular location | Bind the accepted request to it |
| `Admitted` | Which request the destination accepted | Check the result against that installation, request and selection |
| `Committed` | The trial succeeded | Compare a fresh observation from that installation with the approved measurement |

Each step consumes its input. A caller cannot turn a staging report directly into a successful trial through the public API. A [review](21-review.md) can be consumed once. A separate review can approve another composition. The fact that either choice was lawful tells us nothing about which one a particular person requested.

The **Foundation** gives these records meaning. The **Ring** requires a valid grant for the change, including a change to what we trust. The **Engine** keeps the evidence for one change together. An observation can answer *what is*. Someone still has to decide *what ought to be*. A possible improvement answers *what could be*. Only authority can answer *what may be done*.

## What does the previous program find if it comes back?

Suppose the new program reads the valve schedule and rewrites it in a form only it understands. It then fails its trial. The old program starts again. The code is familiar, but it can no longer open tomorrow's schedule. Choosing which program to start solved only half the problem.

Keep the last durable application state while the candidate runs. Let the candidate read it and work in memory. Give the candidate permission to replace it only when the host can identify one running installation and one durable selection, and the two agree. That is the [persistence decision](../src/engine/upgrade/persistence.rs).

```text
                  What will start next?
                  A                  B                  unknown
running A         may save           trial              hold
running B         trial              may save           hold
unknown           hold               hold               hold
```

A failed trial has one useful thing to leave behind. It can record why it returned control. The host must bind that report to the attempt, use an address reserved for diagnostics and carry forward the original application data. A missing report leaves the reason unknown. It must never be necessary to save a candidate's working changes in order to go back.

In the [proof](../proofs/Engine/Upgrade.lean), `writeRequiresAgreement` characterizes permission. `noCandidateInfluence` permits us to swap the candidate's entire working set without affecting an uncommitted write. `rollback` and `anyPrefix` preserve the original configuration and each application address through an arbitrary sequence of trial attempts. This is a model of the state exposed after recovery. It assumes an intact checkpoint, separation of audit addresses from application records, faithful storage and a host that follows the decision. A pump that has already run is outside that guarantee.

## Lifecycle during a handoff

A controller can lose the answer to “save this schedule” after the write
has succeeded. A second write could replace the very evidence it needs.
The [handoff rules](../src/engine/upgrade/lifecycle.rs) separate which work
may enter from what the controller knows about that write.

| Phase | Another change or transition | New bulk read | Status, checkpoint or recovery |
| --- | --- | --- | --- |
| Serving | Accept | Accept | Accept |
| Preparing | Defer | Accept | Accept |
| Quiescing | Defer | Defer | Accept |

These are additional admission checks. Every call still needs its normal
authority. The host derives the phase from the current reservation and
writer. A historical result at the same address cannot hold a reservation.

1. Claim a single `Attempt` before sending. An error returned from the
   closure still consumes the opportunity to send.
2. If the answer disappears, inspect that same attempt. Only the host can
   recognize a complete, authentic receipt. Keep the binding to the
   original admission through the last check.
3. Supply that proof to `decide`. A missing reply leaves the observer free
   to look again. A definitive rejection ends the attempt. An expired
   observation budget ends the wait with the outcome unconfirmed.

The clock bounds how long the observer waits. It cannot show whether a
distant writer saved anything. A fresh affirmative observation is required
even after a long period of silence. During the next boot, the existing
trial and persistence rules still protect the last accepted schedule.

The [Lean model](../proofs/Engine/Upgrade.lean) proves that every successful
trace contains a timely witness preceded only by retryable misses. A stop
cannot be undone by a later observation in that trace. After any finite
number of misses, a timely witness suffices. This conditional liveness
property assumes the observer runs and the transport eventually returns
evidence while the attempt is open. A permanently inaccessible store can
still prevent an orderly transition.

`make compare` pairs the [36 Lean cases](../proofs/Cases/Handoff.lean)
with the [Rust experiment](../examples/compare/handoff.rs). They vary
phase, previous submission, answer and deadline independently. The model
assumes that the host authenticates the witness. It does not verify the
host's disk, TPM, scheduler or network.

## What the host must supply

The greenhouse simulates deliveries and measurements. In a deployment, the host has to authenticate the installation, check signatures, verify that the measured bytes correspond to the running program and supply fresh evidence. It must keep the work identity unique across restarts, protect stored evidence and compare the saved trust decision again when replacing it. If the person responsible for the greenhouse changes that decision during the trial, the returning observer must leave it alone.

The portable library cannot tell whether an instrument is telling the truth. It can tell when two reports identify different work. Keeping that distinction explicit makes it possible to use the same rules with different instruments.

## What we can prove

[Lean](../proofs/Engine/Upgrade.lean) exhibits two compositions with the same base and different measurements. `exactHistory` gives necessary and sufficient conditions for a matching history. `reviewedThroughBoot` connects the original review and its unchanged authority to the final observation. `rollbackKeepsPin` and `replacementRequiresEvidence` explain what happens when the trial fails or a newer decision intervenes. `checkedLaunch` keeps the separate requirements for valid definitions and participant grants.

Suppose one plan ran well all morning. You start a different plan a moment before the inspection. How long have you seen **this** plan working? `noInheritedTime` proves that the new trial cannot count the previous trial's time. `settled` gives the conditions for finishing the wait. The host has to observe the same trial for the required interval and verify it again at the end. A failed observation clears the starting time.

Run `make compare` and compare [the Rust experiment](../examples/compare/upgrade.rs) with [the Lean cases](../proofs/Cases/Upgrade.lean). Out of 4,096 combinations, 512 have the selected delivery. Four also have the right trial. Only one has all the evidence to confirm the choice. Those counts describe the variations we chose. They say nothing about the odds of a real upgrade succeeding.

For the scope of the proof and the assumptions behind the comparison, see [What the proofs establish](05-proofs.md).
