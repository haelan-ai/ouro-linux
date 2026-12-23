# Records and changes

A person asks for a change from another computer. A controller reports
what it observed locally. Both need a record of who spoke and a decision
about what the caller can do.

Start in [the state service](service/src/main.rs). Before taking a request,
[bootstrap](service/src/bootstrap.rs) loads the inventory. The server
uses that inventory to construct the services attached to the store.
[The walkthrough](service/README.md) follows a caller through the checks.

| Responsibility | Code |
| --- | --- |
| Accept a remote connection | [API](api/) |
| Serve records to local programs | [Service](service/) and [store server](store/src/server.rs) |
| Read a document and ask its owners to review the change | [YAML](yaml/) and [configuration intake](config/src/intake.rs) |
| Apply the shared decision to the live records | [Store](store/src/lib.rs) and [contract](../contract/gateway.rs) |
| Preserve and recover evidence | [Journal](journal/) and [envelopes](envelope/) |
| React to records and exercise that behavior | [Controller library](controller/) and [test harness](harness/) |

When tracing a change, keep the caller, the owner of a type and the
reader of a result separate. Each can have a different grant.

## Confirming a controller observation

A condition can cite a single state field such as
`time.Sync.v1.state#synced`. To let readers verify a check,
the controller marks that public fact with `Mark::Confirms` and the exact
successful value. It includes [two sample fields](config/src/observation.rs)
in the state schema. Neither field contributes to drift.

* `revision` is the version of the configuration record named by `source`
  when the controller took its inputs.
* `observation` increases with each completed check under that revision,
  even if the result is identical. A reread keeps the same number.

Both are positive decimal strings. Omit the pair when the inputs cannot
be traced to a specific revision. Readers use `Criterion::declared` and
`Criterion::confirmation` on records visible to them during one continuous
watch. A display color or the passage of time supplies no evidence.
See [the clock poller](../systems/time/src/poll.rs) for an example.
