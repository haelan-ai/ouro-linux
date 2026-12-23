# How to review the Foundation

[Rates](Rates.lean) asks when a pair of observations justifies reporting a rate. It proves that a missing endpoint, a decreasing count or a gap at least as long as the bound cannot produce a rate. Two equal counts in a valid interval give zero. Run `make rates` to compare [288 cases](RateCases.lean) against Rust. The model assumes a shared identity and trustworthy timestamps. The source of the samples, the Linux adapter and a reset hidden between samples remain outside the proof.

A person can ask how much water a flower has, which response would help,
which outcome matters, and who may act. Each question needs different
evidence. A gauge supplies a reading. It cannot sign a grant.

This guide follows those distinctions from a vase of sunflowers to an
operating system. The examples use invented quantities. They make no
claims about living plants or emergency response.

## One liter, two vases

One vase already holds 400 mL above its minimum. The other is at its
minimum. Each loses 100 mL per interval. We can add one liter now.

| Water added | First vase lasts | Second vase lasts | Both last |
| --- | ---: | ---: | ---: |
| 500 mL each | 9 intervals | 5 intervals | 5 intervals |
| 300 mL and 700 mL | 7 intervals | 7 intervals | 7 intervals |

[Gardens.lean](Gardens.lean) checks the arithmetic and proves that no
allocation within this allowance keeps both above or at the minimum for
eight intervals. The assumptions matter. Loss is constant, each vessel
has a capacity, and there is only one chance to refill. In the orchid
example, a vessel that loses water more slowly can still need an earlier
visit because it holds less.

- [Reserve.lean](Reserve.lean) proves when a deadline is feasible for
  any finite list of vessels. `deadline_iff` accounts for individual
  limits and the total required.
- [Allocation.lean](Allocation.lean) asks what can be guaranteed when
  needs are uncertain. In `indistinguishable`, the same evidence requires
  the same choice. If two possible situations admit no common solution,
  more evidence or a different objective is needed. `informative_miss`
  shows when a failed attempt narrows the range of possible needs.
- [Response.lean](Response.lean) gives an exact one-step bound under its
  dose and loss assumptions. A full dose must be available when needed.

## Changing a response within a grant

What happens if two approved rules each try to spend the last unit?

In [Foundation.lean](Foundation.lean), `stale_balance` shows how two
independent readers can spend it twice. `conservation` follows one
ordered intake. `first_waiter` also proves progress through the
affordable prefix. Refusing every request would satisfy the spending
limit alone.

[Revision.lean](Revision.lean) keeps the grant fixed while proposals,
approvals, requests and revocation pass through the intake. For every
admitted request, `authority_boundary` identifies the proposal, the
grant owner's approval and the later request within the grant. Whether
the new strategy works better is a separate empirical question.

[Meaning.lean](Meaning.lean) checks a rule against the exact grant,
subject, writer and current observations. A vase in motion calls for
a warning. Permission to refill alone cannot authorize that warning.
Reporting recovery requires a separate observation after completion
and inside the declared window. That observation alone cannot establish
what caused the recovery.

The same evaluator runs [17 sunflower cases](Sunflowers.lean),
[two changes to a proposed rule](Proposal.lean) and
[10 network link cases](Carrier.lean). Each named case is checked by
kernel reduction. The host supplies the clock, identities, approved rule
and a receipt for this particular request.

## Adding definitions without changing earlier decisions

[Definitions.lean](Definitions.lean) starts with an empty catalog. A
publisher offers a definition with a versioned key, title and references.
The intake consults an existing publication grant. Every reference must
already resolve, and a key can be published only once.

In `Garden.extensionWorks`, Ben can publish a definition for nectar
per flower that uses a definition for volume. Cy can read both. Ben can
read the nectar definition but cannot see the volume title through it.
Ada can publish the volume definition and has no read privilege in this
example. Publishing, naming and reading are separate decisions.

| Question | Result |
| --- | --- |
| Can a submission authorize itself? | `noSelfApproval` refuses it without the external grant. `origin` traces a new entry to an authorized input. |
| Can a later definition replace a known key? | `preserved` retains every old entry across any finite sequence of submissions. |
| Can references lead back to the same definition? | `earlier` gives strict descent in admission order. `noCycle` rules out a cycle from an empty start. |
| Can a reference expose an unreadable title? | `readRequired` needs a read grant for the entry and for every displayed reference. |
| Can an addition change an existing view? | `sameView` preserves the whole result for an existing key, including a refusal, at fixed read permissions. |

Try relaxing the condition on references. In `Garden.danglingReference`,
a reader looks at a definition that refers to a missing entry. When the
entry arrives, the reader sees something new in that old view. The
counterexample explains the premise of `sameView`.

The model assumes trusted grants, exact keys and one ordered catalog.
An approved reader can discover a newly published key. The theorem about
unchanged views concerns keys already present. Free text could contain
sensitive information. The model checks access to a title, leaving the
contents, authenticity and units of that title to the publisher.

### How can the first schema be admitted?

