# Who gets to set the clock?

You sit down at a machine and notice the time is wrong. You know where
it should get the time. You have permission to change its settings.
You enter the address of a time server. The machine accepts it.

Is the clock right yet?

The machine can tell you that it accepted your setting before it has
heard from the server. If you unplug the network cable, the setting
can remain exactly as you left it. There may be no recent evidence of
what time it is.

This distinction is the reason Ouro keeps separate records of what
someone asked for and what a program observed.

## What does a record say?

A record has an address and a value. Its definition tells a reader what
the fields mean. Its address tells a reader which question it answers.
Take a network link the clock might depend on.

```text
network.Link.v1.configuration/eth0
   │      │   │       │        └─ Which link?
   │      │   │       └────────── Which aspect of it?
   │      │   └────────────────── Which version?
   │      └────────────────────── What kind of thing?
   └───────────────────────────── Which namespace?
```

The configuration can ask for one setting and the observed state can
report another. Seeing both is useful. A person authorized to inspect
the state may still have no right to change the configuration. Even the
ability to discover that a record exists is a separate decision.

## Four questions about the same clock

| Question | An answer and its limits |
| --- | --- |
| What is? | A time sample arrived. Its age and source matter. |
| What could be? | A missing reply could mean a network fault, a failed server or a bad name. |
| What ought to be? | Someone responsible for the machine chooses which sources to trust and how accurate the clock needs to be. |
| What may be done? | The current grants determine who can change the setting. |

Recording an objective lets a machine reason about it. People remain
responsible for deciding whether the objective is right and whether the
machine understood it. A convincing explanation of a failure grants no
permission to change a setting.

## What does Linux add?

The Foundation gives programs a common language for those answers. The
Ring governs changes to the records, including changes to the definitions
that describe the system itself. The Engine makes those decisions take
effect in order.

Linux connects that decision to a process, a network interface, a clock
and a way to report what happened. The result is new evidence for the
next decision. If the report stops arriving, the absence of a failure
message alone tells us very little.

[Try the clock example](../Start.md). Then [follow the programs that make it work](01-architecture.md).
