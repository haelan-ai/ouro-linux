# Examples

Each folder here is something an organization can do with a node, with a
README that walks through it. The folders follow the documentation's own
concepts, so each example sits beside the idea it shows:

| Folder | What it holds | Explained in |
| --- | --- | --- |
| `config/` | config: intents a node keeps until they're replaced | the Node book's Records and Config chapters |
| `intents/` | one-off intents, which a node carries out once | the Node book's Records chapter, under Classes |
| `agents/` | agents, as the documents that define them | the Language models book's Agents chapter |
| `plugins/` | plugins, in Rust, that a node takes as extensions | the Node book's Plugins and Extensions chapters | Those with a scenario of their own in CI (`cargo xtask run`) fail the
build when they stop working; the rest are checked by `cargo test -p examples`.

| Example | What it shows |
| --- | --- |
| [intents/offer](intents/offer) | Asking the network what a DHCP server would offer, changing nothing: as a person, and as one of an agent's tools |
| [config/node](config/node) | A whole node's config in one file: links, hostname, the model and the agent that looks after it |
| [config/static-network](config/static-network) | A fixed address, route and resolver, and a hostname read from the node's own disk |
| [config/models](config/models) | Models as config: one file behind two names, each with its own system prompt |
| [agents/taught-memory](agents/taught-memory) | Teaching an agent what the people who run a node know, as signed config |
| [agents/per-domain-agent](agents/per-domain-agent) | An agent whose tools narrow by Cynefin domain |
| [agents/reviewer](agents/reviewer) | A second agent, asked about a change before a person applies it |
| [config/cluster](config/cluster) | Nodes that attest each other and quarantine one that fails |
| [intents/upgrade](intents/upgrade) | Stage a release by day, then ask for it in the maintenance window |
| [intents/named](intents/named) | Intents kept by name in `~/.ouro/intents`, so `ouro apply reboot` and the like just work |
| [plugins/hello](plugins/hello) | The smallest whole plugin, in Rust, added to a node as an extension |
| [plugins/facts](plugins/facts) | A plugin that brings facts from outside systems, such as an inventory or NetBox, in as state config can read |
| [plugins/lookup](plugins/lookup) | A plugin that offers one thing a node can be asked to do once, looking a name up, as an intent a person applies and an agent can be given as a tool |

`cargo test -p examples` checks every config document here against its owner's schema and rules, and `cargo test -p hello -p facts -p lookup` the plugins' own config sides.

The commands assume `ouro` reaches the node (`--node`, or the
default `127.0.0.1:50000` that `make boot` forwards) with credentials
that permit them, and that config is signed by the signer
`OURO_SIGNER` names (`make signer`).
