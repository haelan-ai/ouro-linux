# Why these six rules?

Imagine a greenhouse where a meter can report three water levels. Zero
means empty, one means low and two means full. A gardener finds two
identical entries in the log. Did the meter take two readings? Did
somebody copy one reading twice? Was the meter even connected?

The number alone cannot settle any of that. Before asking whether the
system did the right thing, we need to say what we expect to be able to
tell about the event.

## Take one rule away

Give the meter a description, a writer and a way to report a reading. A
writer can act for someone else. Everyone in that chain needs permission.
An accepted report should produce exactly one write. A refusal should
produce none.

Imagine watching one attempt from outside. You see which program starts,
which settings it uses, the request, the answer and the actual writes.
Later you can compare what you saw with what the machine recorded.
Without that independent observation, a machine that left something out
of its own log could appear to have a perfect history.

We built six variations of this machine in Lean. Each one gives us a
specific reason to ask for one of the Ring's guarantees.

| Rule | What changes in the experiment | What a reader might miss |
| --- | --- | --- |
| 1. Each part describes itself | The meter accepts three even though its approved description ends at two. | The reader has no agreed meaning for the value. |
| 2. Each part holds only what it was given | The running policy adds someone to the list of grantees. The meter writes for that person. | A valid value can come from an unauthorized request. |
| 3. There is one way in | The machine delivers a single acceptance twice and logs both writes accurately. | A complete account can describe a duplicate perfectly. |
| 4. Everything is a record | The machine records the decision and all writes with their causes, but omits the settings it started with. | The reader can see who asked and still lack the policy needed to replay the decision. |
| 5. What runs is measured | The measurement names the approved program. A different program runs and gives the same answers. | Correct answers alone cannot identify what ran. |
| 6. Everything is traceable | The machine records every decision and write but drops the link to the request. | A refusal survives without a way to tell whose request it was. |

Open [the experiment](../proofs/Ring/Independence.lean) at `Holds` to see
what we actually check. `correct` establishes that one machine can
satisfy all six. For each alternative, `others` proves the remaining five
for **every** call in the model. `fails` supplies one call that breaks
the omitted rule. Together they establish `independent`.

## Necessary for what?

Suppose the grower asks for a narrower guarantee.

> Each call writes at most one value. Every value written is in range
> and everyone responsible has permission to write it.

The theorem `minimum` considers every selection of the six checks. A
selection guarantees this property for all the modeled machines exactly
when it includes rules 1, 2 and 3. A machine could keep this promise and
leave us unable to explain a refusal. The grower has to ask for that
explanation too.

Even a machine that passes all six could report a full reservoir while
the plants go thirsty. To test that possibility we would need evidence
about the plants and the delivery of water. The meter experiment stops
at the write.

[Follow a write through two different installations](27-purpose.md#put-the-ring-back)
to see a controller meet all six guarantees and miss the intended tray.

## Where the rules overlap

There is a choice hidden in the phrase “one way in.” The experiment
checks that the installed judge accounts for the answer and the exact
writes. That judge might have been given the wrong policy.

Now require the installed policy to match the approved policy. The
[judge](../proofs/Ring/Enforcement.lean) already checks the value and
the complete chain of authority. Under that assumption, `bound_intake`
proves the first two checks follow from the third. Two questions can
matter independently to a person even when one mechanism answers both.

## What the experiment assumes

Each attempt starts with one enrolled writer, one claim and the same
revision. The caller, delegates, value, expected revision, label and cause
can vary. We trust the observer, the identity of the caller, the original
policy and the ability to compare program measurements. A number stands
for a program measurement. The proof does not check a physical instrument
or calculate a digest.

The experiment checks the effects of the intake. A second route producing
identical effects would be invisible to this observer. Self-description
here covers the value range. Traceability covers the decision and its
writes in one attempt. The result establishes independence for these
precise checks. It leaves open whether a different system, a longer
history or a different objective would need the same set.

Run `make proofs` and follow [the proof guide](05-proofs.md) to inspect the
assumptions Lean used.
