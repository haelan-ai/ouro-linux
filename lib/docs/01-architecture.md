# How Ouro describes itself

Suppose you asked me to look after your greenhouse while you were away.

In the morning I call you.

> The soil in the sunflower room is dry. Can I turn the water on?

You might wonder why I’m calling. You asked me to look after the sunflowers. What did you think I was going to do when they needed water?

Then I tell you the valve also waters the orchids.

## What did you put me in charge of?

Take a moment to picture the greenhouse. Draw the two rooms and put the valve where you think it belongs.

```text
              Greenhouse
              /        \
        Sunflowers    Orchids
              \        /
              One valve
```

If you drew a valve in each room, try opening just one. You’ve described a choice the gardener doesn’t have. If you put the valve under the sunflowers alone, someone looking after the orchids could miss the very thing that waters them.

So we give the valve one identity. Both rooms can point to it. In Ouro a description we keep is a **record**. Each record has an **address** so we can refer to that same valve wherever we encounter it. A connection from one record to another is a **link**.

Suppose you give me permission to change the setting on that valve. A month later you connect a third room to it. Add that room to your drawing.

**Did you just give me permission to water a third room?**

I can still turn the same valve. Now I can water a room neither of us had in mind when we spoke. The permission stayed the same. The consequences changed.

That’s why Ouro keeps two descriptions. One tells us how things fit together. The other tells us what someone may do. We need both to decide whether the permission we gave still makes sense.

There’s a limit worth seeing here. A person who already has permission to change the valve’s setting keeps that permission when the plumbing changes. If we want them to ask again whenever another room is connected, we have to make that a condition of operating the valve. The example has no such condition.

## What should I be able to learn?

Imagine giving someone a tour. You’re happy to show them which rooms you grow flowers in. You’d like to keep the equipment and the readings private.

Here are two drawings of the same greenhouse at the same moment. You can find both in the output of `make greenhouse`. We’ve shortened the labels.

```text
Visitor                         Gardener

Greenhouse                      Greenhouse
├── Orchids                     ├── Orchids
│                               │   └── Valve ────────────┐
└── Sunflowers                  └── Sunflowers            │
                                    ├── Valve ────────────┘ same valve
                                    ├── Light meter       53 pulses
                                    └── Water sensor      18% moisture
                                                          124 drops
```

Looking at the drawing on the left, how many valves are there?

We can’t tell. That’s the answer we want. An empty list of equipment would look exactly the same to this visitor whether there were ten valves or none.

Now suppose the visitor helps maintain the valve. They know the valve exists. They can even read its setting. Should they also be able to find out which rooms share a water supply?

Try drawing the rooms and the valve with **no lines** between them. You’ve just represented something useful. The existence of each thing, the information inside it and the relationship between two things can each disclose something different.

Ouro calls the answer it can give a particular reader a **view**. To build it, first keep only the records, fields and links that reader may see. Then follow the remaining links.

Why does the order matter? Imagine a public building connected to a public instrument through a private room. If we followed every link first and erased the room at the end, listing the instrument under the building would still tell the visitor there was a connection. Starting from what the visitor can see prevents that particular disclosure.

A view is incomplete by design. If I read my copy of the greenhouse and send it back as a replacement, what happens to all the things you kept private? Ouro gives a reading a different Rust type so it can’t be used as a replacement by accident.

## Whose word do we take for it?

Two light meters sit in the sunflower room. One is a spare. They can both count pulses. We want just one of them at a time to supply the reading everyone relies on.

```text
                       Replacement
                            │
Original meter     40 ──────┤     41 arrives late
                            │          refused
Spare meter                 └──── 47 ─────── 53
                                  └─ 2 seconds ─┘
```

If we accepted every report in the order it arrived, the disconnected meter could speak for the room again. We need a way to answer a question about the writer **at the moment the report arrives**.

We call that responsibility **ownership**. It identifies the one writer whose reports we’ll consider for a collection. The writer still needs permission to write the particular reading. Both meters are eligible. Only one holds the current **writer claim**. When the spare takes over, the first meter’s claim stops working. Even if we put the original meter back tomorrow, it needs a fresh claim.

The gardener can read the result without owning the reading. The spare can supply the reading without getting permission to read the gardener’s other records. Neither role gives anyone control of the water.

And there’s a second reason to remember the handoff. Did the light meter count seven pulses between 40 and 47? Those numbers came from different meters. The first interval we can use is 47 to 53. Six pulses in two seconds gives us three pulses per second.

## What may I change?

Let’s go back to the phone call. The water sensor reported 18 percent soil moisture. In this example a person chose to ask for water below 25 percent.

