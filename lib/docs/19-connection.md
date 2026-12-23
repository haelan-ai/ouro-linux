# Is this still my inspection?

Yesterday the gardener asked someone to check the vent above the sunflowers. It was open. Today the gardener asks again. The two questions have the same words, concern the same room and go to the same inspector.

Would yesterday's answer be enough to leave the greenhouse unattended tonight?

The answer can be completely accurate and still belong to the wrong question. Before accepting it, we need to know **which inspection produced it**.

## A place, a person and a piece of work

Suppose you call the greenhouse and the line goes dead. You call back. The same inspector can answer from a different desk. Someone else can answer at the very same desk.

Now suppose you reach the right person. They start a new page each morning and number the jobs from one. You ask about job one. They tell you it's still waiting. Yesterday you watched them finish it.

Both accounts can be true. The missing piece was the page.

| Question | Evidence |
| --- | --- |
| Where should I try to reach the system? | A route, such as a phone number |
| Who answered this time? | An identity verified on this connection |
| Which set of live jobs am I looking at? | The Engine instance holding the reservations |
| Which job on that page? | The request key and a particular admission of that key |
| What may I learn about it now? | The reader's current grants and the rules for disclosing the records |

A **session** is one conversation. A **receipt** identifies work that may outlive that conversation. A live receipt ends with its reservation. A system can preserve history for much longer.

```text
                        One accepted inspection
                                  │
                       peer · Engine · admission
                                  │
       new conversation ──► same peer on this connection?
                                  │ yes
                            same live Engine?
                                  │ yes
                         same admitted question?
                                  │ yes
                       what may this reader see?
                             ╱          ╲
                      full status     no visible status
```

A failed identity check ends the inquiry before the client sends details of the inspection. When the reader cannot see an outcome, silence leaves several possibilities open. Perhaps the work expired. Perhaps the reader lost access. Perhaps this Engine never held that reservation. The reader cannot use the response to tell those cases apart.

## Try it in the greenhouse

Run `make greenhouse`. Look for the first sunflower inspection and the last line. [The gardener](../examples/greenhouse/orders.rs) keeps yesterday's receipt overnight. [The next morning](../examples/greenhouse/recovery.rs) the steward restores a saved tray count. A new inspection uses the same address. The gardener can see the new job.

```rust
let chain = [gardener];
let reader = engine.ring(&chain);
assert_eq!(reader.outcome(yesterday.address()), Some(RequestStage::Waiting));
assert_eq!(reader.follow(&yesterday), None);
assert_eq!(reader.follow(&today), Some(RequestStage::Waiting));
```

The first call asks what occupies this address **now**. The second asks whether this is **yesterday's** work. Both questions are useful. The method signatures make the choice visible.

The [submitter](../src/client/submission/local.rs) receives an exclusive borrow of the Engine. Only after acceptance can it collect the question's version. No other writer can slip in between those steps. The [local receipt](../src/ring/request.rs) holds the Engine instance, address and revision together. A new report changes the answer while the original question retains its version. The Ring checks the reader's current rights on both records each time.

## Where the host comes in

A remote reader cannot borrow another machine's memory. The host must authenticate its peer and supply evidence tied to the session carrying the request. The [connection module](../src/client/connection.rs) gives the host a way to keep that evidence together, compare it with the expected peer and follow a reservation across verified connections. A host that verifies the wrong identity can defeat these checks.

| Responsibility | Where to look |
| --- | --- |
| Keep an address alone from standing in for a receipt | Private construction of [`LocalReceipt`](../src/ring/request.rs) and its compile-fail example |
| Keep transport evidence fixed and check the peer again on a new session | [`Session::bind` and `Connection::verify`](../src/client/connection.rs) |
| Preserve the distinction between recognizing work and revealing it | [Disclosure](../src/ring/disclosure.rs) and [reader tests](../tests/intake.rs) |
| Explain why the key alone can never suffice when it can be reused | [`keyInsufficient`](../proofs/Client/Connection.lean) |

## What if we have to keep an answer overnight?

A grower might keep a signed inspection log. That log can describe yesterday's work long after yesterday's page of open jobs has gone away. For this to work, each entry needs a public identifier that survives with the answer and distinguishes even two requests made at the same time for the same thing. A reader checks that identifier, the issuer and the subject. Reading the log says what the inspector reported then. It cannot reopen the job or establish the position of the vent today.

The [retained answer model](../proofs/Client/Connection.lean) makes the assumption explicit. Given a distinct identifier for each occurrence, `repeatedClock` proves that repeating the time and counter cannot substitute another answer. The theorem assumes faithful storage of that identifier. A copy of the entire log, including the same entry and credentials, would supply the same evidence.

## What the proof covers

Imagine two histories that show a client the same route, peer, Engine and job number. In one history the original job is still active. In the other it ended and that number was assigned again. Any decision based only on those four inputs must give the same answer in both histories. It will be wrong in at least one. This is why the store supplies evidence of the admission at the moment it accepts the job.

[Lean](../proofs/Client/Connection.lean) proves that changing a route alone leaves continuity intact. Replacing the peer, using stale session evidence, restarting the Engine or substituting other work breaks it. Even perfect continuity confers no read permission. Run `make compare` to compare [512 cases](../proofs/Cases/Connection.lean) with [Rust](../examples/compare/connection.rs).

The proof assumes the host authenticates evidence, gives distinct instances distinct identities and enforces the actual grants. The comparison exercises selected examples of that model. Neither establishes that a particular network connection is genuine or that an inspector really looked at the vent.
