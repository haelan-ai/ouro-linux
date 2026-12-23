# Ouro CLI

When you type `ouro get`, the program on your computer has to find the right
node, ask what you can see and decide how to display the answer. This
folder contains the part you interact with from a terminal. The same
node can also serve a desktop app or a program with no screen at all.

## Try it without a node

The terminal builds on [Ouro](../lib/README.md) and [Ouro Linux](../os/README.md),
in the folders beside this one. Use the pinned Rust toolchain and the
[host build prerequisites](../os/docs/02-building.md#requirements) of Ouro Linux.
From this directory, run

```sh
make cli
target/release/ouro --help
target/release/ouro get --help
target/release/ouro navigate --help
target/release/ouro search --help
```

On a node with [search](../os/docs/07-search.md), try
`ouro search "lower tray" --field note --scope both`. Results identify
a location in a live revision or a retained change. To narrow the search
to one change, use `--scope history --change 17`.

Help works before you have credentials or a running machine. Read
[one command from beginning to end](docs/01-terminal.md) to see where
that changes. Then try [installing a command of your own](docs/02-dispatch.md)
or look up [commands and examples](docs/03-commands.md). With a node
selected, [follow the evidence behind a condition](docs/04-navigation.md).

## Read the source

Start at [main](src/main.rs). [Arguments](src/arguments.rs) describe the
built-in commands and [dispatch](src/commands.rs) selects one operation.
The [host library](../os/src/host/client/README.md) supplies the
Linux-specific operations shared with other clients. The [portable client](../lib/docs/16-client.md)
defines what an application can learn from a reply. Today the terminal
also uses Linux's transport and terminal views directly.

## Check a change

`make check` checks formatting, lints the code, runs the Rust tests and
compares command selection with the [Lean model](proofs/Dispatch.lean).
The comparison needs the Lean toolchain named in [lean-toolchain](proofs/lean-toolchain).

`make parity OLD_CLI=/absolute/path/to/ouro` compares two executables in
isolated homes. It checks the commands' help, completion scripts, local
files, errors, exit statuses and forwarding to another program. Use a
trusted executable. These tests run it on your computer.

From `os/`, `make cli` builds this package and puts a copy in
`target/release/ouro`. Packaging and the VM harness use that copy. One
commit holds all three projects and their lockfiles. Keep it to reproduce
a build.

[Mozilla Public License 2.0](LICENSE)