| Question | What we have so far |
| --- | --- |
| What is? | A report from the water sensor saying 18 percent. |
| What could be? | We could ask to open the shared valve. |
| What ought to be? | We want to care for both rooms. A person chose the threshold. We can still question whether it serves both rooms. |
| What may be done? | We need to know who can change the valve’s setting right now. |

A sensor can be wrong. A purpose can be incomplete, poorly understood or morally wrong. Recording it precisely leaves the responsibility for deciding what matters with us. [Try a watering rule that passes while the tray dries out.](29-adequacy.md)

Suppose we know exactly how much water is left. Giving the seedlings the last dose could leave the pump unable to draw more. [Should we use it?](28-viability.md) The answer changes when we promise to come back tomorrow.

Suppose you tell me I can change the setting. Ouro needs a way to recognize me when I make the request and a way to remember exactly what you gave me. I present a **credential** that identifies me to this Engine. The **steward** manages permissions. The permission they give me is a **grant**. It names the operation and the record it applies to. [Who can speak for the greenhouse?](09-authority.md) shows how a grant differs from a writer’s turn.

Try predicting the outcomes in the last part of `make greenhouse`. The gardener asks to change the same setting three ways.

| What the steward changes | By the valve’s address | Through sunflowers | Through orchids |
| --- | --- | --- | --- |
| Lets the gardener see both paths | Refused | Refused | Refused |
| Grants control of the valve | Accepted | Accepted | Accepted |
| Hides the sunflower room’s link to the valve | Accepted | Refused | Accepted |
| Withdraws control of the valve | Refused | Refused | Refused |

The third row is easy to get wrong. We hid one way of finding the valve. The gardener still knows its address and still has permission to use it. To stop the gardener from changing the setting, we need the fourth row.

All three routes meet at the same decision. Ouro calls that decision **admission**. The rules and grants already in force determine whether the proposed change can take effect. A proposal can explain why we should accept it. It can’t approve itself.

Now imagine the visitor can read soil moisture but the gardener wants to keep water use private. Both numbers arrive in one report. Could we show the visitor a graph of drops per second? That graph would give away when we watered the plants. A sensitive count needs separate permission, and [asking for its live rate](07-counters.md) requires that permission too.

## How could we explain that decision tomorrow?

You return to the greenhouse. The setting says “open.” The gardener says the last request was to close it. Both are true.

Look at the last two rows again. The steward withdrew control before the gardener asked to close the valve. Keeping only the final setting would lose the request. Keeping only the last request would give us the wrong setting. So the Engine keeps an ordered **journal** of what was asked and what it decided, including refusals.

Even the journal leaves something unanswered. Did water flow? We’d have to observe what happened after the request. That observation can become the beginning of another decision.

The Engine applies the same process to its own records. During startup it accepts its system record with both required fields. Submit a copy under a fresh address with `members` omitted, and the Engine records a refusal. Both proposals in the diagram use release authority.

![The Ring returns an admitted change or a refusal. The Engine installs only an admitted change and journals both decisions.](Engine.svg)

<details>
<summary>Follow the decision in text</summary>

```text
               What did we observe?
                        │
                        ▼
              What do we propose? ◀── What matters to us?
                        │
                        ▼
  Current grants ──▶ May it happen? ──▶ Record a refusal
  and rules             │
                        ▼
                Accept the setting
                and log the decision
                        │
                        ▼
              What happened outside?
```

</details>

The simulation stops at the setting. A person or a device would have to move a real valve. The journal records the request and its outcome. To recover the gardener’s reasoning we’d also need to keep the evidence behind the request.

## Why describe Ouro itself?

Suppose I challenge that refusal. You show me the request and the decision. Now I want to know what “control” meant, which rule required it and which program enforced the rule.

We’ve spent this chapter describing a greenhouse. We can ask the same questions about the thing looking after it.

- The [Foundation](../src/foundation/mod.rs) gives us the language to describe both. A **schema** is a record that tells us what a particular kind of record must contain. The valve setting needs a yes-or-no value. A system needs a purpose and a set of members.
- The [Ring](../src/ring/mod.rs) gives us the laws that govern change. One of them requires every change to pass through the same intake, even a change to the language itself.
- The [Engine](../src/engine/mod.rs) puts those laws to work. It considers a proposal against the current records, applies an accepted change and keeps the decision.

```text
                  Foundation
               describes │ ▲
                         ▼ │ governs
                       Ring
                         ▲
                enforces │
                       Engine ──── keeps the records and their history
```

**The Foundation describes the Ring. The Ring governs the Foundation.**

