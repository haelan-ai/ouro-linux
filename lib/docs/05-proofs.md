# What the proofs establish

Suppose a gardener can reach a valve through two rooms. If we withdraw control of that valve, is one of those paths still enough to operate it?

Open [`afterWithdrawal`](../proofs/Engine/Transitions.lean). The theorem says that removing the target's grant from any participant blocks a subsequent request. The proof uses `exact`, which requires the target's grant at every step. It never needs to count the paths.

In Rust, start at [`Ring::may_operate`](../src/ring/mod.rs). A direct request needs the exact grant. A request through a room needs the same grant and a visible path. [The greenhouse](../examples/greenhouse/main.rs) attempts all three requests after withdrawal.

## Reproduce the checks

From `lib/`, use `make proofs` to compile the models, replay the compiled modules in Lean's kernel, audit assumptions and generate the Lean case tables. Use `make compare` to repeat those steps and compare the tables with the Rust implementation. `make check` also runs the Rust tests, documentation checks and the greenhouse.

[The audit](../proofs/check/Audit.lean) rejects local axioms and checks the dependencies of compiled declarations, including private helpers. Its allowed Lean axioms are `propext`, `Classical.choice` and `Quot.sound`. A proof that depends on `sorryAx` fails. The report in `target/proofs/axioms.tsv` includes compiler-generated theorems.

