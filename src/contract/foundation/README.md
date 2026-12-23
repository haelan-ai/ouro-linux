# The Foundation and the Ring

Imagine that a vase of sunflowers was full when you left home. It is full when you come back. Did anything happen while you were away?

You can tell three very different stories about that day. The water stayed where it was. A machine filled the vase twelve times. Or the gauge went silent after breakfast and came back just before you looked.

The last reading is the same in every story. What would you trust the machine to do tomorrow?

[Start with a blank machine](../../../Start.md) · [A story about counting](Story.md) · [Trace a real counter](../../systems/network/README.md)

## Which file should I open?

Start with [the first reading](../../../../ouro/docs/08-bootstrap.md). The portable [standard library](../../../../ouro/src/foundation/standard.rs) describes a count, a measurement and the relationship between them. Linux supplies the packet unit, the instrument identity and the timestamps. [Measurement](measurement.rs) passes ordered readings to the [counter calculation](../../../../ouro/src/foundation/counter.rs).

The [protocol manifest](../Cargo.toml) imports Ouro as `systems`. [The catalog](mod.rs) keeps the constants programs use to declare fields and the [checked vocabulary](../../../../ouro/src/foundation/vocabulary.rs) the store uses to interpret them. The portable and distribution definitions use the same `library!` macro.

The boundary with the OS is in [config](../../state/config/src/foundation.rs). It adds units for packets, interrupts and restarts, publishes the records and supplies the vocabulary for the [schema compiler](../../state/config/src/schema.rs). The store checks each writer independently. Neither a field description nor a unit gives anyone a permission.

## Four questions

| Question | What would help us answer it? |
| --- | --- |
| What is? | Readings, their sources, the times they were taken and gaps in observation |
| What could be? | Explanations, alternative responses and experiments that could distinguish them |
| What ought to be? | A purpose, chosen by a person, and a decision about which tradeoffs matter |
| What may be done? | A grant, its limits and an intake that applies those limits to this request |

An observation doesn't become a judgment simply because it was measured. An intelligent proposal doesn't become authorized simply because it is convincing. A human desire doesn't become reality simply because it was expressed.

The Foundation gives those distinctions names. The Ring describes the rules that govern a change. The four questions help us decide which of those distinctions matter in a particular situation.

```
                       HUMANITY
                  Purpose · Judgment
                          │
                          ▼
                     INTELLIGENCE
               Reasoning · Adaptation
                          │
                          ▼
                  ┌───────────────┐
                  │   THE RING    │
                  │               │
                  │   Six rules   │
                  │               │
                  └───────┬───────┘
                          │
                          ▼
              ┌───────────────────────┐
              │    THE FOUNDATION     │
              │                       │
              │ Identity · Meaning    │
              │ Behavior · Authority  │
              │ Relationships · Proof │
              └───────────────────────┘
                          │
                          ▼
                       MACHINE
```

This is a picture of responsibilities. A person can still use the system when no model is running.

## One liter

Two rules can each make a perfectly reasonable choice. Both see one liter left. Each asks for a liter. If both act on that first reading, they spend the same liter twice.

Send both through one intake that accounts for each decision before making the next. The second request sees what the first one spent. Now change the rules. Perhaps each vase should get half a liter, or one should get nothing today. A new strategy can change how the machine exercises a grant while the grant stays exactly the same.

Does the new strategy work better? That takes an observation, an agreed measure of success and a comparison. See the [models and their limits](../../../proofs/Review.md). The water quantities in the models are invented.

## What a developer supplies

Consider one network link. A person asks for an MTU of 1500. The owner accepts the document. The kernel reports 1400. We want to show that disagreement and still know who could change the document, who reported the observation and who can read each.

```
network.Link.v1.configuration/eth0
─────── ──── ── ───────────── ────
   │      │   │       │         │
   │      │   │       │         └── ID
   │      │   │       └──────────── Facet
   │      │   └──────────────────── Version
   │      └──────────────────────── Kind
   └─────────────────────────────── Namespace
```

A namespace can have more than one segment. A child has its own identity. Naming the parent in a grant does not confer rights in the child. The bare subject `network.Link.v1` lets you browse its facets. A document sent for admission names its exact facet.

```yaml
api:
  namespace: network
  kind: Link
  version: v1
  facet: configuration
spec:
  name: eth0
  up: true
  mtu: 1500
```

The [network controller](../../systems/network/src/lib.rs) declares the addresses together.

