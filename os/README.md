# Ouro Linux

Suppose you ask a machine to set its clock using a time server. Can it
reach the server? Does it need a name server first? Who can tell it to
change the clock? How would you know whether it did?

Ouro Linux is a Linux distribution built around records. The request,
the permissions behind it and the clock's observations answer different
questions. The programs that use them can start independently. Each waits
for the evidence its work requires.

[Start with one machine and one setting](Start.md). You can follow the
whole example before you build anything.

## Find your way through the system

| If you want to understand | Start here |
| --- | --- |
| What the machine needs to know before it can act | [00 · Who gets to set the clock?](docs/00-purpose.md) |
| How Linux and Ouro work together | [01 · From boot to a decision](docs/01-architecture.md) |
| How to build and check the system | [02 · Building Ouro Linux](docs/02-building.md) |
| Where a particular part lives | [03 · Source map](docs/03-source.md) |
| Which dependencies the build allows | [04 · Dependency rules](docs/04-dependencies.md) |
| How to follow evidence and changes | [05 · What did the node see?](docs/05-navigation.md) |
| How to find a field in live or retained records | [07 · Searching the node](docs/07-search.md) |
| How to tell whether a proposed fix worked | [06 · Practice](docs/06-practice.md) |
| What the proofs establish | [Reading the proofs](proofs/Review.md) |

## Start in Rust

Open [the source guide](src/README.md) or go straight to
[the first userspace program](src/boot/init/src/main.rs). Follow
`main` into the inventory check and the first program starts. Next open
[the state service](src/state/service/src/main.rs). It establishes who
can write each record before opening the store to other programs.

The [portable Ouro library](../lib/README.md) supplies the Foundation,
the Ring and the Engine. Ouro Linux connects them to a real machine.
The [terminal](../cli/README.md) runs on the computer you use to manage it.

## Try one check

With the [build prerequisites](docs/02-building.md#requirements) in place,
run `make layers` from this directory. It reads the actual Cargo packages.
Try locating the time controller and the state service in the
[workspace](Cargo.toml). Which one could you replace without changing
the code that admits a request?

For another way into the design, read [The sunflower hotel](src/contract/foundation/Story.md).

## License

The original Ouro Linux source code, examples, proofs, and documentation
are licensed under the [Mozilla Public License 2.0](LICENSE).

The [kernel patches](src/machine/kernel/patches/) include upstream code
licensed under the [GNU General Public License version 2](LICENSES/GPL-2.0-only.txt).
See the notices in the patches for details. The Linux kernel, drivers,
firmware, and other third-party components retain their own licenses.