The [first definition record](../src/contract/foundation/README.md#who-describes-the-first-definition)
uses the vocabulary it describes. The release supplies an ordered set of
definitions before the first writer connects. [Admission.lean](Admission.lean)
uses the same `Definitions.run` for this initial set and later contributions.
An entry is available if it belongs to the bootstrap vocabulary or is live
and visible to the writer. The host supplies that decision as `Snapshot.live`.

| Question | What Lean establishes |
| --- | --- |
| Can a release define its own grant? | `source` traces each required key to a granted submission in one of the two stages. `noAuthority` rejects a schema without a writer grant. |
| Can one missing reference be overlooked? | `admitted` requires every reference. `atomic` rejects the batch on a failed requirement. |
| What if a dependency is private or withdrawn? | `ancestry` follows the whole chain. `blockedAncestor` proves refusal if any ancestor is unavailable. |
| Can the order of later publications break startup? | `bootstrap` preserves a batch already resolvable from the release for any sequence of later submissions, given unchanged roles and available bootstrap entries. Its new admission decision equals the current writer decision. |

Run `make fields`. [The Lean cases](AdmissionCases.lean) take typed requirements.
[The Rust test](../src/state/config/src/foundation.rs) sends raw schema
text to real store claims. Two starting catalogs, eight sets of active
contributions, two writer decisions and nine schema variants yield 288
decisions. The comparison checks every row. [Store tests](../src/state/store/src/admission/tests.rs)
also exercise withdrawal, version reuse, writer conflicts and hidden parents.

Lean assumes trusted classifications, exact keys, writer and availability
decisions, and a single ordered snapshot. It proves properties of those
decisions. The parser, credential checks, locking, persistence across boots
and the equivalence of all Rust executions to this model remain outside
the proof. The atomicity statement concerns a schema claim. A publisher
writes the individual definition records separately.

### Can a reader skip a hidden step?

A florist uses a stem label from a garden. The garden defines the label
as an identifier. An identifier is a fact. Now let someone read the
florist's entry and the two general definitions, but withhold the
garden's entry. Starting at the florist, the explanation ends there.
Knowing what an identifier means does not entitle a reader to learn
which private labels use it.

[Fields.lean](Fields.lean) checks a path through definitions with one
parent. A missing entry, branch or refusal ends the path.

* `everyStepAuthorized` requires a read grant at every visible step.
* `sameExplanation` preserves an old path as an ordered catalog grows.
* `restrictedAfterExtension` shows that withdrawing read rights during
  that growth can only shorten the path from the end.
* `hiddenChanges` gives equal paths for equal readable lookups and the
  same traversal bound, even if hidden entries differ.

Run `make fields` to compare [Lean](FieldCases.lean) and
[Rust](../src/contract/foundation/field.rs) for all 16 read combinations
in this example. Rust also tries all 81 ways to retain or reduce those
grants. A second table covers 12 combinations of nature, comparison
and masking. This checks paths and field decisions. It leaves free
text, timing, transport and the distribution of grants outside the model.

## What can a view reveal?

[Views.lean](Views.lean) gives the exact condition for grouping targets
without losing a policy distinction. If any future policy can distinguish
two targets, the representation must let us recover which one was chosen.

[Confidentiality.lean](Confidentiality.lean) addresses a second question.
If two worlds agree on what a reader can see, do they give that reader
the same answers? This property is called *noninterference*. See
`all_answers`, `adaptive`, `delegated` and `stream`. The modeled
queries use the already filtered catalog. Examples show how counts,
references or gaps in sequence numbers can disclose hidden facts.
When a shared balance changes privately, publishing even the outcome of
a request can reveal information. A policy must decide whether to
release that outcome.

These results cover the observations modeled in the file. Timing,
resource use, network traffic, past disclosures and data hidden inside
visible text need their own analysis.

## Can the intake itself change?

[Succession.lean](Succession.lean) models the incumbent admitting a
successor. The previous reader checks the proposal. The candidate cannot
authorize its own adoption. [Composition.lean](Composition.lean) follows
the six rules through changes of reader and nested grants along one
ordered history. Start at `through_time_and_across_scale`.

The guarantees in this model overlap. For example,
[`SelfMaking.every_record_leads_back`](SelfMaking.lean) follows the
cause of every record to a signature for any history reachable through
the intake, even as the replaceable check changes. The intake itself
does part of the work of traceability.

What happens when that machinery works exactly as intended and the
wrong caller gets the last turn? [Purpose.lean](Purpose.lean) compares
two orders of the same requests. Start at `lawful_failure` and follow
`no_later_retry` to see what waiting can accomplish on a spent grant.

[Replacement.lean](Replacement.lean) allows the internal representation
of that history to change. `interchangeable` compares readers satisfying
the stated obligations. `later_disagreement` shows why comparing just
the next answers is insufficient. Two readers may agree today and retain
different evidence for tomorrow. The model trusts the initial reader,
the binding of a release to a reader and ordered state transfer.

## Checking the implementation

From the repository root, run the proof suite, then the host comparisons.

```sh
make proofs
make fields rates pilot requests references telemetry addresses continuity explicit split rollback
```

The combined entry point is `make foundation`. Both `make check` and the check workflow call it. Install the pinned Lean toolchain with elan on the host.

The first command builds every top-level Lean module, with warnings
treated as errors. `leanchecker` replays each module against its imports
using the same pinned Lean kernel. [The audit](check/Audit.lean) walks
the compiled declarations, rejects local postulates and permits only
`propext`, `Classical.choice` and `Quot.sound` as transitive axioms.
The report lists the dependencies of each theorem, including generated
helpers. Its line count is not a count of research findings.

The second command runs independent Lean and Rust computations and
compares their output tables. Each comparison creates a fresh directory
under `target/`. In [Pilot.lean](Pilot.lean), `samePermission` compares
the historical and explicit spellings under the same declarations and
grants. The two lookups must each identify a unique target. The Rust
table uses the explicit address. Earlier spellings in these studies are
historical inputs, with no promise that a current node accepts them.

The command covers the comparisons listed in the [proof index](README.md).
Other models are independent studies. To print the numeric inputs and
expected results of the allowance experiments, run
`lake env lean --run Vectors.lean` from this directory after the build.

Kernel replay checks theorems about the definitions in these files. A
matching table establishes agreement on its rows. A claim about a
running release also requires evidence that its code implements the
model, that inputs meet the assumptions and that the measured release
is the one under review.