```rust
config::foundation::kind! {
    "network.Link.v1" { configuration => pub LINK, state => pub LINK_STATE }
}
```

That expands to checked Rust string constants. The controller still describes its fields and supplies its implementation. The program declares its outputs, and the store checks the writer when it claims them. A new address cannot appoint its writer.

The [link declaration](../../systems/network/src/observed/link.rs) supplies the source and sharing decision once. It expands to these two field declarations.

```rust
Observed::counter("rx_packets", PACKETS, "packets received"),
Observed::rate(
    "rx_packets_per_second",
    "rx_packets",
    "packets received per second, rounded to the nearest whole number over the last sample interval",
),
```

The counter contributes a nonnegative integer bounded by `i64::MAX`, a measurement, its unit and a reference to the unit definition. The rate points back to the counter. The generator supplies the readings and verifies continuity before computing the rate. The [walkthrough](../../systems/network/README.md) follows both fields to the screen.

```
                   Component declaration
                           │
                        Schema
                           │
             ┌─────────────┴─────────────┐
             │                           │
          Behavior                    Meaning
             │                           │
          Authority                   Facet
          Mutability                  Relationships
          Admission                   Description
          Lifetime                    Fields
          Persistence                 Units
             │                           │
             ▼                           ▼
         Enforcement                Representation
             │                           │
             └─────────────┬─────────────┘
                           │
                     Record store
```

A person can read the field description. A program can discover the field and its units. The store enforces the claim and the access policy. Each can refer to the same record. Grouping it differently on screen cannot turn a read grant into a write grant.

## Does a different number mean something changed?

A process ID and a restart count both look like numbers. The answers to two questions tell us what to do with each one.

| Field | What does it mean? | Does a difference count as a change? |
| --- | --- | --- |
| `pid` | An identifier. It tells you which process to inspect. | No. Keep the latest sample. |
| `restarts` | A count. You can graph it over time. | Yes. The program restarted. |

Read the [program declaration](../../systems/node/src/programs.rs) first. Then follow one field through the [compiler](../../state/config/src/schema.rs), the [store](../../state/store/src/described.rs) and the [reference](../../../../ouro-cli/src/get/reference.rs).

A fact defaults to `change`. A measurement defaults to `sample`. Each [comparison definition](../../../../ouro/src/foundation/standard/measurements.rs) names the nature it defaults for. An explicit `compare` overrides that default. Graphs still use the measurement declaration. A comparison cannot make a masked field visible or choose which records persist.

The Foundation applies this to its own [definition records](../../state/config/src/foundation.rs). For example, `category` is an identifier. A contributor can refine an existing meaning by referring to its exact version. The [field compiler](field.rs) follows the chain back to a fact or a measurement. A reader following that chain stops at the first definition they cannot read.

## Who describes the first definition?

The record that describes a definition has a field called `category`. Its meaning is `identifier.v1`, which in turn refers to `fact.v2`. How can the store check that first schema before it has any definition records?

The [release](../../state/config/src/foundation.rs) extends the standard library with packets, interrupts and restarts. [State](../../state/service/src/main.rs) calls `config::foundation::bootstrap` and gives the result and the installed programs’ declarations to [`Store::from_vocabulary`](../../state/store/src/admission.rs). Both checks finish before the socket opens. A bad reference, a duplicate binding or a declaration in the wrong namespace stops startup. The store can already follow both paths below, even if the network program starts first.

```text
category    → identifier.v1 → fact.v2
rx_packets  → packets.v1    → count.v1 → measurement.v1
```

Each name here stands for an exact address, such as `foundation.Definition.v1.definition/packets.v1`. Bootstrap gives the store enough information to interpret that address. It creates no records, opens no writer and grants no one permission to publish. The program that makes the definitions browsable still has to claim its collection, describe each field and supply the agreed meaning for every version.

The Foundation describes the Ring. The Ring governs the Foundation. The first interpreter and the release's choice of initial definitions are part of the trusted starting point. The interpreter checks [compiled declarations and incoming definitions](../../../../ouro/src/foundation/definitions/catalog.rs) with the same rules. A definition can refer only to earlier entries. A proposed definition cannot authorize itself.

### What does a facet commit the writer to?

