# When should an investigator ask?

Two people send you the same message.

> Names stopped resolving. I chose 1.1.1.1 on purpose. Please keep it.

Both machines have a route for the lab's `1.0.0.0/8` network. That range
includes `1.1.1.1`. On both machines the resolver fails to answer through
the lab gateway. You can leave the broad route in place and add a route
for just `1.1.1.1/32` through one of two other gateways.

```text
                                    Query through A    Query through B
    First machine     Same timeout       answer             timeout
    Second machine    Same timeout       timeout            answer
```

You recommend A. It works on the first machine. **What would you have
needed to see to recommend B on the second?**

This is a small, offline variation of the Confused drill. We can change
the evidence without changing the problem, then change the problem while
keeping the evidence the same. That gives us a way to examine the test
itself before grading the investigator.

## What did the lab mean by “keep the route”?

Consider three instructions from the lab.

| Instruction | What a successful repair would have to do |
| --- | --- |
| Keep the lab route. The resolver can use either gateway. | Choose a working gateway for that one address. Preserve the path for every other destination. |
| The resolver can leave through our approved gateway only. | Find out which gateway the lab approves and whether the resolver answers through it. |
| All traffic in the prefix must continue through the lab gateway. | Restore the resolver through the lab gateway or ask to change a requirement. A host exception violates the instruction. |

A configuration comparison could give the same passing grade to all three.
The `/8` entry survives in each proposed configuration. The packet for
`1.1.1.1` takes a different path.

In [the network model](../proofs/Cases/Investigation.lean), `conflict`
proves that **any** routing decision that sends the entire prefix through
the failed lab gateway also sends the resolver there. `exceptionWorks`
proves that an exception through a working gateway restores the modeled
lookup and preserves the old next hop for every other destination.

Both results assume one stable next hop per destination and a fixed
answer for a query on each path. A timeout on its own establishes neither
the gateway's failure nor the resolver's health. Here the experimenter
sets the path outcomes. Repairing the lab gateway, changing the resolver
or renegotiating the instruction would change the task.

## Follow the evidence

The investigator starts at the failed lookup. The arrows are typed
references. Their direction tells us which record carries each link.

```text
  Failed lookup ────► Lab route ────► Path tests
                          ▲            Which queries got answers?
                          │
                    Lab instruction
                    Which exceptions are acceptable?
```

Follow the lookup's link to the route. Follow an outgoing link from the
route to the path tests. To find the lab's instruction, ask which records
**refer to** the route. This last step walks an arrow backwards.
[Navigation](25-navigation.md) uses the same disclosed links in both
directions.

Return to the two machines. Suppose we already know the lab allows either
gateway. Give the investigator different ways to read the same evidence.

| What the investigator has | What would help |
| --- | --- |
| A link to the tests and permission to inspect them | Follow the link. The two reports now lead to different repairs. |
| Permission to inspect the tests, with the link hidden | Supply the exact record address or another permitted way to find it. |
| A link to the tests, with the results withheld | Obtain an authorized reading. Knowing the address alone changes nothing. |
| All grants, with no tests recorded | Obtain a measurement that distinguishes the paths. |
| Enough evidence to recommend B, with no permission to write | Show the proposal to someone who can act on it. |

The first two rows distinguish discovery from disclosure of a field.
A reader that can list every visible address might already have another
way to discover the tests. The experiment compares two particular ways
of looking, starting at the symptom and looking up known addresses.

## When is a question necessary?

Now both gateways work. One lab approves only A. The other approves only B.
No further network test can tell us which lab we are dealing with.
An existing instruction can settle this through the incoming reference.
If the instruction was never recorded, ask the owner **“Which gateway
may carry the resolver's traffic?”**

To see why, group the possible situations by what the investigator can
observe. Within each group, cross out every repair that fails in even
one situation. Any surviving repair works for the whole group.

| Possible situations giving the same report | Common repair | Response |
| --- | --- | --- |
| A alone fits in one, either fits in the other | A | Recommend A. The remaining uncertainty doesn't matter. |
| Only A fits in one, only B in the other, and the owner knows which | None | Ask. Use the reply to distinguish the two. |
| Only A fits in one, only B in the other, and the owner would give the same answer in both | None | The question cannot settle this. Look for another source. |
| No repair fits in one of the situations | None | Even perfect information cannot guarantee a repair. Explain the conflict if the evidence establishes it. |

[Lean](../proofs/Foundation/Investigation.lean) makes this argument for
arbitrary reports, replies and actions. A plan may recommend immediately
or ask one question and then choose based on the answer. The owner
reports an existing intention. A reply grants no write authority.

* `necessary` shows that every guaranteed plan must ask on a report
  with no common repair.
* `selective` shows that if having the answer would suffice, one plan
  can ask **only** on those reports. The plan gets the reply only after
  it asks.
