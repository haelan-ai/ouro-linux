# State

A program reports that a link is up. Another asks to change the link. Both need to know which report they are talking about and who has permission to change it. The state service identifies the caller, checks its declaration and keeps that evidence current while the Engine decides what to install.

## Before the first connection

A program that was given no rights and a program whose declaration
disappeared can both look like an empty permission list. The first is a
valid participant. For the second we have lost the evidence needed to
decide what belongs on the machine.

```text
project's list        organization's additions
       │                         │
       └─────────────┬───────────┘
                     ▼
         check every declaration ◄──── read-only boot image
                     │
          ┌──────────┴───────────┐
          ▼                      ▼
  Unix identities           writer assignments
  and permissions           and configuration judges
          │                      │
          └──────────┬───────────┘
                     ▼
             Production::serve
```

[Init](../../boot/init/README.md) establishes the read-only root. Each process
that needs the program list checks it against the two manifests on that
root. [The loader](../../machine/security/plugin/src/inventory.rs) requires both
lists, even when the organization added no programs. It checks names and
digests, then parses the bytes it just checked. Any missing, unreadable,
extra, repeated or changed declaration stops admission.

Follow [Production::load](../store/src/server/startup.rs).
The same snapshot determines the participants, writers, judges, cleanup
obligations and delegations. Each Unix user is one principal. Programs
sharing that user share its authority. A reserved user can act as the API,
console or restorer only if the release includes that identity.

Only a prepared service can admit several users. Both state and inference
check the connecting user's kernel credentials against the admitted set.
A host using a private store can omit the machine policy. Its listener
accepts only the host's own Unix user. A failed startup cannot select
this mode.

## At the moment of use

A gardener gives an assistant permission to inspect a vent. An inspection
waits behind another edit. Before that edit finishes, the gardener replaces
the grant. Even if the replacement says the same thing, the old request
must return for a new decision.

1. [The listener](../store/src/server/application.rs)
   retains the authenticated caller, the store and the revisions of the
   records that authorized the call. A caller description cannot recreate
   that evidence.
2. [The intake](../config/src/intake.rs) carries the
   application through the queue. A signed action keeps its signer's
   permissions. Recovery checks the author of each surviving setting.
3. [The evidence check](../store/src/server/disclosure/evidence.rs)
   covers the grant, an agent's limits, a document and its schema, or a
   particular running request. Reservation checks the sources and creates
   the request while holding one store lock. A refusal leaves no pending
   action.
4. [Service operations](../store/src/server/operations.rs)
   check their own authority. Editing reads the selected settings under
   the same lock as the decision to disclose them. A log stream checks
   again before sending each entry. Installation requires the current
   install listener and the restorer's report. An upload checks again
   before its final handoff.

Those checks cover evidence in the local store. A remote user's transport
credentials have their own lifetime. Rechecking local evidence cannot
establish that a remote certificate is still valid. A check before a
device operation also leaves the device responsible for completing it.

Run `make fields` to compare [declaration loading](../../machine/security/plugin/src/inventory/comparison.rs)
and [queued requests](../store/src/server/application/tests.rs)
with [the model](../../../../lib/proofs/Ring/Inventory.lean). The
[greenhouse](../../../../lib/docs/20-inventory.md) uses two light meters
and two displays to explain the same distinction.

## Who answered?

A node moves. Its old address now reaches another node in the same organization. Both machines have valid credentials. A request to change one of them has to reach the one the caller selected.

```text
Selected name ──► organization and complete node serial
                                   │
Route ──► TLS connection ──► verify this peer ──► issue the command
                                   │
                      remember this certificate
                                   │
New route or session ──► verify again before following the work
```

Start with [node selection](../../host/client/src/nodes.rs). A named node keeps its issuing authority and complete serial. The [endpoint](../../host/client/src/endpoint/identity.rs) holds the first verified certificate across its workers. An explicit address starts without a filed identity and binds on first use. Selecting an address again starts a separate operation.

