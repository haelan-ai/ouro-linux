# Follow a drop of water

The meter in the sunflower room reports 100 drops. Two seconds later it reports 124. The soil moisture reading is still 18 percent.

You can subtract any two numbers. Why does it make sense to count drops per second here? How do we know the meter is reporting a running total? Who gets to see the answer?

Run `make greenhouse` and open [the water example](../examples/greenhouse/water.rs). The grower defines a unit, the steward admits a record type, the sensor reports what it observed and the gardener reads it.

## Give a unit a meaning

The grower supplies one term.

```rust
let terms = library! { "garden" {
    drops(1): Category::Unit, "Drops of water delivered.", [standard::count()];
}};
```

Read the row from left to right. Its name is `drops`. This is the first edition. It's a unit. A person can read the sentence. A program can follow the last reference to learn what the unit counts.

The [macro](../src/foundation/definitions/library.rs) expands to ordinary Rust. You can write this directly.

```rust
let terms = vec![
    Definition::new(
        Key::new("garden", "drops", 1),
        Category::Unit,
        "Drops of water delivered.",
    ).using(standard::count()),
];
```

Both produce the same proposal. [A test](../tests/library.rs) compares the definitions and their records. It also tries to publish the proposal without permission and checks that the Ring refuses.

The [standard library](../src/foundation/standard.rs) uses the same macro. Open [measurements.rs](../src/foundation/standard/measurements.rs) and follow the reference from `count` to `measurement`. That is as far as the grower needs to go. The interpreter already knows how to validate a unit, a quantity and a measurement.

## Publish the proposal

```rust
let drops = terms[0].key.clone();
engine.apply(&[&author], Change::Publish(terms))?;
```

The steward has given the grower permission to publish this exact edition. Each participant on a delegated call needs that grant. The grower must also be able to read the existing definitions and relationships that explain the proposed unit.

The [Ring](../src/ring/mod.rs) checks those permissions. The [Foundation](../src/foundation/mod.rs) checks the proposed definitions in order. A batch can use a term it declared earlier in that batch. If even the last row fails, the catalog and its visible records stay as they were. The private journal retains the decision.

A reader with the necessary permissions can follow the records.

```text
garden.Definition.v1.definition/drops.v1           unit
  └── foundation.Definition.v1.definition/count.v1       quantity
        └── foundation.Definition.v1.definition/measurement.v1
```

The two version numbers serve different purposes. The first identifies the format of a definition record. The second pins the meaning of the term. Publishing `drops.v2` would leave every reference to `drops.v1` intact.

The first successful publication under a namespace also installs its definition schema. The release reserves its own publishing namespaces at startup. Other publishers can extend the vocabulary under their own grants. Publication gives them no special access to readings or equipment.

## Say what the sensor reports

The steward submits a schema that uses the grower's term.

```rust
let water = Schema::new(
    "garden.Water.v1.telemetry",
    "Water observed in the sunflower room.",
)
.exclusive()
.measurement("percent", standard::measurement(), standard::percent())
.counter_with("delivered", drops.clone(), Counter {
    optional: true,
    rate: Some("flow".into()),
    ..Counter::bounded(u32::MAX.into())
});

engine.apply(&[steward], Change::Define(water))?;
```

The call to `exclusive()` means that only one sensor can report for this collection at a time. The steward grants eligibility to the sensor. The sensor acquires a [writer claim](03-ownership.md).

The example meter has a 32-bit register. It can report between zero and 4,294,967,295 drops. If the meter misses a reading, the sensor can report the moisture alone. That’s what `optional` means here. The name `flow` belongs to a calculation. If the sensor tried to include a field called `flow`, admission would refuse the report.

Both fields hold unsigned whole numbers. Their meanings differ in an important way.

| Field | What a report means | What follows |
| --- | --- | --- |
| `percent` | The proportion observed now | A reading of 18 tells us the moisture at that observation. |
| `delivered` | The total number of drops counted so far | Consecutive readings can tell us the average delivery rate. |

Look for the source of a calculation under `counters`. In this schema, the entry for `delivered` carries the range, whether the reading may be absent, whether it needs extra permission and the name `flow`.