A description of a rule lets us read it. Someone still has to enforce it. A program that could replace its own rules simply by describing new ones would be able to give itself permission to do anything.

## Find it in the running example

Go back to the first block of output, “Engine, read by the steward.” The Engine and the greenhouse each have a purpose and members. That’s enough to use the same system schema for both. Start with the short labels below and follow one branch on each side.

```text
engine                                   greenhouse
├── foundation                           ├── sunflowers
│   ├── schema of a schema               │   ├── moisture and drop count
│   ├── schema of a system               │   ├── light meter reading
│   ├── schemas of definitions           │   └── shared valve ─┐
│   ├── schema of ownership              └── orchids           │
│   ├── schema of an image                   └── shared valve ─┘
│   ├── schema of a light reading
│   ├── 38 standard definitions
│   └── definition of a pulse
├── ring
│   └── six of those standard definitions
└── fingerprints of the program and its starting plan
```

Both drawings begin with a record of type `foundation.System.v1.configuration`. Follow the valve on the right. You can reach it by two paths, and a reader following both gets one copy.

Follow the path on the left from the Engine to the Foundation. Both are systems. Their records give different answers for `purpose` and `members`, but the same **schema** defines which fields belong in a system record and what each can hold. It requires text for `purpose` and links to participating records for `members`.

Where does Ouro keep that definition? The system schema has a record of its own. Its `fields` entry lists the names `purpose` and `members` and their shapes. The **schema for schemas** defines what belongs in that entry. Its own list of fields includes `fields`.

The system schema also points into the Foundation’s vocabulary. The shape of `purpose` tells a reader to expect text. Its definition of `fact` tells the reader what that text represents. The six rules of the Ring have definitions in this same vocabulary.

![The Foundation holds schemas and vocabulary. Follow the system schema’s purpose field to the definition of fact. The vocabulary also defines the Ring’s rules.](Foundation.svg)

```text
foundation.System.v1.configuration/engine
    → foundation.System.v1.configuration/foundation
        → foundation.Schema.v1.definition/foundation.Schema.v1.definition
```

The last record declares the shape of its own fields. You can check the declaration against the data you just read. The [bootstrap test](../tests/bootstrap.rs) does this for every startup record, including that last one.

Try one more path. The definition of `explanation` has a description. What kind of information is that description? Read the schema for definitions and follow `description.nature`.

```text
foundation.Definition.v1.definition/explanation.v1
    → its schema at foundation.Schema.v1.definition/foundation.Definition.v1.definition
        → description.nature → foundation.Definition.v1.definition/explanation.v1
```

You end up where you started. The interpreter can check this because the meaning of `explanation` has a simpler prerequisite, `fact.v2`. The catalog checks prerequisites first. Then it checks how the records use those terms. A description can refer back to itself without ever approving itself.

Try tracing one more idea through the same language. You can find [all four questions](../src/foundation/standard/questions.rs) in the running system. The definition of `permitted.v1` points to the rules for admission and delegation. The question helps us decide what to look for. The Ring still decides whether to let this particular request through.

## Where trust starts

The **host** is the code that starts Ouro. The **image** is the sequence of bytes that make up the program. In the greenhouse the image is the compiled executable. Its digest is a fingerprint computed from those bytes.

At [startup](../src/engine/bootstrap.rs), [`VerifiedImage`](../src/ring/measurement.rs) carries the result of comparing that fingerprint with the expected one. A [release](04-releases.md) also identifies the definitions, schemas and participants that should start together.

The greenhouse command hashes the local executable and the example checks the file again before creating an engine. This demonstrates the comparison. Someone who can replace both inputs can make them agree. The example establishes neither a signed release nor a hardware measurement.

The interpreter understands seven [field shapes](../src/foundation/record.rs). Three hold simple values such as text, a flag or a count. Two describe connections through memberships or labeled references. The last two describe a record’s field layout and its counter declarations. It knows the rules for combining them. How does it read a definition before it has a definition of its own?

1. The measured program supplies the first schema and the [standard library](../src/foundation/standard.rs). Only startup can submit as the release.
2. The Ring takes the entire library as one `Change::Publish`. The [catalog](../src/foundation/definitions/catalog.rs) checks the terms in order. Within this private candidate, the first schema must match the interpreter's seed, describe its own fields correctly and bind a valid definition facet.
3. The Engine uses that schema to check the layout for definition records. It checks the record for every term against the layout. All of this must succeed before anything becomes visible.
4. Startup admits any additional libraries in order. It then checks the system, image, ownership and instrument schemas against the resulting language. The Ring checks subsequent [contributions](02-language.md) against the language in force.

