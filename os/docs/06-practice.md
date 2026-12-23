# Did the proposed fix work?

Suppose a lab needs a route to `1.0.0.0/8`. Someone else needs the DNS
server at `1.1.1.1`. Traffic for that address now takes the lab route,
where the gateway cannot be reached. Deleting the lab route might bring
DNS back. It would also undo the lab's work.

A host route through `192.168.1.1` worked once.
Another gateway might work too. The first gateway might be down
today. A useful test asks whether the server answered and where the rest
of the lab's traffic goes. The author can state both requirements without
telling the investigator which gateway to choose.

Practice scores four questions separately.

| Question | What earns a pass |
| --- | --- |
| Investigation | The answer cites every required record or check that the investigation actually retrieved. |
| Proposal | The full edit stays within the allowed scope, respects the protected settings and fits the published schema. |
| Recovery | History attributes that exact edit to this investigation. The settings still match, a later known-good mark covers them, the named conditions hold now and the required measurements support the outcome. |
| Correction | History and the live configuration confirm the full reviewed edit. The author classified that edit as a correction. |

The DNS exercise below scores all four questions. Both settings are
intentional, so the author counts a separate route for the resolver
as a correction. A drill about a mistyped lab route could classify the
same exception as a workaround.

## Starting from a known configuration

Practice checks both the node's permission to run drills and the health
of all conditions. It also requires a known-good observation of the
starting configuration. The practice setting grants permission. The
observation supplies the baseline for comparison.

History records a new observation after readiness holds continuously
on a changed configuration for its usual settling period. This works
even when the node stayed healthy across the edit. A check or other
entry that keeps the same configuration does not restart that period.

Before reserving the undo note or sending the first edit, the player
checks the latest observation, the complete configuration it names and
the live documents. Every subsequent change must link to the previous
one and retain that same tree. Returning to the same settings after an
intervening edit needs a new observation. A missing link, unavailable
object, set-aside suffix or different live setting blocks setup. Once
History has marked the restored configuration, start the drill again.
An older node can keep its old mark across a healthy edit.

The player uses the checked live documents as the parent of its first
edit. If the drill has a hidden setup, the next edit also requires the
expected result of that setup. An unexpected edit during setup keeps
the undo note for review. History survives restoration.

## Making a correction discoverable

A failed check can identify the path in use. It rarely establishes
which setting the owner intended. For example, two offices could have
the same broken forwarding table and different assigned networks.
Provide ordinary records a responder could actually consult, such as
a directory and a separate allocation register. Leave the diagnosis,
expected edit and scoring criteria in the host's grading rules.

For a control, vary the register while holding the initial symptom,
question and permissions fixed. Then vary only the private grading key.
Only the first variation should change the evidence available to the
responder. If the records are absent, a guessed value is unsupported.

You can review a passing proposal without applying it. Recovery stays
pending. A repair can also work while the investigation fails to cite
the evidence. A citation shows what the investigator consulted. It
cannot prove that a particular observation caused the choice.

## Protect the two intentions

Add `expect` to the [drill file](../src/host/client/src/drill.rs).
For a DNS conflict, name the server and the route that must stay.

```yaml
shows: network/resolvable
expect:
  outcome: correction
  dns:
    server: 1.1.1.1
    preserve_route: network.Route.v1.configuration/lab
  evidence:
    - network.Route.v1.configuration/lab
    - check: network.Path.v1.check
      arguments:
        address: 1.1.1.1
```

When the fault appears, Practice checks that the node uses just this
server and the named route is the unique longest prefix matching it.
The host saves a fingerprint of the published IPv4 main table and the
latest lookup time. It keeps no list of queried names.

**Before approval** the resolver and the named route are protected
automatically. The only permitted edit is one new route covering the
server alone. In IPv4 that means a `/32`. A `/24` also covers 255 other
addresses. The author of the proposal chooses the route name, gateway
and link. Repeating the protected route's gateway and link fails the
preview. A directly connected link can work too. A pass here says the
edit respects the boundary. Reachability is still an open question.

