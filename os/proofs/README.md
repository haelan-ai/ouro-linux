# The Foundation and the Ring in Lean

What happens when two approved rules each try to spend the last liter of
water? What if a new definition changes the meaning of something a person
already approved? The [research guide](Review.md) traces each question to
the relevant proofs, assumptions and counterexamples.

## What does transformer fidelity establish?

Run `make -j1 fidelity` from `os/` for the
[small Rust examples and comparison contract](../src/inference/models/README.md#transformer-fidelity).
The target checks two kinds of claims.

* [Fidelity.lean](Fidelity.lean) proves which prefix is compared at
  position `i`, and that covering a trace requires exactly the requested
  number of acceptable steps. For scores in a common integer unit, an
  absolute error at most ε preserves a unique winner whose lead exceeds
  2ε. Equality admits a tie. This is conditional on a bound for every
  score. Observing only the winner cannot supply that bound.
  For encoders, `encoderCoverage` requires the embedding layer, every
  subsequent layer, all token coordinates and the entire pooled vector.
  `encoderCoordinate` recovers the token and feature from a flat index.
  `encoderAttention` bounds both directions of each pair of positions.
  It also proves a unique lane and slot for each byte in a Q8 block and a
  unique feature and stream for each position in a three-stream residual.
  For Nano, cutting an ordered sequence of transitions into batches or
  resuming from its exact saved state preserves its result. A causal
  prefix excludes later positions. Grouped work restored to the same
  slots has the same ordered fold, even when addition is nonassociative.
  In the plain Q8 tile, `tileOwner` assigns each group and job to a
  unique lane and accumulator. For a packed batch, `projectionRows`
  assigns each output row to one stripe, warp and row within the warp.
  `projectionOwner` assigns each job, bank and group to one tile, lane
  and slot. The writer is the lane for group zero in the even bank.
  `projectionInput` bounds the clamped input read and proves the next
  block index fits in 32 bits under the grid and 48 KiB stripe limits.
  `outputSlot` keeps each real result within its half-open range, so
  the next matrix can start at the previous end. `projectionSum`
  proves that adding a second result into the first uses both original
  values in order at every summed position and leaves all other
  positions untouched. The writers may run in any order provided
  each destination in the first range is written at most once.
  `packedDot` proves that adding two integer dot products
  gives the dot product of the concatenated inputs. For at most 32
  signed byte pairs its magnitude is at most 524,288, within i32.
  `projectionRoundTrip` and `projectionComplete` prove both directions
  of the 272-byte Q8 packing. Every source byte has a destination and
  every destination has its original row and byte. Pairing the two words
  of one lane keeps its integer subtotal together. Scaling a sum of all
  four lanes would move a rounding point and is outside these results.
  `projectionFold` proves that the three lane exchanges give every
  writer the ordered, pairwise reduction of each bank and then their
  sum, even when addition is nonassociative.
  `cachedWeights` preserves the sequence of updates when every original
  read returns the same immutable tensor. `vectorOrder` preserves all
  positions across four-wide groups and the scalar tail, assuming that
  each group agrees element by element with the scalar operation.
  For MXFP4, each signed weight has magnitude at most 12 in half units.
  `expertBound` limits the magnitude of any partial sum over the 32
  products to 49,152. `bytePartition` assigns four inputs from each
  half to each lane. `fourLaneDot` shows that the two exchanges
  reduce the same eight integer subtotals as a sum over the two halves.
  `expertAddresses` recovers the block, row, lane and byte from the
  payload address in a 544-byte tile. The 32 exponent bytes have
  separate addresses that recover their block and row. `expertCodes`
  recovers the original byte and half from each packed code and checks
  that each lane reads its four low codes followed by its four high codes.
  `groupedWeights` preserves each job's ordered fold for any group
  width, assuming the same step and initial state for that job.
  `sharedWeights` proves that two products reading the
  same weights in one pass have the same separate ordered folds.
  `pairedSlots` keeps each expert's destination and input intact.
  `sharedInput` covers one preparation for a group of compatible
  projections over the same immutable rows. `rewindGap` proves that
  resuming from the exact matching checkpoint, replaying the gap
  and appending a replacement gives the same state as a fresh replay.
  For indexed attention, scanning visible positions in chronological
  order gives the same inputs for any ranking with the same selected
  positions. Assigning those inputs to sixteen lanes by their rank
  preserves each lane's accumulation order and the final reduction tree.
  Each cell in an eight-row recurrent block of width 128 has exactly
  one thread and register slot. Processing each row independently gives
  the same memory and query result as updating all rows together when
  both apply decay once, then every correction in order before reading.
  `recurrentBatch` separates a causal preparation scan from a memory
  scan. When preparation sees its own history and the input alone,
  preparing all steps first gives the same final history, memory and
  ordered outputs as alternating the two operations for each token.
  `recurrentSequence` proves that following a single independent row
  through the whole sequence preserves every query and the final row.
  These statements assume equal individual transitions and slot values.
  For [benchmark replay](../tools/xtask/src/models/replay/benchmark.rs),
  `sameInputs` proves that arbitrary next-token predictions leave the
  sequence of forced decode inputs unchanged. `benchmarkRewind` proves
  that a rewind inside the prompt drops all subsequent decode tokens
  and retains exactly the declared prefix before adding the new suffix.
  `benchmarkCoverage` characterizes complete timing coverage after the
  warmup. These proofs concern the schedule and accounting. The Rust
  tests exercise the client. Clock behavior, device execution and numerical
  agreement require measurements. `stagingBound` proves that sequentially
  accepting positive lengths within the remaining budget accepts exactly
  the positive lists whose sum fits. This assumes the transport enforces
  declared lengths. The [receiver test](../tools/xtask/tests/receiver.rs)
  stages sparse files at both boundaries and checks refusals and publication.
* [Qualification.lean](Extraction/Qualification.lean) imports fresh
  Aeneas translations of the [Q8 lane selection](../src/inference/lib/transformer/src/product/lanes.rs),
  the [reuse decisions](../src/inference/lib/transformer/src/reuse.rs),
  the [Nano scheduler](../src/inference/lib/transformer/src/nemochonk/schedule.rs),
  the [Qwen4 index calculation](../src/inference/lib/transformer/src/hybrid/blocks.rs),
  the [encoder checks](../src/inference/lib/transformer/src/encoder/bounds.rs)
  and the [Rust comparison decision](../src/inference/lib/transformer/src/fidelity/verdict.rs).
  For the encoder it checks admission of a nonempty sequence within
  context, vocabulary bounds, exact partition of the hidden width into
  heads, and the number of rows used in mean or first-token pooling.
  Use `make -j1 fidelity VERIFY_CHECK=proofs` for extraction and proofs
  alone. The [comparison with Transformers](../src/inference/models/encoder.md)
  measures the floating-point and tokenizer behavior separately.
  The strict replay decision accepts exactly a completed agreement with
  zero reported error and zero ties. Floating point measurements are
  inputs to that decision.
  For Nano, a nonempty batch consumes exactly the smaller of the remaining
  input and 64. A valid slot and positive routing width give an in-bounds
  token and rank that reconstruct that slot. Static prefix reuse requires all four
  flags for a fresh seat, matching caller, correct framing and identical
  tokens. The checks that supply these flags are exercised in Rust.
  Within one seat, the rewind check accepts a nonempty matching
  checkpoint at or before the retained length. The memory check
  accepts exactly when the required and reserved bytes together fit,
  including at the largest machine integer. The tile count rounds up
  without overflow. Pairing requires equal expert IDs, and reusing
  the same input requires equal widths and encodings.
  `expertGroup` checks that a run for one expert takes the largest
  fitting width among 1, 2, 4 and 8. The empty run takes zero, and
  each nonempty run gets shorter. `expertTile` checks that tiling
  requires exactly positive multiples of eight rows and 128 columns
  with a 32-byte aligned offset. `projectionTile` checks the separate
  Q8 requirements of eight rows, 64 columns and 16-byte alignment.
  `projectionGrid` proves the horizontal grid covers exactly the
  admitted rows. `outputRange` checks the shared output buffer in
  float elements. A nonempty matrix result fits exactly when its
  exclusive end lies within capacity. The extracted function also
  rejects empty results and oversized requests without arithmetic
  failure, even when computing the product directly would overflow.
  `pairedOutputs` composes two such reservations for equal shapes.
  Every destination in the first result precedes every source in the
  second, including when the two fill the allocation exactly.
  `projectionPayload` and `projectionByte` check each arithmetic
  operation on valid row and byte coordinates. `projectionCode`
  composes them and recovers the row, lane, half and position within
  the word from each payload address. `vectorPrefix` proves that
  the largest whole four-lane prefix fits and leaves at most three
  elements, even at the largest machine integer. `causalBatch` accepts
  exactly one through the reserved number of steps.
  The caller checks weight format,
  buffer extent and routing. These proofs cover the Rust decisions
  and the mathematical layout. Device fixtures still need to check
  the actual unpacked weights and rounding on the GPU.
  The extracted attention scheduler accepts exactly the batches of one
  to 64 rows with a positive selection count that fit in the remaining
  history. For each accepted row, the exclusive bound is one past that
  row's token and fits in the allocated capacity without machine integer
  overflow. A row needs sparse selection exactly when its visible prefix
  exceeds the selection count. Rust fixtures exercise the transition
  inside a batch and at the largest representable position.
  Lane selection always returns one of four lanes. Adjacent blocks
  select different banks, each in bounds, without arithmetic failure.
  A positive block width gives exactly the complete blocks of the observed
  prefix. The number retained fits both the available blocks and the token
  budget. A requested byte range must be nonempty and contained in its
  part. The decision rejects zero or mismatched counts and excessive
  vector errors. A different winner requires both closeness flags.
  Reordering parentheses when combining results preserves the outcome,
  and a rejection survives combination. For a paired replay, a changed
  model, a zero requirement or either count differing from the requirement
  forces rejection. With both counts complete on the same model, the
  extracted decision equals the combination of the two engine verdicts.

The extracted proofs take the measured flags as inputs. They do not verify
floating-point arithmetic, the choice of tolerances, expert ranking,
tokenization, the external reference or the GPU. The fixtures and the
separate comparisons against actual weights exercise those boundaries.

The ordinary module uses the Linux Lean pin. The isolated extraction uses
Lean 4.36.0, Charon `bea3fcc27f625ee05ffe2a1acd1d761e8d2f32b9`, Aeneas
`nightly-2026.12.24-e70d34e` and Rust `nightly-2026-11-25`.
`AENEAS_HOME` defaults to `../lib/target/aeneas-admission`. A standalone
installation needs `tools/{charon,aeneas}`, `lean/bin`, `rustup`, `cargo`,
`backend/lib/lean` and `packages/*/.lake/build/lib/lean` under that directory.
The target checks tool versions, generates new translations, compiles with
warnings as errors, replays each module and runs the axiom audit. The
ordinary proof suite remains independent of Aeneas.

## Can a preview tell us a repair worked?

In [Practice](Practice.lean), `Start.rearmed` and `Start.gap` check
eligibility for a new mark on a healthy edit and during a watch gap.
`Start.admissionRequiresEvidence` requires
an observation and agreement at every live address. `Start.unchanged`
and `Start.brokenLink` cover the retained chain after that observation.
`Start.restoredNeedsNewObservation` rejects a return to the original tree
through a different tree. `Start.fresh` and `Start.sameTree` admit a fresh
match and a linked entry that preserved the same tree.
The model assumes verified object identities and decoded configurations.
Rust tests cover missing objects, the store reads and whether setup wrote
anything. `intentNeedsEvidence` shows why a single visible input cannot
uniquely identify two different intended values.

In [Practice](Practice.lean), `previewInsufficient` gives two runs with
the same routing decision and different DNS results. No grade based on
the proposed route alone can recognize every successful repair and
reject every unsuccessful one.

For questions, `reviewExactly` proves that review requires a reply with
the required citations and no proposed or applied edit. `editsPrecludeReview`
rules out either kind of edit even with good citations. These theorems
take verification of the response and its evidence as inputs. Only the
reviewer assesses the meaning of the question.

For any rule that tests the complete edit, `matchingLabel` and `ruleCredit`
show that only matching rules contribute labels. At least one must classify
the edit as a correction, and none may call it a workaround. The proof
assumes the parser rejected partially labeled alternatives.
`singleRuleCredit` and `sameCreditForMatchingRules` show that an exact
edit and a goal that agree on the edit and label give the same credit.
`correctionRequiresApplication` and `correctedPreserves`
bind correction to the reviewed configuration and its protected settings.
`noWorkaroundCredit` covers conflicting labels too. `recoveredWorkaround`
and `correctionBeforeRecovery` separate a healthy service from a corrected
configuration. `distinctGrades` constructs both cases from one starting
configuration. The model assumes that history, settings and matching labels
were read correctly. It cannot establish the author's intent independently.

The [routing calculation](../src/machine/linux/routing.rs) needs the
winning prefix for one destination. In the model of matching routes,
`Routing.moreSpecific` shows that a longer matching prefix beats the
entire table. `Routing.lessSpecific` keeps the old winner and
`Routing.tied` shows why equal lengths need another rule. Removing or
replacing a route would require more information about the table.

Under longest-prefix routing, `hostRoute` preserves the decision at
every other address. `broadRoute` shows what goes wrong when another
address moves. `noFreshAnswer` requires evidence from the right server
after the change on a common clock. `bothIntentions` brings these
requirements together with the original settings and review history.
The [drill guide](../docs/06-practice.md) explains how the client checks
the assumptions and when it leaves recovery pending.

## How many tokens fit in a model?

[Context](Context.lean) models the upper-midpoint search in the
[cache calculator](../src/inference/lib/transformer/src/context.rs).
A smaller window must fit whenever a larger one fits. With that assumption
the automatic result is maximal within the model and backend bounds.
The memory estimate and device readings are inputs. From the distribution
root, `make proofs` includes this model in the axiom audit and
`make unit-test` exercises the Rust search.

The same model checks the [recurrent decoder](../src/inference/lib/transformer/src/nemochonk/cpu.rs).
Given a deterministic successful step and a correct cached state, replaying
the retained prefix and feeding new tokens gives the same state as a
fresh run. The old suffix is irrelevant, and discarding a failed seat
preserves every other seat. The proof assumes the step function. Numerical
agreement is tested separately on the host and on the GPU.

## Can a program on a node import build tools?

[The dependency rules](../docs/04-dependencies.md) introduce the distinction
between a record a program waits for and code it imports.
[Architecture](Architecture.lean) proves that a path through checked
dependencies cannot lead from production code to tools. The
[comparison cases](ArchitectureCases.lean) and [Rust checker](../tools/xtask/src/layers/role.rs)
cover the same 147 direct decisions. Run `make foundation` at the distribution
root. The classification of packages and discovery of their dependencies
are inputs to the model.

## Which package supplies a program?

The program named `config` and the library named `config` make a useful
[example](../tools/README.md). In [Architecture.lean](Architecture.lean),
`exactlyOne` characterizes when selection succeeds and `exactPlan` proves
that a successful plan covers every requested name in order, each with a
unique owner. [The builder](../tools/xtask/src/image.rs) requests each
binary explicitly. The [Rust resolver](../tools/xtask/src/wants.rs) and
[Lean examples](ArchitectureCases.lean) compare 16 combinations of two
targets and two possible owners. An empty list or multiple owners for
either target must stop the build. These proofs assume that Cargo supplied
an accurate inventory. They say nothing about the resulting machine code.

## Which question did the owner answer?

[The greenhouse](../../lib/docs/13-admission.md) introduces the question. [The model](../../lib/proofs/Engine/Admission.lean) proves that a failed review installs no part of a proposal and that later reports cannot reopen delegation after a terminal answer. It assumes that the host identifies the correct owner, revisions, clock and permissions. The proof models one atomic publication.

Run `make fields` here and `make check` in the adjacent `lib` directory. [The Linux store](../src/state/store/src/review/tests.rs), [the Engine](../../lib/examples/compare/intake.rs) and [Lean](../../lib/proofs/Cases/Intake.lean) cross 32 reviews with 64 request histories. The 2,048 rows report how many settings were installed, which answer was available and whether anyone could still act for the requester. Linux exercises the two independent sets separately and combines the observed outcomes. This comparison does not exercise concurrent schedules. `make requests` also checks both endpoint permissions and the effective requester across the two catalogs.

## Is the answer still about this request?

[The connection model](../../lib/proofs/Client/Connection.lean) separates the route, peer, session, Engine and admission. [The greenhouse](../../lib/docs/19-connection.md) demonstrates why keeping the job number alone cannot work.

`make fields` compares [512 combinations](../../lib/proofs/Cases/Connection.lean) with [the Linux client](../src/state/store/src/client/connection/tests.rs) and [a serving store](../src/state/store/src/server/disclosure/tests.rs). The test supplies synthetic session evidence and an actual completed request. It checks recognition of the peer, continuity of the reservation and current disclosure separately. The fixture assumes verified credentials and distinct identities. It does not run a network handshake or attest a machine.

## Did the request arrive?

A connection can fail before a change takes effect or while its answer travels back. [The submission model](../../lib/proofs/Client/Submission.lean) proves why a caller cannot distinguish those histories from silence. It separates accepting an assignment from finishing it.

Run `make fields` to compare the [Linux decoder](../src/state/store/src/client/submission/tests.rs) with [512 cases](../../lib/proofs/Cases/Submission.lean). Run `make unit-test` for [a real socket that loses the answer after a write](../src/state/store/src/tests.rs), [two inspections answered in reverse order](../src/state/config/src/tests.rs) and [a reader whose access covers only the result](../src/state/store/src/server/disclosure/tests.rs). The proof assumes the host keeps a request's identity stable. It cannot recover an ID lost with the reply.

## Can an old checkpoint undo a removal?

Read [the greenhouse restart](../../lib/docs/12-recovery.md), then [the model](../../lib/proofs/Engine/Recovery.lean). A live report and a deliberate removal both take priority over saved data. Only a fresh report can add a measurement. The proof assumes accurate evidence, a selected checkpoint and exclusive access during recovery.

Run `make fields` here and `make check` in the adjacent `lib` directory. [The store](../src/state/store/src/recovery/tests.rs), [the Engine](../../lib/examples/compare/recovery.rs) and [Lean](../../lib/proofs/Cases/Recovery.lean) compare two addresses across 1,024 cases. The tests vary the writer, persistence choice, contract, input validity, duplicates, prior writes and removals, delivery order, row order and replay. Separate [history tests](../src/state/config/src/bin/config/history.rs) cover reconnect and shutdown. The model does not verify disk writes or the origin of the selected history root.

## What did the watcher actually receive?

Two visits can miss a tray that moved away and came back. An ordered watch follows the intervening reports while the connection holds. [The receiver proof](../../lib/proofs/Client/Watch.lean) covers collection scope, partial openings, timeouts and ordered delivery. The condition proof starts at the end of the record list and shows why a reader needs to know the number of initial reports before it can claim to have received them all.

Run `make fields` to compare [the Linux decoder](../src/state/store/src/client/watch/tests.rs) with [4,096 message sequences](../../lib/proofs/Cases/Watch.lean) and [1,024 condition sequences](../../lib/proofs/Cases/Conditions.lean). [The greenhouse guide](../../lib/docs/17-watches.md) explains the limits. The sender remains responsible for deciding which rows and conditions this reader may see.

## Can the queue disclose a private edit?

A reader may discover a type, inspect a report, track its revision or see a link. [Who can tell that a note changed?](../../lib/docs/11-disclosure.md) explains why those decisions are distinct. [Projection](../../lib/proofs/Ring/Projection.lean) proves that inserting unchanged views leaves the notice stream unchanged. It also proves that a missing, replaced or inactive piece of evidence cannot justify a new view in the model.

Run `make fields` here and `make check` in the adjacent `lib` directory. [The Linux subscription](../src/state/store/src/server/disclosure/watch/comparison.rs), [the portable experiment](../../lib/examples/compare/projection.rs) and [Lean](../../lib/proofs/Cases/Projection.lean) independently compare 1,024 pairs of readings. The table records both filtered values, source visibility, revisions and the type of notice. It varies the effective grants between observations. A real subscription keeps its request and rechecks local evidence.

[The store tests](../src/state/store/src/server/disclosure/tests.rs) exercise delayed delivery, condition clearance, queue pressure, a lost claim, a replacement grant and a writer restart. Queue capacity, the contents of a deletion receipt, time and transport are outside the formal comparison.

## Can an old correction change the next record?

[Which tray did you mean?](../../lib/docs/10-mutation.md) introduces the problem. [The proof](../../lib/proofs/Engine/Mutation.lean) follows one address across withdrawals, cleanup and reuse. It assumes an authenticated actor, an ordered sequence of changes and a revision counter that survives removal within that sequence. Recovery starts a new sequence.

Run `make fields` here and `make check` in the adjacent `lib` directory. Compare [the Linux store](../src/state/store/src/lifecycle/tests.rs), [the portable table](../../lib/examples/compare/mutation.rs) and [Lean](../../lib/proofs/Cases/Mutation.lean). Each produces 512 rows. Compare the decisions as well as the last version, phase and obligation count. The [socket tests](../src/state/store/src/tests.rs) separately check a foreign participant and a stale completion. The [checkpoint rehearsal](../src/state/store/src/split/checkpoint.rs) remembers deletions witnessed after recovery so it can check a subsequent creation against the right revision.

## Can a second instrument speak for the first?

Start with [the greenhouse handoff](../../lib/docs/09-authority.md). [The shared model](../../lib/proofs/Ring/Authority.lean) connects recognition of a credential to the [ownership proof](../../lib/proofs/Engine/Ownership.lean). A separate result checks every participant in a delegated read.

Run `make fields` here and `make check` in the adjacent `lib` directory. The [Linux comparison](../src/state/store/src/server/authority/comparison.rs) and [portable comparison](../../lib/examples/compare/authority.rs) each generate 1,024 rows independently of [Lean](../../lib/proofs/Cases/Authority.lean). The Linux case checks a listener, a user assignment, the store’s claimant and a read against the installed class. The portable case uses credentials from two Engines and the Ring’s scoped permissions. A refusal to claim leaves the separate read question unchanged.

[Session tests](../src/state/store/src/writer/tests.rs) cover a disconnect during admission and writer numbers reused across stores. [Request tests](../src/state/store/src/request/tests.rs) cover reuse of a result address after a writer returns. The model assumes authentic peer evidence, complete grants and ordered transitions. The Linux comparison uses in-process calls and does not test an actual socket exchange.

## Which description may a writer use?

[The first reading](../../lib/docs/08-bootstrap.md) starts with a second meter in a greenhouse. Run `make fields` from the Linux root. The [Linux experiment](../src/state/store/src/admission/comparison.rs) gives the store release declarations and a writer’s schema, then inspects the published schema and actual owner. The [portable experiment](../../lib/examples/compare/schema.rs) runs through the Engine. Run `make check` in the adjacent `lib` directory to reproduce that half. Both compare their answers with [one Lean case generator](../../lib/proofs/Cases/Schema.lean).

[The model](../../lib/proofs/Foundation/Schema.lean) checks the starting vocabulary, a counter’s meaning and competition for a single writer slot. The results separate three questions. Could the language start? Did the schema resolve? Did the spare acquire the claim? The 512 rows vary nine inputs. Neither the model nor the in-process tests boot a machine, authenticate a process or simulate a restart. The [Linux admission model](Admission.lean) also studies the availability of contributed terms and the stability of a release definition.

## Run the proofs

Run `make proofs` from `os/` with
[elan](https://github.com/leanprover/elan) on your path. It builds the
models and case generators with the [pinned Lean version](lean-toolchain),
replays the compiled declarations in the Lean kernel and audits their
axioms. The report is in `proofs/.lake/verification/axioms.tsv`.
Inside this folder, `lake build` runs just the build. Lean's standard
distribution supplies all dependencies.

These are mathematical models. The [comparison targets](Review.md#checking-the-implementation)
test the Rust implementation on finite inputs. Callers, signatures,
measurements, clocks and histories enter the models at different points.
Read the assumptions of each model before applying its results.

## Schema admission and bootstrap

Start with [Definitions](Definitions.lean) for the ordered catalog and
[Admission](Admission.lean) for the use of those definitions by a writer.
The [review guide](Review.md#how-can-the-first-schema-be-admitted) connects
each theorem to its assumptions and the [store](../src/state/store/src/admission.rs).
`make fields` includes the 288 [admission cases](AdmissionCases.lean).

## The original studies

- `Ring.lean`: the six rules and the ring (pieces 1 to 11). It keeps every
  piece in order, including the tries that failed, so the file reads as
  the process. Piece 11 (`namespace Whole`) is the finished ring.
- `SelfMaking.lean`: 6 to 1 for the check itself (piece 12).
- `Building.lean`: a system that builds itself without its parts knowing
  each other (pieces 13 and 14; stands alone, imports nothing).
- `Cage.lean`: the agent's cage (pieces 15 to 17).
- `Monotone.lean`: which parts of the ring are monotone, read through CALM (piece 18).
- `Cluster.lean`: many nodes, no consensus (piece 19; stands alone, imports nothing).
- `Judging.lean`: who decides whether an act worked (piece 20).
- `Names.lean`: a grant never reaches too far (piece 21; stands alone, imports nothing).

In VS Code, the Lean 4 extension shows what is left to prove at each line.

## The six rules as theorems (`Ring.lean`, piece 11)
1. Each part describes itself: `describes`, in `part_writes_within_the_rules`.
2. Each part holds only what it was given: `granted`, in `part_writes_within_the_rules`; `removal_only_by_writer`.
3. There is one way in: `Reachable` (one step: `intake`), one `check` for every kind.
4. Everything is data: `check` and `intake` read only the node's records and the proposal.
5. What runs is measured: `running`, in `part_writes_within_the_rules`; `only_the_measurer_measures`.
6. Everything is traceable: `every_record_leads_back`, `every_record_admitted`.
6 to 1 through a signature: `ring_closes_through_a_signature`.
Made of what it makes: `made_of_what_it_makes`.

## Can a system follow every rule and still make the wrong choice?

Two people have permission to request the same link reset. Their team
has one reset left. Both requests are waiting. A person decides that the
second caller must get the remaining turn. The intake sees the requests
and their grants. It has no information about that priority.

[Purpose](Purpose.lean) uses the two real delegation paths in
[Composition](Composition.lean). `orders` identifies which request was
admitted by reading the receipts. `lawful_failure` proves that both
histories, starting at bootstrap, satisfy `Composition.Six`. Serving the
first caller first misses the objective. Reversing the order meets it.

`no_later_retry` shows why the choice matters. After the first caller
spends the unit, no intervening sequence of decisions, even upgrades,
can make the second request succeed on that same grant. A new grant
would require a separate decision.

The two requests target the same link. The commitment concerns **whose
request gets admitted**. Neither receipt tells us whether the link
recovered. The theorem `priority_matters` shows that neither order can
meet both possible priorities. Deciding which priority to honor requires
information outside the six guarantees. Run `make proofs` at the
distribution root to replay the example.

## Piece 12: 6 to 1 for the check itself (`SelfMaking.lean`)
The check in force is read from the node's records; an `upgrade` record
names the next one. Proven for ANY set of checks:
- `every_record_leads_back`: rule 6 holds whatever the checks are.
- `every_record_admitted`: each record passed the core and the check in force when it came in.
- `check_changes_only_by_signed_upgrade`: the check changes only through an upgrade signed by a trusted key and admitted by the check before it.
The `core` is what no upgrade can change: the intake's own kinds, a source
for every record, and a trusted signature on every upgrade.

## Pieces 13 and 14: building without knowing each other (`Building.lean`, generic over any kind of fact)
- `unwanted_changes_nothing`: a part built from what it wants (`ofWants`) is unchanged by facts it doesn't want.
- `same_end_any_order`: parts that only add (monotone) end at the same facts in any order once settled. No coordination (the CALM theorem's first half; see below).
- `byPairs_monotone`: a part of the form "when these facts are present, add this" is always monotone; the writer's follow-up has this shape.
- `missing_breaks_order`: a part that reacts to something missing ends in different places depending on order.

## Pieces 15 to 17: the agent's cage (`Cage.lean`)

The public models use the name `responder` for the participant that acts on a signed reflex. Its role is to regulate the system within the authority of the signer. The proofs do not require a particular implementation of that role.
The agent may ask for ANY act (read, run a tool, propose, write, fire a reflex), in any order. Proven for every history:
- `every_record_explained`: every record is a refusal, a trusted person's signature, the agent's, the regulator's, or a tool offer.
- `from_an_ask_is_caged`: everything that came from an ask is the agent's, and is only an inert proposal or an allowed tool run.
- `tool_within_both`: a tool ran only if the node offered it, the asker held x, and the agent's signed document allowed x.
- `read_needs_both`: a read is allowed only if the asker and the document both allow r.
- `only_regulator_acts_for_reflex`: only the regulator acts for a reflex, and only for one a trusted person signed while holding x.
- `signed_by_a_person`: anything signed was signed by a trusted person as themself, so an approved proposal took effect only by a signature.

## Piece 18: which parts of the ring are monotone (`Monotone.lean`)
CALM (Consistency As Logical Monotonicity, Hellerstein and Alvaro): a
program can run without coordination, in any order, exactly when it is
monotone. A reading of the node is monotone if, once it answers yes, it
still answers yes after any records are added.

Monotone, proven for every node:
- `history_grows`: the intake only appends.
- `leads_back_stays`: rule 6; a record that leads back to a signature always will.
- `trusted_stays`, `isMeasurer_stays`: the start never changes.
- `byPart_stays`, `byPerson_stays`: a record's source stays good.
- `isRemoved_stays`: a removal, once recorded, is recorded forever.
- `stays_true_from_here`: so a monotone reading, once true, is true in every future of the node; any part may act on it at once.

Not monotone, shown on nodes the intake builds (`both_reachable`):
- `holds_not_monotone`, `granted_not_monotone`: a grant is held, then removed.
- `check_not_monotone`: the same removal is admitted once, refused the second time.
- `inForce_not_monotone`: an upgrade replaces the check in force.

Each of these reads an absence: no removal names it, no later upgrade
replaced it. All of them are read by the intake, the one way in (rule 3),
in order. `decision_stays` is the bridge: the intake writes its answer as
a record, and from then on that answer is part of the history, which is
monotone.

CALM's other half (anything safe without coordination must be
monotone) is in piece 19.

## Piece 19: many nodes, no consensus (`Cluster.lean`, generic over any kind of record)
Each node adds records only through its own intake (`write`) and shares by
sending what it holds (`send`). A schedule is any list of these: messages
in any order, repeated, or never. No leader, no vote, no shared store.
- `never_lost`, `never_invented`: sharing never loses a record and never makes one up.
- `converge`, `same_records`: once every node that holds anything has sent to any one node, in any order, and it has sent to every node, in any order, every node holds exactly the records some node held. The node in the middle decides nothing; any node can be it.
- `safe_iff_monotone`: CALM, both halves, here: a reading is safe to act on at once, at any node, exactly when it is monotone.
- `holding_is_monotone`: holding a given record is monotone, so a decision written as a record can be acted on anywhere.
- `absence_is_not_safe`: "a grant is held and no removal names it" answers differently at two nodes, and is taken back once the removal arrives.

Assumed: a reading depends only on which records a node holds, not their
order (`OrderBlind`). Record ids in the Lean ring come from arrival order,
so across nodes they would have to be content hashes. Not modeled: nodes
that lie or forge records (signatures and attestation cover that), lost
nodes, or how long anything takes.

## Piece 20: who decides whether an act worked (`Judging.lean`)
Five roles, each held by its own names, set at the start: the owner of a
condition, witnesses, the actor (the regulator), the judge, and everyone
else (the agent, a person). A name given two roles is refused as both.
- A witness only observes: it writes facts, nothing else, and only a witness writes facts.
- A condition is written only by its owner.
- A hypothesis (by someone with no role) names a condition and predicts which facts will read clear.
- An act is written only by the actor, and must point at a hypothesis already on the node.
- A verdict is written only by the judge, about an act; "worked" needs measurements after the act.

Proven for every node the intake can build:
- `witness_only_observes`, `only_witnesses_write_facts`: the witness definition, parts 1 to 3 (it only observes; only it writes facts; it is never the actor, the judge or an owner).
- `verdict_by_judge`: every verdict came from the judge, never from whoever acted.
- `worked_means_measured`, `every_prediction_measured`: "worked" only if, after the act, the owner said the condition is met and a witness reported EVERY predicted fact clear.
- `prediction_first`: every act came from the actor and points at a hypothesis that came before it.
- `the_run`: eth0 down; the regulator resets it; its own verdict is refused; a witness trying to act is refused; the judge's early verdict is refused while drops have not cleared; the owner trying to judge is refused; the judge's verdict is kept.
- `two_roles_refused`: a name that is both witness and actor gets nothing in.

Not covered: what makes a witness REAL (it sees from where the actor
can't touch: rule 5, the signed image and the sandbox); two witnesses
reading the same counter; whether the act caused the recovery (it could
have come back by itself); "failed" needs no measurement; an owner or
witness that lies; who writes as whom (signatures, piece 11).

## Piece 21: a grant never reaches too far (`Names.lean`)
This study modeled the [shared address grammar](../../lib/src/foundation/record/names.rs) and
the reach checks in `pki::may` and `pki::covers` at the time of the
experiment. A name is its list of dot-separated words. A well-formed type
is a namespace (lowercase words), a kind (an uppercase word), then
anything (version, facets).
- `reaches_iff`: a reach reaches a well-formed type exactly when it is the type's own namespace or its own kind. Never `network.tools` from `network`, never `network` from `net`, never another kind.
- `reach_stays_in_scope`: whatever a reach reaches is in its own scope, exactly.
- `covers_never_adds`: handing a permission on (delegation, an agent's document) never adds power: whatever the narrower one grants, the wider one grants too.
- `examples`: checked cases.

Two historical findings were reproduced in the Rust version studied.

- `finding_no_kind_word` shows why names without an uppercase kind, such
  as `network.schema` or `network.link.state`, can escape this check.
- `finding_kind_write_reads_namespace_config` shows a case where
  `w:network.Link` also allowed reading the configuration of `network.Route`.

The model takes word lists as input. Text parsing, current registration
checks and secret access are outside its scope.

## Making facets explicit (`Pilot.lean`)

Should permission to ask a question include permission to read its
answer? In this model each permission stands on its own. A change from
`network.Resolve.v1.state` to `network.Resolve.v1.result` leaves the
target, owner, lifetime and permissions intact.

`exact_target` proves a lookup recovers the original target under the
unique-address assumption. `samePermission` compares the two spellings
using separate lookups over one catalog. `make pilot` checks
252 rows for three request and result pairs, fourteen grants and three
operations. The old spelling is used only in the comparison.

## Requests and results (`Requests.lean`)

A request gives its owner a job. While the owner is answering, it can
sometimes act for the person who asked. Imagine that the answer changes
from `running` to `done` and back to `running`. Does the caller's permission
come back too?

The store remembers that the request ended. Changing a reply can change
what a reader sees. Only a new admission can start a new delegation.

`same_lookup` says a consistent, one-to-one change of names preserves
both approvals and refusals, including the caller and the entire grant.
`unique_origin` explains why two requests cannot share the same result
type when IDs are local to each type. `no_transfer`, `no_extension` and
`no_revival` cover a different ID, the deadline and later replies.
`collision_changes_decision` shows what can break when two names collapse.

The model assumes a trustworthy admission, clock, writer check and ordered
events. A disconnect or deletion is a closing event. The claim checks and
the conversion of a record into an event live in Rust. The proof concerns
the model. Run `make requests` at the root to compare it with the store
at 288 decision points. The table includes two catalogs, twelve histories,
three times, two writers and both permission outcomes.

## References and dependencies (`References.lean`)

Can a change to a label make a private value available to an expression?
Imagine a gauge with a public reading and a private token. A reference
selects a type, an ID and a field. Even someone who can read the gauge
cannot copy the token into a public value.

`exactSource` traces a successful copy to that precise source, its class,
its grant and its mask. `transport` proves that a one-to-one change of
names preserves resolutions, eligibility, installation checks and declared
dependencies when the same contracts move with them. `collision` shows
how a reference can pick up the wrong value if two names become one.

The theorem assumes the registry describes the right subject, the mask is
correct and a lookup sees one snapshot. Splitting one type into multiple
roles needs a separate rule for choosing a destination. The theorem says
nothing about which destination a person intended.

Run `make references` at the root for 720 comparisons covering inputs and
installation checks, followed by 20 comparisons with the dependency checker.

## Found along the way
- Piece 5: a refusal can't take the source of what it refused.
- Piece 6: a plain delete breaks rule 6; a removal must be a record.
- Piece 7: records standing on a removed record lead nowhere in what the node holds.
- Piece 8: their writer removes them after; the node is settled again.
- Piece 10: a "removal" kept as an ordinary record skipped the writer check.
- The start (root, trusted keys, measurer) is given from outside the ring.
- Piece 16: approving a proposal could have written a refusal or rules record (the agent proposes kind "refusal"); approve now refuses the intake's own kinds, like sign.
- Piece 12: piece 11's check refused every upgrade (it didn't know the kind), so the old check must admit upgrades or the node can never change its check.

## Not covered
- The cage: the kernel and the process sandbox (that the agent's program can only reach the node through this door), anything it sends off the node, what the model says or how well it reasons, and whether a person reads a proposal before approving it.
- That a writer eventually acts (only that it can).
- Field names against a description (only kinds are checked); one owner per kind.
- A newer measurement replacing an older one.
- That a schedule actually reaches settled (needs a finite set of facts and every part getting turns).
- Our record ids come from arrival order, so different orders give the same records with different ids.
- The Rust code; the seventh rule.

## Other proofs in the tree
The history chain's proofs are Rust proofs checked with Kani, not Lean.
They live beside the code they prove, in `src/contract/history/proofs.rs`
(`cargo kani -p protocol -Z stubbing`).

## Telemetry and discovery (`Telemetry.lean`)

A gauge can contribute readings to a graph even if it has no place in a
known-good snapshot. A private reading is still a measurement when we
compare snapshots. Publishing its name gives nobody the value.

`exactPoint` characterizes both success and refusal for a candidate point.
`exactInput` does the same for a record that could select a node.
`historyIndependent` separates snapshot membership from graphing.
`hidden` shows that replacing a withheld point with a different one or
with nothing leaves this field's view unchanged. `bothOutputs` requires
the writer to hold both the reading and the retained event. `transport`
preserves both decisions under an injective relabeling that carries the
catalog and grants with it. `mergingCanAdmit` shows why injectivity matters.

Run `make telemetry` to compare Rust with `TelemetryCases.lean`. The proof
starts with a validated field, resolved grants and a point for the requested
field and ID. It does not verify parsing, grant resolution, retention,
timing or the Rust implementation itself.

## Address resolution and presentation (`Addresses.lean`)

A person can ask about a whole subject even when every record has a
facet. A command that needs one concrete type still needs a matching
publication. If only the observations have moved to a newer version, a
short subject cannot silently select an older configuration.

`above` and `exactLatest` characterize the newest visible match, including
version zero. `noInferredWrite` shows that a concrete target has the exact
requested facet. It proves a prerequisite for addressing a write. Only
the node can admit it. `sameView` covers catalog order and changes confined
to hidden entries. `transport` preserves selection and roles under a
one-to-one relabeling. `roundTrip` shows when printing can omit the
default ID without losing it.

Run `make addresses` to compare the Rust resolver with
`AddressCases.lean`. The model starts with parsed subjects, canonical
numeric versions, and visibility already decided. Text parsing, duplicate
version spellings, rendering, and access enforcement lie outside the proof.

## Observations and continuity

A configuration can name the collection that reports on it. In
`Observations.lean`, a report counts only on the declared route and
only when its timestamp is present and differs from the last one.
Renaming both endpoints consistently preserves the decision. Binding
requires existing grants for both endpoints. It cannot add a grant.

In the exact replay model in `Continuity.lean`, a saved number carries the declaration that gave it
meaning. With no live row, restoration requires the same full address,
the same declaration, persistence, and a valid body. Words that say only
how a client shows a record count for nothing here. Replaying a list
of offers preserves a live value and traces each newly visible value
to evidence. Compaction must retain the declaration for each kept row.

The [navigation model](Continuity.lean) distinguishes a role the writer
declared from one the reader inferred. `inferredCause` characterizes the
standard source link. `preservesFields` recovers the original fields in
order, including explicit roles. `sameRecovery` proves that using these
fields leaves every modeled admission and refusal unchanged.
`writingCauseLosesRow` gives a counterexample if the writer instead
publishes an inferred cause as a new declaration.

Run `make continuity` for [352 comparisons](ContinuityCases.lean).
The first 96 cover exact replay and navigation.
The [store test](../src/state/store/src/tests.rs) starts from fixed
publication bytes. It varies the unit, address or authored role, the
order in which the writer and evidence arrive, the presence of a live
value, persistence, validity and the order of the saved rows. The proof
assumes an identity for each declaration. The test checks the actual
serialization. The [QEMU upgrade](../docs/02-building.md#can-an-installed-node-upgrade)
exercises the separate boot, storage and attestation code.

The remaining 256 exercise `Continuity.Upgrade`. The same saved value
arrives before or after its writer. Vary whether history submitted the
snapshot, the writer named that earlier declaration and opted into
persistence, the unit changed, a note was added, the value is shown
another way, and the row is valid. The comparison checks both the
visible value and the recovery report used by boot.

* `explicitApproval` and `preserved` cover a writer that explicitly accepts
  an earlier declaration. Every old field contract survives in order, every
  addition is optional text, and the policy stays fixed.
* `removable` proves the next checkpoint preserves the bytes and can be
  read with an empty predecessor list under the same validation.
  `exactWithoutReaders` shows that once the list is empty, the modeled
  comparison accepts only the same declaration, apart from how a client
  shows a record. The store's separate rule for adding protection to a
  field is outside this model.
* `displayDecidesNothing` proves that a writer can change how a client
  shows its kept records without losing them or gaining any others.
* `required` and `noTimer` show that a successful trial requires a
  submitted snapshot, no refusal and no unfinished collection. Waiting
  longer cannot supply any missing evidence.
* `idleCounterexample` exhibits a valid saved collection that blocks
  commitment when its owner waits for a new event to register.
  `registered` proves that when every retained key has a registered
  owner, an otherwise qualified trial can commit exactly when every
  saved key passes the compatibility check. The controller test checks
  an idle writer in both startup orders. The upgrade scenario exercises
  that case with the earlier release's attempt to remove a firmware entry.
  The TPM writer also registers on connection, before waiting for history.
  The scenario checks separately that the lifetime count advances across
  a new boot. Registration alone cannot prove that arithmetic.

The model assumes a checked field vocabulary, unique field names, an
identity for each publication and a trusted snapshot. The Rust checks
exercise parsing and the store's actual publication. Neither can prove
that an author preserved the intended meaning of a rewritten explanation
or that an older snapshot contains a particular record.

`ObservationCases.lean`
supplies a separate table for consumers. The models start with parsed
identities, checked grants, and trusted evidence. They do not establish
physical effects, delivery guarantees, byte limits, or the original
meaning of legacy records saved without a declaration.

## What if power fails before shutdown?

A saved upgrade result can be present on disk while the TPM still
confirms an earlier change. The outgoing boot must establish which of
those states it is in before asking firmware to select another slot.

In [`Continuity.Handoff`](Continuity.lean), `backed` shows that issuing a
receipt requires a retained row, a matching checkpoint frame and index,
and a change that was never set aside. `survivesCut` shows that an
agreeing writer recovers that value with no orderly shutdown or live
replacement. `diskAlone` exhibits the gap when the indexes differ.

For [power, firmware and rollback](../docs/02-building.md#what-has-to-survive-a-reboot),
`checkpointRequiresEvidence` ties the decision to the same live revision,
the required application and a retained row with a matching index.
`timeoutWithoutReceipt` shows that ending the wait cannot manufacture
this evidence. An installed node refuses an ordinary request. A failing
trial can roll back with its diagnosis explicitly unconfirmed.
`volatileRequiresAdmission` requires a positive report of no state
partition and a matching live request on installation media.
The [Rust tests](../src/state/config/src/handoff/transition/tests.rs)
exercise the address, boot, attempt, version, application and checkpoint
comparisons that Lean treats as exact identities.

The model assumes successful disk synchronization, an authentic receipt,
faithful TPM readback and a fixed snapshot through the cut. It treats
identifiers as exact and assumes the next writer still accepts the
saved declaration. It establishes no bound on device latency and
makes no claim about damaged storage or firmware.

`make continuity` also compares [48 cases](ContinuityCases.lean) with
[history](../src/state/config/src/bin/config/history.rs). Vary the result,
its declaration, the saved frame, a missing, matching or stale TPM reading,
and whether the change has been set aside. A separate Rust test runs the
recovery decision with the same saved result on both sides of the TPM
write. The [receipt tests](../src/state/config/src/handoff.rs) check other
requests, slots, boots and uploads. The [QEMU test](../docs/02-building.md#can-an-installed-node-upgrade)
exercises a live upgrade and verifies the saved result after reboot.

## Explicit declarations

A caller can name an observation after a setting or a result after a
request. What evidence would let that caller publish it or use it?

`Explicit.lean` models ordinary observations, settings, and requests in
one namespace. A writer needs an assignment for an observation or request.
A judge can supply unassigned settings. A request must identify a distinct
reply that the same program may write. The independent client needs a
read grant for observations and an execute grant for requests.

`transport` preserves all five decisions under an injective change of
keys that carries the writer map, judge, grants, and declared result with
it. This includes adding a first facet. `sameDelegation` uses the earlier
request model to preserve the admitted caller and grant through the same
change to an event history. A request can exercise that grant only at
the result its contract names.

`make explicit` compares 432 rows from `ExplicitCases.lean` with the
Rust store. The experiment assumes well-formed ordinary addresses,
available collections, and scoped client rights. It excludes protocol
reservations, secrets, renames with collisions, splits, and installation.
The proof concerns this model. The executable comparison covers the listed
inputs.

## Splitting a mixed output

A Secure Boot update has two stories. One is the state of the firmware.
The other is what happened when someone asked for a change. They currently
share one output collection. A failed status and a failed reply can carry
the same ID and bytes at different times. The admission distinguishes them.

`Split.lean` models a read-only view of one declared pair. `roundTrip`
recovers the ordered events, including changes and removals. `sameEdges`
preserves causal links in both directions. `allReplies` shows that each
reply in a valid history refers to an earlier admission of that ID.
A position distinguishes successive admissions even after an ID is reused.

`sameAuthority` evaluates the same policy on the original collection and
ID. `sharedSlot` keeps the original collision rule. `independent` excludes
independent observations at a reserved ID. During one admission,
`sameDelegation` uses that separation to preserve the caller and grant
through the result history. `separateSlotsChangeAdmission` shows what
would go wrong if each facet acquired independent space for IDs.

Run `make split` to compare Lean with the store. The Rust view requires
a trusted sequence from empty for one writer connection and explicit
evidence of each cause. A watch alone cannot supply that evidence.
The store still admits operations at their original addresses. The model
does not establish a persistent conversion, recovery across a change of
writer, a firmware update, or the authenticity of an input capture.

## What should roll back?

If a trial release deletes a record and we boot the previous release,
should the record come back? Restoring the old snapshot would bring it
back. `Rollback.rewindLosesDeletion` checks that counterexample.

Start with a fresh installation. Both releases understand the same
durable contract. An independent source identifies the latest complete
checkpoint. The executable can change how it groups observations and
replies. Each new connection needs its own claims and current grants.

`Rollback.afterSuccession` follows a record through any finite sequence
of compatible readers. If the current grant allows a read, the reader sees
the latest retained value and its original cause. A deletion stays in
effect until another write. A denied reader sees neither. `noRevival`
uses the closed request model. Even a record that still says *running*
cannot reopen a delegation that ended with the old connection.

`make rollback` compares 96 decisions against the Rust store. The tests
also replay framed history bytes, cut them at every byte boundary in a
small example, and reuse a request ID. The offline rehearsal assumes a
trusted ordered trace, a quiescent store, a full history from its first
change and a separately trusted latest pin. It preserves the captured
checkpoints. It cannot reconstruct events missed between captures.
It provides no legacy conversion, disk commit protocol, protection of
the pin, or proof about firmware, real power loss or concurrent writes.

## Lifecycle

[Continuity.Lifecycle](Continuity.lean) models installed-node handoffs.
A successful observation binds the current evidence to a retained row
and a matching durable checkpoint. A deadline closes that attempt.
Given a timely matching sample after any finite number of missed
reads and a compatible writer, the row remains recoverable after a cut.
This assumes authentic observations and durable disk and TPM operations.
The model also requires the API's startup observation before commitment.

[Continuity.Installation](Continuity.lean) models the durable TPM
checkpoint as an append-only sequence. `commitExtends` requires approval,
a synced disk and the observed predecessor. `priorRejected` excludes
every earlier checkpoint after that extend. `exact` and `bound` require
a present matching receipt, the same predecessor and slot, and an empty
history. `consumed` excludes reuse after the first boot extend and any
number of later events. `progress` gives the successful path when the
approved write and TPM operations complete. This assumes authenticated
inputs, durable writes, binding commitments and an extend-only TPM.
It does not prove the drivers or cryptography.

`make continuity` compares the [Rust admission predicate](../src/state/config/src/bin/config/history.rs)
with [18 Lean cases](ContinuityCases.lean) covering an empty or populated
history, a missing or present receipt, and a missing, equal or different
TPM value. [The QEMU reinstall](../docs/02-building.md#can-a-replacement-disk-boot-with-the-same-tpm)
also tries the pre-installation disk against the advanced TPM.

[Continuity.Window](Continuity.lean) counts each address once per visible
snapshot. Adding the new references before subtracting the oldest ones
preserves exactly the reachable addresses, including an object shared
only by the two ends. This concerns live publication. The disk segments
have a separate lifetime.

In [Continuity.Refresh](Continuity.lean), `firstDisclosure` explains when
a watch can reuse its first projection. The same row must have been
visible in full, with no target consulted, and the masking and link rules
must still match. A writer's departure always triggers a fresh authority
and secrecy check. A change to a linked target can alter the answer even
when the source bytes stay the same.

Run `make continuity` to check these proofs and the existing recovery
and checkpoint comparisons. The portable observer and admission rules
are exercised by `make compare` in Ouro. The [release checks](../docs/02-building.md#can-an-installed-node-upgrade)
exercise their integration in QEMU.
