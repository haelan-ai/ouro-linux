# What do we need to observe?

Try the lookup again. The [previous investigator](33-discovery.md) can compare the program, transport and name. It sees three distinct attempts.

| Attempt | Program | Transport | Name | Resolver | Outcome |
| ---: | --- | --- | --- | --- | --- |
| 1 | Application | TCP | First | 1.1.1.1 | Success |
| 2 | Application | TCP | First | 1.1.1.1 | Failure |
| 3 | Application | TCP | First | 1.1.1.1 | Success |

Suppose someone tells us to give the investigator more time to think. What calculation on the four input columns could give a different answer for attempt 2?

**None.** A rule using those inputs alone must give the same answer for all three attempts. A more elaborate description computed from those same values has the same limitation.

That gives us a useful question before we know which instrument to ask.

> What could we have observed before the result that would distinguish attempt 2 from both 1 and 3?

The question names two pairs. A candidate observation that distinguishes 1 from 2 but groups 2 with 3 leaves one failure unexplained. The [`separates` theorem](../proofs/Foundation/Distinction.lean) says that separating every such pair is necessary and sufficient to fit the history with a deterministic rule.

## Is the investigator mechanistic?

The investigator here follows a fixed procedure. It compares records, identifies those pairs, tries the distinctions the instruments offer and checks what each surviving rule predicts. The same disclosed inputs produce the same result. No model supplies a diagnosis.

That is different from explaining the mechanism of a failure. A network namespace might predict the outcome perfectly. We still haven't shown what happened to a packet.

There are other limits to the initial finding. We assumed accurate observations of separate events and a stable deterministic relationship. A faulty instrument, a changing system or a genuinely variable outcome could also explain the table. Two writers disagreeing about **one** event raise a [different question](32-prediction.md). A timeout by itself supplies no conclusive negative in this exercise.

## A question can be precise before we can name the instrument

Unlike the earlier exercise, we no longer assume the selected route is fixed. Suppose the system offers two comparisons taken at the start of each lookup.

* Did the attempts select the same route?
* Did they run in the same network namespace?

Consider two possible machines. On one, only attempt 2 took a different route. All three used the same namespace. On the other, all three took the same route and only attempt 2 used a different namespace. Their initial tables are identical. The [`noChoice` proof](../proofs/Cases/Distinction.lean) shows why a procedure given that table alone cannot always pick the useful instrument on its first try.

The procedure can specify what evidence would help. Someone still has to provide a way to measure it. A model or a person could suggest a new distinction here. We can test the suggestion by the same rule regardless of who made it.

## Make the explanations disagree

Now suppose **both** comparisons distinguish attempt 2 from the others. We can represent the history with local labels. Each column starts a new set of labels. Equal labels within a column mean the instrument reported the same value.

| Attempt | Route | Namespace | Outcome |
| ---: | ---: | ---: | --- |
| 1 | 0 | 0 | Success |
| 2 | 1 | 1 | Failure |
| 3 | 0 | 0 | Success |
| 4 | 0 | 1 | Withheld |

The fourth attempt takes the earlier successful route in the namespace of the failed lookup. The investigator has its input comparisons before seeing any answer.

```text
                           Attempt 4
                          ╱         ╲
                Same route           Same namespace
                  as 1 and 3            as 2
                     │                    │
               Predict success      Predict failure

            Has this combination occurred before?
                               │
                              No
```

| Fourth verdict | Rule using route alone | Rule using namespace alone | Rule using both |
| --- | --- | --- | --- |
| Success | Still fits | Refuted | Still fits |
| Failure | Refuted | Still fits | Still fits |

The combined rule had no forecast for this new combination. It earns no prediction credit for fitting the result afterward. The [`refuted` theorem](../proofs/Foundation/Distinction.lean) shows exactly when adding a verdict breaks an earlier grouping. The [`fourth` example](../proofs/Cases/Distinction.lean) checks both branches.

