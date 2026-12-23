# What would prove us wrong?

A DNS probe through gateway A gets an answer. The investigator recommends A. The application tries the same resolver through A and fails.

Did the probe lie?

Both readings could be accurate. A routing rule might treat the probe and the application differently. The investigator made a prediction without realizing it.

> If the probe succeeds through A, the application will succeed through A too.

Writing that sentence down **before** the trial changes what we can learn from it. We can name the expectation that failed. We can also ask what the revised explanation predicts about something we haven't tried.

## The missing possibility

Keep the lab's `1.0.0.0/8` route and the user's choice of `1.1.1.1`. As in [the previous experiment](31-experiment.md), the owner permits a host exception for `1.1.1.1/32` through either A or B. Here the investigator starts with two explanations.

| Explanation | Probe via A | Application via A | Application via B |
| --- | --- | --- | --- |
| Only A works | Yes | Yes | No |
| Only B works | No | No | Yes |

The positive probe rules out the second row. Every remaining explanation recommends A. Now a representative private trial reports a **conclusive failure** through A. There are no rows left.

That last step matters. The trial challenged the one explanation we had left. It gave us no answer about B. Even the conclusion “neither route works” needs an explanation that fits the evidence.

The [Lean example](../proofs/Cases/Prediction.lean) calls this `wrong`. It gives the exercise author a machine where the probe works through A and the application works only through B. The investigator can follow every elimination correctly and still recommend the wrong route. The real machine was missing from the original list.

There are two reasons to run a test. **Disagreement** tells us where a result could choose between explanations. **Agreement** tells us where a surprising result could challenge an assumption they all share. After the first probe there is no disagreement at all. Testing the application through A is still valuable because the recommendation depends on it working.

## What would we try next?

Add two possibilities. Perhaps the application can use only B. Perhaps neither gateway works for the application. Both allow a positive probe through A and both predict a failed probe through B. Replaying the first two observations keeps both possibilities alive.

```text
  Observations already made                 A new prediction to test

  Probe A       Application A               Application B
     ✓                ×            ┌──────► succeeds    Only B works for the application
                                   │
                          both fit ┤
                                   │
                                   └──────► fails       Neither works for the application
```

A second probe might be cheap. Even a perfect answer from either probe leaves the same two possibilities. Only the application trial through B can separate them with the available tests. A timeout leaves both possibilities open.

| What the instruments report about that trial | What the investigator can say |
| --- | --- |
| Both report success | Recommend the host exception through B under the revised assumptions. |
| Both report an explicit failure | Neither proposed exception works under those assumptions. |
| No verdict arrives | The choice remains open. |
| One reports success and one reports failure for the same event | The reports conflict. Withhold judgment and examine the instruments. |

In this simulation the instrument can give an explicit negative verdict. A real DNS timeout establishes only that the observer saw no answer by its deadline. A later retry is a different event. Its success need not contradict the earlier report.

The [Rust experiment](../examples/compare/prediction.rs) runs this sequence in stages. The exercise author supplies the extra explanations. Replaying old evidence tests their consistency. **They earn no credit for predicting the old results.** The experiment files their predictions for the new trial before either writer reports its outcome.

## How much does a good record tell us?

Suppose an investigator has predicted every lookup correctly so far. Does this settle what will happen through a gateway it has never tested?

Take its prediction rule. Make a second rule that gives exactly the same answers except on that new test, where it gives the opposite answer. Both fit the entire history. If we admit arbitrary rules, the history cannot choose between them. This is the `hindsight` theorem for deterministic yes or no answers.

There is an even easier way to avoid ever being wrong. Allow every outcome on every test. The theorem `unfalsifiable` shows that these are exactly the explanations that survive every possible history. Counting how often an explanation survived would reward saying nothing.

A useful review of an investigation can ask three separate questions.

1. **What did you predict?** Identify the exact forecast and a result that would have contradicted it.
2. **What did you learn?** Identify the observation that ruled out an explanation. Keep the original miss visible when revising the explanation.
3. **What remains uncertain?** State which alternatives survived, which tests can separate them and which decisions they agree on.

## The same repair can have different causes

Consider two machines. On one, a local rule blocks B. On the other, a fault farther upstream blocks B. Both the probe and the application succeed on A and fail on B on both machines.

With these instruments, every possible sequence of replies on one machine is also possible on the other. Choosing the next test based on the last reply cannot guarantee a diagnosis. A would still work on both machines. An investigator can recommend A and leave the location of the fault unresolved.

The [general proofs](../proofs/Foundation/Prediction.lean) make the assumptions explicit.

