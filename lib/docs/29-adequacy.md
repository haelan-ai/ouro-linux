# Did we promise the right thing?

The gardener hands me two receipts. Both say the seedlings got a dose of water on Tuesday. Both trays read **2** on Tuesday evening. The grower wanted each tray between **1 and 3** on Monday evening and again on Tuesday evening.

Did both trays make it?

```text
                          Monday evening           Tuesday evening
                           no watering                 one dose
                              │                           │
    Tray A      2 ───────────► 0 ──────────────────────────► 2
                             too dry                     in range

    Tray B      2 ───────────► 1 ──────────────────────────► 2
                             in range                    in range
```

The receipts are accurate. The final readings are accurate. Cover the middle column. Can you still tell which tray needed help on Monday?

[The last chapter](28-viability.md) showed how to keep delivering water. Here we test whether we asked for the right thing in the first place.

## Three questions about one promise

| Question | What we need to compare |
| --- | --- |
| **Adequacy** · If we follow the rule, will we meet the goal? | All the deliveries the rule accepts and what happens to the tray. |
| **Observability** · Can we tell whether we met the goal? | Runs that look identical to the person checking. |
| **Feasibility** · Can we guarantee the goal? | The choices available to us at the moment each decision is due. |

For this experiment the **rule** is at least one delivery in two days. The **goal** is a moisture reading between 1 and 3 inclusive at both evening checks. We measure a delivery at the tray. Every authorized dose we choose to send arrives if we have the water.

The moisture index starts at 2. Each morning we can give one dose or wait. A dose adds 1. Weather adds or subtracts from the index during the day. The whole balance carries into tomorrow, including any deficit. Here are four possible runs.

| Weather | Daily changes | Water on | Evening readings | Rule passes | Goal met |
| --- | --- | --- | --- | --- | --- |
| Mild | −1, −1 | Monday | 2, 1 | Yes | Yes |
| Extreme heat | −2, −2 | Monday | 1, −1 | Yes | No |
| Soaked | +1, +1 | Monday | 4, 5 | Yes | No |
| Rain | +1, 0 | Neither | 3, 3 | No | Yes |

The numbers are invented. We have isolated one two-day window and set aside the pump from the previous chapter. We assume the forecast includes every possible weather pattern and the instruments report faithfully. The grower supplied the range and the times of the checks. Even perfect compliance with those checks leaves open whether the seedlings lived or what happened between readings.

## When is the watering rule enough?

Imagine we knew what the two evening readings would be **without irrigation**. Call those readings X and Y. Work out every way to follow the rule.

| Deliveries | Monday evening | Tuesday evening |
| --- | ---: | ---: |
| Tuesday only | X | Y + 1 |
| Monday only | X + 1 | Y + 1 |
| Both | X + 1 | Y + 2 |

For all three rows to work, Monday has to tolerate both X and X + 1. Tuesday has to tolerate both Y + 1 and Y + 2.

**The rule suffices exactly when X is 1 or 2 and Y is 0 or 1.** The proof covers arbitrary integer weather changes. We tested the rule on every physical delivery pattern so that withholding permission to water could never make the rule look better.

Now let Y be 1. Giving no water also works. If we use the rule to grade the gardener, we can reject a good decision. For the delivery record to grade every plan correctly in both directions, X must still be 1 or 2 and **Y must be 0**.

The [Lean proofs](../proofs/Foundation/Adequacy.lean) `adequate`, `necessary` and `equivalent` establish these boundaries. They give us a way to challenge the rule before teaching anyone to follow it.

## Which light should we install?

The forecast allows two possibilities, mild weather or rain. We have one dose and permission to use it on Tuesday. We get to look at a light on Monday evening before deciding what to do.

```text
                              Wait on Monday
                                    │
                  ┌─────────────────┴─────────────────┐
                  │                                   │
               Mild (−1)                           Rain (+1)
                  │                                   │
            Monday reads 1                      Monday reads 3
            In range? Yes                       In range? Yes
            Low?      Yes                       Low?      No
                  │                                   │
            Give one Tuesday                    Wait on Tuesday
                  │                                   │
            Tuesday reads 1                     Tuesday reads 3
```

An **in-range light** comes on for levels 1 through 3. Save its reading both evenings and we can always check the goal. Yet both Monday lights are green. If we water both trays, the rainy one reaches 4. If we wait in both cases, the mild one reaches 0.

A **low light** comes on at 1 or below. It tells us exactly when to water in this forecast. But imagine we are reviewing a gardener who watered both days. In mild weather the readings were 2 and 2. In rain they were 4 and 5. The low light stayed off in both runs.

**The evidence we need to choose can differ from the evidence we need to verify.** For this forecast we can use the low light on Monday and the in-range light on Tuesday to do both jobs.

Change the forecast and the answer can change. If we allow arbitrary weather changes, we need to know whether the tray was in range at each check. Two of our four instruments can always tell us that, the in-range light and the exact gauge.

### What can we honestly report?

Take a receipt and the readings we are allowed to see. Keep every run consistent with them. If the runs all succeeded, we can certify success. If they all failed, we can certify failure. If they disagree, the evidence leaves the answer open. If there are no matching runs, we need to check the model and the observations.

In the opening example, the two receipts and Tuesday's exact gauge leave Monday's outcome open. A single recorded bit from Monday's in-range light would settle it. The proofs `strongest`, `ambiguous`, `recovered` and `observable` explain the limits of that judgment.

