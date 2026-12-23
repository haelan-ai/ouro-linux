# When should you stop trusting a record?

A report can be accurate when it arrives and useless by the time you need it. A newer report might contradict it. Its author might have stopped reporting. Someone might have deliberately taken it out of use.

In each case, someone looking at the system now needs to know what they can rely on. Someone looking back needs to know how that changed. Ouro answers those questions with a live view and an ordered history.

## Try a decision before you run the example

A note says a tray of orchids is on the east bench. You and I each have a copy. You correct yours to say west. I correct mine to say north. Your correction reaches the greenhouse first.

Suppose we both have permission to edit. Should my correction go through?

Run `make greenhouse` and look for **Which bench holds the orchids?** Open [the tray exercise](../examples/greenhouse/tray.rs) beside the output. The numbers in the comments follow the decisions in order.

### Two copies of one note

Ouro gives the note an address, `garden.Tray.v1.state/orchids`. The `v1` in that address identifies the edition of the schema, the description of what a note must contain. Every correction in this example uses that same schema.

The note itself has a version too. The first note is version 1. Your correction says, in effect, “Replace version 1 with west.” If accepted, it becomes version 2. My correction still says, “Replace version 1.”

```rust
let early = version(engine, steward, &tray)?;
let current = version(engine, gardener, &tray)?;
engine.apply(&[gardener], Change::replace(current, note("west")))?;
let delayed = engine.apply(&[steward], Change::replace(early, note("north")));
assert_eq!(delayed.unwrap_err(), Refusal::Conflict);
```

The Engine has enough evidence to say I edited an older copy. It has no way to tell which bench the tray is actually on. Before trying again, I should read the new note and check the bench. Retrying automatically with a newer version would defeat the purpose of checking.

Three decisions belong to the [schema](../src/foundation/schema.rs). They vary independently.

| Declaration | Question it answers |
| --- | --- |
| `exclusive()` | Does one writer have to hold the collection at a time? |
| `versioned()` | Must a writer create at a vacant address or replace a specific version? |
| `fresh_for(3)` | For how many ticks after acceptance may a reader rely on this report? |

The tray uses the last two. A meter sending a complete new count can use `Change::put` when its schema allows unconditional reports. A versioned schema refuses that shortcut, even through a room. Any writable collection can use conditional creation and replacement. A version is bound to the Engine and address that issued it. Every submission checks the current grants and any required writer claim.

### Three ticks of silence

The greenhouse advances its clock by hand. Imagine making a mark on paper each time a round of inspections ends. Both corrections arrived before the first mark. Only the accepted correction counts as a report.

| Tick | What a visitor can read | What the gardener can establish |
| --- | --- | --- |
| 0 | West | The report is current until tick 3. |
| 1 or 2 | West | The same deadline still applies. |
| 3 | No location | The last report expired. |

The exercise jumps straight to tick 3. Run it again in your head with a fresh report at tick 2. Even if the bench is still west, that report would extend the deadline to tick 5. Registering a cleanup obligation would leave it at tick 3.

The clock starts at zero. Only the steward can submit `Change::Advance` with a strictly greater tick. The Engine records which live reports expired during that advance. Passing a deadline takes a report out of live reads, routes, links and counter samples. A gap breaks a rate calculation even if nobody checked during the gap.

The tick counts time since the Engine **accepted** a report. It cannot establish when someone last checked the bench. A host that stops advancing the clock also stops expiration. A schema without a lifetime has no time limit. Its published `fresh_ticks` field is zero.

### The tray leaves

The assistant is responsible for collecting the tray’s tag. The gardener decides when to take the note out of use. Each has a different job.

| Step | What changes |
| --- | --- |
| `Hold` | While the note is live, the assistant registers a cleanup obligation. Edits preserve it. |
| `Withdraw` | The gardener freezes the note. No new reports or obligations can arrive. |
| `Remove` | The first attempt fails with `Pending`. The tag is still outstanding. |
| `Finish` | The assistant reports that the tag is back. Only the registered participant can finish its own work. |
| `Remove` | The gardener reads the latest version and asks again. The record leaves the store. |

