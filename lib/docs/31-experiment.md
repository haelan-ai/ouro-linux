# Can we find out without changing everyone's route?

You need to reach the resolver at `1.1.1.1`. The lab route includes that address. A lookup through the lab gateway timed out. Two other gateways, A and B, both answer on the local network. The lab allows a host exception through either one.

Which gateway would you recommend?

```text
                        What you can already see       What you want to know
                         Current     A and B            DNS via A   DNS via B
                         lookup      answer ARP
       West              timeout        yes                ✓           ×
       East              timeout        yes                ×           ✓
```

These are two of the machines from [the previous experiment](30-investigation.md). The right columns are the exercise author's answer key. Cover them. Knowing which neighbor answers on the local link leaves you with the same question about DNS.

In that experiment we sometimes handed the investigator an existing record of both path tests. **Where would that record come from?**

## Three ways to learn something

| Operation | What the investigator does | What would make the result useful |
| --- | --- | --- |
| Observe | Read an earlier result. | It describes the same resolver, path and conditions that matter now. |
| Probe | Send a query through A with the shared table untouched. | The query takes the path that the proposed exception would use. |
| Intervene | Install the exception in a trial table and run the lookup there. | The trial exercises the relevant forwarding behavior and leaves other traffic alone. |

Suppose we already have an up-to-date result for A. Use it. Otherwise, if the application would use the same path as a directed probe, that probe can tell us just as much as a trial. Suppose instead that the application follows a routing rule that the probe bypasses. Now installing the rule in a representative private table may be the only informative test available.

Two questions decide whether a trial helps. **Whose traffic can it affect?** And **would the result carry over to the application?** Perfect isolation can still give us a misleading result if the trial uses a different network policy.

The experiment varies these assumptions independently. It models the tools we would need. It gives no running system a new way to send packets or change a route.

## When to stop

Imagine an ideal test of A. The instrument can tell us conclusively whether the resolver works on that path. It returns **yes** in West and **no** in East. With those two possibilities alone, either answer settles the choice.

Now allow a reply to get lost. A genuine answer from A still distinguishes West from East. Silence is possible on both machines.

```text
  Same starting report
          │
       Test A
          ├── Answer from A ──► Only West remains. Recommend A.
          └── Silence ────────► West and East both remain.
                                      │
                                   Test B
                                      ├── Answer from B ──► Recommend B.
                                      └── Silence ────────► Still open.
```

A timeout tells us that a reply didn't arrive by the deadline. Even if every attempt so far timed out, the missing replies could have come from either machine. We can have a useful test without a guarantee that it will settle the question.

[The general proof](../proofs/Foundation/Experiment.lean) allows the next test to depend on everything learned so far. A plan must terminate, have permission for each test, preserve the protected state and choose a suitable repair for every possible reply. There is no fixed call limit.

For **two** individually repairable situations with no common repair, `criterion` gives an exact test. A guaranteed plan exists if the initial reports differ or there is a test safe and authorized in both situations whose possible replies have no overlap.

Why can't a longer plan always do better? Start with identical reports. If every available test has a reply in common, follow that reply in both situations. The investigator sees the same thing and chooses the same next test. Repeat until the plan stops. It gives the same recommendation on both machines, so one recommendation fails.

This argument assumes stable situations and that each common reply remains possible on every repetition. A test that alters the next test's possible results, a delivery guarantee after some number of attempts or a probability of success would present a different problem. The theorem concerns a guarantee. It says nothing about the likelihood of learning something on the next try.

## The hint that made the exercise easier

Why would a conclusive **no** for A justify picking B? Because we told the strategy designer that the machine had to be West or East. What if both paths are broken?

Remove the pair and the promise that a repair exists. There are 16 combinations of working and acceptable gateways. Give the investigator the owner's instruction, permission to probe both paths and a conclusive instrument that follows the application path. Give it no earlier measurements.

1. Consider only the gateways the owner accepts.
2. Test the first candidate. Stop on a positive result.
3. On a conclusive negative, try the next candidate if one remains.
4. When every acceptable candidate has been ruled out, report that neither exception meets the requirements.

[Lean](../proofs/Cases/Experiment.lean) proves in `allNetworks` that this strategy works throughout the model. In `oneProbe` even choosing which single path to test based on the instruction cannot guarantee success. When the owner allows both, the untested path might be the only repair or it might fail as well.