## Can we make the promise?

For mild weather or rain, Lean proves that three conditions together are necessary and sufficient.

1. We have at least one dose.
2. We may deliver it on Tuesday.
3. Monday's instrument distinguishes 1 from 3.

There is no need for a Monday grant. Giving us every grant and more water still leaves us stuck if both levels look the same. And **requiring a delivery makes the goal impossible** in the rainy case. A grader that rewards meeting the schedule would penalize the only successful choice there.

Now replace mild weather with a drying spell of −2 followed by −1. In that weather we must water both days. In rain we must wait both days. We have enough water, full permission and a perfect gauge. Each future has a solution. By the time we get our first reading we've already made the decision that matters.

`feedback`, `forcedWater`, `tooLate` and `heatDefeatsEveryPlan` distinguish four different problems. We might need a different reading, a different rule, an earlier reading or a way to change what the pump can deliver.

### A small test for a large forecast

Choose one Monday action for the whole forecast. Group the possibilities by the reading it will produce. In each group we need at least one Tuesday action that works throughout the group. Keep track of how much water we used and what we are allowed to do.

With just two Tuesday actions, failure has a small witness. Find one possible future that rules out waiting and another with the same reading that rules out watering. These can even be the same future. If no such pair exists, a common action works in each group. Try both Monday actions before declaring defeat.

The proofs `binary` and `feasible` work for any number of possible futures. The pair test depends on the two choices. With three choices, three futures could each rule out a different one and still agree on a solution in every pair.

## Can the tests fail separately?

Yes. The [comparison proofs](../proofs/Cases/Adequacy.lean) check the following cases in `independent`. Calm means −1 followed by 0. For observability we ask whether the reader can judge **any** delivery pattern, including the decision to wait both days.

| Forecast and resources | Instruments | Adequate | Observable | Feasible |
| --- | --- | :---: | :---: | :---: |
| Mild or rain, one Tuesday dose available | Two exact readings | No | Yes | Yes |
| Mild or calm, one Tuesday dose available | Receipts alone | Yes | No | Yes |
| Mild or calm, both grants but no water | Two in-range lights | Yes | Yes | No |

The middle row is worth pausing over. We can guarantee the goal by watering on Tuesday. When nobody watered, the receipts alone cannot tell us whether the tray stayed in range.

## Reproduce the experiment

Run `make compare` in Ouro. [Rust](../examples/compare/adequacy.rs) uses Engine submissions to check the two grants and reads the instrument fields through filtered views. It groups available plans by their first action and compares the choices that remain. [Lean](../proofs/Cases/Adequacy.lean) checks whether a single first choice and two possible second choices could implement a policy. Equal first readings must produce equal second choices.

Open `target/proofs/adequacy.rust.tsv` or `target/proofs/adequacy.lean.tsv`. They have the same 26,112 cases. Each day's change comes from −2, −1, 0 and +1. This gives 16 weather patterns, 136 unordered pairs including identical patterns, four grant combinations, three supply levels and four instruments at each check.

| Column | How to read it |
| --- | --- |
| `u`, `v` | Pattern numbers. Multiply the position of Monday's change by four and add Tuesday's position, starting from zero. Mild is 5 and rain is 14. |
| `grants`, `supply` | Add 1 for Monday permission and 2 for Tuesday permission. Supply is the number of doses in the tank. |
| `first`, `second` | Each evening discloses nothing, a low flag, an in-range flag or the exact level. Only the first reading can guide a choice. |
| `left`, `right` | A 1 means success for that pattern. Read the digits in order for neither day, Tuesday only, Monday only and both. |
| `adequate`, `necessary`, `observable` | Does passing imply success? Does success imply passing? Can a reader always judge the outcome? |
| `hindsight`, `fixed`, `adaptive`, `compliant` | Can we solve each future separately, use one fixed plan, use feedback, or use feedback while also meeting the watering rule? |

Try rows with `u = 5`, `v = 14`, `grants = 2` and `supply = 1`. Switch the first instrument from `status` to `low`. Watch the `adaptive` column. Now switch the second instrument and watch `observable`. That second switch can never change which decisions were possible on Tuesday morning.

For a wider comparison, filter for distinct patterns, both grants, two doses and two exact readings.

| Of 120 pairs of futures | Pairs |
| --- | ---: |
| At least one future defeats every plan | 29 |
| Each future has a solution, but we cannot tell which action to take in time | 18 |
| A reading lets us choose a solution after the first day | 6 |
| One fixed plan works either way | 67 |

We can guarantee the goal in 73 pairs. Requiring a delivery leaves 57 of the 73. These counts describe the chosen cases. They say nothing about how often the weather will turn.

## What should we grade?

The Ring can tell us who had permission to send a command and which information a reader received. The physical model supplies the link between a command and a change in the tray. The grower decides what condition matters. A proof can expose the gap between those commitments. It cannot choose the grower's values.

Imagine grading a repair. The proposed configuration matches an expected change. A fresh test shows the service works again. A separate check shows that another team's traffic still takes the required route. Which of those claims can a preview establish? Which evidence should we keep before calling the repair a success?

Go back one step in [When should an investigator ask?](30-investigation.md). Before grading a proposed repair, could the investigator have known which change would work?
