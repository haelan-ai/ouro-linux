# Ouro

Ouro is a Rust library for building systems that can describe themselves and govern how they change.

You want an AI agent to record each change it recommends and the reason for it. You submit the proposed record format to two machines running the same program. One accepts it. The other returns `InvalidDefinition`.

The agent could read every line of source code and still miss the difference. Each machine can load different definitions at startup.

With Ouro, your application can give the agent a way to inspect the definitions each machine loaded and follow the links between them. The agent can propose a correction based on what it finds. The running system checks the proposal against the rules already in force.

## Describing a system

The agent can start by asking what belongs to each system. A **system** is a group of parts that work together for a purpose. Any part can itself be a system.

Ouro keeps a system’s description in a **record** with an address and a set of named fields. A **schema** describes the fields a record must have. [The schema for systems](src/foundation/standard.rs) requires two.

```rust
Schema::new(standard::SYSTEM, "A purpose and a set of participating records.")
    .fact("purpose", Shape::Text, standard::fact())
    .field("members", Shape::Members)
```

The `purpose` field holds text. The `members` field holds the addresses of the records that describe the parts.

The schema is also a record. It has a field called `fields` that lists `purpose` and `members`. What describes the schema record?

```text
A system record
   │ described by
   ▼
Schema for systems
   │ described by
   ▼
Schema for schemas ◄──┐
   │ described by     │
   └──────────────────┘
```

The schema for schemas lists `fields` among its own fields. Ask for its schema again and you get the same record. At [startup](src/foundation/mod.rs), Ouro uses this built-in schema to check every schema record, including its own.

## The standard library

A schema’s `description` is text. So is an identifier. How can the agent tell what the text means?

Ouro gives each meaning a name and stores its **definition** in a record. The terms Ouro needs to describe its own parts form the core of its [standard library](src/foundation/standard.rs).

In the system schema, `standard::fact()` links `purpose` to [the definition of a fact](src/foundation/standard/measurements.rs), “An observed attribute of a subject.” Other terms build on it.

```text
fact
├── identifier
├── explanation
└── status
```

The [schema for definitions](src/foundation/definitions/mod.rs) says that every `description` is an `explanation`. Here’s the one we find when we look up `explanation` itself.

> An account of what something means or why it happened.

We can [extend the library](src/engine/release.rs) with `rationale`, an `explanation` of why someone proposed a change. That gives us a term for the `why` field in the agent’s recommendation schema.

## The Foundation

Definitions give us a vocabulary. Schemas tell us how to combine those terms into records. Together they form the [Foundation](src/foundation/mod.rs), the language a system uses to describe itself.

The [startup code](src/engine/bootstrap.rs) collects the addresses of the initial definitions and schemas in `definitions` and builds a system record.

```rust
standard::system(
    "foundation",
    "Describe systems using the release vocabulary.",
    definitions,
)
```

The Foundation’s members include the very schema we used to describe it.

## The Ring

The standard library begins with [six rules](src/foundation/standard/rules.rs). Here’s the first rule and the check Ouro implements in Rust.

```text
description    Each part describes itself.
contract       Check every record against an admitted schema.
```

An admitted schema is one the system has already accepted. Leave `purpose` or `members` out of the Foundation’s record and it fails this check.

The six rules form a system called the [Ring](src/ring/mod.rs). Its members, `laws`, are the addresses of the same six records we included in the Foundation.

```rust
standard::system("ring", "Govern changes under the six rules.", laws)
```

```text
Foundation ──┬── schemas
             ├── other definitions
             └── six rule records ◄── Ring
```

The Foundation describes the Ring. The Ring governs changes to the Foundation, including new definitions and schemas.

## The Engine

The [Engine](src/engine/mod.rs) runs inside your application. It uses the Foundation to interpret a proposal and the Ring to decide whether to apply it.

The same program can start with different libraries. To tell those cases apart, Ouro calculates [two fingerprints](src/engine/release/manifest.rs) at startup.

- `sha256` identifies the program. Ouro calls the bytes of the program its *image* and [checks their fingerprint](src/ring/measurement.rs) against the one your application trusts.
- `composition` covers that image plus the starting libraries, schemas, participants, and permissions.

The Engine’s members are the Foundation (`language`), the Ring (`ring`), and the record holding both fingerprints (`image`).

```rust
standard::system(
    "engine",
    "Admit changes in order and record each decision.",
    [language, ring, image],
)
```

The Engine submits its own record through the [same path](src/engine/live.rs) it uses for later changes. The release your application approved authorizes these first changes. The Engine still checks `purpose` and `members` against the schema for systems and verifies that all three members exist.

The Engine keeps decisions in memory, including refusals. A reader with access can [trace a value to the decision that supplied it](src/client/navigation.rs). Your application decides what to save between runs.

## Why did the change fail?

To investigate `InvalidDefinition`, the agent can start at the Engine and follow its members. In the [startup test](tests/bootstrap.rs), `owner` can read the entire release. Following membership links with [`below`](src/ring/disclosure.rs) reaches every record in it.

```rust
let root = Address::new(standard::SYSTEM, "engine");
let all = engine.ring(&[&owner]).view();
let release = all.below(&root);
assert_eq!(release, all);
```

With that view of both machines, the agent finds matching program fingerprints and different compositions. It compares the definitions each Foundation supplies for the proposed `why` field.

```text
Machine A    why ──► rationale ──► explanation ──► fact
Machine B    why ──► rationale (missing)
```

Only the first machine loaded the library that defines `rationale`. The agent can propose adding that definition to the second. Once an authorized publisher adds it and the submitter can read it, the second machine accepts the original schema unchanged.

## Build and test

Use [Rust 1.92.0](../rust-toolchain.toml) and Make. Ouro uses only the Rust standard library and forbids unsafe code.

```sh
make test
make docs
```

Open `target/doc/ouro/index.html` for the API reference. With [Lean 4.37.1](proofs/lean-toolchain) installed through elan and `shasum` available, `make check` also runs the [proofs and Rust comparison cases](docs/05-proofs.md#reproduce-the-checks).

## Further reading

- [Where Ouro began](docs/origins.md) tells the story behind the design.
- [The four questions](docs/00-purpose.md#four-questions) distinguish what is, what could be, what ought to be, and what may be done.
- [Where trust starts](docs/01-architecture.md#where-trust-starts) explains which descriptions the Engine can check and what your application must establish first.
- [Embedding Ouro](docs/14-live.md#what-can-two-systems-share) compares the two ways to put the Engine to work.
- [How Ouro describes itself](docs/01-architecture.md) walks through a greenhouse. Run `make greenhouse` with `shasum` installed.
- [Source guide](src/lib.rs) · [All chapters](docs/README.md)

[Mozilla Public License 2.0](LICENSE)
