# What does a dry tray tell us?

Imagine a grower about to take apart a pipe. The soil feels dry. A sensor
reads 18%. The grower suspects that the pipe is blocked.

What would you check before getting a wrench?

A hot afternoon could leave the tray just as dry with water flowing.
A faulty meter could report 18% even in wet soil. Knowing exactly who
published the number helps us check the report. We still need a way to
tell the explanations apart.

Run `make greenhouse`. Open [the investigation](../examples/greenhouse/evidence.rs)
beside [the meter](../examples/greenhouse/water.rs). The gardener can read
the meter and write a note. Only the sensor can supply its own reading.

## Separate the statements

| Form | Example | What a reader learns |
| --- | --- | --- |
| Observation | The sensor reported 18% moisture. | What a source reported observing. |
| Assertion | The tray is dry. | What the gardener says is so. The cutoff for dry might depend on the plant. |
| Hypothesis | The supply pipe is completely blocked. | One possible explanation. Flow at the outlet could challenge it. |

**Evidence is a relationship.** A reader cites an observation in support
of a particular claim or as a reason to question it. That same reading
can be relevant to several questions. Its significance can differ for
each one.

```text
sensor reading              gardener's note
      18% ── supports ────► The tray is dry.
                             The pipe may be blocked. ◄── What is the flow?
```

The first arrow records how this reader interprets the reading. The
second line identifies a question for the outlet meter. The gardener
narrows the hypothesis to a complete blockage since the meter was reset.
The meter counted 124 drops at that outlet. That challenges the proposed
explanation. A blockage that began after the last drop is still possible.
Silence from the meter would leave today's flow unknown.

## Declare what the fields mean

The [standard library](../src/foundation/standard/statements.rs) gives
each form a versioned definition. A library can refine one, for example
to describe a diagnosis as a kind of hypothesis. The description of a
schema carries the reference to the chosen definition. A reader can
follow that reference to find the meaning of a field named `explanation`.

```rust
let schema = Schema::new("garden.Diagnosis.v1.state", "A gardener's assessment of a tray.")
    .statement("condition", Shape::Text, Form::Assertion)
    .statement("explanation", Shape::Text, Form::Hypothesis)
    .field("instruments", Shape::References);
```

The record has one facet, `state`, and two different kinds of statement.
The facet governs the minimum behavior of the record. The forms describe
what the author means by the two values. A label such as `observation`
on a plain field supplies neither meaning nor permission.

[Schema admission](../src/foundation/contract.rs) checks the exact root
of a statement. The [schema](../src/foundation/schema.rs) accepts text,
flags and counts. Text must contain more than whitespace. An explicit
observation needs a report. A measurement on a report also supplies an
observation, so the sensor can keep its unit, comparison policy and counter
rules. A desired setting of 18% uses the same unit without implying that
anyone measured 18%.

## Follow one citation

The gardener writes a note whose `instruments` field references the
sensor record. That reference lets a reader find the instrument. It
doesn't identify the revision the gardener read, or even establish that
the gardener opened the reading. The following reader makes a fresh
comparison.

```rust
let dry = ring.statement(&note, "condition").unwrap();
let blockage = ring.statement(&note, "explanation").unwrap();
let moisture = ring.statement(meter, "percent").unwrap();
let support = ring.evidence(&dry, &moisture, Bearing::Supports).unwrap();
let citations = [support];
assert_eq!(ring.assess(&dry, &citations), Assessment::Supported);
assert_eq!(ring.assess(&blockage, &citations), Assessment::Unresolved);

let drops = ring.statement(meter, "delivered").unwrap();
let challenge = ring.evidence(&blockage, &drops, Bearing::Challenges).unwrap();
assert_eq!(ring.assess(&blockage, &[challenge]), Assessment::Challenged);
```

1. [Read a statement](../src/ring/disclosure.rs). The reader needs to
   see, inspect and track the record, inspect its schema and follow the
   relevant definitions. Sensitive fields need their own disclosure grant.
   Expired and recovered readings cannot supply a live statement.
2. [Cite a reading](../src/ring/evidence.rs). The Ring checks both fields
   and a visible reference from the claim's record to the observation's
   record. Shared membership of a room supplies no such reference.
   The reader chooses `Supports` or `Challenges`. The Ring cannot judge
   whether a particular experiment is persuasive.
3. [Assess the citations](../src/foundation/evidence.rs). The Ring checks
   each citation again against the current Engine, addresses, revisions,
   fields and grants. An identical report at a new revision requires a
   fresh citation. A citation for the condition leaves the explanation
   open even though they share an address and a revision.

| Usable citations supplied for that exact claim | Assessment |
| --- | --- |
| None | `Unresolved` |
| Only support | `Supported` |
| Only objections | `Challenged` |
| Both | `Conflicting` |

These are answers about the supplied evidence. A reader can omit evidence,
make a poor judgment or disagree with another reader. A repeated citation
carries no extra weight. Conflicting judgments can even concern the same
reading. There is no vote and no automatic promotion to truth.

A citation is a value a reader holds in memory. Assessing it makes no
write. A program that wants to publish a finding must submit a record
through the ordinary admission path. Revocation changes what the Ring can
confirm now. It cannot make someone forget an earlier disclosure.

## Return to the four questions

* **What is?** The meter reported 18%. We can trace the accepted write.
* **What could be?** A blockage and evaporation both deserve consideration.
* **What ought to be?** A grower chooses the conditions the plants need.
  A recorded goal can be mistaken, incomplete or misunderstood. People
  remain responsible for evaluating it.
* **What may be done?** A flow check and opening the valve each need the
  relevant authority. Support for a hypothesis grants neither.

[Navigation](25-navigation.md) can identify the decision that produced a
record. Explaining a physical event requires a separate investigation.

## What the proofs establish

The [Lean model](../proofs/Foundation/Evidence.lean) takes a reader's
disclosures, current revisions, expiry ticks and visible references as
inputs. It assumes an exact revision identifies the same contents and
declaration within an Engine.

* `issued` and `needsObservation` identify what a usable citation requires.
* `sameEvidence` permits reordering, repetition and changes to unusable
  citations while the set of usable citations stays the same.
* `timeCannotSupplyEvidence` holds the reports, grants and references
  fixed. Advancing the clock can expire evidence on either side. If an
  objection expires, a conflict can become support alone without any new
  observation. Checking what disappeared matters.
* `noDiagnosisFromDryness` constructs two possible gardens that agree on
  dryness and disagree about the pipe. Any rule that answers yes or no
  from dryness alone gets at least one garden wrong.

Run `make check` to compare [Rust](../examples/compare/evidence.rs) and
[Lean](../proofs/Cases/Evidence.lean) on 324 cases. [Additional tests](../tests/evidence.rs)
cover independent Engines, two claims in one record, contributed definitions
and membership. The model assumes correct disclosure. It cannot certify
a sensor, a human judgment or the cause of an incident.

## The six rules

1. **Strengthens self-description.** The schema declares each statement's form.
2. **Keeps authority.** A citation gives its holder no grant.
3. **Keeps one intake.** Ordinary admission governs reports and notes.
4. **Keeps records.** The statements and references live in records. The assessment is a derived view.
5. **Keeps measurement.** Program identity answers a different question from the accuracy of its report.
6. **Strengthens traceability.** Each citation identifies two precise fields and revisions. The reader can distinguish the accepted write from a proposed explanation.
