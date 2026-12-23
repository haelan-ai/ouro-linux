# Who can change a reading?

A light meter in the greenhouse reports a level of 1. You unplug it to move it closer to the sunflowers. When you reconnect it, a report arrives with a level of 2.

Which side of the room did that reading come from?

Checking the instrument's identity won't tell you. It's the same meter. Checking that 2 is a valid reading won't tell you either. What you need to know is whether it took the reading while it was responsible for the place you are asking about.

Ouro can check a narrower fact. Did the report come with the authority to speak for that place **during this turn as its writer**? It still takes a trustworthy instrument and a correct installation to say where the light actually fell.

## Separate three questions

| Question | Evidence | What can change independently? |
| --- | --- | --- |
| Who sent this? | A credential issued to the participant | A session can end. |
| Who can report for this collection now? | The current writer claim and its generation | A meter can leave and return with the same identity. |
| Which reading is being replaced? | The revision the writer observed | Another reading can arrive while the writer still holds its claim. |

A generation counts successful acquisitions of a claim. A revision identifies a particular version of a record. One claim can last for thousands of revisions. A delayed report can have the right revision and the wrong generation.

A grant answers a different question again. It says what a participant may do. Being eligible to claim a collection gives the instrument a chance to become its writer. The [assignment](../src/ring/authority/assignment.rs) and the [live claim](../src/ring/authority/ownership.rs) can therefore give different answers. If someone asks a program to act on their behalf, each participant in the chain must permit the operation.

## Follow a report

```text
credential + claim + grants + destination
                    │
          Ring checks authority ────── refused
                    │
                Authorized
                    │
          validate this value ──────── refused
                    │
                  Checked
                    │
          Engine checks revision ───── conflict
                    │
          install and record the decision
                    │
          what may this reader see?
```

Why check authority first? Suppose a stranger submits a report with a field called `private_note`. If the response says that this field must contain text, the stranger just discovered something about a private form. If it says that revision 12 has already been replaced, they learned about activity. A caller without authority needs neither answer.

1. Start at [the meter experiment](../examples/compare/enforcement.rs). Find the first call to `claims.acquire`. A second acquisition after release changes the generation. A previous handle still names the first one.
2. Follow [`Writer::authorize`](../src/ring/enforcement.rs). Ordinary reports, system publications and reviewed requests have different routes. The route comes from the admitted description and the host's registration. A caller cannot select it by changing the label on the report.
3. Follow `Authorized::validate`. Rust moves the permission into validation. Only a successful check produces a `Checked` value. [`Edit::report`](../src/engine/hosted.rs) consumes that value with its destination. A failed attempt leaves a private receipt when the host submits the refusal.
4. The [record rules](../src/ring/mutation.rs) check the destination and revision against the live table. A successful edit gets a new revision. The Engine checks an entire batch before installing any part of it.
5. The [disclosure rules](../src/ring/disclosure/policy.rs) answer the reader's question independently. A visitor can be allowed to discover a meter without seeing its reading. The visitor's rights cannot affect the level that was installed.

The [greenhouse](../src/ring/mod.rs) resolves participants and validates Foundation records itself. A [hosted Engine](../src/engine/hosted.rs) lets a trusted service authenticate connections, decode an external format and supply those facts to the same writer check. The service must hold its lock until submission finishes. A private constructor prevents accidentally replacing a checked body. It cannot prove that the host supplied truthful evidence or kept the lock.

## Try changing one fact

Run `make compare` and open `target/proofs/enforcement.rust.tsv`. The first column numbers the cases. Each of eight switches contributes a number when it is on.

| Number | With this switch on |
| --- | --- |
| 1 | The writer is enrolled. |
| 2 | The claim generation matches. |
| 4 | The destination accepts ordinary reports. |
| 8 | The delegate also has permission. |
| 16 | The value fits the schema. |
| 32 | The writer saw the current revision. |
| 64 | The visitor can discover the address. |
| 128 | The visitor can inspect the field. |

In row 255 all eight switches are on. The visitor sees 2. Subtract 2 and look at row 253. The old claim was refused, so the visitor still sees 1. Now look at row 127. The report succeeded, but the visitor cannot inspect it. The table uses 0 for a hidden value and includes a separate visibility column. The actual stored level is still 2.

[The Lean model](../proofs/Ring/Enforcement.lean) establishes the acceptance rule for an arbitrary chain, one address and a revision with room to advance. In `hidden`, changing the proposed contents, private schema and current revision cannot change the refusal for a caller without authority. The proof concerns the decision returned by this model. It says nothing about timing, physical sensor accuracy or a host that invents credentials. Comparing the tables checks the implementations on these inputs. The proof and the experiment answer different questions.