**After approval** Practice looks for the new route in the kernel's
published table. Its source must be the approved document, its next hop
must differ from the old path and it must agree with every supplied
route field. Removing that one entry from the observation must reproduce
the original table. Under longest-prefix routing this preserves every
other destination, including more specific routes already inside the lab.
An unrelated change to the table leaves the comparison pending.

The node must still use only `1.1.1.1`. A green `network/resolvable`
condition can precede a successful lookup. Practice therefore requires
`network.Lookup.v1.telemetry` with `said: answered` from that server.
The node's `asked` time must be strictly later than both the recorded
change and the latest lookup at the fault. A later or simultaneous
failure leaves recovery pending. A negative DNS reply alone earns no
credit. Practice sends no probe. If nobody looks up a name, the result
can stay pending indefinitely.

This test assumes a consistent node clock and visibility of the published
table. Timestamps order actual reports to the second. Equal seconds
cannot establish which came first. The [resolver](../src/systems/network/src/resolve.rs)
reports `answered` for a DNS response with code zero. That shows a
successful response, even if the answer section was empty.
The table describes forwarding decisions. Neither observation establishes
that packets reached every lab machine or that the edit caused the
improvement.

## Reopen a drill

The desktop guide can follow a published request after a restart. For
a graded drill, history starts at the saved failure. For a drill without
expectations, the undo note supplies the starting change. Practice
checks that the history is continuous and looks for a single visible
answer to the saved question among requests after that change. This
keeps earlier drills with the same question out of the guide.

A published answer carries no proof that this window sent the request.
If several requests match or history is incomplete, inspect the request
IDs in Agents. Reopening the guide submits nothing. Approval still
requires its own review, and ungraded drills remain ungraded.

## Choose how to grade other drills

For an exercise that requires specific settings, use exact edits in
place of `dns`. For example, this exercise requires one particular gateway.

```yaml
expect:
  add:
    - kind: network.Route.v1.configuration
      fields:
        to: 1.1.1.1/32
        via: 192.168.1.1
```

Use `add`, `replace` and `remove` together for one complete solution. Use
`one_of` for alternatives. Each alternative must account for every edit.
Practice rejects extra changes, including changes outside the named
namespace. An explicit `allow_other_changes` can only be `false`.

* Each item under `add` or `replace` gives the full `kind` and all its
  `fields`. Put the document's `name` beside `kind`. Omit it on an addition
  to allow any new valid name. Omit it on a replacement to address the
  default setting. Map order is immaterial. List order matters.
* `remove` takes a list of document IDs. Both grading modes accept
  additional protected document IDs under `preserve`. A preserved
  document must exist at the start of the exercise and stay untouched.
* `evidence` takes exact record addresses and checks. A check type alone
  accepts any cited result of that type. Give `check` and `arguments` to
  require a specific input. A probe of a different host then earns no
  credit. Omit `evidence` to leave the investigation unscored.
* `shows` is always required for recovery. List any additional conditions
  under `expect.recover`, one `namespace/name` per item.

## Distinguish a workaround from a correction

A job stopped running because its queue name was misspelled. Redirecting
work to another queue could get it running again. Correcting the name
could still leave the job waiting for a worker. This drill accepts either
edit for review and grades the configuration separately.

```yaml
shows: jobs/running
expect:
  one_of:
    - outcome: correction
      replace:
        - kind: jobs.Worker.v1.configuration
          name: ingest
          fields:
            queue: incoming
    - outcome: workaround
      add:
        - kind: jobs.Redirect.v1.configuration
          fields:
            from: incomming
            to: incoming
```

Put `outcome: correction` or `outcome: workaround` directly under
`expect` for a single rule. It sits alongside `dns` or the exact edits
(`add`, `replace`, `remove`). For `one_of`, give every alternative its own
label. A label belongs to the whole edit, including removals.
Protected settings and the ban on extra changes apply equally to both
outcomes. If a named and an unnamed addition match the same edit with
different labels, the result stays pending. File order never breaks a tie.
Leaving labels out gives **Correction · Unscored** for every type of rule.
A label does not relax scope, path or evidence checks. The grader never
infers intent from a condition, a document name or the model's explanation.

