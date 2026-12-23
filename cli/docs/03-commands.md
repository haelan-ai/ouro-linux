# Commands and examples

## Inspect one subject

```sh
ouro get network.Link.v1 -o reference
ouro get network.Link.v1 -o schema
ouro get network.Link.v1.state/eth0 -o yaml
```

The [reference renderer](../src/get/reference.rs) answers the first two questions from visible schemas. The manual includes your access and field descriptions. The YAML view emits one document per type with `type` and `schema` keys. Neither needs live values. The last command asks for the observation itself. See [the counter guide](../../os/src/systems/network/README.md) for an example.

## Follow a read

Use [`ouro navigate`](04-navigation.md) to ask about one address at a
time. For example, `ouro navigate why network/resolvable` asks which
evidence the network controller cited.

Start at [`Store::open`](../src/get.rs). Finding a collection, reading one address and listing a collection use [the shared reader](../../lib/src/client/mod.rs). The [state service](../../os/src/state/service/README.md#follow-a-read) decides what this caller may see. Rendering a reference, choosing a table layout and following a live watch are separate decisions. A failed page ends the listing with an error so a script cannot mistake a partial list for the complete answer.

## Follow a submission

An edit names the configuration it started from. If another person has changed it since then, the node can refuse the edit. A request for work can instead come back with a new ID. [The apply command](../src/commands/configuration.rs) prints the assigned address. You can use it to inspect the record there now.

The [client](../../os/src/state/store/src/client/submission.rs) sends once. An affirmative reply can mean work is still underway. A lost reply can follow a real change. Check the available records and history before deciding whether to submit again. [The state service](../../os/src/state/service/README.md#follow-a-submission) explains what the ID lets you read.

### Follow one answer across connections

[Submit a request](../../os/src/host/client/src/requests.rs) when you need to know which answer belongs to your question. The Rust client resolves the declared result type on the connection that will carry the signed request. Only an accepted reply with a matching reservation produces a `Tracking` value. It holds the destination and the receipt together. The CLI's printed address alone cannot recreate it.

Call `report` to read the owner's answer. Use `outcome` when you need the stage of the request and may inspect both records. Each read checks the original admission again. A missing observation proves neither completion nor failure.

The node can accept the request while its history entry is waiting for publication. Keep the receipt. The warning describes what the node knew when it answered. Sending again may start another job.

## Review a correction

Suppose you preview a return to change 7. Someone adds a document while you read. A fresh calculation at confirmation could delete a document you never saw.

[Prepare the revert](../../os/src/host/client/src/history/review.rs) once. History supplies the target. The live configuration supplies the starting point, called the parent. The client calculates the replacements and deletions and draws the preview from those same documents. Confirmation consumes the plan on its original connection. Even `--yes` prepares a plan first.

If the node refuses an older parent, read the configuration and prepare a fresh review. The parent covers the configuration visible to the editor, with sensitive values masked. It identifies contents. It cannot distinguish two visits to identical visible contents. A mask preserves the live sensitive value. [Signing](../../os/src/state/store/src/client/submission.rs) checks the same starting point even when the receiving node expects the original text.

[Stopping a drill](../../os/src/host/client/src/drill.rs) uses this path too. Automatic cleanup checks what the drill itself changed. When somebody else's edit intervenes, the recovery note stays available for a person to review. A disconnected review cannot switch to another process listening at the old socket.

When a drill includes [expectations](../../os/docs/06-practice.md), the same note also holds the criteria for grading one attempt. Keep the drill open while checking the result. A client that understands the agent's answer can compare its cited observations and proposed configuration with those criteria on this computer. Recovery requires a separate check of history and live conditions. None of these reads approves a change.

## Follow a watch

The [console](../src/console.rs) follows [an ordered watch](../../os/src/state/store/src/client/watch.rs). On reconnection the [browser](../../os/src/machine/terminal/view/src/lib.rs) replaces its rows and discards old conditions. A condition that disappeared during the interruption may never send a clearance on the new connection.

[Focus](../src/focus.rs) waits for the last condition promised with the snapshot so the first drawing describes one instant. When an older source omits the count, Focus can still display a separate read of its conditions. That read may be newer than the records. [The shell](../src/shell.rs) prints subsequent record changes and leaves the initial snapshot out of its change log.

## Commands

The node's command-line client, for an organization running nodes. It runs
on the administrator's computer, never on a node.

Its command line is clap's: `ouro --help`, and `--help` after any
command, list everything. Its commands are verbs on the node, and nouns
for what isn't the node itself, with verbs under them. Every command on a
node takes `--node <host:port | socket>` and `--credentials <file>`:

```text
ouro get [<namespace> | <type>[/<id>]]
ouro navigate <get|describe> <address>
ouro navigate <links|references|members|history|why> <address> [--limit N] [--after TOKEN]
ouro fetch [<namespace> | <type>[/<id>]]
ouro apply [--signer <file>] [--based-on <type/id>] <file.yaml | name>
ouro config diff [<change> [<change>]]
ouro config revert [--yes] [--signer <file>] [<change>]
ouro config sign [--yes] --signer <file>
ouro console [<namespace> | <type>]
ouro verify
ouro stage <stamped release>
ouro upgrade [<stamped release>]
ouro inference verify <model> --trace <https-url> --sha256 <hex> [--node <node>] [--signer <file>]
ouro model chat [--temperature <t>] [--seed <n>] [--tokens <n>] <model>
```

`organization credentials --permit` takes permissions (`read`, `apply`, or
`apply:<scope>` such as `apply:network` or `apply:inference.Model`, `power`,
`upgrade`, `generate`, `recovery`, `probe`), `all`, or a preset: `network`
(read, apply:network, probe), `inference` (read, apply:inference,
generate), `operations` (read, power, upgrade) or `admin` (all). The
console's boot chain screen (`b`) says who the credentials name and what
they permit.

`--signer` can be `OURO_SIGNER` instead; a node stamped with a config
CA takes config only signed.

And on this computer, with an organization's keys, each taking
`--organization <name>` (the organization's folder):

```text
ouro organization ceremony [<dir>]
ouro release stamp [--extension <file>]... [--yes] <generic release> [<stamped release>]
ouro node install [--size <size>] [--config <file>] --signer <file> <stamped release> <disk>
ouro organization credentials --permit <permissions | preset | all> <name> [<file>]
ouro organization signer <name> [<file>]
ouro extension pack <dir> [<file>]
```

Tab completes commands and options. For `get` and `fetch`, it also asks
the node for namespaces, types and IDs as you type. `navigate` takes
exact addresses and makes no reads during completion. `ouro completion install` puts
it in the shell you log in with, or the one you name (bash, fish or zsh),
for each new shell, and `ouro completion remove` takes it out.

`get` prints what the store keeps, which persists: with nothing, its
namespaces; with a namespace or a type, a line each record; with one
record, its spec. `fetch` takes what the node hands out once and keeps
no copy of after, by the same address, and lists what is waiting as `get`
does: so far the break-glass recovery phrase, `trust.Recovery.v1.secret`. Write it down and keep it offline.
Fetching it also acknowledges a recovery that was used. Its state,
whether it was fetched or used, is `get`'s:
`trust.Recovery.v1.state`.

`console` shows the store as live tables to move through. The top lists
the namespaces with their conditions, a namespace lists its kinds, a kind
lists its records with what is desired beside what is observed, and a
record opens on its own screen. A row is lit for a second after anything
in it changes.

A release is one file, an OCI image in a tar: the boot image, the
extensions it pins, and its manifest, which the release key signs.
`make kernel` builds `target/env/<ENV>/build/releases/boot/generic.tar`; `trust
stamp` reads a generic release, stamps and signs its boot image, and
writes the stamped release, with the stamp in it
(the organization's `releases/<name>.tar` unless named).

An image an organization adds, `extension pack`'s file, is laid out the
same way and signed the same way: pack signs its manifest with the home's
project's release key (`unlock --project` opens a sealed one), and
`extension add` and `release stamp --extension` take only an image a
project they know signed, checked as a release is. One packed before
images were signed is refused, and has to be packed again. The node
doesn't change: it trusts the pin in its signed boot image.

## Follow an upgrade

Suppose I approved a release yesterday. This morning I added a program
and stamped the release again. Which one should this machine run?

The release name is the same. The [two signatures](../../os/src/host/client/src/stamp/01-composition.md)
answer different questions. The project signs the base image. The organization
signs a statement about the composition, including a measurement of what
the firmware should start. This measurement changes when we add that program.

1. [Prepare and review](../../os/src/host/client/src/stamp/composition.rs) keeps the programs, grants,
   organization and image together. Signing uses the [same review mechanism](../../lib/src/client/review.rs)
   as a configuration change. A changed signing key requires fresh review.
2. [Upload](../../os/src/host/client/src/upgrade.rs) checks a file using the same verifier as the
   installer. The [transport](../../os/src/state/store/src/client/staging.rs)
   matches the staging report to the authenticated destination, base,
   measurement and this specific transfer. An old report of identical
   contents cannot acknowledge a new upload.
3. [Boot](../../os/src/boot/slots/README.md) selects an idle slot, rechecks
   what was written and schedules one trial. The request carries the
   selection. The client keeps the exact result address from admission
   across the restart. The client and boot controller use the same
   [trial check](../../os/src/state/store/src/client/staging.rs).
   A report about slot B appears only if the boot, request and delivery
   match. The final result must independently identify that selection.
4. [Pin](../../os/src/host/client/src/upgrade/pin.rs) asks the same installation for a fresh quote
   after the trial commits. A pin records the key and image we expect
   to recognize on a later visit. Updating it requires an existing key,
   unchanged trust evidence and a measurement matching our verified
   choice. A recovery warning or unlocked disk keys also stop this step.

### Staging ahead of time

`ouro upgrade <file>` follows the upload it just made. `ouro stage <file>`
stops after staging. A later `ouro upgrade` selects the **current** report
once. A different operator may have staged something else in the meantime.
To hold a choice across that interval, keep the [explicit action](../../os/examples/intents/upgrade/README.md)
when you review the report.

You can choose a release staged from another computer. Automatic pinning
then requires a matching verified archive under the organization's
`releases/` directory. If the client cannot establish the match it reports
the committed slot and why it left the pin alone. Check the node's current
attestation and your approved release before making a separate trust
decision. Repeating the upgrade would start another trial.

See [Which program took over?](../../lib/docs/23-upgrades.md) for the
portable contract and its proof. The [comparison](../../os/src/host/client/src/upgrade.rs) passes
4,096 histories through the Linux result parser and the Engine. Run
`make foundation` from the distribution root to compare them with Lean.

`apply` takes a file, or the name of an intent kept in
`~/.ouro/intents/<name>.yaml`. An argument with a `/` or a `.yaml` is
a file, and a name with no file there fails. A reboot is an intent like
any other, a file you keep there, and applying it changes no config.
`ouro intents install` writes the node's reboot and shutdown intents there,
`reboot.yaml` and `shutdown.yaml`, keeping any of yours by those names:

```sh
ouro intents install
ouro apply reboot
```

`apply` sends the config documents in a file, YAML separated by `---`, to
the node's intake: for each namespace they name, they become its whole
config, if every owner accepts them; if one refuses, nothing changes, and
ouro says why. A model is config too: an `inference.Model.v1.configuration` document
names its `url` and `sha256`, the node fetches and loads it, and applying
the namespace without it deletes it.

`model chat` is a conversation with a loaded model: each line you type is your
turn, in the model's chat format (ChatML so far), and the model's answer is
written as it comes. The node keeps the conversation, so each turn runs
only its own tokens, until the end of input (Ctrl-D) or `/exit`, or until
it fills the model's context. `--temperature` (0.7 unless set; 0 picks
the likeliest token each time, which small models repeat themselves
with) and `--seed` (a new one each chat unless set) set how it picks,
among the likeliest tokens that make up 90% of the chances, and `--tokens`
the most one answer takes (512 unless set).

It reaches the store through apid, at `127.0.0.1:50000` unless
`--node` names another address, or a Unix socket by its path. apid
takes only TLS with a client certificate the access CA signed, and one
credential reaches every node: ouro reads the organization's `admin.pki`,
or the file `--credentials` or `OURO_CREDENTIALS` names.

Keys: ↑ and ↓ move, → or Enter opens, ← or Esc goes back, Home and End go to
the top and the bottom, PgUp and PgDn move half a window, / searches and n and
N find the next and the last match, e edits, R reboots and S shuts down (each
asks first), q quits. 1 to 4, Tab or F1 to F4 switch tabs.

## Verify inference

For a private Nano GPU comparison, use the
[local trace replay](../../os/src/inference/models/README.md#private-nano-gpu-replay).
It uses the authenticated inference connection and keeps the trace on
the workstation. The following signed check runs both engines on the node.

With a matching Qwen4 or Mistral 5 Nano model loaded on the GPU, issue a signed live check.
Use the URL of a direct HTTPS download and the SHA-256 supplied by the
trusted [reference exporter](../../os/src/inference/models/README.md#replaying-qwen4-or-nano-on-a-node).
Choose an address safe to record in history. Credentials, query strings,
fragments and redirects are refused.

```sh
ouro inference verify qwen4-35b-a3b --node haelan/conception \
  --trace "$TRACE_URL" --sha256 "$TRACE_SHA256"
```

The node fetches the trace and does the computation. The terminal prints
the result address and uses the original receipt to follow the report.
This needs permission to execute the check and read the result. The
request itself can remain hidden. If no report is visible within the
first 30 seconds, the terminal stops waiting and the outcome is unknown.
Once a running report arrives, the computation can take as long as needed
within the node's reservation.
A pass covers 128 CPU predictions with residuals and logits and 128 CUDA
predictions with logits. It reports near ties separately. A rejection,
incomplete report or unavailable admission returns an error. Inspect the
printed address with `ouro get` before submitting another check. Interrupting
the terminal stops observation and leaves the check running on the node.

## Editing

The only way to change the node is a config apply through the API, so `e`
edits config, never a record directly. It loads the config through the
API as YAML documents and opens it in `$VISUAL`, `$EDITOR` or vi: at the
top the whole node's, in a namespace the namespace's, in a kind that
kind's documents, and on a record that record's document. When none is
set, a starter is built from the schema the kind's owner publishes at
`<type>.schema`.

- Documents are plain YAML: required fields first, then, after a blank
  line, every optional field the document doesn't set as a key with no
  value, which leaves it unset. What each field means and takes is listed
  under `fields` on a record's screen, from the schema.
- A refused edit opens again with the reason beside the field it names;
  leaving it unchanged abandons it.
- Each edit opens with the rules its namespace's config must keep.
- A kind that is config is always edited as itself; a starter says where
  the value comes from now, such as DHCP, and that setting it overrides
  that. A kind that isn't config opens the document it comes from, by its
  `source=` chain; what the kernel made says it isn't config.
- An apply replaces the config of every namespace it has documents for, so
  the rest of the namespace goes along unchanged.
- An edit that changes what other records come from names them and asks
  before it applies.
- The owners' verdicts show beside the keys.

## Try a read

With a configured node, run `ouro console network.Link.v1.state`. To inspect
one link, select its row. To see the configuration for that kind, open
`ouro console network.Link.v1.configuration`.

For a local store that changes under the console, see the
[churn fixture](../../os/tests/fixtures/churn/). Pass its printed
socket to `ouro console --node <socket> fixture.Input.v1`.

## Home and organizations

ouro keeps what is yours in its home, `~/.ouro` unless
`OURO_HOME` names another (a development environment's, a test's): your
intents in `intents/`, and each organization you work for in
`organizations/<organization>/`, which is that organization's key
ceremony's folder (`public/`, and `private/` where keys are made or used),
with your credentials (`admin.pki`), your signer (`admin.signer.pki`), the
nodes you've pinned (`known_nodes`) and the stamped releases the trust
badge knows nodes by (`releases/<name>.tar`). The organization is the one
`OURO_ORGANIZATION` names, or the only one there is. `--organization`,
`--credentials` and `--signer` default to it; `--signer` uses your
`admin.signer.pki` only if it's there.
