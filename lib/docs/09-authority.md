# Who can speak for the greenhouse?

Suppose you replace a broken light meter. You give the replacement the name on the label of the old one. The readings start coming in again. A moment later a message arrives from the old meter.

Both messages give the right name. Both have the right shape. Both might even give the right reading.

Which one should the greenhouse accept?

To answer that, we need to know who sent each message, what we allowed that participant to do and who is responsible for the reading *now*. Each answer can change independently of the others.

## Four things we can give someone

| What we give | What it answers | What it leaves open |
| --- | --- | --- |
| A name | Which participant do we mean? | Who is presenting that name? |
| A credential | Which enrollment does this caller hold? | Which operations are permitted? |
| A grant | What may this participant do, and where? | Is the collection available? |
| A writer handle | Who acquired this collection, and on which turn? | Does this particular report satisfy the contract? |

The **Foundation** gives us the words to describe a collection, its contract and the evidence of ownership. The **Ring** judges the request against the evidence already in force. The **Engine** applies the accepted change and records the decision.

```text
         primary                                 spare
   credential + grants                    credential + grants
             │                                      │
             └───────── may compete for light ───────┘
                                │
                       one vacant slot
                                │
                      primary takes turn 1
                                │
                         primary leaves
                                │
                       spare takes turn 2
                                │
                  a late report from turn 1
                                │
                              refused
```

A grant can survive the end of a turn. If the primary returns and takes turn 3, the report from turn 1 still belongs to turn 1. This is why a claim carries a number called a **generation**. Each new acquisition advances it. Giving up the slot preserves the number.

## Follow a reading

Run `make greenhouse`. Open [the light meter example](../examples/greenhouse/light.rs) and follow the primary and the spare. The following steps explain what to look for inside the Engine.

1. **Recognize the participant.** The host decides whom it is enrolling. The [directory](../src/ring/authority/identity.rs) issues an opaque credential. A second greenhouse can have a meter with the same name. The second credential only works in the directory that issued it.
2. **Check the grant.** [An exact right](../src/ring/authority/grant.rs) names the operation and its target. The right to claim a collection lets a meter compete. The right to operate on a record lets it submit a value at that address. An exclusive collection requires both.
3. **Take a turn.** [The Ring](../src/ring/ownership.rs) checks the grant and asks the [slot](../src/ring/authority/ownership.rs) whether it is available. The Engine records the outcome. Only a successful acquisition produces a [writer handle](../src/engine/ownership.rs).
4. **Submit the report.** The Ring checks the current credentials, the grants, the handle and the contents. The Engine applies the decision through [one intake](../src/engine/mod.rs). The journal keeps names and a description of the claim. A copy of that entry cannot be used to sign in or issue another report.

The spare can have exactly the same grants as the primary. That fact alone cannot displace a working meter. Neither writer automatically gets to read everything it can write. Discovery, reading fields, following a link and changing a record have distinct rights.

## What changes when someone acts for you?

Suppose you ask a helper to read a moisture report. The helper serves many gardeners. It can read reports you cannot. You can read some that it cannot. Whose permissions should apply?

For a delegated read, **everyone in the chain must be allowed to make this read**. A third participant can further limit the operation. An empty chain authorizes nothing. If a host lets a program read its own reports, that entitlement answers only the program's part of the question.

A host can give someone a group of rights using a short description called a **scope**. Here `r` means read. A namespace groups kinds, and a kind groups versions and facets. The [permission rules](../src/ring/authority/permission.rs) use the declared behavior of the target to interpret the scope.

| Grant | An ordinary report in `garden` | A secret of kind `garden.Passcode` |
| --- | --- | --- |
| `r:garden` | Yes | No |
| `r:garden.Passcode` | Only a report of that kind | Yes |
| Both participants acting together, one grant each | Only a report of that kind | No |

Why keep both grants? If we write down only the narrower spelling, `r:garden.Passcode`, the first participant appears to have explicitly asked for access to the secret. That never happened. Ouro keeps the original restrictions and tests each one against the actual operation. A scope for `garden` also stops at the namespace boundary. A nested namespace such as `garden.beds` needs its own grant.

## Where the guarantees come from

- **Rust** keeps the constructors for credentials and Engine writer handles private. A directory belongs to its host. Creating your own directory gives you no entry in anyone else's. The portable slot and grant functions are tools for a trusted host. Private Engine state keeps callers from replacing its directory or slots.
- **The running host** must authenticate peers, supply every participant and keep admission ordered against withdrawal. An identity that was valid when a message arrived may have expired by the time the host processes it. A host accepting a batch of collections checks the entire batch before acquiring any of them.
- **Lean** proves statements about [enrollment and delegation](../proofs/Ring/Authority.lean) and [successive writers](../proofs/Engine/Ownership.lean). The proofs assume distinct enrollment evidence and ordered transitions. They do not establish that a host identified a physical meter correctly.

To test those boundaries yourself, start with [six small experiments](../tests/authority.rs). Then follow [the Rust comparison](../examples/compare/authority.rs) and [the Lean comparison](../proofs/Cases/Authority.lean). Run `make compare` and open `target/proofs/authority.rust.tsv`. Each row answers three questions. Was the presented identity recognized? Did that participant acquire the light meter? Could a separate group read the moisture report?
