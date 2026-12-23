# The smallest whole plugin

`hello` owns one namespace, `hello`, with one config kind, `Greeting`, and publishes what it makes of it as state. It is the shape of every plugin on a node, from the network to inference, small enough to read in one sitting, and it comes to a node the way a third party's plugin does: in an extension.

| File | What it is |
|---|---|
| `src/lib.rs` | its config side: the kind's schema, the owner that judges it, and the state worked out from it. It needs no node, so its tests run on any computer. |
| `src/main.rs` | the plugin: a controller that judges proposals, reads the applied config, and publishes `hello.Greeting.v1.state/default` |
| `greeting.yaml` | a `Greeting` to apply |
| `hello/` | the extension, named `hello`, as `ouro extension pack` takes it: `plugins/hello.yaml`, the plugin's declaration, and `bin/hello`, the program, once it is built |

## Build it, and check it

```sh
cargo test -p hello
cargo build --release -p hello --target aarch64-unknown-linux-musl
mkdir -p examples/plugins/hello/hello/bin
cp target/aarch64-unknown-linux-musl/release/hello examples/plugins/hello/hello/bin/
```

## Add it to a node

```sh
ouro extension pack examples/plugins/hello/hello hello.tar
ouro release stamp --extension hello.tar target/releases/boot/generic.tar stamped.tar
ouro upgrade stamped.tar
```

Packing signs the image with your project's release key, so `ouro project ceremony` comes first, or `ouro unlock --project` where the project is sealed; the stamp takes only an image a project it knows signed.

Stamping lists what `hello` may do and asks before it accepts it: its user, which the stamp gives it; no capabilities; and the namespace `hello`. The upgrade writes the extension to the idle extensions half, and the trial boot commits only once `hello` is running.

## Use it

```sh
ouro get hello.Greeting.v1.state/default       # text=Hello, world!   source=kernel
ouro apply --signer target/admin.signer.pki examples/plugins/hello/greeting.yaml
ouro get hello.Greeting.v1.state/default       # text=Hello, world!   source=hello/hello.Greeting.v1/default
ouro get hello.Greeting.v1.schema/default      # the kind's schema, which ouro's editor builds documents from
```

## What it shows

- **One writer per type.** The declaration's `type=` lines name every type it writes: `hello.Verdict.v1`, which makes it the judge of `hello`'s config, and `hello.Greeting.v1.state`. The store lets it claim nothing else, and it reads only what it writes.
- **Config through an owner.** The intake routes every `Greeting` to the plugin as a proposal, and it judges it against the schema before anything is written. A `Greeting` without `to` is refused, naming the field.
- **State with its cause.** The state's last line names the document that made it, or `kernel` when nothing configured it.
- **Facts and measurements.** Its state's schema marks `text` as a fact, since it changes only when the config does.

Explained in the Node book's Plugins and Extensions chapters, in the project's documentation.