The optional [`make predictions`](37-predictions.md#reproduce-the-extraction)
uses a separate toolchain to check functions extracted directly from Rust
with Aeneas. It covers [how one addition affects a selection](37-predictions.md).
The caller still has to supply the right evidence and record identities.

## Challenge a guarantee

What breaks if we take a rule away? [Why these six rules?](24-independence.md)
walks through six alternatives to the same meter. In
[Independence](../proofs/Ring/Independence.lean), `independent` separates
the guarantees, `minimum` identifies the ones needed for one specific
objective, and `bound_intake` shows where guarantees overlap. The
alternatives live entirely in Lean. The Rust comparison for the ordinary
judge is in [the enforcement cases](../proofs/Cases/Enforcement.lean).

Could all six checks pass while the wrong tray gets water?
[Can I trust it to water the right tray?](27-purpose.md) starts with
an observer and a task. [Purpose](../proofs/Foundation/Purpose.lean)
characterizes when a choice is possible, tests each question by omission
and shows why there need not be one least informative view.
[Irrigation](../proofs/Ring/Purpose.lean) connects the existing controller's
writes to two installations. It assumes the stated plumbing behavior.

What if the right tray gets water and we lose the ability to do it again?
[Should we use the last dose?](28-viability.md) compares success in the
weather we had with a guarantee across the weather we could have had.
[Viability](../proofs/Foundation/Viability.lean) proves what follows from
each promise. [Three runs](../proofs/Ring/Viability.lean) separate safety,
recurring delivery and preservation of future options under the same judge.

Does a delivery in every two-day window meet the grower's goal?
[Did we promise the right thing?](29-adequacy.md) follows one window.
[Adequacy](../proofs/Foundation/Adequacy.lean) derives the exact conditions
under which the rule suffices, distinguishes the readings needed to act
from the readings needed to verify the outcome, and characterizes when
one policy can handle several possible futures.

Could an investigator have found a repair with the evidence available?
[When should an investigator ask?](30-investigation.md) changes one
gateway, instruction or grant at a time. [Investigation](../proofs/Foundation/Investigation.lean)
proves when every successful strategy must ask, when a single strategy
can ask only in those cases and what happens if the owner stays silent.

What if nobody has made the observation we need?
[Can we find out without changing everyone's route?](31-experiment.md)
compares directed probes and temporary route changes. [Experiment](../proofs/Foundation/Experiment.lean)
characterizes when an adaptive plan can separate two possibilities. It also
gives a test for whether every interruption preserves the protected state.

What if the probe succeeds and the application still fails?
[What would prove us wrong?](32-prediction.md) follows an investigator who
left the real explanation off the list. [Prediction](../proofs/Foundation/Prediction.lean)
shows what an observation can eliminate, why a perfect fit to the past can
mislead and when a repair can be justified with the cause still open.

[Where did the explanation come from?](33-discovery.md) takes away the
list of explanations. [Discovery](../proofs/Foundation/Discovery.lean) shows
how to construct candidates from observations and when the simplest ones
can predict the single missing combination of yes or no fields.

[What do we need to observe?](34-distinction.md) gives the investigator two
attempts it cannot tell apart. [Distinction](../proofs/Foundation/Distinction.lean)
shows why computing more fields from the same inputs cannot solve that
problem and when comparing private values is enough to test an explanation.

## Follow a guarantee

| Question | Lean | Rust |
| --- | --- | --- |
| Can a late refusal leave half a change? | [`complete`, `refusal`, `deniedRow`, `staleBasis`, `competition`, `replay`](../proofs/Engine/Live.lean) | [Live decisions](../src/engine/live.rs) and [boundary tests](../src/engine/hosted/tests.rs) |
| What can a caller learn by sending a bad report? | [`acceptance`, `hidden`, `labels`, `disclosed`](../proofs/Ring/Enforcement.lean) | [Writer evidence](../src/ring/enforcement.rs) and [reader decisions](../src/ring/disclosure/policy.rs) |
| Can a page link disclose a hidden row? | [`hidden`, `progress`, `complete`](../proofs/Client/Query.lean) | [Client](../src/client/mod.rs) and [page selection](../src/client/page.rs) |
| Can I find a hidden relationship by starting at the other end? | [`confined`, `converse`, `hiddenInsertion`](../proofs/Client/Navigation.lean) | [One index for both directions](../src/client/navigation/index.rs) |
| Which decision supplied a visible value? | [`exactHistory`, `privateAttempt`, `currentCause`](../proofs/Client/Navigation.lean) | [History for one address](../src/ring/history.rs) |
| Can a reference, a second claim or waiting supply missing evidence? | [`issued`, `needsObservation`, `sameEvidence`, `timeCannotSupplyEvidence`, `noDiagnosisFromDryness`](../proofs/Foundation/Evidence.lean) | [Reading and checking citations](../src/ring/evidence.rs) and [tests](../tests/evidence.rs) |
| Can an unnamed document select an arbitrary named record? | [`sameSlot`, `uniqueSpelling`](../proofs/Foundation/Document.lean) | [Document names and storage keys](../src/foundation/record/document.rs) |
| Can a host mix two different answers between pages? | [`bounded`, `privateRow`, `cannotMix`, `exactContinuation`, `stillDisclosed`](../proofs/Client/Routes.lean) | [A question held open across a connection](../src/client/navigation/hosted.rs) |
| Can a partial watch look complete? | [`withheld`, `retry`, `ordered`, `terminal`, `Conditions.withheld`, `Conditions.complete`](../proofs/Client/Watch.lean) | [Receiver](../src/client/watch/stream.rs) and [interruption tests](../tests/watch.rs) |
| Can a lost reply prove that nothing happened? | [`oneShot`, `uncertainty`, `exactOutcome`, `success`](../proofs/Client/Submission.lean) | [Submission](../src/client/submission/mod.rs) and [outcome disclosure](../src/ring/disclosure.rs) |
| Can a new connection safely follow an earlier question? | [`exactEvidence`, `bindingPersists`, `keyInsufficient`, `exactObservation`](../proofs/Client/Connection.lean) | [Session and receipt](../src/client/connection.rs) and [local reader](../src/ring/request.rs) |
| Can an old checkpoint undo a deletion or create a new sample? | [`currentWins`, `deletionWins`, `noPrefix`, `replay`, `noNewSample`](../proofs/Engine/Recovery.lean) | [Collection checks](../src/engine/recovery.rs) and [restart tests](../tests/recovery.rs) |
| Can a delayed change reach the next tray? | [`staleForever`, `waitForHolders`, `completion`, `lastHolder`](../proofs/Engine/Mutation.lean) | [Record transitions](../src/engine/records.rs) and [the experiment](../examples/compare/mutation.rs) |
| Can two meters hold the same collection or reuse a surrendered handle? | [`oneWriter`, `exact`, `handoff`](../proofs/Engine/Ownership.lean) | [The ownership checks](../src/ring/ownership.rs) and [writer tests](../tests/ownership.rs) |
| Can a release replace a definition or invent a participant grant? | [`composed`, `enrollment`, `checked`](../proofs/Engine/Release.lean) | [Launch](../src/engine/bootstrap.rs) and [release tests](../tests/release.rs) |
| Can a failed trial overwrite the previous program's settings or records? | [`writeRequiresAgreement`, `rollback`, `noCandidateInfluence`, `anyPrefix`](../proofs/Engine/Upgrade.lean) | [Boot selection](../src/engine/upgrade/persistence.rs) and [host assumptions](23-upgrades.md) |
| Can a trial confirm a different composition of the same program? | [`exactHistory`, `reviewedThroughBoot`, `rollbackKeepsPin`, `checkedLaunch`](../proofs/Engine/Upgrade.lean) | [Trial](../src/engine/upgrade.rs) and [greenhouse handoff](../examples/greenhouse/upgrade.rs) |
| Can a definition approve itself or replace an existing definition? | [`noSelfApproval`, `noReplacement`, `preserved`](../proofs/Foundation/Definitions.lean) | [Schema admission](../src/foundation/mod.rs) and [authority checks](../src/ring/mod.rs) |
| Can a term explain its own description without depending on itself for admission? | [`recursiveDescription`, `Example.explanationWorks`](../proofs/Foundation/Contracts.lean) | [The definition schema](../src/foundation/definitions/mod.rs) and [the self-description test](../tests/bootstrap.rs) |
| Can a bad row leave half a library installed? | [`atomic`, `missingGrant`, `missingReading`, `complete`, `orderedBatch`](../proofs/Foundation/Library.lean) | [Staged publication](../src/foundation/mod.rs) and [library tests](../tests/library.rs) |
| Can a new term reinterpret a facet or confer authority? | [`unique`, `stableBinding`, `authority`, `confidential`](../proofs/Foundation/Contracts.lean) | [Schema binding](../src/foundation/schema.rs) and [authorized sampling](../src/ring/disclosure.rs) |
| Can a publisher change the initial language, skip a grant or replace a writer with a valid description? | [`seedIntact`, `bootstrapRequiresGrant`, `missingParent`, `sameRole`, `refusalPreservesOwner`, `occupied`, `won`](../proofs/Foundation/Schema.lean) | [Bootstrap](../src/foundation/vocabulary.rs), [resolver](../src/foundation/contract.rs) and [tests](../tests/vocabulary.rs) |
| Can a later reading hide a gap or a reset in the window? | [`exactWindow`, `bounded`](../proofs/Foundation/Rate.lean) | [Rate calculation](../src/foundation/rate.rs) and [counter tests](../tests/rate.rs) |
| What can a steward learn from the startup records? | [`faithful`, `selfDescription`, `privateByDefault`, `noControl`](../proofs/Engine/Bootstrap.lean) | [Bootstrap](../src/engine/bootstrap.rs) and [inventory tests](../tests/bootstrap.rs) |
| Does grouping records grant control? | [`authority`, `eachGrant`, `exactPaths`](../proofs/Foundation/Systems.lean) | [The Ring](../src/ring/mod.rs) |
| Can a private relationship change a reader's answers? | [`confined`, `exactDisclosure`, `privateDialogue`, `composition`](../proofs/Ring/Disclosure.lean) | [Disclosure before traversal](../src/ring/disclosure.rs) |
| What changes when a write succeeds or fails? | [`traced`, `refused`, `admitted`, `forever`, `afterWithdrawal`](../proofs/Engine/Transitions.lean) | [Submission and history](../src/engine/mod.rs) and [Engine tests](../tests/engine.rs) |

### Where can I resume?

Two people can see different answers to the same question. A continuation
therefore records both the question and the answer it came from. In the
[model](../proofs/Client/Routes.lean), `stillDisclosed` says that a resumed
page keeps the same subject and direction, contains at most 128 rows, and
that both participants still have access to both endpoints of every row.
The model uses exact equality for snapshots. It assumes the host has
already removed private fields. It does not verify a transport's encoding
or its fingerprint implementation.

Deciding which record a question means comes first. The [document
proofs](../proofs/Foundation/Document.lean) start after parsing. They
exclude the reserved ID from explicit names and show that two valid
documents address the same slot only when their identities agree.
The [Rust comparison](../examples/compare/document.rs) starts with the
text itself. It reads and writes each spelling and compares all 36 pairs
across two namespaces against [Lean](../proofs/Cases/Document.lean).
The comparison tests the examples. The theorem covers arbitrary parsed IDs.

### Who gets a turn?

[Identity and delegation](09-authority.md) explains why knowing an instrument’s name is insufficient. In [the model](../proofs/Ring/Authority.lean), `sameNameIsInsufficient` and `closedCannotReclaim` distinguish the enrollment from its label. `claimed` connects authentication to the ownership proof. `noInheritance` shows why a released or revoked generation cannot take responsibility for a later result, even at the same address.

`eachParticipant` and `noAmplification` apply to chains of arbitrary finite length. `explicitSecret` requires each original read grant to name the kind. Where the host separately recognizes a program's own access, `ownerCannotLend` preserves every other restriction. The decisions concern a fixed target. The [Rust tests](../tests/authority.rs) also exercise how the target’s namespace and behavior determine which grants reach it.

### Writer authority

The [ownership model](../proofs/Engine/Ownership.lean) follows one exclusive collection. `issued` and `busy` characterize acquisition. `oneWriter` proves that any two current handles identify the same writer and generation. `exact` requires an operation grant for every participant, including the writer. `silence` makes reports unavailable on departure.

`handoff` uses `neverRevived` to prove that giving up a live claim or losing eligibility permanently invalidates that handle through any finite sequence of grants, claims, withdrawals and reports. Generation numbers are natural numbers in the model. Rust refuses to advance past the largest representable generation. The model assumes one authenticated engine and a complete chain, with a separate state per collection. [Rust tests](../tests/ownership.rs) also try crossing engines, address boundaries and routes. Follow [a sensor replacement](03-ownership.md) through the records.

### Release composition

The [release model](../proofs/Engine/Release.lean) accepts a host measurement decision, publication policy and final validation as inputs. `checked` requires all checks to succeed before a launch can return. `composed` preserves the starting catalog and requires publication authority for every added edition across any number of libraries. `enrollment` establishes both directions for initial participant grants. Every declared grant appears and every issued grant was declared. The model treats the steward's existing identity and permissions separately.

In [the Rust implementation](../src/engine/release.rs) the host supplies a trusted digest and exact publication permits. [The tests](../tests/release.rs) check concrete binding to the supplied executable and plan, and the refusal of additional stewardship. Lean assumes the measurement result. It does not verify the digest algorithm, the manifest encoding, the physical origin of the program or the host's trust policy. See [what starts together](04-releases.md).

### Startup and self-description

The startup proof assumes a closed collection of descriptions. Every link has both endpoints, every report has a subject and the collection contains no grants. It generates explicit reading permissions for the steward. The resulting view equals that collection. For every reachable description, a query from the root returns it. These grants give no one control. A different reader initially sees nothing.

The Rust inventory test checks the concrete description. It walks from the Engine to all startup records, reads the declared fields of each type and compares them with the actual fields. It also attempts to grant control over protected records. The Lean theorem covers arbitrary closed descriptions. The test checks the particular description this interpreter constructs.

The [self-description proof](../proofs/Foundation/Contracts.lean) separates a field's meaning from the prerequisites of publishing a term. If an admitted layout assigns a term to its own description, that lookup survives any finite sequence of library batches. No chain of prerequisites can lead back to the term. The proof assumes an ordered starting catalog and a fixed layout. A two-term example shows that a circular prerequisite would fail. The Rust test reads the actual startup records to check the layout.

### A vocabulary that can grow

[Follow a drop of water](02-language.md) through one publication. A grower wants to define a new unit. If that unit refers to a quantity the grower cannot read, what should the catalog look like afterward?

[Library](../proofs/Foundation/Library.lean) proves that a missing grant or an unreadable external prerequisite leaves the whole catalog unchanged. A successful batch adds exactly one entry per proposal. Its references resolve in order and existing entries retain their meanings. The model takes category validation and authorized reading as input predicates. The [Rust catalog](../src/foundation/definitions/catalog.rs) implements the checks, including access through intermediate references.

[Contracts](../proofs/Foundation/Contracts.lean) assumes a fixed interpreter. Two schemas bound to the same edition must agree on the behavior it supplies. Extending the catalog preserves a valid binding. Adding descriptions preserves the exact grant decision for every chain and right. The sampling theorem assumes a complete list of required rights. If any participant lacks any one of them, the model returns no sample. The Rust tests withdraw individual rights to check how the implementation assembles that list.

[Admission](../proofs/Ring/Admission.lean) studies the chain from a unit through an event count to a measurement, and refinements of facts and measurements. It assumes the roles and availability of definitions. Its result is specific to those chains. Rust also allows ratios and other quantities for ordinary gauges.

### What lets the first writer start?

[Before the first reading](08-bootstrap.md) walks through a release, a proposed meter and its spare. [Schema](../proofs/Foundation/Schema.lean) connects the library checks to an ordered starting vocabulary. Every successful batch includes the required prefix and has permission for every entry. A valid counter requires a visible path to a count and a measurement. A compatible facet and a free slot are separate requirements.

The model takes the initial definitions, grant decisions and visible lookup as inputs. It represents one count with two possible operation roles. The claim theorem concerns a vacant slot or a different incumbent. It abstracts away renewals by the same writer. It does not verify a parser, a hardware measurement, the source of permissions, locking or crash recovery.

### A rate needs a history

[Rate](../proofs/Foundation/Rate.lean) relates a scan over an arbitrary list of observations to a condition on every adjacent pair. A reported rate requires a continuous window, positive elapsed time and a rounded value that fits in 64 bits. The proof assumes a source identifies the Engine, address, field and unit. It takes times, counts and predecessor identities as inputs.

The [Rust journal](../src/engine/mod.rs) tracks the previous accepted event at each address and connects it to a new report only when the credential chains match. This lets the [comparison](../examples/compare/rate.rs) distinguish two reads of the same event from two separate reports of the same value. The model assumes accurate predecessor information. Neither the proof nor the comparison certifies the physical meter or clock.

### Two observations from the same instrument

An instrument can hand us two consecutive counts. The Engine can give a reader two samples with evidence of their order in its journal. Do we get the same answer if the observations agree?

[`sameAnswer`](../proofs/Foundation/Counter.lean) establishes that the two-point calculation and the journal model agree for every pair of optional counts, every nonnegative elapsed time, every gap limit and every starting position and clock origin. It assumes one source and consecutive events. A collector has to establish those facts. A missing report remains a missing answer. [The example](07-counters.md) explains why.

The same [model](../proofs/Foundation/Counter.lean) separates absence from a present value. `absent` requires a valid range and permission to omit the field. `present` requires the reported count to fall inside the range. `requiresSource` shows that a live answer needs ordinary access, any required field grant and a current report. `privateHistories` shows that a blocked query gives the same answer for any two histories. It assumes correct access and freshness decisions. [The Rust tests](../tests/rate.rs) exercise those decisions, including a watch over a hidden count.

The separate theorem `noDowngrade` says that if the rate passes the sensitivity check and is public, its source must be public. That one check cannot establish the confidentiality of an entire system.

### Configuration and requests

[Admission](../proofs/Engine/Admission.lean) asks whether any part of a proposal can slip through a failed review. `changed`, `duplicate` and `noPrefix` leave the previous value intact if the basis changes, a key repeats or a verdict is missing or negative. `unanimous` establishes the other direction for a nonempty set of distinct keys.

[Review](../proofs/Client/Review.lean) asks what was actually approved. `exactSubmission` binds the destination and parent to the caller's current permission. `consumed`, `isolated` and `neverReassigned` describe how a client can hold several independent previews. For every installed document, `correspondence` exhibits the precise affirmative answer at its proposal address. `noSubstitution` rules out a replaced answer and `unchanged` proves that a valid, unanimous batch can succeed.

[Publication](../proofs/Engine/Publication.lean) proves that acknowledged entries followed by the outstanding entry account for every admission in order. `blocked` prevents overtaking and `once` rules out a second delivery after success. `sameReceipt` and `sameDisclosure` in [Submission](../proofs/Client/Submission.lean) separate publication from evidence of identity and current access.

`liveOnly` characterizes when a running request can support delegation. Both permissions, the original claim and time before the deadline are necessary. `noReopening` follows arbitrarily many further reports after completion, failure or closure. The model assumes the host supplies the right identities, time, complete set of verdicts and revisions. It abstracts one atomic installation. It does not verify the Rust compiler, concurrent storage, decoding a report or the inspector’s honesty.

### One decision at a time

[Live](../proofs/Engine/Live.lean) models a proposal as a function of the preceding state. The outcome either supplies an entire replacement or refuses it. `complete` shows that an approved batch with distinct addresses and room for the decision installs every proposed value and preserves every other address. `receipt` establishes the interval the decision takes. `exhausted` leaves both data and history unchanged if there is insufficient space. `competition` covers an approval that loses its basis when another change succeeds. `replay` allows the two systems to use different numbers of receipt positions for the same decisions.

The model keeps logical history. The host may retain just a suffix of that history. It assumes exclusive access, an accurate lookup of supporting revisions and an installer that finishes its work. It does not establish crash consistency, fairness between writers or the correctness of a host's authentication.

### Recovery

[The model](../proofs/Engine/Recovery.lean) distinguishes an unused address, a live report, a recovered report and an address retired in this run. `installs` proves that a valid candidate reaches an unused address. `noPrefix` covers a refusal anywhere in the collection. `hidden` compares a single reader's answer across two possible histories when today's grant or mask hides the field. `preservesGrants` follows from the fact that the transition can change only the table.

The evidence includes the host's trust decision, the live claim, persistence, compatibility and per-row admission. The model assumes those answers are accurate and the table stays under exclusive control. It does not verify a decoder, a storage device, a wall clock or selection of the latest checkpoint. [What should survive the night?](12-recovery.md) explains the division of responsibility.

### Membership and disclosure

The model uses [distinct keys](../proofs/Foundation/Identity.lean) for different addresses. It represents a report as a Boolean and a membership as a directed edge. A path can have any finite length. The graph may contain cycles and shared members.

With grants and other facts held fixed, changing memberships preserves authority. The visible answers stay equal precisely when all memberships the reader could see stay equal. This includes finite sequences of queries chosen in response to earlier answers. It excludes timing, resource use and changes to the reader's grants.

Read [`Garden.counterexamples`](../proofs/Ring/Disclosure.lean) to see two mistakes. Traversing private links before filtering reveals a connection. Inheriting a parent's permissions gives control of a child without a grant.

### What a reader can learn from change

[Projection](../proofs/Ring/Projection.lean) models a private note, a separate reference and a revision. Two different notes produce the same view when both are masked and the revision is either unchanged or withheld. A visible link needs both endpoints and the edge. Applying a notice reconstructs the next view. Inserting any number of unchanged views at the start of a stream leaves its notices unchanged.

A second result applies to requests justified by other records. Every successful observation requires each such record to have its expected revision and remain live. The proof assumes an accurate lookup and lifetime check. It covers the information in the view and the kind of notice. It leaves the host’s wire encoding, scheduling and clock outside the model.

### Writes and withdrawal

The transition model holds one Boolean field per address. It takes credential authentication, schema validity and protected addresses as inputs. It proves that scalar writes preserve grants and protected values through any finite sequence. Withdrawal is a separate, already authorized change. The modeled trace places the newest event first. The Rust journal appends events and includes administrative changes.

## What the comparison exercises

The two implementations generate rows independently. Lean computes reachability by considering intermediate vertices. Rust traverses the filtered graph with a queue. The [Rust comparison program](../examples/compare/main.rs) uses the public API, including enrollment, grants and ordinary submissions.

- [Purpose](../proofs/Cases/Purpose.lean) and [Rust](../examples/compare/purpose.rs) compare 2,048 choices. Eight isolated Engine attempts supply the permission results. The example supplies the objectives and predicted deliveries.
- [Viability](../proofs/Cases/Viability.lean) and [Rust](../examples/compare/viability.rs) compare 5,184 watering schedules. Lean proves how the repeated days settle. Rust uses observed command values from three isolated Engine calls, solves for the levels that can guarantee service and detects cycles.
- [Adequacy](../proofs/Cases/Adequacy.lean) and [Rust](../examples/compare/adequacy.rs) compare 26,112 cases. Lean eliminates the policy function for a pair of weather patterns. Rust intersects permitted plans using the first evening's disclosed readings. The second reading is available only for verification.
- [Investigation](../proofs/Cases/Investigation.lean) and [Rust](../examples/compare/investigation.rs) compare 104,448 cases. A reader follows links to a path measurement and incoming references to the owner's instruction. The experiment separates finding a repair from permission to submit it.
- [Experiment](../proofs/Cases/Experiment.lean) and [Rust](../examples/compare/experiment.rs) compare 6,912 cases across nine pairs of networks. The [trial](../examples/compare/experiment/trial.rs) checks interrupted edits, revoked authority and stale cleanup. A separate strategy handles all 16 networks with ideal probes.
- [Prediction](../proofs/Cases/Prediction.lean) and [Rust](../examples/compare/prediction.rs) compare 39,375 cases across 63 starting sets and 625 histories. The [trial](../examples/compare/prediction/trial.rs) files hypotheses before two writers report. It rechecks the exact statements when judging the run.
- [Discovery](../proofs/Cases/Discovery.lean) and [Rust](../examples/compare/discovery.rs) compare 52,488 cases across eight field selections and 6,561 histories. A [separate scorer](../examples/compare/discovery/validation.rs) hides a result from the learner in 2,048 trials. The [Engine exercise](../examples/compare/discovery/study.rs) checks what happens when a reader loses access to an observation.
- [Distinction](../proofs/Cases/Distinction.lean) and [Rust](../examples/compare/distinction.rs) compare 28,800 cases involving two instruments. A [separate Engine exercise](../examples/compare/distinction/study.rs) varies which comparisons an investigator can read, withdraws a grant and expires the reports.

- [Live](../proofs/Cases/Live.lean) checks 256 pairs of proposals against [two actual room settings](../examples/compare/live.rs). Each row includes both decisions, the resulting levels and the notices a reader observed. [Which change took effect?](14-live.md) walks through four rows.
- [Enforcement](../proofs/Cases/Enforcement.lean) checks a report and a separate read in 256 combinations. [The Rust case](../examples/compare/enforcement.rs) reacquires a real claim, submits edits and checks the installed value even when the reader sees nothing. [Who can change a reading?](15-enforcement.md) explains the inputs and the boundary of the proof.
- [Query](../proofs/Cases/Query.lean) varies visibility, a second collection, the cursor and the limit in 256 combinations. [The Rust case](../examples/compare/query.rs) varies real grants. [What can a visitor see?](16-client.md) explains why the proof of complete traversal assumes a fixed snapshot.
- [Navigation](../proofs/Cases/Navigation.lean) checks 64 sets of grants both alone and with each of 64 possible delegate grants. [Rust](../examples/compare/navigation.rs) and Lean compare 4,160 answers across incoming and outgoing links, direct members, page hints, authority, history and the cause of the current value. [Follow the valve](25-navigation.md) for the meaning and limits of the comparison.
- [Evidence](../proofs/Cases/Evidence.lean) and [Rust](../examples/compare/evidence.rs) compare 324 cases across both field meanings, both directions of judgment, time, revisions and visibility. [The greenhouse investigation](26-evidence.md) explains what the model assumes about the reader and the physical world.
- [Routes](../proofs/Cases/Routes.lean) supplies 256 pairs of reader and delegate grants for a host to replay against its own reader. Ouro Linux runs that comparison with `make fields`. The model starts from masked citations and compares ordered answers exactly. A host that uses a fingerprint assumes it distinguishes different answers. [Rust tests](../tests/routes.rs) check what the shared client does when a peer gives it a mismatched reply.
- [Watch](../proofs/Cases/Watch.lean) follows 4,096 four-message sequences through [the receiver](../examples/compare/watch.rs). [Conditions](../proofs/Cases/Conditions.lean) checks progress at every step of 1,024 openings, including unknown counts. [Did the tray move?](17-watches.md) explains why delivery and health are separate questions.
- [Submission](../proofs/Cases/Submission.lean) compares [1,024 combinations of delivery, publication and observation](../examples/compare/submission.rs). [Did anyone check the vent?](18-submissions.md) explains which decisions survive an interrupted reply.
- [Connection](../proofs/Cases/Connection.lean) compares [512 reconnects](../examples/compare/connection.rs). [Is this still my inspection?](19-connection.md) explains how identity, admission and disclosure can vary independently.
- [Schemas](../proofs/Cases/Schema.lean) covers 512 combinations of initial definitions, publication permission, unit, edition, nature, duplicate field, facet and competing writer. The three results distinguish language startup, resolution and exclusive ownership. [Rust cases](../examples/compare/schema.rs)
- [Libraries](../proofs/Cases/Library.lean) covers 128 combinations of the two publication grants, a read grant, the parent category, declaration order, a duplicate and a reference to a different edition. Each row compares the decision and both resulting entries. [Rust cases](../examples/compare/library.rs)
- [Pairs](../proofs/Cases/Counter.lean) covers 288 pairs of reports, including absent observations, zero, the largest count and times immediately around the gap limit. [Rust cases](../examples/compare/rate.rs)
- [Rates](../proofs/Cases/Rate.lean) covers 3,000 three-point windows over different clocks, gap limits, counts and sources. Four more cases check a repeated read, an omitted update, a changed writer and a fresh equal count. [Rust cases](../examples/compare/rate.rs)
- [Systems](../proofs/Cases/Systems.lean) covers all 64 directed graphs without self-links on three records, eight sets of visible addresses, eight permission profiles and two private reports. The 8,192 rows compare visible records, visible links, the two possible reported values, direct control and routed control. [Rust cases](../examples/compare/systems.rs)
- [Writes](../proofs/Cases/Engine.lean) covers 32 combinations of the target grant, link permission, route choice, first proposal's validity and withdrawal. Each row compares two decisions, the final value and the count of journaled write attempts. [Rust cases](../examples/compare/transitions.rs)
- [Intake](../proofs/Cases/Intake.lean) and [its Rust counterpart](../examples/compare/intake.rs) cross 32 configuration reviews with 64 request histories. The 2,048 rows compare the installed count, the visible answer to an authorized reader and whether delegation remains possible. Closure and expiry both make the answer unavailable in this comparison. [The greenhouse tests](../tests/intake.rs) distinguish the two.
- [Review](../proofs/Cases/Review.lean) compares [64 combinations of two votes and three interventions](../examples/compare/review.rs) in both proposal orders. [What did I just approve?](21-review.md) explains the distinction between an editor's approval and the owners' verdicts.
- [Publication](../proofs/Cases/Publication.lean) compares [64 delivery schedules](../examples/compare/publication.rs). [Did the gardener need to ask twice?](22-outcomes.md) follows the evidence across a failed write.
- [Recovery](../proofs/Cases/Recovery.lean) and [the Rust driver](../examples/compare/recovery.rs) compare both resulting values in 1,024 cases. They vary the writer, persistence choice, contract agreement, invalid or repeated input, an earlier report, its removal, arrival order, row order and replay.
- [Projection](../proofs/Cases/Projection.lean) compares 1,024 pairs of views with different grants, source visibility, field sensitivity, presence, contents and revisions. [The Rust experiment](../examples/compare/projection.rs) treats an ordinary read as permission to track revisions. [Who can tell that a note changed?](11-disclosure.md) explains what changes when tracking is granted separately.
- [Mutation](../proofs/Cases/Mutation.lean) compares 512 combinations of a prior occupant, two cleanup obligations, intervening edits, withdrawal, participant identity and delayed revisions. [Which tray did you mean?](10-mutation.md) walks through the two removal policies.
- [Authority](../proofs/Cases/Authority.lean) covers 1,024 combinations. Three bits choose the issuer, eligibility and vacancy. Six choose whether each of three readers has access and whether it names the kind. One chooses whether the report is secret. The [Rust cases](../examples/compare/authority.rs) use the Engine for the identity and claim decisions and the Ring's scoped permission rules for the read.
- [Ownership](../proofs/Cases/Ownership.lean) covers 256 combinations of eligibility, operation grants, delegation, relinquishment and withdrawal. It compares competition, current visibility and whether the original handle can still write. [Rust cases](../examples/compare/ownership.rs)
- [Releases](../proofs/Cases/Release.lean) covers 256 combinations of the measurement decision, publication permit, missing edition, duplicate term, name collision, reader grant, operation grant and invalid field binding. Each row probes actual discovery and write access after startup. [Rust cases](../examples/compare/release.rs)
- [Upgrades](../proofs/Cases/Upgrade.lean) covers 4,096 combinations of reported contents, transfer, installation, request, location, trial and subsequent observation. The columns separate staging, commitment and eligibility to update trust. [Rust cases](../examples/compare/upgrade.rs)

Inspect the paired `*.lean.tsv` and `*.rust.tsv` files in `target/proofs/`. Any difference fails the build. Agreement on these inputs is evidence about the Rust implementation. The general theorems apply to the Lean models.

## Trust boundary

The host authenticates the participants and supplies a complete credential chain. It establishes the identity of the running image and the trustworthiness of the expected digest. The model assumes serialized requests in one engine. It makes no claim about hardware, crash recovery, separate trust domains, a sensor's accuracy or the physical effect of a request.
