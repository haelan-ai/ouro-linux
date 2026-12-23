# Follow the evidence

Names stopped resolving soon after someone changed a route. How do you
decide whether the two are connected?

Start with the report of the failure. A **condition** is a judgment a
program publishes, such as whether the node can resolve names. Ask what
the program used to reach that judgment.

```sh
ouro navigate why network/resolvable
```

On Ouro Linux, the network controller cites the collection of DNS lookups.
With permission to read both ends, you can see this line.

```text
network/resolvable  [source · cause] → network.Lookup.v1.telemetry/*
```

Read the arrow from left to right. The condition's `source` field cites
the lookups as evidence. The word `cause` describes that citation. You
still have to establish why DNS failed.

The `*` stands for a whole collection. To learn what the lookups measure,
read their schema. To find other reports that refer to the same
collection, follow the arrow backwards. Quote the star to keep your
shell from expanding it.

```sh
ouro navigate describe network.Lookup.v1.telemetry
ouro navigate references 'network.Lookup.v1.telemetry/*'
```

## What changed?

Suppose you suspect the route named `lab`. Ask which published changes
affected it. If you find a change numbered 17, read its record.

```sh
ouro navigate history network.Route.v1.configuration/lab --limit 3
ouro navigate get history.Change.v1.state/17
```

The change is on the **left** of the arrow. It names the route, even
if somebody has since deleted that route. History shows the published
changes you can read, newest numbered change first. A recent change alone
doesn't establish that traffic to the name server used the route.

Some settings have no name. To ask for the hostname's history, give
its type alone. Use `/*` to select a whole collection in navigation.

```sh
ouro navigate history network.Hostname.v1.configuration
ouro navigate references 'network.Route.v1.configuration/*'
```

The `document:` prefix checks that the address is a setting. It also
works with a name, as in `document:network.Route.v1.configuration/lab`.

## Choose one step

| Operation | Start with | What you get |
| --- | --- | --- |
| `get` | Record | Its current revision and contents |
| `describe` | Record or collection | The published schema under its own address |
| `links` | Record or condition | All kinds of outgoing links |
| `references` | Record, condition or collection | Incoming links, including citations of a record's whole collection |
| `members` | Record | Direct members declared by the writer |
| `history` | Record | Published changes that name this address |
| `why` | Record or condition | Evidence cited by its writer |

Every relationship keeps its original direction. Try finding the system
that includes the `init` program, then ask what that system contains.

```sh
ouro navigate references node.Program.v1.state/init
ouro navigate members node.System.v1.state/init
ouro navigate links node.System.v1.state/init
```

Copy either record address into your next command. The type already
contains its namespace, as in `node.Program.v1.state/init`.
If the writer cited a particular field, the terminal prints its name in
parentheses beside the destination. Use just the address to read the record.

## Continue a longer answer

Relationship queries return up to 16 links by default. Choose `--limit`
from 1 through 128. When the output offers `--after TOKEN`, append that
option and its value to the same command. Each invocation makes a fresh
read. If the visible relationships changed, discard the earlier pages
and start again without `--after`.

The node checks your access at every step. Each command accepts the
usual `--node` and `--credentials` options. A continuation grants no
access. An empty page means the node disclosed no matching relationship.
Other readers may see a different answer.

## Check the implementation

Follow [the terminal command](../src/navigate.rs) into
[the shared reader](../../os/src/state/store/src/client/navigation.rs).
The [node's disclosure rules](../../os/docs/05-navigation.md)
explain how it selects visible rows before taking a page.

`make check` runs [the command against a private store](../tests/navigation.rs).
It also compares [command selection](../src/others.rs) with
[the Lean model](../proofs/Dispatch.lean). The model assumes the parser
reserves built-in names. [The cases](../proofs/Cases.lean) exercise that
assumption for `navigate`, including when another executable offers the
same name. The [relationship proofs](../../lib/proofs/Client/Routes.lean)
cover the shared reader separately.
