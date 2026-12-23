# The Foundation and the Ring in Lean

What happens when two approved rules each try to spend the last liter of
water? What if a new definition changes the meaning of something a person
already approved? The [research guide](Review.md) traces each question to
the relevant proofs, assumptions and counterexamples.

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

[The greenhouse](../../ouro/docs/13-admission.md) introduces the question. [The model](../../ouro/proofs/Engine/Admission.lean) proves that a failed review installs no part of a proposal and that later reports cannot reopen delegation after a terminal answer. It assumes that the host identifies the correct owner, revisions, clock and permissions. The proof models one atomic publication.

Run `make fields` here and `make check` in the adjacent `ouro` directory. [The Linux store](../src/state/store/src/review/tests.rs), [the Engine](../../ouro/examples/compare/intake.rs) and [Lean](../../ouro/proofs/Cases/Intake.lean) cross 32 reviews with 64 request histories. The 2,048 rows report how many settings were installed, which answer was available and whether anyone could still act for the requester. Linux exercises the two independent sets separately and combines the observed outcomes. This comparison does not exercise concurrent schedules. `make requests` also checks both endpoint permissions and the effective requester across the two catalogs.

## Is the answer still about this request?

[The connection model](../../ouro/proofs/Client/Connection.lean) separates the route, peer, session, Engine and admission. [The greenhouse](../../ouro/docs/19-connection.md) demonstrates why keeping the job number alone cannot work.

`make fields` compares [512 combinations](../../ouro/proofs/Cases/Connection.lean) with [the Linux client](../src/state/store/src/client/connection/tests.rs) and [a serving store](../src/state/store/src/server/disclosure/tests.rs). The test supplies synthetic session evidence and an actual completed request. It checks recognition of the peer, continuity of the reservation and current disclosure separately. The fixture assumes verified credentials and distinct identities. It does not run a network handshake or attest a machine.

## Did the request arrive?

A connection can fail before a change takes effect or while its answer travels back. [The submission model](../../ouro/proofs/Client/Submission.lean) proves why a caller cannot distinguish those histories from silence. It separates accepting an assignment from finishing it.

Run `make fields` to compare the [Linux decoder](../src/state/store/src/client/submission/tests.rs) with [512 cases](../../ouro/proofs/Cases/Submission.lean). Run `make unit-test` for [a real socket that loses the answer after a write](../src/state/store/src/tests.rs), [two inspections answered in reverse order](../src/state/config/src/tests.rs) and [a reader whose access covers only the result](../src/state/store/src/server/disclosure/tests.rs). The proof assumes the host keeps a request's identity stable. It cannot recover an ID lost with the reply.

## Can an old checkpoint undo a removal?

Read [the greenhouse restart](../../ouro/docs/12-recovery.md), then [the model](../../ouro/proofs/Engine/Recovery.lean). A live report and a deliberate removal both take priority over saved data. Only a fresh report can add a measurement. The proof assumes accurate evidence, a selected checkpoint and exclusive access during recovery.

Run `make fields` here and `make check` in the adjacent `ouro` directory. [The store](../src/state/store/src/recovery/tests.rs), [the Engine](../../ouro/examples/compare/recovery.rs) and [Lean](../../ouro/proofs/Cases/Recovery.lean) compare two addresses across 1,024 cases. The tests vary the writer, persistence choice, contract, input validity, duplicates, prior writes and removals, delivery order, row order and replay. Separate [history tests](../src/state/config/src/bin/config/history.rs) cover reconnect and shutdown. The model does not verify disk writes or the origin of the selected history root.

## What did the watcher actually receive?

Two visits can miss a tray that moved away and came back. An ordered watch follows the intervening reports while the connection holds. [The receiver proof](../../ouro/proofs/Client/Watch.lean) covers collection scope, partial openings, timeouts and ordered delivery. The condition proof starts at the end of the record list and shows why a reader needs to know the number of initial reports before it can claim to have received them all.

Run `make fields` to compare [the Linux decoder](../src/state/store/src/client/watch/tests.rs) with [4,096 message sequences](../../ouro/proofs/Cases/Watch.lean) and [1,024 condition sequences](../../ouro/proofs/Cases/Conditions.lean). [The greenhouse guide](../../ouro/docs/17-watches.md) explains the limits. The sender remains responsible for deciding which rows and conditions this reader may see.

## Can the queue disclose a private edit?

A reader may discover a type, inspect a report, track its revision or see a link. [Who can tell that a note changed?](../../ouro/docs/11-disclosure.md) explains why those decisions are distinct. [Projection](../../ouro/proofs/Ring/Projection.lean) proves that inserting unchanged views leaves the notice stream unchanged. It also proves that a missing, replaced or inactive piece of evidence cannot justify a new view in the model.

