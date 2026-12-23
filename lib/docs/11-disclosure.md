# Who can tell that a note changed?

Imagine you’re taking care of the orchids. You need the latest light reading to decide whether to move them. The gardener keeps a private note on the same report.

You open the report twice. Both times, it says the orchids got six hours of light. Between visits, the gardener corrected a spelling mistake in the note.

**Should your screen refresh?**

A refresh would tell you something. So would a larger file size, a new revision number or a notification that said “something changed.” Hiding the words leaves all those other ways of learning about the note.

This is why Ouro separates observation from disclosure. An observation tells the system what someone reported. Disclosure determines what a particular reader may learn from it.

## Try the decision yourself

Suppose the private note is the only thing that changed. The report was revision 7. Now it’s revision 8. Each of these people can see the address.

| Reader | What the reader can inspect | May track revisions? | What changes on screen? |
| --- | --- | --- | --- |
| Visitor | The address alone | No | Nothing |
| Gardener on duty | Light reading | No | Nothing |
| Steward | Light reading | Yes | Revision 7 becomes 8 |
| Author with permission to read the note | Light reading and note | No | The corrected word appears |

The steward can tell that someone revised the report. The revision alone gives no reason for the change. Someone could have submitted the same light reading again.

Now give the visitor permission to see which room contains the tray. That relationship is useful on its own. Seeing the tray in the room grants no permission to read the note, monitor the report or open a valve.

## What the Ring checks

The Foundation describes the report, including which fields are sensitive and which values are references. The Ring evaluates the grants applicable to this reader. If a program acts for someone, the applicable restrictions travel with the request.

```text
                    One report
                         │
                 Can I see it?
                    ┌────┴────┐
                    no       yes
                    │         │
                 absent    address
                              │
             ┌────────────────┼────────────────┐
             ▼                ▼                ▼
        Inspection        Navigation        Tracking
        field values      visible links     revision and status
             │                │
        private field?    may I follow it?
        check its grant   can I see the other end?
```

A reference inside an ordinary field needs both inspection and permission to follow the link. A room’s membership list can support navigation on its own. Private membership still needs its field grant. These checks also apply when following a path through several rooms.

Start in [the disclosure rules](../src/ring/disclosure/policy.rs). Follow [the Ring](../src/ring/disclosure.rs) to see how it builds a reading. A reading can omit information. Rust gives it its own type so you can’t accidentally write a partial report back over the complete one.

## Why order matters

A watch starts with a snapshot. Think of the snapshot as everything you could see if you opened the screen now. At the next observation, the Engine builds your view again and compares the two.

```text
     earlier report                   later report
           │                                │
    earlier permission               current permission
           │                                │
           ▼                                ▼
     what you saw                     what you can see
           └──────────────┬─────────────────┘
                          ▼
                   what to tell you
           appeared · changed · lost · quiet
```

If you lose sight of a report, the screen needs to forget its address. It needs no private copy of the new report to do that. If both views are the same, there’s nothing to send. A private edit therefore occupies no space in a queue carrying only visible changes, provided the reader also lacks revision tracking.

A watch answers “what looks different to me now?” A journal answers “what happened along the way?” A gardener could open a valve and close it between two visits. The [greenhouse watch](../src/ring/observation.rs) can show the same reading on both visits. The private journal can still account for both actions.

A host can also deliver each change as it happens. It must decide what the reader can see **before** placing the change in a queue. If it waits until delivery, an old note might be read under tomorrow’s rules. Enough private activity could even fill the queue and disconnect the reader.

## Where the guarantee ends

Changing a grant affects future decisions. It cannot recall information already disclosed. A host decides how long credentials remain valid and which grants include revision tracking. It must check the evidence that supports a request while it selects the data.

Run `make check`. [The observation tests](../tests/observation.rs) follow actual readers as permissions change. [The disclosure tests](../tests/disclosure.rs) vary the grants independently. [The proof](../proofs/Ring/Projection.lean) shows when two views agree, when an old delegation loses its justification, and how to reconstruct the next view from a notice. It assumes the host supplied accurate evidence. It says nothing about how long a response took, the memory it used or what someone might infer from the six hours of light itself.

What if the next reader arrives after a restart? [Follow a tray of sunflower seeds through the night](12-recovery.md).
