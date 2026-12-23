# From boot to a decision

Before there is a store, there is a program the kernel starts. Linux gives
it process ID 1. We call it init. It has to answer a question that
will come up again each time a program asks to change a record.

**Who is this program, and what was it given?**

A directory listing tells init which files it can see. An extension
may still be waiting for its disk. A missing file could also mean that
a program was removed. The signed image carries an inventory so init
can distinguish what belongs on the machine from what is available now.

## Start the machine

```text
         Firmware and the selected boot image
                          │
                  Linux starts init
                          │
           measure programs and check inventory
                          │
            start the eligible processes
                  ┌───────┴────────┐
             state service     other programs
                  │                │
           admit definitions       │
           assign writers          │
           open the socket ◄───────┘
```

The branches show responsibilities. Processes can run concurrently.
A process can be alive and still be waiting for a record, a socket or
a disk. A dependency in the Rust build says which code a program uses.
A condition describes something the running program needs to observe.

1. [Init](../src/boot/init/src/main.rs) mounts the kernel filesystems.
   [Admission](../src/boot/init/src/admission.rs) starts measurement and
   checks the program inventory. [Access](../src/boot/init/src/access.rs)
   prepares the resources that an unprivileged program cannot create.
2. [Program startup](../src/boot/init/src/program.rs) starts the eligible
   programs under their assigned identities. [Supervision](../src/boot/init/src/supervision.rs)
   handles the storage lock, delayed extensions, restarts and signals.
3. [State](../src/state/service/src/main.rs) calls
   [bootstrap](../src/state/service/src/bootstrap.rs) before accepting
   requests. An invalid initial vocabulary stops the service. A program
   that asks to be a writer cannot invent its own assignment.
4. [Configuration](../src/state/config/src/bin/config/main.rs) looks for
   saved documents. On a fresh machine the [network controller](../src/systems/network/src/main.rs)
   can apply the installation settings when it sees the required evidence.
   [The first boot](../Start.md) follows those records to the clock.

## Change one record

Imagine two people reading the same configuration. One person makes
a correction. The second submits an edit based on the copy they read
earlier. Both people have permission. Which version did each approve?

A [certificate](../src/machine/security/pki/src/lib.rs) can grant a
caller or configuration signer specific operations. For example,
`w:network.Route` lets its holder edit routes and `x:node.Reboot`
lets them request a reboot. The [Ring](../../lib/src/ring/authority/permission.rs)
checks the operation and its scope. An unrecognized line such as
`apply` grants nothing. Check the grants on both certificates before
upgrading a machine that relies on those credentials.

```text
        A client on another computer             A local program
                     │                                 │
                Linux API                              │
                     └───────────────┬─────────────────┘
                             State service
                    establish identity and evidence
                                     │
                               Linux store
                                     │
                           Engine::transact
                                     │
     Greenhouse ── Engine::apply ──► Engine::submit
                                     │
                         judge the proposed change
                         reserve the decision record
                         install any admitted changes
                         record the outcome
```

Follow [the API](../src/state/api/src/main.rs) to
[the service](../src/state/service/README.md). In the
[store](../src/state/store/src/lifecycle.rs), find `Inventory::submit`.
A proposed edit goes to [the hosted Engine](../../lib/src/engine/hosted.rs).
The [greenhouse](../../lib/examples/greenhouse/main.rs) enters through
[Engine::apply](../../lib/src/engine/mod.rs). Both reach
[Engine::submit](../../lib/src/engine/live.rs).

The Engine has one turn in which to check the basis of the change and
install it. A stale revision can be refused even if both grants are
valid. A successful edit still leaves a controller with work to do.
[Follow a packet count](../src/systems/network/README.md) for an example
of the evidence that comes back.

## Where the guarantee ends

A shared decision procedure cannot tell whether a physical clock tells
the truth. Linux must supply accurate credentials, reliable storage and
observations from the right device. The [recovery model](../../lib/docs/12-recovery.md)
explains what survives a restart. [The boot controller](../src/boot/slots/README.md)
explains how a machine decides which image to keep.

Continue with [the build](02-building.md), [the source map](03-source.md)
or [the Rust and Lean checks](04-dependencies.md).
