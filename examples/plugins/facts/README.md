# Facts from outside systems

Most organizations already keep facts about their machines somewhere else: an inventory, a CMDB, NetBox. `facts` is a plugin that brings them onto the node as state, so config can read them through expressions and agents can see them like any other fact. The node only reads the facts and acts on them; the business logic stays where it already lives.

| File | What it is |
|---|---|
| `src/lib.rs` | its config side: the kind it owns, `facts.Source.v1`, where each source is, and how records become devices. Its tests run on any computer. |
| `src/main.rs` | the plugin: it reads each source every minute, on a thread of its own, and publishes what it found |
| `sources.yaml` | two sources: a file the extension carries, and an export served over HTTP |
| `hostname.yaml` | config that reads a fact: a hostname with the machine's rack in it |
| `facts/` | the extension, named `facts`: `plugins/facts.yaml`, the plugin's declaration; `share/devices.yaml`, an inventory's records; and `bin/facts`, the program, once it is built |

## Sources
A source is one URL, and its scheme picks how it is read:

| Scheme | Read from | Trusted because |
|---|---|---|
| `file:///…` | a file on the node, such as `/extensions/facts/share/devices.yaml` | it ships inside the extension, signed and verified with the release |
| `http://…` | a server, with one plain HTTP GET | only the network: plain HTTP proves nothing about who answered, so use it only where the network is trusted |

A new kind of source, such as NetBox's own API, is a new `Location` in `src/lib.rs` and a new arm in `main.rs`'s `read`, and nothing else changes. HTTPS would need a TLS library, which is a crate the node takes only with approval; until then, export NetBox's devices to a file, or serve them on a trusted network.

Records are YAML documents, one per machine: a `name`, then any fields, each plain text:

```yaml
name: node-1
address: 10.0.0.11
rack: r12
role: storage
```

## Build it, and add it to a node

```sh
cargo test -p facts
cargo build --release -p facts --target aarch64-unknown-linux-musl
mkdir -p examples/plugins/facts/facts/bin
cp target/aarch64-unknown-linux-musl/release/facts examples/plugins/facts/facts/bin/
ouro extension pack examples/plugins/facts/facts facts.tar
ouro release stamp --extension facts.tar target/releases/boot/generic.tar stamped.tar
ouro upgrade stamped.tar
```

Packing signs the image with your project's release key, so `ouro project ceremony` comes first, or `ouro unlock --project` where the project is sealed; the stamp takes only an image a project it knows signed.

## Use it

```sh
ouro apply --signer target/admin.signer.pki examples/plugins/facts/sources.yaml
ouro get facts.Source.v1.state              # devices=3, or error= and why
ouro get facts.Device.v1.state/node-1       # address, rack, role, site, and source=facts/facts.Source.v1/inventory
```

Config reads a fact through an expression, and follows it when it changes:

```sh
ouro apply --signer target/admin.signer.pki examples/plugins/facts/hostname.yaml
```

The hostname becomes `node-1-r12`. Until the fact is published, the document waits, accepted but not acted on.

## What it shows
- **Pluggable sources.** Where facts come from is one URL in config; how each kind is read is one small piece of code.
- **Facts as state.** Each device is an ordinary state record, with its cause on its last line, so `ouro`, expressions and agents read it with nothing added.
- **Refuse rather than half-publish.** A record the plugin can't publish faithfully, such as one without a name or with a field that isn't plain text, makes its whole source an error, named in `facts.Source.v1.state`.
- **A device no source names any more goes**, so the node never keeps a stale fact.

Explained in the Autonomic computing chapter on emergent behavior, in the project's documentation.
