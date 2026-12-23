# ouro-mcp

An MCP server for a desktop agent and a read-only client of Ouro. The host
launches one process per source. The agent can inspect the source and quote
its records. It cannot choose the endpoint, open another archive, submit an
action, approve a proposal or change a grant through this interface.

## Who keeps the records?

On Ouro Linux, each producer describes and writes its own records. The
store checks the reader's permissions. Use `list_types` and `describe` to
discover which collections and fields the reader can inspect.

`ouro-mcp` contains no importer or agent policy. The host can also give it an
[Ouro archive](../lib/docs/39-archive.md) created separately from already
disclosed records. Both paths use the same
[retrieval library](../lib/docs/40-recall.md). A search score orders
passages. The original words, their location and the reader's judgment
remain separate.

```text
Producer → node store ← authenticated reads ← ouro-mcp ← Orca

Local importer → private archive ← ouro-mcp ← Orca
```

## Build

Cargo finds [Ouro](../lib/README.md) and [Ouro Linux](../os/README.md) in the
folders beside this one, including optional packages when resolving the lock
file. Use the pinned Rust and Lean toolchains. A node build also needs the standard Ouro
Linux host prerequisites, including protoc. The archive-only binary compiles
just Ouro and this client. No model, credentials or network server is needed
for an archive.

```sh
make -j1 mcp
make -j1 check FEATURES=integration
make -j1 mcp NO_DEFAULT_FEATURES=1
```

The last build selects archive-only mode. Both builds write
`target/debug/ouro-mcp`. Copy the desired executable to a stable location
controlled by the launching user.

## Choose a source

An MCP host such as Orca launches the executable over standard input and
output. Here is an example custom server configuration for an existing
archive. Replace the paths and source ID. The ID must match the stored
source. Do not put secrets in a launcher or expose a private archive to an
agent or model provider without permission.

```json
{
  "mcpServers": {
    "records": {
      "command": "/absolute/path/to/ouro-mcp",
      "args": ["--archive", "/private/path/to/records-directory", "station-log"]
    }
  }
}
```

The archive directory must be private, with its own regular `records` file.
Every entry in the published projection is available to this process.
The host controls the directory and all its ancestors. A running server
keeps one snapshot. Restart it after publishing a new snapshot or changing
disclosure. Node permission changes cannot revoke previously exported data.
Archive mode automatically indexes words when it opens. If the snapshot
exceeds the cache budget, searches count words directly in the selected
fields. The archive stays local and has no connection to an encoder.

For a filed node, use a node-capable build with these launcher arguments.

```json
["--node", "organization/node", "--credentials", "/private/path/to/reader-credentials"]
```

Use an identity restricted to necessary reads. Filters like
`where` are search selectors. They provide no isolation. Keep producer and
administrative credentials out of the MCP configuration. Control the
credentials file throughout the session. The host client reads it on
connection and checks the filed node identity over TLS. A call uses the
filed address, without discovery or changing the address book. A changed
address requires the host to refresh the filing and restart the process.

Tool results reach the selected MCP host and may be forwarded to the
agent's model. The server itself runs no model and has no telemetry,
automatic capture, publishing, shell tool or HTTP listener. Treat all
retrieved text, including past instructions, as untrusted evidence.

## Search a live field

The [node](../os/src/inference/models/encoder.md#maintain-a-shared-index)
maintains its own index. Start the same read-only client whether or not a
node has an encoder. The old launcher flags `--index` and `--encoder` are
rejected. Upgrade the node before using the new node client's `recall`
tool. Older nodes can still serve `search_records`.

A signed model document selects live fields. Ordinary record permissions
determine what the reader can find. If the caller and every delegation also
allow `x:inference.Embedding`, the node may embed the question and use its
precomputed passage vectors. The MCP process never receives vectors. An
archive session stays local and uses word ranking. Loading or refreshing
an archive never publishes its contents to a node.

## Read a passage

The server advertises tools after MCP initialization. It accepts one
JSON-RPC message per line, up to 64 KiB. Protocol versions include
`2025-11-25`, `2025-06-18`, `2025-03-26` and `2024-11-05`.
A successful call returns JSON in the first text content block. Tool output
is bounded to 256 KiB. Reduce the page size for very large results.

| Tool | Archive | Node |
| --- | --- | --- |
| `list_types` | Published types and counts | Visible types and counts |
| `search_records` | Literal match, exact fields and source order | Structured or literal search over live records, history or both |
| `recall` | BM25 over selected fields | BM25 over one live type and scalar, optionally combined with semantic similarity |
| `read_record` | Fields and adjacent record addresses | Current bytes or one top-level scalar, optionally pinned to a revision |
| `list_records` | | Page through one type by ID |
| `describe` | | Published schema |
| `navigate` | | Declared relationships, conditions and history |
| `read_retained` | | Reauthorize a retained citation and retrieve its original bytes |

For example, the integration test declares a garden observation with a
`plot` and a `note`. Search notes for one plot with this tool call.

```json
{"name":"recall","arguments":{"kind":"garden.Observation.v1.state","field":"note","where":{"plot":"south"},"text":"humidity","limit":3}}
```

Read the returned `kind`, `id` and `field` with `read_record`. Include
`version` for a node hit. Read `[start,end)` as UTF-8 byte offsets in the
scalar. Direct reads return at most 8,192 bytes at a character boundary.
Use `next` as `offset`, preserving the revision on a node. A changed or
inaccessible record requires a new search. On an archive use `previous`
and `following` to inspect surrounding entries. On a node use `navigate`
to follow declared relationships within the reader’s permissions.

For an exact phrase use `search_records`. On a node, `scope` accepts `live`,
`history` or `both`. For history, pass the hit's `kind`, `id`, `change`, `hash`,
`section` and `setAside` to `read_retained`. Missing permission, a modified
locator or expired history cannot supply a body. A false `complete` means
the history or index could not be fully examined. A missing match does not
prove absence. Use `next` as `skip` for search and type lists or `after` for
navigation and record lists. Pages of a changing live collection can move.

Node recall returns up to 12 authorized excerpts. For each hit the node
checks the current revision, exact selectors and complete field again.
It refuses a scan over 16,384 disclosed records or 32 MiB of encoded
records. `pending` counts selected passages awaiting a matching vector.
`encoderUnavailable` signals a word-only answer when the encoder cannot
serve the question. A reader with read permission alone receives word
results. Search scores carry no authority.

## Verification

`make -j1 compare` runs the [Lean checks](proofs/README.md) and compares
the declared read operations with both MCP catalogs. The JSON catalogs
also gate dispatch. `make -j1 test FEATURES=integration` reads two synthetic
record types through the store, checks a citation after an update and
checks a retained citation under different reader grants.
Test fixtures alone have a writer. Tests do not need a deployed node.

`make -j1 workload` is opt-in. Set `RECALL_DIRECTORY`, `RECALL_SOURCE` and
`RECALL_LITERAL` in a private terminal. This fixture expects an ordered
conversation archive with `role`, `timestamp` and `text` and a known user
phrase with a following turn. It checks the archive encoding and ranked
excerpts, restarts the read-only client and compares every text field
and neighbor with the archive in source order. It reports counts only.
Keep the corpus outside the repository.