[The Rust experiment](../examples/compare/experiment.rs) runs the same strategy across all 16 combinations. Four need no test because the owner accepts neither exception. Ten need one test. Two need both. In a separate check, an inconclusive reading leaves the question open. “Neither exception works” requires evidence of its own.

## What does undo promise?

Suppose the investigator saves the old route, writes A, runs a lookup and restores the old route. Stop it immediately after the write.

```text
                           Before       At interruption      After a clean undo
  Edit shared table        lab              A                  lab, newer revision
  Edit private table       lab              lab                lab, same revision
```

The table shows the route used by everyone else. In the first row a later undo can succeed, yet another program could already have sent a packet through A. Permission to perform the first edit also tells us nothing about permission to undo it later.

[The trial fixture](../examples/compare/experiment/trial.rs) submits versioned edits through the Engine. It interrupts cleanup, revokes the writer's grant and lets a newer edit arrive before the undo. The Engine refuses the revoked writer and rejects the stale revision. Those are useful protections. Either refusal can prevent a compensating edit from restoring the original value.

For the private trial we can make a stronger, narrower promise.

> At every stopping point, the shared route is the same as it would have been with the same independent outside edits and no experiment.

[The proof](../proofs/Cases/Experiment.lean) checks that promise in `isolated`. An outside edit should survive. Restoring the snapshot from the start of the investigation could erase that edit. The `sent` theorem also shows the limit of the promise. Restoring both route choices leaves the send count higher. The query, any disclosure to the resolver and the history of the experiment have consequences of their own.

Here private and shared tables are separate records in memory. The proof concerns the modeled route, and Rust checks the record and its revision. Neither establishes kernel isolation, cleanup after a real crash, DNS reachability or permission to disclose a particular query.

## Reproduce the comparison

Run `make compare` in Ouro. Open `target/proofs/experiment.lean.tsv` and `target/proofs/experiment.rust.tsv`. Lean tests for disjoint replies. Rust enumerates all eight ways of choosing one of two gateways from three possible replies. It checks each choice in every situation that could produce the reply.

There are nine pairs that require different recommendations, 64 grant sets, two probe behaviors, three trial arrangements and two delivery conditions. That makes 6,912 rows. For each pair the strategy designer knows the two possibilities. The investigator sees only its observations and test replies.

| Grants | What is available | Pairs with a guaranteed recommendation out of nine |
| ---: | --- | ---: |
| 0 | Current symptoms only | 0 |
| 1 | Earlier results for both paths | 8 |
| 3 | Earlier results and the lab instruction | 9 |
| 12 | Permission to run both probes with their results withheld | 0 |
| 20 | A conclusive probe through A | 6 |
| 28 | Conclusive probes through either gateway | 8 |
| 28 | Both probes can lose their replies | 0 |
| 48 | A representative private trial | 8 |
| 48 | A private trial with unrelated forwarding behavior | 0 |
| 48 | A representative trial that edits the shared route | 0 |

The ninth pair for the two ideal probes has two working gateways on both machines. One owner accepts only A and the other only B. No path test can answer a question about the owner's intent.

To reproduce a grant set, add 1 for reading past path results, 2 for reading the instruction, 4 or 8 for operating probe A or B, 16 for reading test results and 32 for operating the trial route. The trial grant applies to the address selected for that exercise. It carries no approval to install a permanent repair.

* `matched` says whether the probe represents the proposed path. A mismatched probe can give either answer. Trial arrangements are `isolated` for a representative private table, `different` for an unrepresentative private table and `shared` for an in-place edit.
* The reply columns show the possible readings in the first and second situations separated by a slash. `Y/N` distinguishes them. `?Y/?` means a positive reply settles the choice while silence leaves it open. `N` is an explicit negative available to the ideal instrument. `?` means no usable verdict. `denied` means no permission to launch that test.
* `protected` applies to the trial route. `guaranteed` says whether at least one allowed strategy guarantees a suitable recommendation. `first` lists the first sufficient option in table order, with `open` when none guarantees an answer. The table includes hypothetical outcomes of unsafe trials so the author can see what the safety check excludes.

If a trial leaves every route unchanged but sends a private name to a new resolver, which promise did it keep? What else would you need to protect before authorizing it?

We also assumed we knew when a probe represented the application. [What would prove us wrong?](32-prediction.md) follows what happens when that assumption fails.
