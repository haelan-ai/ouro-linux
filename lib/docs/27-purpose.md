# Can I trust it to water the right tray?

I give you one dose of water for two trays. Both can take it. The one
on the left is drier, and I ask you to water the drier tray.

You open the left valve. The log confirms that you did. A second
instrument on the supply line confirms that one dose left the tank.

**Which tray got the water?**

```text
         Before maintenance                After the hoses were swapped

         left valve ──► left tray           left valve ──► right tray
        right valve ──► right tray         right valve ──► left tray

        Command        Open left           Command        Open left
        Tank           One dose out        Tank           One dose out
        Dry tray       Watered             Dry tray       Still dry
```

Suppose I had perfect evidence of who you were, what you saw, what you
were allowed to do, which program opened the valve and exactly what it
wrote. I could still have this problem.

Where should we put the next instrument? That depends on whether you
need to choose a valve **before** watering or tell me what happened
**afterward**.

## Start with the job

For one decision, draw a boundary around everything that chooses what
to do. Call that the system. Outside it are the situations it can face
and someone who can say what would count as doing the job. We can move
the boundary. If we include the hoses, we also take responsibility for
what comes out of them.

Try building the simplest possible table. Each row is a situation. Put
a tick beside every action that would do the job in that situation.
For now, imagine we can fill in this table from outside the system.

| Situation | Open left | Open right | What the controller sees |
| --- | :---: | :---: | --- |
| Hoses straight | ✓ | | Left tray drier |
| Hoses crossed | | ✓ | Left tray drier |

Every row has a solution. The controller still cannot guarantee delivery.
It receives the same message both times. There is no column with a tick
in both rows.

Here is the first result, before introducing records, grants or the Ring.

> A controller can always do the job exactly when, for each report it
> can receive, some action works in every situation that gives that report.

The forward direction follows by looking at the action the controller
chooses. In the other direction, pick one common action for each group
of rows. That gives a policy. [Lean proves both directions](../proofs/Foundation/Purpose.lean)
in `common` for arbitrary situations, reports and actions.

An action could be a whole plan. Here we allow exactly one choice and
require a guarantee. A guess can succeed on a particular morning.
Asking a person or testing the hoses first would give us a different
decision problem. The proof establishes the existence of a policy. We
still have to implement it and check that the system follows it.

## Why do four questions keep coming up?

Where did we get the ticks? Try putting one in the table yourself.

1. **What is?** An observation identifies the drier tray.
2. **What could be?** For each valve, list where the dose could go.
   Include the possibility that no water arrives.
3. **What ought to be?** The grower says which deliveries fulfill the job.
4. **What may be done?** Check which valves this controller may operate.

Give a valve a tick if the controller may use it, we have at least one
predicted outcome and **every** predicted outcome fulfills the purpose.
An empty prediction earns no tick. Knowing a hose is blocked and having
no information about the hose call for different responses.

Now cover one answer with your hand. Can you still choose correctly?
In each row below the two jobs agree on all three remaining answers.
Each job has exactly one solution.

| Hidden answer | What stays fixed | Only left works | Only right works |
| --- | --- | --- | --- |
| What is? | Straight hoses, water the drier tray, both grants | Left is drier | Right is drier |
| What could be? | Left is drier, water the drier tray, both grants | Straight hoses | Crossed hoses |
| What ought to be? | Left is drier, straight hoses, both grants | Prioritize the left tray | Prioritize the right tray |
| What may be done? | Left is drier, straight hoses, either delivery is good | Only left granted | Only right granted |

The [omission proof](../proofs/Foundation/Purpose.lean) defeats every
policy that uses only the remaining answers. It applies to this way of
describing these jobs. If the hoses were permanently fixed, for example,
we could build that answer into the controller.

### Must the controller answer all four?

Imagine someone beside the valves doing the work above and sending you
two bits. The first says whether left works. The second says whether
right works. Pick either marked valve. If both bits are clear, report
that you cannot promise delivery.

Lean checks this policy in `picked` and `compressed`. It also proves in
`cannotExplain` that the two bits leave a question unanswered.

| What happened upstream | Left works | Right works | A useful next step |
| --- | :---: | :---: | --- |
| Both hoses work, neither grant is held | No | No | Ask the owner for access |
| Both grants are held, both hoses are blocked | No | No | Inspect the water supply |

Enough information to choose can be too little information to explain
the choice. Moving the decision upstream also moves the responsibility
for checking the answers. A message saying “left works” grants no rights.

### Would more authority help?

Suppose neither valve has a tick. Give the controller permission to
open any valve. What else did it learn about the hoses?

Keep the observations, predicted outcomes and purpose fixed. The
[proof](../proofs/Foundation/Purpose.lean) `changesChoice` shows exactly
when extra authority changes the answer. At least one of the newly
permitted valves must already have guaranteed the delivery. If several
grants together help, `oneEnough` proves that one of them suffices here.
That depends on the plumbing. A pump and a valve that have to operate
together could require two grants.

