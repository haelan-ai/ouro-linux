# Where did the explanation come from?

The [last experiment](32-prediction.md) ended with a failed prediction. A probe reached the resolver through gateway A. The application tried the same resolver through A and failed. We handed the investigator two new explanations.

This time we give it the records.

| Attempt | Program | Transport | Name | Outcome |
| ---: | --- | --- | --- | --- |
| 1 | Probe | UDP | First | Success |
| 2 | Application | TCP | First | Failure |

The resolver and gateway stay fixed throughout the exercise. The instrument supplies conclusive results for separate attempts. A timeout would give us no verdict. Conflicting reports about a single attempt would need review first.

**Which differences could explain why these two outcomes differ?**

The name is the same. The program and transport both changed. A rule that uses only the program could fit both observations. So could a rule that uses only the transport. They make opposite predictions about an application lookup over UDP.

```text
                         Try the application over UDP
                                        │
                    ┌───────────────────┴─────────────────┐
                    │                                     │
             Group by program                     Group by transport
                    │                                     │
        The application failed last time.         UDP worked last time.
                 Predict failure.                  Predict success.
```

We can now design a test from a disagreement between explanations the investigator generated itself.

## Change one thing

The application succeeds over UDP. That rules out grouping by program alone. The one remaining minimal explanation says UDP works and TCP fails.

Before treating this as a diagnosis, try the probe over TCP.

| First name | UDP | TCP |
| --- | --- | --- |
| Probe | ① Success | ④ **Success** |
| Application | ③ Success | ② Failure |

The fourth observation overturns the transport explanation. Something more interesting has emerged. The two programs differ **on TCP**. The two transports differ **for the application**. We need both distinctions to describe these four results.

Each distinction has a pair of witnesses.

| If we omit | These attempts become indistinguishable | What they disagree about |
| --- | --- | --- |
| Program | ② and ④ | Application fails, probe succeeds on TCP |
| Transport | ② and ③ | TCP fails, UDP succeeds for the application |

The learner never received a rule about an application using TCP. It constructed the grouping from these differences. It still has no evidence about the mechanism. For example, these observations alone cannot tell us where a packet was dropped.

## The assumption hidden in a simple rule

Try the application over TCP for a **second name**. The grouping we just found predicts failure. In the exercise the lookup succeeds.

Compare this fifth observation with the second. The program and transport are identical. Now the learner can point to a pair that requires the name as well.

Why did it make the wrong prediction? Omitting the name was sufficient to explain the first four outcomes. In making a forecast it assumed that the name would continue to make no difference. Every previous lookup had used the same name. **There had been no opportunity to test that assumption.**

This is the distinction between the two forecasts in the results below.

* A minimal grouping asks what would happen **if the omitted fields made no difference**. It gives us a hypothesis to test.
* A grouping with every available field leaves a new combination open. It shows how far the evidence reaches without the extra assumption.

This matters for the operator. A plausible answer to “what should I investigate next?” can be far too weak to answer “what caused this failure?”

## How the learner works

A grouping places attempts with the same selected values together. For a deterministic explanation, every attempt in a group must have the same outcome. The [general proof](../proofs/Foundation/Discovery.lean) shows that this condition is both necessary and sufficient to construct a rule that fits the observations.

Lean enumerates the subsets of the supplied fields. Rust starts with one group and examines pairs of opposite outcomes. Whenever a candidate fails to separate a pair, Rust tries each available field that distinguishes them. Both keep every grouping that fits and loses that property if any of its fields is removed.

Minimal here means **nothing in the grouping can be dropped**. A two-field grouping and a one-field grouping can both qualify. The [DNS cases](../proofs/Cases/Discovery.lean) include an example in `differentSizes`. If two different outcomes agree on every available field, no deterministic rule in this vocabulary can fit. We may need another observation, a better instrument or a different assumption about stability.

For a consistent grouping, a forecast is definite exactly when all rules using that grouping and fitting the history agree. The proof `forced` checks this by completing the unknown entries twice, once with success and once with failure. The theorem `freshIdentifier` explains a trap. Grouping by a unique request identifier can fit the entire past and leave every new request unanswered.

## Hide one answer

How do we know whether the learner can predict an outcome it hasn't seen?

