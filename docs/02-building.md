# Building Ouro Linux

There are three things you can build independently. Ouro is the portable
library. Ouro Linux connects it to a machine. The terminal is one way to
talk to that machine. Start with the part you want to understand.

## Requirements

Keep the [Ouro library](../../ouro/README.md) and this checkout side by
side as `ouro/` and `ouro-linux/`. The [protocol](../src/contract/Cargo.toml)
imports Ouro directly. The [host library](../src/host/client/README.md) lets
other applications manage Linux installations without a terminal.

Add [the terminal](../../ouro-cli/README.md) alongside them as `ouro-cli/`
for `make cli`, release packaging and the full checks. Run `make cli`
here to place the executable in `target/release/ouro`. The binary comes
from the terminal's own locked build. Local path dependencies identify
a directory, so preserve all three source revisions when reproducing a build.

From a clean checkout of Ouro Linux, record the three revisions used
for a release build. Keep this list with the release artifacts.

```sh
for repo in ../ouro . ../ouro-cli; do
    printf '%s ' "$repo"
    git -C "$repo" rev-parse HEAD
done
```

Run `make layers` here to check the dependency boundary. Run `make check`
inside `ouro/` for the portable library and its greenhouse example.
[Before the first reading](../../ouro/docs/08-bootstrap.md) introduces the
shared language. Follow [Linux bootstrap](../src/contract/foundation/README.md#who-describes-the-first-definition)
to see how the node checks that language before opening the state socket.

- The Rust toolchain and target are pinned in `rust-toolchain.toml`, and rustup installs them on first use.
- Docker with buildx, for the kernel build. On macOS, Colima provides the Docker engine.
- QEMU (`qemu-system-aarch64`).

On macOS, install and start the build tools with Homebrew.

```sh
brew install colima docker docker-buildx qemu
colima start --vm-type vz --mount-type virtiofs --cpu 8 --memory 12
```

## Check the source without booting a machine

Run these commands from the root of this repository. Run `make` for the
full list. The [Makefile](../tools/Makefile) explains each target.

| Command | What it checks |
| --- | --- |
| `make layers` | [Package boundaries](04-dependencies.md) and access to the machine |
| `make boundary wants` | Independence from private products and the declarations that supply required records |
| `make lint` | Formatting and Clippy warnings across build targets. Use `make fmt` to format the code. |
| `make unit-test` | Host tests, terminal tests and checks that use a Linux kernel in a container |
| `make proofs` | Lean proofs and the assumptions their results depend on |
| `make foundation` | Proof replay and agreement between the Rust and Lean examples |
| `make -C ../ouro-cli check` | The terminal's own tests and command routing |

## Build and exercise a node

`make programs` builds init and the node programs for ARM64 Linux.
`make initramfs` packs them into the filesystem the kernel opens at startup.
`make kernel` builds the local environment's signed QEMU release. The
kernel build uses Docker's cache to reuse unchanged objects. See
[the kernel build](../src/machine/kernel/Dockerfile) and
[the board descriptions](../src/machine/boards/).

| Command | What happens |
| --- | --- |
| `make smoke-test` | Start a new node and check readiness and attestation against the release. |
| `make check` | Run the source checks, tests and proof comparison, including the smoke boot. |
| `make integration-test XTASK_JOBS=1` | Run each scenario on its own copy of the first boot, one scenario at a time. Some scenarios need several guests. |
| `make boot` | Run the local disk in QEMU. Press Ctrl-A then X to stop it. |
| `make jetson` | Build a disk image for the Jetson Orin Nano developer kit. |
| `make nightly` | Exercise the configuration harness over 50,000 cases and run tests that need a model. |
| `make qualify` | Check a [model](../src/inference/models/README.md) against its reference and held-out scores. |

The integration suite can run scenarios concurrently by default. Set
`SCENARIOS` to isolate a failure. Inspect the console transcript as well
as the exit status. A node can power off successfully while a child was
left running or a required observation never arrived.

Next, use [the source map](03-source.md) to find the code behind a check.