Access to a new instrument is a different experiment. It could let the
controller distinguish the two installations. That suggests a useful
question to ask before expanding authority. Which distinction would the
new observation let us make, or which already understood action would
the grant let us take?

## Is there one smallest useful view?

For a question with one correct answer, there is a simple test. Whenever
two situations have different answers, the report must tell them apart.
Nothing else needs to be disclosed to compute that answer. This is
`exactAnswer`. It says nothing about permission to disclose it.

Now let the grower sometimes accept either tray. Ask two people to
design a one-bit display.

| Grower's instruction | Does it have to be left? | Does it have to be right? |
| --- | :---: | :---: |
| Left only | Yes | No |
| Either | No | No |
| Right only | No | Yes |

The first person tells you to water left on “yes” and right otherwise.
The second tells you to water right on “yes” and left otherwise. Both
policies always work.

Could we keep just the distinctions common to both displays? The first
display groups “either” with “right only”. The second groups “either”
with “left only”. Any report that can be computed from *either display
alone* must therefore group all three instructions together. It fails.

`eitherReport` and `noCommonReduction` prove this. Two equally small
views can each do the job while revealing different things. Choosing
between them can require a decision about privacy or whose preference
wins a tie. The purpose alone leaves that choice open.

## Put the Ring back

[The original six-rule experiment](24-independence.md) checks a controller
that accepts a scalar. Use that scalar as a selector. One selects the
left valve and two selects the right. The [new experiment](../proofs/Ring/Purpose.lean)
uses the same controller, the same six checks and the actual list of
writes the controller made.

`governedFailure` proves all six checks hold for every call to that
controller. Then it exhibits the accepted write of one. Follow that
write through straight hoses and the left tray gets water. Cross the
hoses and it stays dry. The Ring experiment covers the intake and its
record. The physical connections lie outside that boundary.

| When | What we want to know | A distinction that suffices here |
| --- | --- | --- |
| Before watering | Which valve reaches the left tray? | A current inspection of the connections |
| After opening left | Did the left tray get water? | A trustworthy observation of the receiving tray for this dose |

`before` and `afterCommand` give exact conditions in the two installations.
`ledgerInsufficient` rules out **every** verifier using the command history
alone. `receiptSuffices` assumes an independent observer can identify the
destination. A tank meter alone cannot make that distinction.

Suppose the controller has an outdated drawing of the hoses. It answers
all four questions and confidently chooses left. `incompletePrediction`
reproduces this failure. The [delivery theorem](../proofs/Foundation/Purpose.lean)
makes the missing premise explicit. The actual outcome must be among
the outcomes the controller considered. Even a complete prediction is
judged against the purpose we supplied. We could have misunderstood the
grower too.

## Try the experiment

Run `make check` in Ouro. [Rust](../examples/compare/purpose.rs) tries
each valve with the public Engine under each grant pattern. It compares
the permission query with the actual attempt and an observer's reading.
The experiment reuses those eight decisions as it varies the garden.
[Lean](../proofs/Cases/Purpose.lean) computes the table independently.

There are two observations, four objectives, eight possible sets of
outcomes per valve and four grant patterns. The 2,048 rows in
`target/proofs/purpose.rust.tsv` split as follows.

| What the supplied model supports | Cases |
| --- | ---: |
| At least one permitted valve guarantees the requested delivery | 360 |
| A valve guarantees delivery, but every such valve lacks a grant | 312 |
| A successful delivery is possible, but no valve guarantees it | 960 |
| No listed outcome succeeds and at least one valve has no prediction | 192 |
| Both valves have predictions and none of the outcomes succeed | 224 |

These counts describe the cases we chose. They cannot tell us how often
hoses get crossed. For the tray and valve sets, bit 0 selects left and
bit 1 selects right. In the two outcome columns, bits 0, 1 and 2 stand
for no delivery, delivery to the left and delivery to the right. The
aims in order from zero are the drier tray, left, right and either.
The example breaks ties to the left. The last column, `enabling`, lists
the single grants that would turn a hold into a choice. Among the 312
cases where authority was the obstacle, 144 needed the left grant, 144
needed the right grant and 24 could use either. In the remaining 1,376
holds, even granting both valves could not guarantee delivery.

## What would we trust it with?

We have a reason to keep four kinds of information distinct when we
explain this decision. We have no proof that four is a universal count
or that a particular vocabulary is inevitable. The six guarantees tell
us a great deal about the command. Success depends on what we promised
and where we can observe its fulfillment.

Try changing the promise from “deliver one dose” to “keep the seedlings
alive while I am away”. Which observations would you need to repeat?
When should the system ask for help? What happens if no one answers?

Start with a smaller promise in [Should we use the last dose?](28-viability.md).
The hoses are in the right place. Now the grower has to come back tomorrow.