Three yes or no fields give eight combinations. Give each combination its own outcome. There are 256 possible tables. For each table the [Rust scorer](../examples/compare/discovery/validation.rs) hides one answer at a time, gives the learner the other seven and checks the forecast. Only the scorer sees the hidden answer.

A field matters to the actual table if changing just that field changes the outcome somewhere. The scorer can check this because it has all eight answers.

| Fields that matter in the complete table | Correct | Wrong | No forecast |
| ---: | ---: | ---: | ---: |
| 0 | 16 | 0 | 0 |
| 1 | 48 | 0 | 0 |
| 2 | 240 | 0 | 0 |
| 3 | 0 | 304 | 1,440 |
| **All trials** | **304** | **304** | **1,440** |

The split has an exact explanation. The [`transfer` theorem](../proofs/Foundation/Discovery.lean) holds for any finite number of Boolean fields. Assume the outcome is a stable function of those fields, that the learner has the whole vocabulary and that it has accurate observations of every combination except one. Under these conditions, **each minimal grouping predicts the missing answer correctly if and only if at least one field is irrelevant to the actual rule**.

To see why, picture a square with one corner missing. Suppose the true rule ignores the column and the candidate ignores the row.

```text
                      Left          Right

          Top           ? ─────────── a     True rule makes these equal
                                      │
                                      │     Candidate makes these equal
                                      │
          Bottom        c ─────────── b     True rule makes these equal
```

The three known answers must agree. The true rule fills the gap from the right. The candidate fills it from below. They get the same answer. If both ignore the same field they can just copy the same neighbor. In a larger table, hold all the other fields fixed to get this square.

Conversely, when every field matters, any grouping that drops one field must fail somewhere. If it fits all seven known entries, the error has only one place left to hide. Keeping every field leaves the missing combination unanswered.

The learner sees the same seven answers whether the eighth is success or failure. It cannot tell which row of the score table applies. These counts cover all possible assignments equally. They do not estimate reliability on a real network.

## What the Engine checks

In the [staged run](../examples/compare/discovery/study.rs), an instrument writes observations. A separately enrolled investigator reads the disclosed statements and files each set of predictions as a hypothesis before the next result arrives. The exercise checks that the forecast is still at the same revision afterward.

Withdraw the investigator's inspection grant for the fifth observation. Repeating discovery returns the earlier two-field explanation. The newer record still exists. The investigator has lost access to the example that disproved its prediction. A smaller view can make an explanation look stronger.

The learner receives the field vocabulary and a fixed experimental setting. It can combine those fields and find evidence against a proposed grouping. It cannot invent a missing instrument, establish that the vocabulary is complete or infer physical causation. This study runs offline. It sends no DNS queries and makes no changes to the live operator.

## Reproduce the results

Run `make compare` from Ouro. The staged run and scoring assertions execute during the discovery comparison. The two implementations produce `target/proofs/discovery.lean.tsv` and `target/proofs/discovery.rust.tsv`.

Add 1 for application, 2 for TCP and 4 for the second name. The eight positions run from 0 through 7 in that order. In `reports`, a dot means no conclusive observation. The field selection `menu` uses the same bits to say which distinctions the learner may consider. A grouping numbered 0 treats all attempts alike.

| Reports | Menu | Minimal rules | Full |
| --- | ---: | --- | --- |
| `Y.......` | 7 | `0=YYYYYYYY` | `Y???????` |
| `Y..N....` | 7 | `1=YNYNYNYN,2=YYNNYYNN` | `Y??N????` |
| `YY.N....` | 7 | `2=YYNNYYNN` | `YY?N????` |
| `YYYN....` | 7 | `3=YYYNYYYN` | `YYYN????` |
| `YYYN...Y` | 7 | `7=YYYN???Y` | `YYYN???Y` |
| `YYYN....` | 1 | `-` | `-` |

Read `3=YYYNYYYN` as a rule using program and transport. It predicts failure for the application on TCP for either name. A question mark leaves a combination open. A dash means that the available fields cannot explain the observations. The full comparison covers 6,561 histories across eight field selections, or 52,488 cases.

When the operator proposes a repair, which difference between the test and the real application is it assuming it can ignore?

[What do we need to observe?](34-distinction.md) repeats a lookup with every field we know how to compare held fixed. The result changes.
