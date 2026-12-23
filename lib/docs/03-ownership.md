# Who can speak for the meter?

The primary light meter reports 40 pulses in the sunflower room. You replace it. The spare reports 47. A moment later a report arrives from the primary. It says 41.

Which number should the gardener see? Could the room have received seven pulses during the handoff?

The first question is about ownership. The second is about evidence. Run `make greenhouse` and follow [the handoff](../examples/greenhouse/light.rs).

## Give someone responsibility

A collection is all the records of one fully qualified type. The light meters report to `garden.Light.v1.telemetry`. An individual reading has an ID, such as `sunflowers`.

```rust
let schema = Schema::new("garden.Light.v1.telemetry", "Light detected in a room.")
    .exclusive()
    .counter("pulses", terms[0].key.clone());
```

The author decides that this collection needs one writer at a time. Other collections can have several independently authorized writers. The valve setting in the example works that way. The [schema](../src/foundation/schema.rs) records the decision in its `exclusive` field. Changing a field name or choosing the telemetry facet grants no one ownership.

There are three distinct decisions.

| Question | What answers it |
| --- | --- |
| Who may ask to take responsibility? | The exact `Right::Claim` grant for the collection. Both meters have it. |
| Who holds that responsibility now? | The accepted claim. At most one meter can hold it. |
| Where may that meter write? | `Right::Operate` on the exact address. Both meters can operate only on the sunflower reading. |

The spare can compete without receiving any access to the primary's readings. The gardener can read the value without acquiring either meter's authority.

## Follow the first report

```rust
let first = engine.claim(primary, LIGHT)?;
first.apply(engine, &[primary], report(40))?;
```

1. [The Engine](../src/engine/ownership.rs) submits the claim with the primary's credential. [The Ring](../src/ring/ownership.rs) checks eligibility and vacancy against the current state.
2. The accepted claim creates an ownership record. The primary gets a `Writer` handle for this particular turn as writer, called a **generation**.
3. The handle accompanies the report. The Ring checks the issuer, collection, generation, and writer's credential. Every participant in the call also needs permission to operate on the target. If the call follows a path through a room, that path must be visible.
4. The Engine accepts the report only if its fields and links meet the schema. The [journal](../src/engine/mod.rs) retains the proposal and the decision, including the names of recognized participants and a description of the claim presented. See [how credentials and grants work](09-authority.md).

A claim goes directly to the participant who asks for it. A write can involve several participants. In `&[caller, writer]`, the writer is last. Both need the exact operation grant. Only the writer needs the live claim. The host must supply the full chain.

## Replace the meter

An authorized reader can inspect `foundation.Ownership.v1.state/garden.Light.v1.telemetry`. No entry exists before the first successful claim. An empty writer field means a previous owner has left. The number remains so the next acquisition can advance it.

| Event | Writer | Generation | Live reading |
| --- | --- | ---: | --- |
| Primary reports | primary | 1 | 40 |
| Steward withdraws the primary's eligibility | vacant | 1 | unavailable |
| Spare claims the collection | spare | 2 | unavailable |
| Primary's late report arrives | spare | 2 | unavailable |
| Spare reports | spare | 2 | 47 |
| Spare reports two seconds later | spare | 2 | 53 |

Withdrawing eligibility from the owner ends its claim in the same decision. The owner can also yield with `Writer::relinquish` and remain eligible. Withdrawal of an address grant blocks writes there while leaving the collection claim intact.

A new generation starts with no current reports. The [reader](../src/ring/disclosure.rs) filters out readings from earlier generations before following links or giving out samples. The journal preserves those reports. A reader may still hold a snapshot it obtained earlier.

The answer to the first question is 47 once the spare has reported. The delayed 41 is refused. We cannot tell how many pulses arrived between instruments. From 47 to 53 on the spare we can calculate **three pulses per second**.

Even if the primary returns under the same name and wins a new claim, the old handle stays invalid. Dropping a handle or losing a connection does not inform this in-memory engine. The host must arrange an explicit handoff or withdrawal. There is no timeout or automatic failure detector.

## Where to check the guarantee

- **Rust types** keep the constructor of [`Writer`](../src/engine/ownership.rs) private. The public `Claim` description is safe to record without issuing a working handle.
- **Engine checks** compare the handle with the live claim on every operation. [The tests](../tests/ownership.rs) try stale handles, a second engine with identical names, a hidden path and a different facet.
- **Lean** proves [exclusivity and permanent invalidation](../proofs/Engine/Ownership.lean) under explicit assumptions. The [comparison](../examples/compare/ownership.rs) exercises the Rust API under 256 combinations of grants and changes.

Next, [see how both meters receive their initial permissions](04-releases.md).