The schema is itself a record at `foundation.Schema.v1.definition/garden.Water.v1.telemetry`. It carries the description, field shapes, minimum behavior, whether the Engine manages the record, whether a claim is required, and labeled references. Follow `delivered.unit` to find the grower's definition. Follow `delivered.counter` to see why subtracting successive counts makes sense. A gauge could also use drops as its unit, for example to report how many remain in a chamber.

[Schema](../src/foundation/schema.rs) lets the author vary several decisions independently.

| Declaration | What admission checks | Default comparison |
| --- | --- | --- |
| `field` | Required shape | None |
| `fact` | Shape and a nature rooted in `fact.v2`, such as an identifier or status | A difference signals change |
| [`statement`](26-evidence.md) | A scalar, its declared form and the behavior needed to report an observation | A difference signals change |
| `measurement` | A whole number, a nature rooted in `measurement.v1` and a unit of a declared quantity | Keep the sample |
| `counter` | A cumulative measurement whose unit belongs to the standard count quantity | Keep the sample |
| `counter_with` | The same count, plus bounds, whether the report may omit it, and a unique name for any rate | Keep the sample |

Use `comparing` to select a different comparison for a named fact, statement or measurement. A caller can ask `Comparison::signals` whether a difference matters. The journal keeps admitted reports under either policy. A unit explains a value. It doesn't establish that the sensor is calibrated or that a value falls within a physical range.

## Read two reports

The sensor also needs permission to write one address, `garden.Water.v1.telemetry/sunflowers`. The gardener has permission to see and inspect the report, the schema and the definitions behind the selected field, and to follow their links. The visitor, grower and sensor each lack some of those permissions.

```rust
let reader = engine.ring(&chain);
window.push(reader.sample(&source, "delivered", time));
```

[Sampling](../src/ring/disclosure.rs) checks the current grants at every step. A missing report, a hidden prerequisite or a field that isn't a counter yields `None`. The caller keeps that gap in the window.

```rust
let rate = reader.rate(&source, "flow", &window, Duration::from_secs(5));
```

The reader asks for `flow` by name. The Engine finds the source in the schema and checks access to it again. The last sample must still be the current observation from this Engine and this field. The [sample](../src/foundation/rate.rs) carries the evidence of continuity. The [calculation](../src/foundation/counter.rs) yields 12 drops per second. It requires two or more consecutive reports for the same field, unit, address, engine and writer chain. Each interval must be positive and shorter than the gap limit. A decreasing count, skipped report, missing sample or result too large to represent breaks the window. The average uses the first and last counts and rounds to the nearest whole event per second, with ties rounded up. [Try changing one report](07-counters.md) to see when the answer disappears.

Suppose the next reading is 124 again. A fresh report supports a rate of zero. Reading the same stored report again tells us nothing about delivery since the meter last spoke. Ouro checks the order of accepted writes to tell the two apart. Unrelated activity in the journal doesn't break continuity.

The host supplies observation times. The Engine cannot tell whether a sensor repeated old information in a new report, or reset and recovered between reports. A reader can keep a disclosed sample. Withdrawing access blocks future samples. The computed rate stays with the reader. Publishing it would require another admitted change.

## Explore the rest of the library

A [facet](../src/foundation/standard/facets.rs) names an aspect of a subject. The standard vocabulary binds ten facets to four minimum behaviors.

| Behavior | Standard facets |
| --- | --- |
| Configuration | `configuration` |
| Observation | `effective`, `state`, `telemetry`, `condition`, `result`, `definition` |
| Request | `check`, `action` |
| Secret | `secret` |

`Schema::new` selects a standard facet from the address. A contributed facet needs an explicit `Schema::facet` binding. Admission verifies the name, edition and behavior. A permission always identifies a separate right. Declaring a request gives nobody permission to execute it.

The Engine checks these contracts at admission. A controller would handle a request and report the outcome. Secret delivery requires a separate mechanism. Ordinary writes to secret schemas are disabled. Keep sensitive values out of proposals, since even refused proposals enter the steward's journal.

The [four questions and views](../src/foundation/standard/questions.rs) describe how to interpret information. Admission, delegation, audit and evidence are discoverable definitions. They supply no additional queries or privileges. The [six rule records](../src/foundation/standard/rules.rs) explain the laws the interpreter enforces. Publishing a description of a rule cannot install executable behavior.

Next, [follow a change of writer](03-ownership.md). The [proof guide](05-proofs.md) explains what Lean proves about publication, authority and sampling.
