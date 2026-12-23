# What did I just approve?

The note on an orchid tray says **east bench**. You walk over to the
north bench, find the tray there and write a correction. Before you hand
it in, the gardener moves the tray to the west bench and updates the note.

You both have permission to change the note. You both saw what you
reported. Which bench will the next person walk to?

If we accept the last correction to arrive, they'll go north. What got
lost was the fact that you were correcting **east**. Nobody asked you
whether to replace **west**.

Try `make greenhouse`. Follow the two corrections in
[the tray exercise](../examples/greenhouse/tray.rs). The gardener hands
in the first one. Yours arrives with the version of the note you saw.
The Engine refuses it. The visitor sees west.

## What does a yes belong to?

It helps to separate three decisions.

| Question | Who can answer it? |
| --- | --- |
| Is this the change I meant to make? | The person reviewing the proposed edit |
| May this person make it here? | The Ring, using current evidence of authority |
| Can these settings take effect together? | The owners judging their settings and the Engine checking the whole batch |

Suppose you have two windows open. One suggests opening a vent a little
and the other suggests opening it all the way. A button that sends
“yes, open this vent” leaves the receiver guessing which suggestion you
saw. A button that returns a single-use reference to the displayed review
lets the receiver retrieve one particular change.

```text
destination + original reading + proposed edit
                      │
                   Review ───────────► preview
                      │                  │
                      │◄────── confirm this one
                      ▼
                   Approved
                      │
                 submit once
                      │
         check authority and original reading
                      │
                ask the owners
                      │
         check the whole batch under one lock
                      │
              publish or refuse
```

The [client review](../src/client/review.rs) owns the inputs used to
draw the preview. You can read the preview repeatedly. In Rust,
`approve(self)` consumes the review. `submit(self, ...)` consumes the
decision. The compiler rejects a second use. Closing the window can
discard the review without sending anything.

A lost reply leaves another question open. Did the change take effect?
The decision has already been spent. Look for the result before deciding
whether to prepare another edit. [Following a submission](18-submissions.md)
explains why a timeout alone cannot answer that question.

## What if two owners say yes?

The orchid room calls for a vent opening of 10 percent. The sunflower
room calls for 20 percent. Both owners agree. A list with two yeses
would still look right if someone exchanged the settings.

[The Engine](../src/engine/admission.rs) takes each proposal address
together with its candidate. It can look up the candidate to ask the
owner a question. At the last check the host can accept or refuse each
pair. The only values the public method can return for installation are
the original pairs, in order. A single refusal drops all of them.

Read [the Ring's configuration check](../src/ring/admission.rs) for
the in-memory path. The Ring checks the gardener's grants and validates
each record. When owners answer asynchronously, the host must also keep
track of which owners, settings, questions and replies were involved.
It checks them again under the same exclusive access that publishes the
result. [Which change took effect?](14-live.md) follows the evidence
that remains.

## What have we established?

[The Lean model](../proofs/Client/Review.lean) separates the two moments
when something can go wrong.

* **Before submission** a different destination, an obsolete parent or
  missing authority blocks the edit. The model includes an example of
  how silently substituting the latest parent defeats that check. Taking
  one handle leaves other reviews alone.
* **Before publication** every installed document must correspond to
  the affirmative answer for that exact question and revision. With
  distinct questions, unchanged evidence and every answer present and
  affirmative, the whole nonempty batch succeeds.

Run `make compare` and read `target/proofs/review.rust.tsv`. The
[experiment](../examples/compare/review.rs) varies both votes, the order
of the rooms, an exchange of questions, an edit to the current settings
and a replacement of the first answer. Cases 3 and 7 are the two
successful rows. Only their order differs.

The model assumes a trustworthy association between a revision and
its contents. It also assumes the host authenticates the caller and
holds exclusive access for the final check and publication. Agreement
on these 64 cases tests the implementation against that model. A proof
about the model cannot establish that a screen told the truth, that
someone read it or that a physical vent moved.

Continue to [Did the gardener need to ask twice?](22-outcomes.md) to follow a decision after approval.
