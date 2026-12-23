# Which change took effect?

Two gardeners arrive at the greenhouse before sunrise. They both read the same settings. One wants the vents open while the other wants them closed. Each has a good reason. Each gets approval.

They return to the controls at the same time.

Does it matter who gets there first? It depends on what they asked for. “Set the vents to 30 percent” can make sense regardless of their current position. “Change the settings I just reviewed” depends on what the gardener saw. If somebody has since replaced those settings, the second gardener deserves a chance to look again.

The distinction matters even if both gardeners have permission. **Permission answers who may act. A revision identifies what they agreed to change.**

## What has to happen together?

Imagine that the sunflower room and the orchid room share a fan. The gardener wants to open one vent while closing the other. The two settings belong to one proposal. If the second control is unavailable, installing the first setting alone would give the gardener a configuration nobody requested.

The Engine gives each proposal a turn. During that turn it can read the current records, check every part of the proposal and prepare the changes privately. It also needs room to record the outcome. If that room is unavailable, it stops before installing anything.

```text
                One proposal for both rooms
                            │
                 Read the current state
                            │
                Check both destinations
                            │
              Reserve room for the decision
                            │
               ┌────────────┴────────────┐
            accepted                   refused
               │                         │
       Install both settings     Keep both old settings
               │                         │
               └────────────┬────────────┘
                     Record the outcome
                            │
                 End this exclusive turn
```

A reader can now ask for the settings. A person investigating the change can ask a different question. Which proposals did the Engine consider, and why did this one take effect? Those questions can require different permissions. A refused proposal may carry private information even when the settings are public.

The Engine can make publication of the settings atomic. The motors move independently. [Did the vent open?](13-admission.md) explains how to find out.

## What can two systems share?

A program can keep its own list of participants and issue credentials to the gardeners. A service can instead recognize a gardener through an authenticated connection. That service is the **host**. It must establish who is asking and which permissions apply. A name in a receipt is useful for an investigation. Anyone can write down a name.

```text
    Foundation values                   Encoded records
   Engine credentials                Host authentication
           │                          and policy checks
           │                                  │
     Engine::apply                 Engine::transact or based_on
           └────────────────┬─────────────────┘
                     Engine::submit
                            │
                  Ring checks revisions,
                  ownership of cleanup,
                  withdrawal and removal
                            │
                    Engine installs
                  and records a decision
```

The two systems can retain different evidence. In the greenhouse the steward can read one private event for the complete proposal. A host can keep a short window of receipts, one for each address. The receipts share the position of the first one, called the transaction. Each also identifies its own position. If older receipts fall out of the window, the remaining numbers keep their meaning.

A host can supply the exact records that justified a decision. For example, a proposal at revision 3 and the owner's acceptance at revision 1 are two separate facts. The Engine checks each number against its own address. Replacing or withdrawing either record invalidates that evidence. A receipt preserves the addresses and revisions. Finding the original contents later depends on the host's retention policy.

Suppose the first gardener returns and asks for exactly the settings already in place. The owner still checks the proposal. If the evidence holds, the Engine can record the confirmation without advancing a setting's revision. An investigator can see that someone reviewed the settings again. A reader watching for changes sees no new event.

## Follow it in Rust

1. Open [the two-room experiment](../examples/compare/live.rs). Each application uses an actual credential. The reader watches the vents and the steward counts decisions.
2. Follow [`Engine::apply`](../src/engine/mod.rs) into [`Engine::submit`](../src/engine/live.rs). The exclusive borrow lasts through judgment, installation and recording. Only code inside the Engine implements the private interface that supplies these steps.
3. [The greenhouse path](../src/engine/native.rs) asks [the Ring](../src/ring/admission.rs) about the gardener's grants and the declared settings. [The hosted path](../src/engine/hosted.rs) takes edits bound to their purpose and checks the revisions behind them. [Who can change a reading?](15-enforcement.md) follows the writer and its evidence through the Ring.
4. Both use [the Ring's record rules](../src/ring/mutation.rs). Find the check for a stale version. Follow the private `Admitted` value to [installation](../src/engine/records.rs). The installer consumes that value. A caller with a read-only view cannot construct one.
5. [The hosted tests](../src/engine/hosted/tests.rs) change the last setting before a batch arrives, replace an approval, and leave just one receipt position for a two-record decision.

## Try it

Run `make compare`. Open `target/proofs/live.rust.tsv`. The first proposal asks for level 1 in both rooms. The second asks for level 2. Zero in this experiment means no setting was installed.

| Mask | First | Second | East | West | Decisions | Reader notices |
| --- | --- | --- | --- | --- | --- | --- |
| 0 | Refused | Refused | 0 | 0 | 2 | 0 |
| 3 | Accepted | Refused | 1 | 1 | 2 | 2 |
| 48 | Refused | Accepted | 2 | 2 | 2 | 2 |
| 51 | Accepted | Accepted | 2 | 2 | 2 | 4 |

Look at the last two rows. The settings agree. The history explains what happened in between. The reader in this experiment looked after each decision. A reader who looked only at the end could have missed the first change.

[Lean](../proofs/Engine/Live.lean) proves that two histories with different receipt counts can preserve the same values through any finite sequence of matching decisions when both have room. The theorem `complete` covers the other half of the gardener's expectation. Every approved setting takes effect when the addresses are distinct and there is room for the decision. All other settings stay as they were. The theorem `confirmation` covers a successful review that leaves the value alone. The [comparison](../proofs/Cases/Live.lean) varies permission for each room, repeated addresses and order. It checks 256 histories. Agreement on those cases gives us evidence about the implementations. The proof assumes the judgments and the preceding state used by each system are accurate.

The decision order belongs to one running Engine. An in-memory receipt alone cannot establish what survived a power loss. [Recovery](12-recovery.md) asks which evidence can cross that boundary.