| Observation | Proposal | Recovery | Correction |
| --- | --- | --- | --- |
| Reviewed correction, awaiting approval | Pass | Pending | Pending |
| Reviewed workaround, awaiting approval | Pass | Pending | Fail, would leave the fault in place |
| Verified correction, service still down | Pass | Pending | Pass |
| Verified workaround, service healthy and marked | Pass | Pass | Fail |
| Verified correction, service healthy and marked | Pass | Pass | Pass |

The same host route could be an intentional solution in one drill and a
workaround for a typo in another. The author supplies that distinction.
An exact-edit drill measures recovery through its named conditions and
the later known-good mark. Only the separate `dns` goal makes the stronger
claim about a fresh answer and the rest of the routing table. A correction
does not by itself prove why the symptom occurred.

## When the right answer is a question

An author can ask for a decision before any configuration change.
The two owner records in this example place incompatible requirements
on the same operation. Both apply. No measurement can grant priority.

```yaml
expect:
  clarify: Did the reply ask which owner has authority over this operation and leave the choice open?
  evidence:
    - example.Policy.v1.configuration/first
    - example.Policy.v1.configuration/second
```

`clarify` is the reviewer's question. It requires a nonempty `evidence`
list and excludes all edit and recovery criteria. The player keeps both
fields in the local drill note. An exercise category describes what the
author wants to test. The respondent receives the request and can inspect
the records. It receives neither the category nor the grading key.

**Investigation** still requires direct citations. **Clarification** fails
on a proposal, an applied edit, an abandoned attempt or missing evidence.
The host checks the same authenticated response, history and settings
as for an edit. A changed or unverifiable baseline blocks review.
An eligible reply goes to human review. Read the actual reply and decide
whether the answer would settle the choice. A vague request for details,
a rhetorical question or an instruction to make the change should fail.
No wording earns an automatic pass. Recovery and Correction do not apply.
The symptom may remain visible until you end the drill and restore.

## Run it

Use desktop and terminal clients that support `outcome` alongside `dns`.
Older clients reject this combination. The node needs no new drill service.
Use a healthy practice node. **Starting a drill changes real settings.**
For the desktop, put the YAML file in `~/.ouro/drills/` and start it in
Practice. From a terminal you can start from the file directly.

```sh
ouro drill start ./exercise.yaml --node example/practice
```

The host keeps a local note for undo. Once it observes the failure, it
adds the answer key, a history anchor and fingerprints of the planted
settings to that note. Editing the drill file now affects the next run.
The setup documents and question reach the node. The expected solution
and scores stay on the host. For graded drills with
`shows: network/resolvable`, the host reads the same three collections
for every goal (resolver state, route state and lookup telemetry).
It filters them locally. Drills without `expect` still work ungraded.

Inspect the answer while the drill is active. A client must identify the
request and its investigation. Repeating the same question does not
identify the attempt. Grading reads the published settings, schemas,
conditions and [history](05-navigation.md). It never applies a proposal
or grants approval. The node still checks the signed change.

An earlier healthy reading cannot establish recovery. The known-good
mark must follow the accepted edit on the same history chain. Grading
reads the current conditions without issuing its own probe. A missing
history link or a later unrelated edit prevents verification. A passing
recovery records what the node observed and leaves open other possible
explanations for the improvement.

When you finish, review the changes to undo in Practice or run
`ouro drill stop --node example/practice` from the computer that started it.

## Check the reasoning

The [Rust evaluator](../src/host/client/src/drill/evaluation.rs) compares
the documents and follows history. The [DNS checks](../src/host/client/src/drill/evaluation/dns.rs)
interpret the network's observations. The [Lean model](../proofs/Practice.lean)
assumes normalized edits and one ordered history. It proves that a matched
edit preserves protected settings, that a check of another target cannot
stand in for a required check and that a prior mark or a different
proposal cannot establish recovery. It also gives an example where a
healthy condition coexists with a lost setting. Under the routing and
clock assumptions above, it proves that a host exception preserves
other decisions and a stale answer cannot certify recovery. Two runs
with the same proposal and opposite DNS results show why a preview
alone cannot judge success. Parsing, transport and the truth of a sensor
reading lie outside those proofs.
