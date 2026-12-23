# Should we use the last dose?

I'm leaving for a week. I ask you to keep watering the seedlings.
On the first morning there's one dose left in the tank. You give it
to the seedlings. That night it rains. In the morning there's one
dose in the tank again.

This happens every day I'm away. I come home to a perfect record.
The right tray got water every day. Every command was authorized.
The measurements agree with the log.

**Would you trust the same system next week?**

## The morning before we knew it would rain

Imagine a little pump that needs water in its intake to draw from a
well. Leave some water in the tank and it draws one more unit overnight,
up to a capacity of three. Empty the tank and it loses its prime. Only
rain can restart it. A shower puts one unit back into an empty tank.

```text
                              One unit this morning
                             /                     \
                     Give it now                  Wait
                          │                         │
                       Empty                 Intake stays wet
                      /     \                       │
                  Rain       Dry               Rain or dry
                   │          │                     │
 Tomorrow          1          0                     2
                   │          │                     │
              Back here   Need rain           Give one each day
                          to restart          and keep one in reserve
```

Nothing in the week's log was false. The decision used up something
the log of successful deliveries doesn't show. We lost the ability to
keep the promise on our own if it stayed dry.

These are invented rules for a small experiment. We assume a working
well, perfect readings, one decision each day, unchanged grants and
any sequence of rainy and dry nights. Nobody comes by to prime the
pump. Change any of those assumptions and we have to check the answer
again.

## What did I actually ask for?

Let's try three tests. The first two score the run we experienced.
The third asks about alternatives at the moment of each decision.

| Test | What would count as failure? |
| --- | --- |
| **Safety** | On any day we request more than one unit, or more than the tank holds. |
| **Liveness** | Some morning arrives after which the tray never gets water again. |
| **Preserving viability** | A decision leaves even one possible next morning from which no strategy can guarantee both safety and liveness. |

The controller can request zero, one or two units. The pump delivers
as much of the request as it can. An overdraw breaks the safety promise.
A request to an empty tank delivers nothing. Liveness counts water
that reaches the tray. It gives no credit for issuing a command.

For the third test, tomorrow's controller can change course. It knows
the initial level and past weather and can work out the current level.
It has to choose before learning tonight's weather. It must be able to
handle every future weather pattern, including permanent drought.

We can now derive two facts about this pump.

* **A morning is viable exactly when the tank has some water.** With
  one unit or more we can wait once, then deliver one unit every day.
  At zero, a dry spell that lasts forever defeats every strategy.
* **A decision preserves viability exactly when it leaves some water
  behind.** If it empties the tank, one dry night takes us to zero.
  If it leaves any water, the pump refills even on a dry night.

The rule about keeping a reserve came from the pump and the promise.
We never supplied it to the judge as a condition for accepting a write.

## Can each test fail on its own?

Give the controller [all four answers](27-purpose.md). It knows the
exact level, every possible next level for each command, the grower's
instruction and which commands it may issue. The grower has permission
to use all three settings. That includes two units, which this tray
cannot safely take.

| What the controller does | Safe | Water keeps arriving | Preserves viability |
| --- | :---: | :---: | :---: |
| Start at three. Give two once, then one every day. | No | Yes | Yes |
| Start at three. Wait forever. | Yes | No | Yes |
| Start at one. Give one, wait twice, then give one every day. The first night is dry. It rains on the second. | Yes | Yes | No |
| Start at one. Wait once, then give one every day, whatever the weather. | Yes | Yes | Yes |

In the third run we actually reach zero. The opening story is subtler.
With rain every night, **every morning we observe is viable**. Every
decision still risks losing the guarantee. Checking morning readings
alone would miss that distinction.

[Lean checks these runs](../proofs/Ring/Viability.lean) in `unsafeOnly`,
`idleOnly`, `riskOnly` and `lucky`. Each command goes through the
[same reference controller](../proofs/Ring/Independence.lean). The
proof checks all six modeled rules, the answers available at each
level, acceptance and the exact write. Each day uses a fresh command
slot. Water carries over between days. The proof makes no claim about
recovering a multi-day journal after a crash.

