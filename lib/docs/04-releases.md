# What starts together

Imagine approving a greenhouse that has a primary meter and a spare. The program stays exactly the same, but somebody adds a third participant with permission to write. Would checking the program file catch that change?

No. The instructions the program receives at startup have changed. We need to check those too.

## The program and its plan

The **host** is whatever starts Ouro. Here it's [a small Rust module](../examples/greenhouse/host.rs) in the example. The **image** is the program's bytes. Here it's the compiled greenhouse executable. The **release plan** lists the additional libraries, schemas, participants and permissions that should accompany that program.

The standard library is part of the executable. A [`Release`](../src/engine/release.rs) describes additions to it. Read [`light::plan`](../examples/greenhouse/light.rs) to see the greenhouse's complete plan.

```rust
Release::default()
    .library(terms)
    .schema(schema)
    .participant("primary", rights.clone())
    .participant("spare", rights)
```

This plan supplies a unit called a pulse, a type of light reading and two participants. Each has permission to ask to be the writer and to operate on one address. Neither has yet asked.

## Who approves those additions?

A digest is a fixed-size fingerprint of some bytes. The host is responsible for establishing which program actually runs, which fingerprints it trusts, and who may supply each definition.

1. [`VerifiedImage::check`](../src/ring/measurement.rs) compares the supplied bytes with the expected SHA-256 digest.
2. [`Release::measure`](../src/engine/release/manifest.rs) calculates a second fingerprint. It covers the first digest, the ordered libraries, the schemas and each participant's initial rights. The encoding includes field types, string lengths and library boundaries. A change to a counter’s range, optionality, sensitivity or derived name changes that fingerprint. The `release.v3` format also distinguishes grants to inspect different fields of the same record.
3. [`Release::verify`](../src/engine/release.rs) checks the second fingerprint against the approved expectation. A separate list of exact publication permits must cover every additional definition. A permit for one edition cannot approve another.
4. Verification consumes the inputs and returns a `VerifiedRelease`. The caller cannot change its contents before [`Engine::launch`](../src/engine/bootstrap.rs).

**The greenhouse simulates the approving party.** The Makefile hashes the executable locally. The example computes its own expected plan fingerprint and supplies the permit for `garden.light.Definition.v1.definition/pulses.v1`. Someone who controls these inputs could replace them together. A deployment must establish trust independently. This example performs no signature verification or hardware attestation.

## How the Ring judges the release

The startup procedure works in a private candidate engine. It admits the standard vocabulary first, then the additional libraries in order. A library can use an earlier edition. It cannot replace it. The six standard rules remain the governing rules even if a contributor describes a local rule of its own.

The Engine admits its schemas and the additional schemas. It describes the release inventory, including both fingerprints in `foundation.Image.v1.telemetry/engine`. The inventory remains a description of startup. The grower's later contribution of a drop in the [water example](02-language.md) has its own record.

The first enrollment creates the steward. Later enrollments receive their declared grants. A duplicate name, unknown collection in a claim grant, invalid schema or missing prerequisite stops the launch. Only a fully admitted launch gives the host credentials to distribute. The host must deliver each one to the right participant. A new engine doesn't share credentials or writer handles with any other engine.

Each namespace used to publish release terms is reserved for the release. The reservation is exact. In the example, reserving `garden.light` still leaves the grower free to request a publication grant in `garden`.

Choosing to save reports changes what a future system may learn. The release encoding `release.v4` binds the persistence choice in each supplied schema. [The release tests](../tests/release.rs) change just that choice and check that the earlier approval no longer matches.

## Where the boundary lies

`Engine::bootstrap` is the standard-only case. A composed launch uses the same intake with the extra verified inputs. Both run in memory. Failed startup returns an error to the host. The candidate and its journal never escape, so the host must retain evidence of a failed launch. This provides no recovery guarantee across a power loss.

The [release tests](../tests/release.rs) change the image, unit, schema and permissions separately. The [comparison](../examples/compare/release.rs) probes what an enrolled participant can see and write. Next, [read what the proofs establish](05-proofs.md).
