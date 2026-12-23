# When do two counts make a rate?

You’re about to leave the greenhouse. The watering system says it delivered 124 drops. Is water still flowing?

Try to answer that from the number alone. You could have arrived just as the last drop fell, or hours later.

Now imagine watching the meter for two seconds. This time you see it go from 100 to 124. You have enough information to say **an average of 12 drops per second during those two seconds**. You still don’t know whether the last drop fell at the start of the interval or the end.

## Change one thing

Run `make greenhouse`. Look for “Water delivered, read by the gardener.” Imagine replacing one detail of that report at a time.

| First report | Two seconds later | What can we say about this interval? |
| --- | --- | --- |
| 100 | 124 | The average was 12 drops per second. |
| 100 | 100 from a new report | The meter counted no additional drops. |
| 100 | 100 from reading the same report again | We learned nothing about the intervening time. |
| 100 | 24 | The count went down. We need a new starting point. |
| 100 | 124 from a replacement meter | Each meter is telling us about its own history. |

These examples assume an honest cumulative count. A meter could reset and recover between reports. Two numbers can’t rule that out.

## Which part knows what?

A gardener can describe a drop. A meter can report a number. Only the part keeping track of the meter can tell us whether two reports belong together.

```text
   What does the number mean?          Where did it come from?

     delivered is a counter             Same meter and field?
                │                       Consecutive reports?
             drops.v1                   Same writer throughout?
                │                                 │
             count.v1                             │
                │                                 │
          measurement.v1                          │
                │                                 │
                └───────────┐         ┌───────────┘
                            ▼         ▼
                       Comparable counts
                              │
                       Enough time data?
                              │
                      Average per second
```

The [grower’s declaration](../examples/greenhouse/water.rs) gives a drop its meaning. The [catalog](../src/foundation/definitions/catalog.rs) follows the exact editions of the terms. A gauge of soil moisture is also a measurement. Its unit leads to a ratio. Even a gauge with a unit of count needs an explicit counter declaration before the reader can ask for this calculation.

The [Ring](../src/ring/disclosure.rs) decides whether the gardener may read the report and follow the definitions explaining that field. Only then does it return a [sample](../src/foundation/rate.rs). The sample carries the count and the declared unit. It also carries private evidence of which report came before it. The reader can use that evidence without learning a writer’s identity or the positions of other entries in the journal.

Finally, the [Foundation](../src/foundation/counter.rs) checks each neighboring pair. Time must advance by less than the chosen gap limit. A missing report, reset or break in the sequence makes the whole window unusable. With a continuous sequence we divide the total change by the total time and round once to the nearest whole event per second. Ties round up. A result too large to represent gets no numeric answer.

Try 100, 2, 124. Looking only at the endpoints would give a convincing answer. Checking the middle report catches the reset.

## What can we share?

Suppose we let visitors see a graph of the rate while keeping the count private. Every rise on that graph tells them something about the hidden report. A rule that protects the count needs to account for information we derive from it.

The portable function [`permits_rate`](../src/foundation/counter.rs) checks one condition on a proposed publication. A rate derived from a sensitive count must be at least as restricted. Passing that check gives the publisher no authority to write a record or disclose it to a particular reader. In the greenhouse, `flow` names the rate of `delivered`. The gardener queries the current report through [`Ring::rate`](../src/ring/disclosure.rs). No new public record appears.

Try imagining that the grower also marks `delivered` as sensitive. Reading the moisture percentage would still be possible. Reading the count would require an additional `Right::Sensitive` grant naming the address and `delivered`. An unauthorized reader sees the same omission on an initial read and later updates. A separate grant to track revisions can still reveal that a new report arrived.

Now take that grant away from someone who already saw both counts. A fresh query for `flow` returns no answer. They can still subtract two numbers they remember. [This test](../tests/rate.rs) checks both outcomes. The steward’s private history retains submitted values, so the sensitivity setting is unsuitable for storing secrets.

## Check the reasoning

There are two ways to present the evidence. A collector can supply a pair of consecutive reports from one instrument. The Engine can supply two readings with evidence that they were consecutive in its journal. [The proof](../proofs/Foundation/Counter.lean) shows when both ways give the same answer. A collector that groups reports from two instruments together has violated an assumption of that proof.

Run `make compare` and open `target/proofs/counter.rust.tsv` beside `target/proofs/counter.lean.tsv`. Find the two rows that start with 0 and 1 and end their intervals at 1,999,999,999 and 2,000,000,000 nanoseconds. One nanosecond changes the answer from 1 to a dash. The experiment sets its gap limit at two seconds. Reaching it breaks the window. The greenhouse demonstration uses five seconds, so its two-second interval qualifies.

The [proof guide](05-proofs.md) describes what these comparisons cover. The [writer handoff](03-ownership.md) shows where the evidence of continuity comes from.
