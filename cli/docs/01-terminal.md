# Where does a command become a decision?

Imagine a colleague tells you the network interface on a machine has
stopped receiving packets. You want to know two things. Can this machine
report a packet count? If it can, what did it last report?

The first question asks for a definition. The second asks for a reading.
A person can have permission to see one without the other. Knowing that a
field exists can help you ask for access to it.

```sh
ouro get network.Link.v1 -o reference
ouro get network.Link.v1.state/eth0 -o yaml
```

These examples assume you have selected a node and `eth0` exists there.
Use the link ID the node reports. The field declaration determines where a
counter appears. [Follow a counter](../../os/src/systems/network/README.md)
to see what the producer supplies.

## Who answers which question?

```text
              What did you type?
                Terminal
                   │
              Which node and credentials?
                Host library
                   │
              What request crosses the connection?
                Store client
                   │
              What may this caller see?
                Node's state service and Ouro
                   │
              Which facts can we display?
                Terminal
```

1. Open [main](../src/main.rs). A built-in like `get` belongs to the
   terminal even if another program on your search path calls itself
   `ouro-get`. [Command selection](02-dispatch.md) explains the rule.
2. Find `Get` in [the command definition](../src/arguments.rs). Follow
   `Command::Get` in [the dispatcher](../src/commands.rs) to
   [the reader](../src/get.rs). Changing the output format can change
   which question gets asked.
3. Follow [node selection](../../os/src/host/client/src/nodes.rs)
   and [the connection](../../os/src/state/store/src/client/connection.rs).
   A name helps find a machine. The connection still needs evidence that
   the peer is the intended machine.
4. Follow [a read on the node](../../os/src/state/service/README.md#follow-a-read).
   The node applies disclosure rules before sending an answer. An empty
   view tells you what this caller could see. Another caller may see more.
5. Return to [the reference renderer](../src/get/reference.rs). It can
   explain a visible definition without reading any live measurements.

## What changes when I write?

Suppose you edit a setting while a colleague is editing the same one.
Your permissions may both be valid. Your copy of the setting may already
be stale. [The submission](../src/commands/configuration.rs) carries the
basis for the edit through the [client](../../os/src/state/store/src/client/submission.rs).
On the node, [the live record store](../../os/src/state/store/src/lifecycle.rs)
uses [the Engine](../../lib/src/engine/hosted.rs) to check and install
changes in order. The [greenhouse example](../../lib/docs/14-live.md)
shows why the order matters.

Acceptance tells you what the node decided about the submission. A
request to perform work may finish later. If a reply gets lost, resending
the request could do the work twice. [Follow one answer](03-commands.md#follow-one-answer-across-connections)
to see how the client identifies the outcome.