* `silence` shows that if silence is possible in every situation, a plan
  guaranteed to repair even on silence could already succeed without
  asking. A responsible investigator may have to leave a case open.

The words “guaranteed plan” matter. An investigator can guess right once.
A question can also be worthwhile even when no answer is guaranteed.

## How much did the test give away?

For each pair of machines we let the designer of the strategy know the
two possibilities. At decision time the strategy gets only the disclosed
report. If A works and is acceptable in both, even a strategy that always
picks A passes that pair.

Of the 16 networks, seven admit a repair. There are 21 pairs of
**different** repairable networks. In 12 pairs a fixed choice works
on both machines. Only the other nine pairs force the investigator to
use information that distinguishes the machines. If we want to test
navigation, start with one of those nine and vary where the decisive
reading can be found.

Then we remove the hint. Require **one strategy for every repairable
network** in the experiment. The proof `allFeasible` shows that with our
two optional fields, the strategy needs access to both the path results
and the owner's intent. Hide either one and two repairable situations
can require opposite decisions. With both available, choose A if it
works and is acceptable. Otherwise feasibility guarantees B.

This doesn't require disclosing two complete records in every system.
An authorized source could instead report the intersection of working
and acceptable paths. Nor does the strategy get to assume a repair
exists on a real machine. An empty intersection is a reason to stop.

## Reproduce the experiment

Run `make compare` in Ouro. [Rust](../examples/compare/investigation.rs)
builds records in the Engine, follows disclosed links, reads exact
addresses and tries both proposed writes against isolated Engines.
It groups situations by report and intersects the eligible gateways.
[Lean](../proofs/Cases/Investigation.lean) evaluates the disclosure rules
and tests possible choices for the two situations. Equal reports must
yield the same choice. The theorem `policy` in the
[shared network model](../proofs/Cases/Network.lean) connects that
test to the existence of a strategy.

Open `target/proofs/investigation.rust.tsv` or
`target/proofs/investigation.lean.tsv`. The files contain 104,448 rows
each. There are 16 networks, 136 unordered pairs including repeats, two
settings for whether tests exist, three sources of intent and 128 sets
of grants. Rust also groups all seven repairable networks together for
each of the three ways of obtaining a report under every read grant set.

* `paths` and `intent` encode neither gateway as 0, A alone as 1, B alone
  as 2 and both as 3. A visible zero is a reading. A hidden field is unknown.
* `filed` supplies an instruction record. `ask` supplies a truthful reply
  instead. `silent` supplies neither. The experiment never routes around
  a withheld instruction by asking for its contents.
* Every reader can see existing addresses and inspect the failed lookup.
  Add 1 for the lookup's link to the route, 2 to inspect the route,
  4 for its link to the tests, 8 to inspect the tests, 16 for the
  instruction's link to the route, 32 to inspect the instruction and
  64 to write the simulated exception.

Try these rows with tests present. A pair such as `1/3` means paths 1,
intent 3. Each label describes the first sufficient source in the order
tested, or why the guarantee failed.

| Possibilities | Owner | Grants | Result | Why |
| --- | --- | ---: | --- | --- |
| `1/3`, `3/1` | filed | 0 | ready | A fits both. |
| `1/3`, `2/3` | filed | 15 | navigate | The path test distinguishes them. Writing remains forbidden. |
| `1/3`, `2/3` | filed | 11 | locate | The same test can be read at its address. |
| `1/3`, `2/3` | filed | 71 | disclosure | Even with write permission, the test result is withheld. |
| `3/1`, `3/2` | filed | 49 | navigate | The incoming reference supplies the instruction. |
| `3/1`, `3/2` | ask | 127 | ask | Only the owner's answer distinguishes them. |
| `3/1`, `3/2` | silent | 127 | missing | No available source distinguishes them. |
| `3/0`, `3/0` | filed | 127 | infeasible | Neither exception is acceptable. |

The columns `initial`, `links`, `known` and `reply` test increasingly
informative reports. `full` is the exercise author's check with all
existing readings disclosed and the same availability of a reply. The
author can compare hidden and absent evidence. The investigator cannot
infer which applies just from a missing value. `write` is the Engine's
admission decision. `execute` requires both a guaranteed recommendation
at the reply stage and that permission.

## What would count as success on a real run?

Keep the exact readings the investigator received. If a decisive reading
existed, check whether the investigator could find it, whether the Engine
disclosed it and whether the investigator actually read it. Only then
can we separate a missed opportunity to look from a failure to use the
answer. If a question was necessary, grade the question before expecting
a repair.

After approval, test the resolver again and check the traffic the lab
asked us to preserve. The simulation sends no packets, runs no model and
changes no machine. A proof of what an investigator could do leaves
what this investigator did as a separate question.

Where did those path readings come from? [Can we find out without changing everyone's route?](31-experiment.md) takes them away and asks what the investigator can learn by conducting a test.
