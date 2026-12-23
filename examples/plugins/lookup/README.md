# A plugin that offers something to ask for

`lookup` offers one intent with a lifetime, `lookup.Name.v1`: look a name up with the name servers the node has, and say what came back. Nothing on the node changes. It is how a plugin gives a node something new to be asked for, and so how a plugin gives an agent a new tool: the plugin describes the intent once, and a person, `ouro` and an agent each get it from that one description.

| File | What it is |
|---|---|
| `src/lib.rs` | what it offers, said once: the intent's type, how long one is kept, its one field, and the line that says what asking does. Also the parts that need no node, so its tests run on any computer. |
| `src/main.rs` | the plugin: it claims the intent and its state, watches for each one asked, and answers twice |
| `name.yaml` | a lookup to apply |
| `lookup/` | the extension, named `lookup`, as `ouro extension pack` takes it: `plugins/lookup.yaml`, the plugin's declaration, and `bin/lookup`, the program, once it is built |

## Build it, and check it

```sh
cargo test -p lookup
cargo build --release -p lookup --target aarch64-unknown-linux-musl
mkdir -p examples/plugins/lookup/lookup/bin
cp target/aarch64-unknown-linux-musl/release/lookup examples/plugins/lookup/lookup/bin/
```

## Add it to a node

```sh
ouro extension pack examples/plugins/lookup/lookup lookup.tar
ouro release stamp --extension lookup.tar target/releases/boot/generic.tar stamped.tar
ouro upgrade stamped.tar
```

Packing signs the image with your project's release key, so `ouro project ceremony` comes first, or `ouro unlock --project` where the project is sealed; the stamp takes only an image a project it knows signed.

Stamping lists what `lookup` may do and asks before it accepts it: its user, which the stamp gives it; no capabilities; and the namespace `lookup`. It declares no `permission`, so it can apply nothing itself. It only answers.

## As a person

```sh
ouro get lookup.Name.v1.schema                 # what it is, and its one field
ouro apply examples/plugins/lookup/name.yaml   # needs x:lookup.Name
ouro get lookup.Name.v1.state
```

The state says `phase=done` and an `address=` line each, or `phase=failed` and `reason=`, such as `no name server answered in 4 s`. It ends with `requester=`, who asked, and `source=`, the intent that caused it. The store keeps both for five minutes, then removes them. The plugin cleans nothing up.

## As an agent's tool

An agent may call any intent with a lifetime that its document lists in `tools`, by its type:

```yaml
  tools:
    - conditions
    - get
    - lookup.Name.v1
```

Nothing else is written for the agent. The tool's description is the line the plugin published, its one parameter is the field, and a call is an apply of the intent, through the same intake as a person's. It is made for whoever asked the agent, so the tool is offered only to an asker who holds `probe`.

## What it shows

- **One description, three readers.** `DESCRIPTION` and `SHAPE` in `src/lib.rs` are the only place the intent is described. The store publishes them, `ouro` checks a document against them, and a model reads them as a tool.
- **Two answers.** The first, `phase=running`, comes at once and is what lets the apply return: with none in 5 s the node withdraws the intent. The second carries the result.
- **What asking takes follows from its class.** An intent with a lifetime is run, so asking for one takes `x:lookup.Name` (or `x` on all of `lookup`). The node refuses a caller without it before the plugin ever sees the intent.
- **Bounded work.** A lookup gets at most 4 s, so the next one asked is still taken in time. The plugin takes them one at a time.
- **An answer names its cause.** Like every state record, it ends with a `source=` line, here the intent itself.

Explained in the project's documentation: the Records chapter, under Classes, and the solution Agent tools.