[One transport](../store/src/client/connection.rs) receives one attempt to open an authenticated stream. An unreachable node can be tried again while the client is opening. Once it opens, its connector has consumed the dial. A caller that loses the connection must connect anew and verify the peer. The certificate and the value used to bind an attestation quote to the session are kept together. Recognizing a node cannot tell us which release it booted. [Attestation](../../host/client/src/trust.rs) answers that question separately.

[An upgrade](../../host/client/src/upgrade.rs) deliberately follows a node through a reboot. The endpoint remains the same, while the new boot supplies fresh evidence. The release identified by the retained answer and the trial of the selected slot are the evidence for this workflow. Ordinary live requests end with their issuing Engine.

### A complete delivery

A sender can disconnect after sending the boot image but before sending
the extensions it needs. A short transfer must leave no release for the
boot controller to pick up. Even a second upload of the very same release
needs its own acknowledgment.

[The receiver](../store/src/server.rs) checks the
stream including its explicit end. [The upload directory](../store/src/upload.rs)
is private to one transfer until the receiver publishes it with a single
rename. The consumer holds the directory while it reads the bundle.
Interrupted reception can leave temporary files after a crash. Boot sees
only the complete bundle. The transfer identifier is a correlation value.
The normal permissions still govern who may upload or request a trial.

[Staging](src/release/incoming.rs) permits a boot image of at most
512 MiB and up to 1 GiB of extensions in total for one transfer. Install
and upgrade share these bounds. Each extension consumes its declared
length, including block padding and the integrity tree. A zero length,
a duplicate name or a length exceeding the remaining budget fails before
the next file is opened. The stream checks the actual length of every
part. The board's partition sizes, release signatures, measurements and
trial checks still apply. A node with the old 512 MiB limit per extension
first needs an ordinary release whose parts fit that receiver.

[The client](../store/src/client/staging.rs) waits for
a matching staging report. A newer upload can replace that report before
the client sees it. In that case the caller may time out. Inspect the
current stage before deciding whether to try again.

## Follow a submission

A client sends a request to map a volume. The node accepts it. If a second client asks about the same data, which device belongs to the first request? The intake assigns a distinct reservation to each request. Checking the data still matters after we have found the right answer.

```text
Client                         Node
prepare the message
send once ───────────────────► authenticate the caller
                               admit the edit or reserve the request
read the decision ◄─────────── send verdicts and any reservation
          │
          ├── read_report ───► disclose one result record
          └── outcome ───────► check the reservation and both read grants
```

1. [The client](../store/src/client/submission.rs) attaches the signed parent, original text and proposal reference for an edit. A delegated request carries the requester's evidence separately. Both use [the same sender](../../../../lib/src/client/submission/mod.rs). A preparatory read can fail before any write is sent.
2. [The service](../store/src/server.rs) establishes who is asking. [The intake](../config/src/intake/request.rs) assigns a request ID. Running, acknowledgment and completion can all yield an affirmative first reply. A negative reply can also report a failure after work began. Restoring a sequence at boot has its own contract and can report individual refusals alongside restored entries.
3. [A receipt](../store/src/client/submission/outcome.rs) binds the peer to the exact pair of keys, the live store and this admission. The [store](../store/src/request/reservation.rs) distinguishes its own lifetime and each live admission with separate 16-byte identifiers. The client checks the declaration and verdict against the original reply. The [volume caller](../../inference/service/src/main.rs) also checks the requested root.
4. [The joint observation](../store/src/server/disclosure/outcome.rs) checks the same identities and both addresses under one lock. It verifies the reservation, owner and time, then applies the ordinary field masks. Execution permission alone gives no inspection right on a request. A hidden pair and an absent pair both yield an empty response. A caller with permission to read just the result can still use `read_report`. It verifies the reservation under the same lock and applies the same field masks without revealing the joint stage.