Suppose a program declares a telemetry collection in the release. Its writer submits an observation. The declaration identifies the facet. The operation supplies the behavior. The [shared resolver](../../../../ouro/src/foundation/contract.rs) checks that the two agree. If the program instead declared an action, the observation would fail. If no facet is bound, the store makes no assertion from the spelling of a raw address. The operation still has to pass its ordinary schema, role and permission checks.

The [Linux adapter](../../state/store/src/admission/contract.rs) translates the checked document into a record containing a contract. It keeps the original document for constraints specific to the wire format, including field shapes and lifetime. A successful resolution preserves the exact address it checked.

### Who speaks for a collection?

An address can tell you exactly what a program wants to describe. It cannot tell you who sent the message. Even when the sender is known, another instance may already be reporting for that collection.

```text
Linux supplies the evidence                Ouro makes the shared decisions

Unix peer + listener + session number  ──►  find a live enrollment
signed program declaration             ──►  check the right for this target
caller and agent restrictions          ──►  require every applicable grant
current writer and generation          ──►  acquire a vacant slot or refuse
```

The [service](../../state/store/src/server.rs) obtains the peer from the socket. [Writer enrollment](../../state/store/src/writer.rs) binds a session to one listener and that peer. A session number can recur in another store. Its private credential cannot. A message already in flight when the stream closes must still present a live enrollment under the claim lock.

[Linux policy](../../state/store/src/server/authority.rs) decides eligibility from the signed writer assignment and the configuration protocol role. The [shared slot table](../../../../ouro/src/ring/authority/ownership.rs) decides whether the collection is available. Repeating a live declaration keeps its generation. A new acquisition advances it. A [pending request](../../state/store/src/request.rs) keeps the generation it began under so that its delegation and cleanup cannot reach into the next writer’s turn.

For a read, the [certificate adapter](../../machine/security/pki/src/lib.rs) translates the authenticated permission and the target’s declared class for the [Ring](../../../../ouro/src/ring/authority/permission.rs). A program's right to see its own output cannot stand in for the client's permission. A delegated read keeps the original constraints through the final check. Actual secret retrieval also requires the store’s dedicated fetch path.

The host’s in-process store is trusted. Calling `Store::writer` there creates a local participant that can relinquish and reclaim. A socket client must open a new session after disconnect. Neither kind of enrollment persists through restart.

### Follow a schema into the store

```text
writer's declaration
        │   check words, field shapes and class
        ▼
      Schema
        │   resolve each declared meaning and unit against this writer's view
        ▼
     Resolved
        │   obtain every claim in the batch under the same lock
        ▼
     Admitted
        │   consume the admitted schema and its collection together
        ▼
  published schema
```

Start at [the service](../../state/store/src/server.rs) for a caller's identity and [the writer policy](../../state/store/src/server/authority.rs) for its rights. Follow the [claim](../../state/store/src/lib.rs) to [admission](../../state/store/src/admission.rs) and [publication](../../state/store/src/published.rs). State, secret and intent claims share this path.

Rust enforces the order. Only admission can construct `Admitted`. Publication consumes it once, with the collection it was checked for. The store checks changing facts at runtime, including who holds a claim and which definitions the writer can still use. If one claim fails, the batch publishes no schemas. The refusal can still leave a trace.

### What happens when a library comes and goes?

Imagine a florist who calls a stem label a tag. A garden supplied the meaning of the label. The florist can compile a schema locally, but the store needs the exact tag and label definitions before admitting a claim that uses the tag. A caller who cannot read the label receives the same refusal as one whose garden is absent. When a program acts for someone else, each applicable read limit must allow the reference.

A publisher declares `library: yes` on its state collection and describes `category`, `description`, `behavior` and the `uses` links. [The publisher](../../state/config/src/foundation.rs) generates this declaration. The collection's address alone gives a program no rights.

If the garden withdraws its label, new claims that depend on it fail. Existing schemas keep their admitted meaning. For the lifetime of this store, a returning publisher can supply the same category, description and links at the same version. Changing them requires a new version. Bootstrap definitions remain available for interpretation throughout that lifetime. An ordinary saved row cannot restore a live library.

