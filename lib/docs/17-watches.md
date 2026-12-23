# Did the tray move?

You leave the orchids on the east bench. When you come back, they're on the east bench. A gardener tells you they spent the afternoon on the west bench.

You both agree on where the tray is. Only one of you saw it move.

A reader needs to know which question a source can answer. A **sample** describes what the reader can see at one instant. Comparing two samples gives the difference between them. An **ordered watch** starts with a sample and follows each change the source discloses while the connection holds.

```text
Time                 morning          afternoon          evening
Recorded location      east ──────────── west ──────────── east
Two visits             east                               east
Continuous watch       east              west             east
```

A single visit is enough to find the orchids. If you promised to call someone every time the tray moves, it matters which source you choose. Even the continuous watch can only tell you about moves someone recorded and you had permission to see.

## Try it in the greenhouse

Run `make greenhouse`. In [the tray example](../examples/greenhouse/tray.rs), a visitor keeps a notebook. The first page contains everything the visitor can see. There is no entry for the orchids yet.

```rust
let mut notebook = Samples::default();
let opening = notebook.observe(&engine.ring(&[visitor]))?;
// The gardener reports the east bench, then corrects it to west.
let changes = notebook.observe(&engine.ring(&[visitor]))?;
```

The second visit adds one entry, **west**. Someone checking after each report would also have seen **east**. Later, the location expires. The visitor must forget it. That tells us the last report is too old to use. The orchids could still be there.

[Observe](../src/client/watch/mod.rs) gives both kinds of reader the same events. Its `DELIVERY` constant tells a caller which promise the source makes. [Samples](../src/client/watch/samples.rs) asks the [Ring](../src/ring/observation.rs) for a fresh view on each visit. The first successful visit fixes the Engine and participants. Switching to another participant would compare two people's permissions and could reveal a private change.

## Where does a watch begin?

Suppose the greenhouse has more trays than fit in a single message. You have received the first page. Can you remove every tray missing from that page? You would erase the entries on the pages still to come.

The [ordered receiver](../src/client/watch/stream.rs) keeps the pieces private until it receives the final one. It checks the collection and rejects a repeated address. Then it delivers a single `Snapshot`, even if the list is empty. Replace the previous list and discard its old condition reports. A request in that snapshot might have been handled yesterday. Treating it as a new request could repeat the work.

Some sources also report **conditions**, judgments such as “the vents are open.” A watch of the entire store can include a count of the initial reports this reader may see. The service has to count them after applying the reader's permissions. Even the number of private reports could give something away.

| What arrived | What the reader knows |
| --- | --- |
| A snapshot with two reports promised | The record list is complete. Two reports are still due. |
| The vents are open | One report remains. |
| The irrigation pump has failed | The opening is complete. The greenhouse needs attention. |
| A later clearance for the pump | Withdraw its old report. The reason it disappeared could be a change in access. |

An explicit zero means the source has no opening reports for this reader. An omitted count on a whole-store watch leaves completeness unknown. A watch of one collection carries records alone. In every case, `opening_complete()` answers a question about delivery. Deciding whether enough sensors reported and what counts as healthy belongs to the system evaluating the evidence.

## What if we stop hearing from the source?

A local timeout only says the reader stopped waiting. The same watch can resume with its earlier pages intact. A broken connection, invalid sequence or out-of-scope row ends the watch. A fresh connection starts with a new snapshot. The gap between them stays a gap. If the question is what happened during that interval, look for independent evidence in the history.

After the opening, `Created`, `Updated` and `Deleted` describe changes to the **reader's view**. Someone can gain access to a record that already existed. A private link can disappear while the underlying record keeps the same revision. A reader may receive a receipt for removal without ever seeing the contents. Let the [disclosure decision](11-disclosure.md) determine the visible difference.

## Check the claim

Run `make compare`. [Lean](../proofs/Client/Watch.lean) proves that partial openings stay private, a local timeout preserves progress and accepted changes retain their order. A second set of theorems checks when the promised condition count can reach zero. The model assumes the source reports the right count, applies disclosure correctly and sends the promised reports in order.

[The Rust receiver](../examples/compare/watch.rs) follows the same [4,096 message sequences](../proofs/Cases/Watch.lean) and [1,024 condition sequences](../proofs/Cases/Conditions.lean). Every intermediate answer matters. A reader can act on a brief false report of success even if the final screen looks right.

[The tests](../tests/watch.rs) also cover repeated addresses, invalid scopes and interrupted openings. These checks cannot establish whether a sensor told the truth, whether a report was missing before the watch began or what happened while a reader was away.

A visitor sees the vent open on the next visit. Does that mean the inspector received the gardener’s request? [Did anyone check the vent?](18-submissions.md)