* `falsified` requires an incompatible observation for every discarded explanation. `replay` shows that filtering in stages gives the same answer as checking all the evidence at once while the predictions stay fixed. If a reading is withdrawn, `withdrawal` shows why a discarded explanation can become possible again.
* `challenge` characterizes an outcome that would eliminate every survivor. The [DNS example](../proofs/Cases/Prediction.lean) proves in `informative` when either conclusive outcome would eliminate some explanations and keep others.
* `exhausted` rules out drawing a conclusion from an empty set. `sound` requires both a true explanation among the candidates and observations consistent with it. Agreement between writers alone cannot establish either premise.
* `indistinguishable` and `noDiagnosis` describe the limit of the available tests. The [DNS proofs](../proofs/Cases/Prediction.lean) check both the common repair and the one useful new test in the earlier example.

## What Ouro can check

The [trial harness](../examples/compare/prediction/trial.rs) creates a fresh Engine for each simulated run. It files a versioned hypothesis with one field per test. Only then can two separately enrolled writers submit observations. All three accepted writes occur at the same clock tick. The order comes from the sequence of accepted changes.

At review the Ring must disclose the same fields at the same revisions. Rewriting a forecast or reading with identical values, substituting a reading from another Engine, revoking inspection or letting a reading expire prevents that review. This does not turn an unavailable reading into a negative verdict.

In Lean, `noBackfill`, `exactPair` and `timeCannotCreateCredit` assume a fixed boundary between statements on file before the trial and reports obtained afterward. Adding later statements cannot put a new hypothesis on the earlier list. The experiment supplies that boundary. It cannot establish when a person first knew the answer.

This is an offline study of the existing Foundation. The harness supplies the meaning of each test, a stable simulated machine and the rules for evaluating the answers. No packets are sent. No repair is applied. The running operator has no new behavior.

## Reproduce the comparison

Run `make compare` in Ouro. Compare `target/proofs/prediction.lean.tsv` with `target/proofs/prediction.rust.tsv`. Lean filters lists of explanations against histories. Rust reads the forecast and both reports through the Ring and intersects sets of matching predictions.

There are four tests in order, probe A, probe B, application A and application B. Each can be untried (`.`), inconclusive (`?`), positive (`Y`), explicitly negative (`N`) or disputed (`!`). The two writers report on the same event for each test. This gives 625 histories. Each is evaluated against all 63 nonempty starting sets from the table below, for 39,375 comparisons. These are alternative starting assumptions about the same evidence. They are not independent field trials.

| Bit | Explanation | Probe A | Probe B | Application A | Application B |
| ---: | --- | --- | --- | --- | --- |
| 1 | B blocked locally | Y | N | Y | N |
| 2 | B blocked upstream | Y | N | Y | N |
| 4 | Only B works | N | Y | N | Y |
| 8 | Probe uses A, application uses B | Y | N | N | Y |
| 16 | Probe uses A, application cannot use either | Y | N | N | N |
| 32 | Both work | Y | Y | Y | Y |

Add the bits for `prior` and `survivors`. A common repair contributes 1 for A or 2 for B. The `tests` column adds 1, 2, 4 or 8 in test order when the surviving predictions disagree. It tells us where a conclusive answer would teach us something. Permission, safety and delivery still need the [separate experiment checks](31-experiment.md).

For each test still awaiting a conclusive answer, `challenges` shows the verdict that would rule out **all** survivors. A dot means the test already has a verdict or the survivors disagree about its answer.

| Reports | Prior | Decision | Survivors | Repairs | Tests | Challenges |
| --- | ---: | --- | ---: | ---: | ---: | --- |
| `Y...` | 5 | recommend | 1 | 1 | 0 | `.YNY` |
| `Y.N.` | 5 | reopen | 0 | – | – | – |
| `Y.N.` | 29 | open | 24 | 0 | 8 | `.Y..` |
| `Y.N?` | 29 | open | 24 | 0 | 8 | `.Y..` |
| `Y.NY` | 29 | recommend | 8 | 2 | 0 | `.Y..` |
| `Y.NN` | 29 | neither | 16 | 0 | 0 | `.Y..` |
| `Y.N!` | 29 | disputed | – | – | – | – |
| `YNYN` | 63 | recommend | 3 | 1 | 0 | `....` |

Read the first two rows together. In the first, zero tests distinguish the survivors because only one explanation remains. The third character of `.YNY` warns that an application failure through A would overturn that explanation. That is precisely the observation in the second row.

Across the table, 5,840 cases have at least one survivor and no remaining disagreement. In 5,664 of those cases an outstanding test could still overturn every surviving explanation. The counts describe the exercise we constructed. They say nothing about how often this happens on a running machine.

We supplied the two replacement explanations ourselves. [Where did the explanation come from?](33-discovery.md) asks the investigator to construct its own.