The [tests](../../state/store/src/admission/tests.rs) exercise those boundaries. The [Lean model](../../../proofs/Admission.lean) states why later publications cannot redirect a bootstrap reference. The [review guide](../../../proofs/Review.md#how-can-the-first-schema-be-admitted) separates the proof from the assumptions and shows how to compare it with Rust.

Run `make wants` at the Linux root to check the built-in declarations before building a release. Run `make fields` to compare the [Linux writer claims](../../state/store/src/admission/comparison.rs) against the [same 512 cases](../../../../ouro/proofs/Cases/Schema.lean) used by the Engine. [The proof guide](../../../proofs/README.md) distinguishes the assumptions of this comparison from a test of an actual boot.

## Read the system you are using

```sh
ouro get network.Link.v1
ouro get network.Link.v1.configuration/eth0
ouro get network.Link.v1.state/eth0
ouro get network -o facets
ouro get network.Link.v1 -o reference
ouro get network.Link.v1 -o schema
ouro get foundation.Definition.v1.definition
ouro get foundation.Definition.v1.definition/packets.v1
```

Use `-o reference` for the readable manual and `-o schema` for a YAML document per visible type, including the shape of nested fields. Both read the caller’s schemas. The YAML view omits relationships outside that catalog. `-o yaml` still prints actual records. A schema describes a record and cannot be applied as configuration.

The reference is assembled from the schemas available to the caller. Field descriptions still come from the author. A schema can tell you which fields an operation expects. Someone has to explain when to try it, how to recognize success and what to do if it fails.

| Standard facet | Meaning | Expected contract |
| --- | --- | --- |
| `configuration` | The desired document | Kept intent |
| `effective` | The owner's accepted configuration | Observation |
| `state` | What currently holds | Observation |
| `telemetry` | Facts and measurements | Observation |
| `condition` | Whether a requirement holds and why | Observation |
| `check` | A question | Request with a lifetime |
| `action` | Work requested | Request with a lifetime |
| `result` | The answer to one request | Observation associated with the request |
| `definition` | A description others can use | Observation |
| `secret` | A separately delivered value | Secret |

The actual class comes from the store's claim. Requests declare their exact result. A match on an ID alone cannot establish causality. For example, `boot.SecureBoot.v1.result/7` belongs to request 7. The state of the firmware at boot lives separately at `boot.SecureBoot.v1.state/held`. Looking at the latter alone cannot establish that request 7 succeeded.

Admission, delegation, audit and evidence are ways of examining relationships across records. The library names these views. The generic CLI currently offers facet, permission tree and reference output. The four named views have no separate CLI switches.

## Extending the vocabulary

The [portable library](../../../../ouro/src/foundation/standard.rs) and the [distribution](../../state/config/src/foundation.rs) both use `library!`. This example describes a new quantity and unit in an independent namespace.

```rust
use config::foundation::{library, Category};

library! { pub GARDEN in "garden" {
    NECTAR: "nectar", 1, Category::Quantity, "Volume of nectar per flower", [];
    DROP: "drop", 1, Category::Unit, "One calibrated drop", [NECTAR.key];
}}
```

The library contains data. `Catalog::extend` checks the grant supplied by its host, uniqueness, version, description and earlier dependencies before returning a new catalog. A denied batch leaves the old catalog untouched. A reader needs permission for each referenced definition. The OS publisher goes through a normal writer claim for its collection. A component publishing the example needs the corresponding declared output `garden.Definition.v1.definition`. Only publish links that the collection's readers may know.

The built-in definitions describe the vocabulary, including `definition` itself and the six rules. The initial interpreter, schema checks and grant enforcement remain Rust in the measured release. Data cannot authorize a new interpreter. The catalog is immutable across accepted additions. Publishing records to a live store involves individual writes and can be interrupted. The model does not establish crash atomicity for those writes or prove that a publisher tells the truth.

## What persists through change

A machine can remember the past perfectly and still make a terrible decision about the present. One question worth asking about every new definition is whether it changes how we would read yesterday's evidence.

The [proof guide](../../../proofs/Review.md) separates what holds in a model from the examples compared with Rust. It leaves room for the precision of mathematics, the adaptability of intelligence and the irreducibly human responsibility of deciding what matters.

## The six rules

1. **Each part describes itself. Strengthens.** The library includes definitions of facets, units and the rules themselves.
2. **Each part holds only what it was given. Strengthens.** Namespace boundaries and exact writer claims apply independently of presentation.
3. **There is one way in. Keeps.** The standard library and a contributor publish through the store.
4. **Everything is a record. Strengthens.** Readers can inspect the definitions through the ordinary record interface.
5. **What runs is measured. Keeps.** The code and built-in definitions travel in the release. The model assumes that the host checks the running image.
6. **Everything is traceable. Strengthens.** A result identifies its request. A definition records its source and earlier definitions.