The exercise supplies that fourth combination. Actually arranging it could change the system or disclose the query. Evaluating a forecast carries no permission to conduct the [experiment](31-experiment.md).

## What needs to be disclosed?

The instrument knows the private route and namespace values. The investigator receives only authorized comparisons. The [`sameFit` and `samePrediction` proofs](../proofs/Foundation/Distinction.lean) show why this works. Renaming values in a way that preserves equality preserves the fit and the forecast in this model.

Equality itself discloses information. Knowing that two attempts used the same namespace might reveal a relationship. In the [Engine exercise](../examples/compare/distinction/study.rs) each instrument publishes two separately readable observation records. One compares earlier attempts with one another. The other compares the current attempt with those earlier attempts.

The exercise changes a withheld comparison, grants inspection, withdraws it and expires the observations. Withdrawing access changes what a fresh review may use. It cannot erase what the reader already learned.

**When can we stop asking?** Suppose the rule needs both route and namespace. The current route differs from every previous route. No namespace comparison could make a previous attempt match both fields. The investigator can stop with “no previous match.” If a match is still possible and the missing field can take a fresh value, the information so far permits both a match and a new combination. See `stop` and `needComparison` in the [proof](../proofs/Foundation/Distinction.lean).

Two shortcuts would make this look too easy. A unique attempt ID distinguishes every past pair and leaves every new attempt unmatched. Copying the outcome into a field would fit the history perfectly. The [`leakage` proof](../proofs/Foundation/Distinction.lean) shows why fitting a history cannot establish that the input was available before the outcome. The harness supplies the order and assumes faithful comparisons for the same four attempts.

## Reproduce the comparison

Run `make compare` in Ouro. The results are in `target/proofs/distinction.lean.tsv` and `target/proofs/distinction.rust.tsv`. Lean groups attempts by their selected values. [Rust](../examples/compare/distinction.rs) works directly with pairwise comparisons. With all comparisons visible, a separate scoring step supplies each possible fourth verdict and rechecks the grouping against the original values.

There are eight possible sequences of three verdicts, 15 equality patterns per instrument and four independent choices each for past and current access. That gives 28,800 cases. The first five columns are inputs for the exercise author. The investigator only gets the comparisons its view permits.

| Reports | Route | Space | Past | Current | Gaps | Rules | Full |
| --- | --- | --- | ---: | ---: | ---: | --- | --- |
| YNY | 0100 | 0101 | 0 | 0 | 5 | `-` | `-` |
| YNY | 0100 | 0101 | 3 | 0 | 5 | `1=ask1,2=ask2` | `ask3` |
| YNY | 0100 | 0101 | 3 | 1 | 5 | `1=Y,2=ask2` | `ask2` |
| YNY | 0100 | 0101 | 3 | 3 | 5 | `1=Y,2=N` | `?` |
| YNY | 0110 | 0010 | 3 | 3 | 5 | `3=Y` | `Y` |
| YNY | 0112 | 0010 | 3 | 1 | 5 | `3=?` | `?` |

* `route` and `space` give the instrument patterns in attempt order. For example, `0100` groups 1, 3 and 4 together.
* For `past`, `current` and the rules, use 1 for route, 2 for namespace, 3 for both and 0 for neither.
* For `gaps`, add 1 for attempts 1 and 2, 2 for 1 and 3, and 4 for 2 and 3. All rows shown have opposite outcomes on the first and last pairs.
* `rules` lists every minimal grouping that fits. `full` uses all instruments with disclosed historical comparisons. A dash means the available groupings cannot fit the history.
* `ask2` identifies a missing namespace comparison. It sends no request. `?` means that no previous attempt matches the known part of this grouping. `Y` and `N` are conditional forecasts.

Read the last two rows together. Both instruments are necessary in this history. In the last row the fourth route is new. Even without the current namespace comparison we know there can be no match.
