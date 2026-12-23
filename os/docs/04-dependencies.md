# Why check dependencies?

A time controller may need a name server to find a time source.
What does it need from the network program? An answer to a lookup.
That answer can arrive as a record. The controller can use it without
linking the code that chose a server or sent a packet.

There are two questions here.

* Which records must be available before the program can do its work?
  [The declaration check](../tools/xtask/src/wants.rs) looks for a producer
  for each read and wait. It also checks for duplicate producers and cycles
  in declared waits. Run `make wants`.
* Which code can the program bring into its own executable?
  [The dependency check](../tools/xtask/src/layers.rs) assigns every local
  package a role, checks each dependency and follows paths into machine
  code. Run `make layers`.

## Follow an import

A developer implementing a controller wants to read a disk. Start at
[the controller's manifest](../src/systems/storage/devices/Cargo.toml).
Look for `platform`. Follow the requested features into the
[machine gateway](../src/machine/gateway.rs). A gateway is a Rust crate
that exposes selected parts of a responsibility through its public API.

```text
controller  ── imports ──►  platform  ── exposes ──►  selected operations
    │                          │
    └─ exchanges records       └─ uses the contract supplied by protocol
                                                  │
                                                  ▼
                                          portable Ouro
```

Linking an operation makes it possible to call the function. The
program still needs access to the device. Its declaration, the inventory
admitted at boot and the isolation applied when it starts determine which
resources are available to it.

## Read the package rules

The directories group code by the problem it solves. Several problems
can require the same level of access. For example, init and the state
service have different jobs. Both have to work before any controller
can do useful work.

| Role in the checker | Packages | May depend on within this workspace |
| --- | --- | --- |
| Protocol | `src/contract` | None. This is the one direct consumer of portable Ouro, which uses only the Rust standard library. |
| Platform | `src/boot`, `src/machine`, `src/node` and the API, journal and service in `src/state` | Protocol, platform, records |
| Records | Other explicitly listed libraries in `src/state` | Protocol, platform, records |
| Controllers | `src/systems` | Protocol, platform, records, controllers |
| Reasoning | `src/inference` | All the preceding roles and reasoning |
| Clients | `src/host` | All the preceding roles and clients |
| Tools | `tools`, `examples`, `tests` | Any role |

Direction is the first check. When crossing into a role with a gateway,
use its gateway. The records and tools roles can import inner packages
directly. Four destinations also permit direct imports to avoid cycles
through configuration. They are the membership, disk layout, terminal
view and wizard packages. All four still have to pass the direction check.
[The role definitions](../tools/xtask/src/layers/role.rs) list the exact
paths. An unrecognized package fails the check.

One more restriction follows the dependencies of the record libraries
and their supporting packages. Adding a feature to a gateway can pull in
code that talks to a physical device. The [graph check](../tools/xtask/src/layers/graph.rs)
follows the selected features, including aliases, to detect that path.
The [portable boundary](../tools/xtask/src/layers/portable.rs) checks
the separate package outside the distribution.

## What can we prove about this arrangement?

Consider a path of imports from a program on the node. Every step must
stay at the same level or move down. It follows that even a very long
path cannot end in a build tool. Moving code while preserving its role,
access and dependencies preserves this decision.

[Architecture.lean](../proofs/Architecture.lean) proves these statements
for a graph whose edges all passed the policy. It also proves when a
direct import must pass through a gateway. `make foundation` compares
[the model](../proofs/ArchitectureCases.lean) with the Rust decision for
all 147 combinations of source role, destination role and access.

The proof assumes that the graph and the classification are correct.
Reading Cargo metadata, assigning roles to real directories and following
features remain Rust responsibilities. [The tests](../tools/xtask/src/layers/tests.rs)
exercise those steps. A proof about imports alone cannot tell us whether
a running program received the right grant.