### When a change takes effect before the journal catches up

Suppose you set a link's address and lose the connection. You might have changed the very route the reply would have taken. Check the current settings and history before deciding what to do next. Silence alone cannot tell you what the node decided.

A reply with `awaiting_publication` tells you more. The node accepted the change. Its record for the history and saving programs had yet to reach the local store when the node replied. Keep the request receipt if it supplied one. Sending the same text again asks for new work.

```text
reserve a position → decide → hold the evidence → publish → history and saving
                        │             ▲              │
                     refusal          └── retry ─────┘
```

Follow [the intake](../config/src/intake.rs) from `take`. It holds the apply lock through the decision and the first publication attempt. [The capacity check](../config/src/intake/size.rs) accounts for the original edit, verdicts and the entire resulting configuration. Settings retained while an owner is disconnected consume capacity because the owner can return. This accounting gives no reader access to those settings.

[The publication stream](../../../../lib/src/engine/publication.rs) gives each attempt a position. A refusal can leave a gap. An acceptance holds the exact evidence and any deferred action together. [Delivery](../config/src/intake/publication.rs) uses the intake's writer claim. If an occupied address prevents the write, the existing entry cannot stand in for this decision. The periodic tick or a later submission tries to publish the same bytes. Later changes wait behind that entry or receive a refusal. The old request never runs a second time to repair its history.

This ordering lasts for one live intake. An acknowledgment from the store establishes publication. History and saving have their own work to do afterward. A crash before publication can lose the outstanding entry. A permanent write failure can keep later changes blocked.

[The socket test](../config/src/intake/publication/tests.rs) follows one accepted inspection through a collision, a delayed write and a second inspection. [The comparison](../config/src/intake/publication/cases.rs) exercises the same 64 delivery schedules as [the proof model](../../../../lib/proofs/Engine/Publication.lean). Run `make fields` from the distribution root.

### Why the public ID has three parts

Two restarts can show the same time and both intakes can be handling their first request. The intake gives the store the current second and apply number. The store adds a fresh 128-bit value and returns the resulting `seconds.apply.occurrence` as the public request ID. It uses the kernel's random source and refuses the request if the source fails. Clients should retain the complete ID as an opaque string.

An owner that preserves an answer over a planned reboot preserves that public ID with it. A different request for the very same release would have a different ID, assuming a fresh occurrence. The private live reservation does not have to survive the reboot. An exact copy of all credentials and records would reproduce the same evidence. This check cannot by itself detect restoration of such a copy.

Losing the first reply can mean losing the ID. Sending again can repeat the work. A receipt applies to the issuing node and its current reservation. It cannot establish continuity across a reinstall. [The greenhouse](../../../../lib/docs/19-connection.md) explains the distinction.

## Follow a change

```text
             Unix socket and signed program declaration
                                 │
                   Linux authenticates the caller
                                 │
                  Store locks the current state
                                 │
               Ring checks claims and the proposal
                                 │
                        Engine::submit
                          │         │
                   all accepted   refused
                          │         │
                    install all     │
                          └────┬────┘
                         record outcome
                               │
                filter notices for each reader
```

