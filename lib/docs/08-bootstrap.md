# Before the first reading

A grower buys a second water meter. The person who installed it says the display shows 100. The gardener needs to decide whether the sunflowers have had enough water.

One hundred **what**? Drops delivered so far? Percent moisture? The serial number of the meter?

The grower can settle that question before connecting the meter. Its description says the number counts drops. The gardener can now ask a different question. **Which meter is allowed to report for this room?** If we replace the meter, the meaning of a drop stays the same. The writer changes.

A system starting for the first time faces both questions. It needs enough language to check the first description, even when nobody has published a reading yet. We call that starting process **bootstrap**.

## What has to be there first?

A **definition** gives a term a meaning. A **schema** uses those terms to describe a kind of record. A **grant** says who may do something. A **claim** establishes which eligible writer currently speaks for a collection. Each answers a question the others leave open.

```text
       What does the number mean?              Who can report it?
                    │                                    │
      drops → count → measurement              grant to claim the meter
                    │                                    │
          checked description                      writer available?
                    │                                    │
                    └───────────────┬────────────────────┘
                                    ▼
                         this writer may report
                        under this description
```

The meter's author supplies the meaning of a drop. The standard library already describes an event count as a kind of measurement. A count can increase by 24. A moisture percentage can also increase by 24. Only the count tells us how many events occurred.

There is a complication. The definitions are records too. How can we check their fields before we have a way to describe a field?

## Where the circle starts

The first program knows how to represent a record, check a few field shapes and read a small initial layout. We have to trust that starting machinery and the process that chooses it. Making the rules readable lets us inspect them. A description cannot verify the program that reads it.

1. The host supplies the release's declarations and an independent decision about who may publish each one. The [standard library](../src/foundation/standard.rs) must appear in full, in order, before any additions.
2. [Publication](../src/foundation/mod.rs) builds a private candidate. Each term can refer to earlier terms. The candidate must also admit the layout that describes schemas, including its own layout, and check each publisher's definition records.
3. If a step fails, the caller gets no partial vocabulary. If it succeeds, the caller gets a [Vocabulary](../src/foundation/vocabulary.rs). It can interpret the meter's description. It cannot speak for the meter.
4. A writer submits a schema. The [contract check](../src/foundation/contract.rs) follows the exact editions the writer can use. A known word with an unavailable prerequisite cannot justify a claim.
5. The system checks the writer's authority and current ownership before the writer can report. A spare can have a perfectly good description and still have to wait.

**The Foundation describes the Ring. The Ring governs the Foundation.** The initial interpreter enforces the checks. A proposed definition of a rule cannot approve its own publication or install new enforcement code.

## What a developer supplies

Here the greenhouse contributes one unit. The square brackets list the earlier definition that gives the unit its meaning.

```rust
use ouro::{Category, library, standard};

let garden = library! { "garden" {
    drops(1): Category::Unit, "Drops delivered.", [standard::count()];
}};
```

The result is a proposal. A program can also keep [constant declarations](../src/foundation/declaration.rs) alongside its field definitions. Both forms reach the same [catalog](../src/foundation/definitions/catalog.rs). A reader can follow the references through the published data.

```text
garden.Definition.v1.definition/drops.v1
   └── foundation.Definition.v1.definition/count.v1
          └── foundation.Definition.v1.definition/measurement.v1
```

A meter can declare that its observation belongs under `garden.Meter.v1.telemetry`. The suffix helps someone find the measurement. The release binds a particular definition of telemetry, and the operation supplies its behavior. The two must agree. An observation under `.state` can also be valid. An observation presented as an `.action` contradicts the declared request contract. Changing the label never gives someone permission to act.

## Follow the types

Start at [Record](../src/foundation/record.rs). A record pairs an address with its contents. A reading can carry named values. A schema proposal carries a `Contract`. A [stored version](../src/foundation/record/storage.rs) can keep its revision, phase and pending cleanup work around those contents. A storage partition must agree with the full namespace before the store can expose a logical record.

[Schema::contract](../src/foundation/schema.rs) extracts what a second implementation must understand about the fields, references and behavior. Each implementation still checks its own encoding and lifecycle constraints. [Resolved](../src/foundation/contract.rs) keeps the checked contract with the address that was checked. Only the resolver can construct that evidence. Current authority and ownership still have to be checked where changes take effect.

## See the distinction yourself

Run `make greenhouse` and watch the first meter lose its ability to write. Then run `make compare`. Open `target/proofs/schema.rust.tsv` next to `target/proofs/schema.lean.tsv`. Each numbered row changes a particular combination of inputs.

| Row | Change from the first case | Language starts | Description accepted | Spare wins |
| ---: | --- | --- | --- | --- |
| 0 | All prerequisites present, no owner | Yes | Yes | Yes |
| 1 | Someone edited a standard definition | No | No | No |
| 2 | Nobody granted publication of the unit | No | No | No |
| 8 | The counter cites percent | Yes | No | No |
| 16 | An observation is declared as an action | Yes | No | No |
| 128 | The original meter already holds the claim | Yes | Yes | No |
| 256 | The observation uses the state facet | Yes | Yes | Yes |

When startup fails, the remaining columns are false because the later steps cannot run. The [Rust experiment](../examples/compare/schema.rs) checks the vocabulary, launches the Engine for each accepted bootstrap and asks the spare to claim the meter when possible. The [Lean model](../proofs/Foundation/Schema.lean) describes the decisions under explicit assumptions. [The proof guide](05-proofs.md) explains the limits of the comparison.

Return to the grower's question. We can now tell what the reading means and who reported it. We still need evidence that the meter works and a judgment about how much water these sunflowers need.
