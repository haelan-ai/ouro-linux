# Follow a packet count

```sh
ouro get network.Link.v1 -o reference
ouro get network.Link.v1.state -o schema
ouro get network.Link.v1.state/eth0 -o yaml
ouro get network.Link.v1.state.series/eth0
```

Read those commands as four questions. What does this mean? How is it described? What is the current reading? How has it changed? Use an interface your node actually has. Your credentials determine what you can see.

## Start at the declaration

The live writer and host tools can both call
[`network::observations()`](src/lib.rs) for the published descriptions of
network state and telemetry. [The writer](src/main.rs) adds its own
prerequisites and configuration declarations. A schema tells us what
the fields mean. To learn which route the kernel selects for a particular
IPv4 address, ask [`network.Path.v1.check`](src/live.rs). Its neighbor
state comes from the cache. The separate `network.Solicit.v1.check` asks
the kernel to probe the next hop. Check the address, link and next hop
before comparing replies because the route can change between checks.

The [link declaration](src/observed/link.rs) has a row like this.

```rust
"rx_packets", Statistic(0), PACKETS, "packets received", YES;
```

* `Statistic(0)` selects the first 64-bit word of Linux's `rtnl_link_stats64`. This is the part the kernel expert supplies.
* `PACKETS` identifies a [unit](../../state/config/src/foundation.rs). Its definition points at [count, which points at measurement](../../../../lib/src/foundation/standard/measurements.rs).
* The description tells the reader what we counted. `YES` preserves the existing permission to include the raw count in an anonymized export. The derived rate needs its own decision before it can be exported that way.

The local Rust macro generates a source binding, an `Observed::counter` and an `Observed::rate`. The [compiler](../../state/config/src/schema.rs) looks up the exact definitions in the [catalog](../../contract/foundation/measurement.rs). A missing unit, a different version or a unit of volume cannot fill the role of a count. A contributing program can use `published_in` with its extended catalog.

With access to the definitions, the interesting parts of the generated YAML look like this.

```yaml
type: network.Link.v1.state
schema:
  class: state
  fields:
    - name: rx_packets
      type: integer
      value: measurement
      unit: packets
      unit-definition: foundation.Definition.v1.definition/packets.v1
    - name: rx_packets_per_second
      type: integer
      value: measurement
      unit: packets/s
      rate-of: rx_packets
```

Other fields, descriptions and bounds are omitted here. The [store](../../state/store/src/described.rs) checks the local relationship, the units and sensitivity. It checks the form of a unit address. Resolving the definitions is the compiler's job. A writer can still misreport a physical observation.

## Where did the number come from?

[The controller](src/main.rs) starts a [generator](src/counters.rs). Its sampling pass takes one link dump over [rtnetlink](src/link.rs) and reads the interrupt table once for all interfaces. [Linux documents](https://docs.kernel.org/networking/statistics.html) why reading each statistic through a separate sysfs file repeats work. The sampler still wakes once a second. Observing an unchanged count takes a second observation too.

An eBPF program attached to `net/netif_receive_skb` answers a different question. Did the packet reach this point in the stack while the probe was attached? A packet can count at the interface and be dropped before that point. Comparing the two can guide an investigation. Their difference alone cannot tell us how many packets were lost.

[Statistics](src/statistics.rs) compares consecutive samples for the same interface identity. A count of 100 followed by 130 after 1.5 seconds gives 20 packets per second. The [adapter](../../contract/foundation/measurement.rs) supplies the frames and their monotonic times. The [Foundation](../../../../lib/src/foundation/counter.rs) checks every adjacent pair and divides the total change by elapsed time. It rounds to the nearest whole event per second, with ties up. Slow traffic can round to zero. Check the raw counts before concluding that nothing moved.

| What we saw | What appears on the record |
|---|---|
| First sample | Count only |
| Two comparable samples with the same count | Rate of zero |
| Counter decreased or a reading went missing | No rate for that interval |
| A new interface identity or a gap of at least two sample intervals | A new baseline |

There are limits to what sampling can establish. An unobserved reset followed by enough traffic can leave a larger count. A stalled collector can leave an old observation on the node. Check freshness as well as value. A reset request takes a fresh snapshot before touching the link.

## Who uses the result?

The count and its rate are fields on a single observation. They arrive together under the existing writer claim and read policy. The field's meaning determines its eligibility for a graph. A second copy of the reading would introduce a second opportunity for the two to disagree.

| Consumer | What it derives |
|---|---|
| [Store](../../state/store/src/series.rs) | A bounded series of eligible measurements. The [declaration](../../state/service/declaration.yaml) sets one hour and 200,000 points across the store, in memory. |
| [History](../../state/config/src/bin/config/history.rs) | A moving measurement alone does not trigger a persisted change. |
| [CLI](../../../../cli/src/get/reference.rs) | A readable manual and a YAML view of visible schemas. |
| A graph or agent | Names, units, recent points and the relationship between a rate and its source. A diagnosis still needs evidence. |

## How to check the result

Run `make unit-test` for Linux field positions, changes of identity, missing samples and schema checks. Run `make rates` for the [Lean model](../../../proofs/Rates.lean) and 288 pairs of observations. The check compares the model with the protocol, the [link decoder](src/statistics.rs) reading synthetic kernel frames, and a [greenhouse instrument](../../../../lib/examples/compare/rate.rs) reporting through the Engine. The examples share the counter implementation. Linux keeps its own store, writer checks and instrument identities. The comparison ends at the collector's output. It exercises unsigned 64-bit arithmetic up to its limit. The published [integer shape](../../state/config/src/schema.rs) has a signed 64-bit upper bound. A successful arithmetic test above that bound says nothing about whether a reader can accept the value.

The QEMU smoke test also asks a live node for both traffic counts, both rates and the generated schema.