Startup records the image, the definitions, the six rules and the three systems that group them. It then enrolls the **steward**, who manages enrollment, definitions, grants and private history. The release gives this credential explicit read access to each startup record and link. These grants carry no write access. The meters receive the grants in the approved plan. Startup returns a running system only when the whole sequence succeeds.

The Engine description covers the release vocabulary. A new type gets its own definition record. It does not silently join the protected startup inventory. A reader needs permission to discover that new record.

## Follow one change in Rust

The greenhouse declares the valve's desired setting once.

```rust
Schema::new("garden.Valve.v1.configuration", "Whether the shared valve should be open.")
    .field("open", Shape::Flag)
```

The address identifies the type and one instance.

```text
garden.Valve.v1.configuration/shared
  │      │    │       │          └── ID
  │      │    │       └───────────── facet
  │      │    └───────────────────── version
  │      └────────────────────────── kind
  └───────────────────────────────── namespace
```

A namespace can have several segments. Each address selects a specific record. No permission comes from a namespace prefix, a facet name or a place in the tree.

1. The steward submits `Change::Define`. The Foundation checks the candidate against the current language, rejects duplicates and publishes the description as a record. Publishing the schema gives nobody permission to write a valve setting.
2. The gardener reads the sensor through a [filtered view](../src/ring/disclosure.rs). The gardener's code decides whether to request water. The Engine has no knowledge of plants.
3. [`Engine::apply`](../src/engine/mod.rs) borrows the Engine exclusively. [`Engine::submit`](../src/engine/live.rs) passes the proposal to [`Ring::admit`](../src/ring/mod.rs). A write needs an exact grant from every participant. A request through a room also needs a visible path. The admitted schema must match every field.
4. Only the Ring can construct `Admitted`. The Engine consumes it once to install the change. An unsuccessful request leaves the stored data and grants alone.
5. The Engine appends an `Event` containing the participants’ names, the proposal and the decision. An unrecognized credential leaves an empty place in the chain. Live credentials stay out of history. The previous events identify which changes had already taken effect. The steward can inspect this private history.

This records who asked for what, by which route and with what outcome. It does not capture every observation that influenced the gardener's thinking. The physical position of a valve would require its own observation.

## Find the grants in the code

The names below come from [`Right`](../src/ring/authority/grant.rs). See [how a reader’s view is built](../src/ring/disclosure.rs) and [who can speak for the meter](03-ownership.md).

| Grant | What it allows |
| --- | --- |
| `See(a)` | Discover that record `a` exists. |
| `Inspect(a)` | Read ordinary fields when `a` is visible. |
| `Sensitive(a, field)` | With visibility and inspection, read that particular sensitive count. Its live rate requires the same access. |
| `Link(a, b)` | See a membership when both ends are visible. A labeled reference also requires inspection of its source. |
| `Publish(key)` | Propose exactly one edition of a definition. Using an existing term also requires access to its meaning. |
| `Claim(type)` | Ask to be the sole writer for this exact collection while it is vacant. |
| `Operate(a)` | Create or replace the complete record at `a`. An exclusive collection also requires its current writer's handle. |

A member belongs to a system. A reference explains a relationship, such as the unit a field uses. `View::below` follows memberships only. Writing a link in an ordinary record requires control of the source, visibility of the destination and the link grant.

An authorized writer can deliberately submit a whole new record, which can remove existing links. Replacing a system's membership leaves the other records and their grants intact.

A saved reading remains something the reader has already learned. Withdrawing a grant affects future reads and writes. The Engine checks the current permissions again even if the caller remembers a previously successful request.

[Tracking, withdrawal and cleanup](06-lifecycle.md) each have their own requirements.

## The six rules in the code

| Rule | What enforces it here |
| --- | --- |
| Each part describes itself | Published schemas, the startup inventory and the check against the schema's own layout |
| Each part holds only what it was given | Engine-bound credentials and the intersection of explicit grants |
| There is one way in | One private submission path for startup and ordinary proposals |
| Everything is a record | Schemas, systems, rules and values are addressable records. Administration and history use typed proposals and events in a private journal. |
| What runs is measured | A digest comparison before an engine can exist, with the evidence supplied by the host |
| Everything is traceable | The ordered journal retains accepted and refused submissions, including withdrawn grants and replacements |

The journal lives in memory. An image mismatch occurs before that journal exists and returns an error to the host. A read is a query over a snapshot. The Engine records changes and attempted changes, without logging individual reads.

Next, [follow a drop of water](02-language.md). See [what the proofs establish](05-proofs.md) for the mathematical assumptions behind these guarantees.
