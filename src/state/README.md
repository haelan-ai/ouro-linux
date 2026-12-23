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