## When the third test follows from the first two

There are two ways to weaken or strengthen the question that change
the answer. Both [results in Lean](../proofs/Foundation/Viability.lean)
apply to arbitrary states, actions and disturbances in this model.

**Could things still turn out well?** On a safe run with recurring
deliveries, yes, at every point. Just take the remaining part of that
run. It supplies one successful continuation. This is `possibleAfter`.
It would be impossible to construct a third independent failure with
this meaning of viability.

**Does our strategy guarantee success whatever happens?** If it does,
it already preserves viability. Pick any morning and any disturbance
after the decision. The rest of that strategy must still succeed
against every future disturbance. Otherwise we could join the bad
future to the morning we picked and defeat the original guarantee.
This is `winningPreserves`.

The useful distinction lies between those questions. A successful run
can depend on luck. A guarantee concerns choices we can still make
when luck runs out.

## Would I be happy with that promise?

Suppose the tank is full when I leave. You wait seven days and start
watering every day when I get back. All three tests pass, even in a
drought. Lean proves this for **any finite absence** in `noDeadline`.
The controller can choose the length of the delay in advance.

If the seedlings need water sooner, I have to say so. Try “in every
pair of consecutive days, give the tray water at least once.” Now two
days without a delivery are enough evidence of failure. With one unit left,
we can wait today, let the pump refill and start watering tomorrow.
`byTomorrow` proves this stronger promise is feasible from exactly the
same starting levels. Require water **today** as well, and `lastUnit`
shows the conflict at one unit. We would need a new source of water,
help with the pump or a different promise.

Nothing here establishes how long a real seedling can survive. The
two-day window is an example of a requirement someone must justify.
In [Did we promise the right thing?](29-adequacy.md) we follow the
water into the tray and try to justify that requirement.

## Try the comparison

Run `make compare` in Ouro. Open `target/proofs/viability.rust.tsv` or
`target/proofs/viability.lean.tsv`. Read each string of digits as three
individual days followed by a fourth day that repeats forever. A one
in the rain column means a shower that night.

| Start | Commands | Rain | What to look for |
| ---: | --- | --- | --- |
| 1 | `1111` | `1111` | Daily service and a viable morning every day. Compare the row with rain `0000`. |
| 1 | `1001` | `0100` | The tank reaches zero tomorrow. A shower rescues the run, but it misses the two-day promise. |
| 3 | `0001` | `0000` | All three original tests pass. The two-day promise fails. |
| 1 | `0111` | `0000` | Waiting once secures repeated delivery even in drought. |

Four initial levels and six combinations of command and weather in
each of four positions give 5,184 cases. Of the 320 that pass all three
original tests, 192 also meet the two-day promise. The other 128
illustrate what the original promise allowed. These counts describe
this set of schedules. They give no estimate of the chance of rain.

[Lean](../proofs/Cases/Viability.lean) proves that the repeating part
reaches a fixed level within three repetitions. It proves the four
verdicts for the infinite run with any finite opening sequence.
[Rust](../examples/compare/viability.rs) reads the three command values
back from independent Engine submissions and follows each schedule
until the level and schedule position repeat. Only deliveries in the
cycle count for liveness. Rust separately finds viable levels by
repeatedly asking where it can force a safe delivery and still be able
to do it again. The comparison exercises a simulated pump.

## What belongs in Ouro?

The four questions let us describe the decision. The six checks let us
hold the controller accountable for its writes. Neither chooses the
grower's promise or makes the controller fulfill it.

I would keep the distinction between a successful run and a guarantee
in the Foundation's vocabulary. The greenhouse supplies the meaning
of delivery, the deadline and the pump behavior. We have no reason
from this experiment to add a seventh rule to every write.

We already ask a similar question during an upgrade. The new image
boots and the saved records open. If the next write changes their
format, can the previous image still recover them? The
[trial persistence rule](23-upgrades.md#what-does-the-previous-program-find-if-it-comes-back)
keeps the old checkpoint available while the candidate is on trial.
Its proof has its own assumptions. It cannot recover water a pump
has already dispensed.