1. [Start at main](src/main.rs). The program checks the release vocabulary, reads the installed declarations and constructs the [store](../store/src/admission.rs) before accepting connections. The store owns one Engine for ordinary records and typed conditions.
2. [The socket service](../store/src/server/authority.rs) identifies the program. A claim grants an exclusive turn to write a collection. [The writer directory](../store/src/writer.rs) distinguishes the current session from an earlier session with the same number.
3. [A configuration review](../store/src/review.rs) lets the owners answer without holding the store lock. The service takes the lock again to check all the owners, their generations, the earlier settings and each answer. An old acceptance cannot approve a replacement proposal.
4. [The store adapter](../store/src/lifecycle.rs) supplies the affected records and the exact proposal and answer revisions. Follow `Inventory::configure` through `Engine::based_on` into [the shared decision](../../../../lib/src/engine/live.rs). [The Ring](../../../../lib/src/ring/mutation.rs) checks each proposed revision. The Engine installs the entire group before returning any events.
5. [Delivery](../store/src/lib.rs) applies [each reader's restrictions](../store/src/server/disclosure/watch.rs). Two changed addresses can produce two messages. A snapshot taken under the store lock sees the entire installed decision. Receiving a single message does not establish that a reader has received the complete set.

## Follow a single report

Suppose a network program reports the number of packets an interface received. Its signed assignment says which collections it can claim. Its connection identifies the program making the call. Neither tells us whether another writer already holds that collection.

1. [The listener](../store/src/server/authority.rs) decodes the signed assignment. [The Ring](../../../../lib/src/ring/authority/assignment.rs) decides which claims that assignment permits. A program that reviews requests can read its inputs without acquiring their output collections.
2. Follow `Store::update` to `State::authorize` in [the store](../store/src/lib.rs). The store holds its lock while the [writer check](../../../../lib/src/ring/enforcement.rs) consults the current session and claim. Only then can the program receive a detailed schema error. The store validates the bytes against the admitted description.
3. [The adapter](../store/src/lifecycle.rs) passes the checked report to [the Engine](../../../../lib/src/engine/hosted.rs). The caller's expected revision still has to match. A withdrawal needs the same authority. Cleanup is a separate operation bound to a holder, label, destination and revision.
4. [The reader](../store/src/server/disclosure.rs) translates a graph or a schema back to its subject. [The Ring](../../../../lib/src/ring/disclosure/policy.rs) checks the original grants and every restriction. A client that may read or run a check can discover it without being able to inspect another client's request.

When an owner disconnects, a setting can remain installed. Its class still governs the next claim and which cleanup work is allowed. The [handoff tests](../store/src/lifecycle/tests.rs) exercise that gap. A result can have work of its own left to finish. [The interleaving test](../store/src/split/tests.rs) follows two requests while only one result is being withdrawn.

## Follow a read

A person looking at a link may be allowed to see its counters while the address that supplied a reading stays private. Even a byte count can disclose something if it includes the length of that hidden address.

1. [The CLI](../../../../cli/src/get.rs) asks [the connection](../store/src/client.rs) for a reader. A reader borrows that connection. It has no method to write, sign or fetch a secret.
2. [Ouro’s client](../../../../lib/src/client/mod.rs) asks for a catalog, one record or a page. [The adapter](../store/src/client/query.rs) sends the question with the caller’s existing restrictions and timeout.
3. [The service](../store/src/server/disclosure.rs) decides what can be shown. The count of bytes covers the disclosed fields. [The listener](../store/src/server.rs) divides the resulting ordered rows into [pages](../../../../lib/src/client/page.rs). A continuation only appears when another visible row exists.
4. The client checks the reply against the requested address and cursor. Each call can observe a newer state. Use a watch when it matters which records changed between observations.

Run `make fields` from `os/`. [The socket test](../store/src/tests.rs) named `query_cases` asks the same 256 questions as [the greenhouse model](../../../../lib/docs/16-client.md). It constructs the disclosed rows in the store. The separate restricted-reader test checks whether a private address affects a page or a byte count.

## Follow a watch

A person opens the console while the network is coming back. The first report looks good. The clock's failure is still in transit. The console can show each report as it arrives, but the node must wait before deciding that all of them hold.

1. [The store](../store/src/lib.rs) takes the record snapshot, collects the current conditions and registers the watch under one lock. [Disclosure](../store/src/server/disclosure/watch.rs) happens before counting or queuing. An unrelated reader's activity cannot add to this reader's count.
2. [The listener](../store/src/server.rs) can divide the records into parts. It sends the count of initial conditions with the whole snapshot or its final part. If the opening cannot fit in the queue, the service ends the subscription without certifying a complete set.
3. [The Linux client](../store/src/client/watch.rs) owns the connection and translates replies into inputs for [Ouro's ordered receiver](../../../../lib/src/client/watch/stream.rs). A local timeout preserves progress. A broken connection requires a fresh opening. A watch of one collection never includes conditions.
4. [The node](../../systems/node/src/conditions.rs) waits for the full set. [History](../config/src/bin/config/history.rs) starts its readiness interval from a complete opening and restarts the wait after a gap. A snapshot tells us what stands now. It cannot fill a gap in observation.

Run `make fields` to compare [the decoder](../store/src/client/watch/tests.rs) with [the Lean model](../../../../lib/proofs/Client/Watch.lean). The [socket tests](../store/src/tests.rs) exercise delivery, restricted counts and loss of a slow reader. [Did the tray move?](../../../../lib/docs/17-watches.md) explains the guarantees a client can rely on.

## What the service still owns

The Engine has exclusive access to its records during a turn. Linux holds the surrounding lock while checking identity and grants, updating the vocabulary and request indexes, and delivering the permitted changes. This is why access to the raw store or a hosted Engine is restricted to trusted service code.

One private receipt per address allows an investigation to follow an accepted configuration to the proposal and verdict revisions behind it. The latest 1,024 receipts stay in memory. The sequence belongs to this run. Retaining evidence across a restart is the job of [history](../config/src/bin/config/history.rs). A decision in memory cannot guarantee that the disk write completed.

## Three answers to the same question

Imagine asking whether a network configuration took effect. [The socket test](../config/src/tests.rs) named `socket_reviews_leave_private_receipts_for_refusal_change_and_confirmation` follows three attempts.

1. A client supplies just one interface. This example's owner requires a loopback interface too. [The intake](../config/src/intake/configuration.rs) records a refusal against the proposal before withdrawing it. There is no change to the settings.
2. The client supplies both interfaces together. The Engine records which two proposals and which two owner verdicts supported the change. Both settings share one transaction.
3. The client asks for those settings again. The supporting records are new. The settings keep their revisions. This lets an investigator distinguish confirmation from silence without waking a reader waiting for a change.

## What did each owner approve?

A namespace can contain two settings of the same kind. Its owner could say yes twice and the wrong change could still land if the questions were exchanged. Follow [one review](../../../../lib/docs/21-review.md) through the shared Engine.

1. [Configuration intake](../config/src/intake/configuration.rs) merges the edit, preserves masked fields and supplies the expression evidence. Emptying a namespace is a separate proposal that must stand alone.
2. [The store](../store/src/review/candidate.rs) gives each setting a position within its namespace. The owner's question and the installed document come from that same setting. References help the owner evaluate an expression. The installed setting retains the expression itself.
3. [The review](../store/src/review.rs) remembers the owner generations and prior settings. Publishing a proposal requires a vacant answer. The store remembers the proposal revision and the first verdict revision it observes. Owners can work without holding the store lock.
4. To publish, the store reacquires the lock, checks the scope, proposals and affirmative verdicts, and installs the batch with its evidence. A replaced yes requires a new review even if it says yes again. A refusal leaves the active settings alone.

Run `make fields` and find the 64 review cases. [The store test](../store/src/review/tests.rs) checks the final values in both rooms after each decision, including preservation of an intervening edit.

## Try it

Run `make fields` from the distribution root. [The meter comparison](../store/src/server/authority/comparison.rs) supplies the route and delegation inputs from [the model](../../../../lib/proofs/Ring/Enforcement.lean). It uses real sessions, claims, encoded values and the filtered reader. [Who can change a reading?](../../../../lib/docs/15-enforcement.md) explains how to read the table. The [live comparison](../store/src/review/tests.rs) exercises both the private receipts and the reader’s watch. The same file contains a race between two approved reviews. [Which change took effect?](../../../../lib/docs/14-live.md) explains why only one can win when both rely on the same prior settings.