Run `make fields` here and `make check` in the adjacent `ouro` directory. [The Linux subscription](../src/state/store/src/server/disclosure/watch/comparison.rs), [the portable experiment](../../ouro/examples/compare/projection.rs) and [Lean](../../ouro/proofs/Cases/Projection.lean) independently compare 1,024 pairs of readings. The table records both filtered values, source visibility, revisions and the type of notice. It varies the effective grants between observations. A real subscription keeps its request and rechecks local evidence.

[The store tests](../src/state/store/src/server/disclosure/tests.rs) exercise delayed delivery, condition clearance, queue pressure, a lost claim, a replacement grant and a writer restart. Queue capacity, the contents of a deletion receipt, time and transport are outside the formal comparison.

## Can an old correction change the next record?

[Which tray did you mean?](../../ouro/docs/10-mutation.md) introduces the problem. [The proof](../../ouro/proofs/Engine/Mutation.lean) follows one address across withdrawals, cleanup and reuse. It assumes an authenticated actor, an ordered sequence of changes and a revision counter that survives removal within that sequence. Recovery starts a new sequence.

Run `make fields` here and `make check` in the adjacent `ouro` directory. Compare [the Linux store](../src/state/store/src/lifecycle/tests.rs), [the portable table](../../ouro/examples/compare/mutation.rs) and [Lean](../../ouro/proofs/Cases/Mutation.lean). Each produces 512 rows. Compare the decisions as well as the last version, phase and obligation count. The [socket tests](../src/state/store/src/tests.rs) separately check a foreign participant and a stale completion. The [checkpoint rehearsal](../src/state/store/src/split/checkpoint.rs) remembers deletions witnessed after recovery so it can check a subsequent creation against the right revision.

## Can a second instrument speak for the first?

Start with [the greenhouse handoff](../../ouro/docs/09-authority.md). [The shared model](../../ouro/proofs/Ring/Authority.lean) connects recognition of a credential to the [ownership proof](../../ouro/proofs/Engine/Ownership.lean). A separate result checks every participant in a delegated read.

Run `make fields` here and `make check` in the adjacent `ouro` directory. The [Linux comparison](../src/state/store/src/server/authority/comparison.rs) and [portable comparison](../../ouro/examples/compare/authority.rs) each generate 1,024 rows independently of [Lean](../../ouro/proofs/Cases/Authority.lean). The Linux case checks a listener, a user assignment, the store’s claimant and a read against the installed class. The portable case uses credentials from two Engines and the Ring’s scoped permissions. A refusal to claim leaves the separate read question unchanged.

[Session tests](../src/state/store/src/writer/tests.rs) cover a disconnect during admission and writer numbers reused across stores. [Request tests](../src/state/store/src/request/tests.rs) cover reuse of a result address after a writer returns. The model assumes authentic peer evidence, complete grants and ordered transitions. The Linux comparison uses in-process calls and does not test an actual socket exchange.

## Which description may a writer use?

[The first reading](../../ouro/docs/08-bootstrap.md) starts with a second meter in a greenhouse. Run `make fields` from the Linux root. The [Linux experiment](../src/state/store/src/admission/comparison.rs) gives the store release declarations and a writer’s schema, then inspects the published schema and actual owner. The [portable experiment](../../ouro/examples/compare/schema.rs) runs through the Engine. Run `make check` in the adjacent `ouro` directory to reproduce that half. Both compare their answers with [one Lean case generator](../../ouro/proofs/Cases/Schema.lean).

[The model](../../ouro/proofs/Foundation/Schema.lean) checks the starting vocabulary, a counter’s meaning and competition for a single writer slot. The results separate three questions. Could the language start? Did the schema resolve? Did the spare acquire the claim? The 512 rows vary nine inputs. Neither the model nor the in-process tests boot a machine, authenticate a process or simulate a restart. The [Linux admission model](Admission.lean) also studies the availability of contributed terms and the stability of a release definition.

## Run the proofs

Run `make proofs` at the repository root with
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
This study modeled the [shared address grammar](../../ouro/src/foundation/record/names.rs) and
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

In `Continuity.lean`, a saved number carries the declaration that gave it
meaning. With no live row, restoration requires the same full address,
the same declaration, persistence, and a valid body. Replaying a list
of offers preserves a live value and traces each newly visible value
to evidence. Compaction must retain the declaration for each kept row.

Run `make continuity` for the store comparison. `ObservationCases.lean`
supplies a separate table for consumers. The models start with parsed
identities, checked grants, and trusted evidence. They do not establish
physical effects, delivery guarantees, byte limits, or the original
meaning of legacy records saved without a declaration.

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