Each successful edit, hold, withdrawal or completion advances the version. Losing a writer or crossing a deadline changes availability independently. An expired report can be replaced. A withdrawn record stays frozen until removal. A new writer needs its own authority for every step.

Removal leaves the last version number and the private journal behind. Reusing the address gives the new record a higher version. An old proposal carrying the previous version cannot change the new record. Existing grants and links name addresses. They can apply to a new occupant at that same address. Choose a new address when that continuity would be inappropriate.

The Engine checks who reported completion. It cannot verify that a physical tag came back. If the assistant loses permission, the obligation remains. The steward can restore permission to that participant. A permanently unavailable participant can block removal indefinitely.

[Which tray did you mean?](10-mutation.md) follows a correction that arrives after removal and explains when a writer can ask for automatic removal after cleanup.

## Who gets to know?

Make a prediction before reading step 6 of the exercise. Can the visitor tell whether the note expired or the gardener withdrew it?

A watch starts with the view its reader can see. Each poll takes another snapshot with the same authenticated participants and their current grants. Only then does Ouro compare the two snapshots.

```rust
let mut tour = engine.ring(&[visitor]).watch()?;
// Other participants can now submit changes.
let changes = tour.poll(&engine.ring(&[visitor]))?;
```

The visitor has `See` and `Inspect`. The location disappears. The visitor gets the same notice if access is revoked. The assistant can track progress without reading the location.

| Exact grants on this address | What they allow |
| --- | --- |
| `See` | Discover the live note. Add `Inspect` to read its ordinary fields. |
| `See` and `Track` | Read version, phase, deadline and outstanding count. This can reveal activity even when the fields stay identical. |
| `See` and `History` | Read [accepted changes](25-navigation.md) and participant names for this address, even after removal. Field grants still apply. |
| Both plus `Operate` | Propose conditional creation or replacement. |
| All three plus `Remove` | Withdraw, then remove after cleanup. |
| `See`, `Track` and `Finalize` | Register and complete your own obligation in your own name. |

A watch reports the latest visible differences, one per address. If the tray moved twice between polls, a visitor could miss the intermediate location. If the final view equals the original one, the visitor receives no notice. Someone with tracking permission could still see a version change. The steward’s private history contains every accepted and refused proposal during this run. Everything here lives in memory.

## Follow the checks

Start with [the Ring’s decisions](../src/ring/lifecycle.rs). Follow an accepted report to [the Engine](../src/engine/lifecycle.rs), then look at [what reaches an observer](../src/ring/observation.rs). The [lifecycle tests](../tests/lifecycle.rs) try stale edits, multiple workers and a change of writer. The [observation tests](../tests/observation.rs) change permissions and hide links.

[The lifecycle model](../proofs/Engine/Lifecycle.lean) follows one writable address with natural numbers for versions and time. It takes authorization, schema validity and writer checks as inputs. Rust also checks version identity and refuses arithmetic overflow.

- `noReuse` and `afterRemoval` show why delayed copies cannot regain their old version.
- `stillHeld`, `noSkipping` and `removal` show what must happen before cleanup can end.
- `expiry` covers the exact deadline. `traceSurvives` preserves prior events through any finite sequence.

[The observation model](../proofs/Ring/Observation.lean) follows one scalar field. `reconstruct` shows that applying a notice to the previous snapshot recovers the new projection. `disappearance` compares lost visibility with removal. `noninterference` says that histories with identical authorized snapshots at every poll produce identical notices. It assumes fixed grants for that sequence and makes no claim about execution time. [Links](../proofs/Ring/Disclosure.lean) and [writer generations](../proofs/Engine/Ownership.lean) have separate models.

Run `make compare` to compare [Lean’s answers](../proofs/Cases/Lifecycle.lean) with [Rust’s answers](../examples/compare/lifecycle.rs) on 2,048 combinations of permissions, version checks, timing, attempted cleanup and visibility. The [proof guide](05-proofs.md) explains how to inspect the results and what the comparison can establish.
