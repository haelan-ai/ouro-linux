# Building Ouro Linux

There are three things you can build independently. Ouro is the portable
library. Ouro Linux connects it to a machine. The terminal is one way to
talk to that machine. Start with the part you want to understand.

## Requirements

All three are folders of one repository. Ouro Linux is `os/`. It finds
the [Ouro library](../../lib/README.md) beside it in `lib/`, and the
[protocol](../src/contract/Cargo.toml) imports it directly. The
[host library](../src/host/client/README.md) lets other applications
manage Linux installations without a terminal.

[The terminal](../../cli/README.md) is in `cli/`. Release packaging and
the full checks use it. Run `make cli` here to place the executable in
`target/release/ouro`. The binary comes from the terminal's own locked
build.

One commit names the source of all three. From a clean checkout, record
it with the artifacts of a release build.

```sh
git rev-parse HEAD
```

Run `make layers` here to check the dependency boundary. Run `make check`
inside `lib/` for the portable library and its greenhouse example.
[Before the first reading](../../lib/docs/08-bootstrap.md) introduces the
shared language. Follow [Linux bootstrap](../src/contract/foundation/README.md#who-describes-the-first-definition)
to see how the node checks that language before opening the state socket.

- The Rust toolchain and target are pinned in the repository's [`rust-toolchain.toml`](../../rust-toolchain.toml), and rustup installs them on first use.
- Docker with buildx, for the kernel build. On macOS, Colima provides the Docker engine.
- QEMU (`qemu-system-aarch64`) and `swtpm` for the guest's virtual TPM.

On macOS, install and start the build tools with Homebrew.

```sh
brew install colima docker docker-buildx qemu swtpm
colima start --vm-type vz --mount-type virtiofs --cpu 8 --memory 12
```

## Check the source without booting a machine

Run these commands from `os/`. Run `make` for the
full list. The [Makefile](../tools/Makefile) explains each target.

| Command | What it checks |
| --- | --- |
| `make layers` | [Package boundaries](04-dependencies.md) and access to the machine |
| `make boundary wants` | Independence from private products and the declarations that supply required records |
| `make lint` | Formatting and Clippy warnings across build targets. Use `make fmt` to format the code. |
| `make unit-test` | Host tests, terminal tests and checks that use a Linux kernel in a container |
| `make -j1 fidelity` | [Small transformer fixtures](../src/inference/models/README.md#transformer-fidelity), Lean and the isolated Aeneas extraction, offline |
| `make proofs` | Lean proofs and the assumptions their results depend on |
| `make foundation` | Proof replay and agreement between the Rust and Lean examples |
| `make -C ../cli check` | The terminal's own tests and command routing |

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
| `make cuda BOARD=spark` | Assemble the GB10 kernels and build the unsigned helper and CUDA extension under `target/extensions/nvidia/cuda`. |
| `make cuda BOARD=jetson` | Build the Orin variant under `target/extensions/nvgpu/cuda`. |
| `make nightly` | Exercise the configuration harness over 50,000 cases and run tests that need a model. |
| `make qualify` | Compare a [model](../src/inference/models/README.md) with the pinned reference on fixed prompts. |

The standalone CUDA build uses the same driver selection and pinned
inputs as its board's image. It needs no signing key. Its root hash
identifies the built extension. The [on-device checks](../src/inference/models/README.md#testing-on-a-spark)
exercise that extension on the actual GPU.

The integration suite can run scenarios concurrently by default. Set
`SCENARIOS` to isolate a failure. Inspect the console transcript as well
as the exit status. A node can power off successfully while a child was
left running or a required observation never arrived.

## Can a replacement disk boot with the same TPM?

Run `make integration-test SCENARIOS="--alone reinstall-tpm"`. The test
boots a signed node to readiness and shuts it down. It keeps the firmware
variables and the same swtpm directory, sets the original disk aside,
and installs over the network onto a blank replacement. It checks the
new node through a second boot. It then puts the original disk back and
requires an explicit checkpoint mismatch in the config journal and no
published history anchor. The replacement must still boot and attest.
An unreachable guest fails the test.

Use an updated client and updated installer media for a reinstall with
an existing TPM checkpoint. A prebuilt disk alone cannot authorize the
replacement. Keep the TPM intact. Reinstalling deliberately starts a new
history and makes the old disk ineligible for recovery on this TPM.
An ordinary upgrade preserves the existing history.

1. The client signs the install code approved from the console, the
   resolved disk, size and erase choice, the release manifest, the new
   identity and the signed config together. The installer checks this
   separate approval with the first config signer and its current code.
   A saved config signature alone cannot replace a checkpoint.
2. The installer writes the previous checkpoint and a digest of the
   issued certificate into the wrapper of the first signed apply. It
   syncs the disk before asking trust to commit the exact generation-one
   slot. Trust checks the predecessor, extends the durable checkpoint
   with an installation-specific digest and reads it back under one lock.
   The durable index is never reset.
3. A blank installer has no history writer. Its own reboot requires the
   completed installation report and the matching admitted reboot request.
   A timeout, missing writer or failed install provides no such evidence.
4. On first boot config recomputes the commitment from the sole first
   slot. It requires the live checkpoint to match and no retained history
   to import. It syncs the boot frame and confirms the next TPM value
   before offering an empty snapshot. Normal checkpoint verification
   governs later boots.

A cut before the install extend leaves the previous checkpoint in
force. An incomplete replacement may need another authorized install.
After the extend, the exact first slot can retry if a cut left only
uncommitted empty start frames. Once the boot extend succeeds the old
receipt no longer matches. Losing the committed frames requires
recovery. A TPM read error stops the attempt.

## Publish a release

From the top of the repository, build every file a release holds. The
images are signed with your project's release key, so open the project
first if it is sealed.

```sh
ouro unlock --project
make release PROJECT="$HOME/.ouro/project"
ouro lock --project
```

`target/releases` then holds these files and nothing else. The version is
the commit's `v` tag.

| File | What it is |
| --- | --- |
| `ouro-linux-<board>-<version>-arm64.tar` | The image for each [board](../src/machine/boards/), signed by the project and not yet stamped for an organization |
| `ouro-darwin-<version>-arm64` | The terminal |
| `ouro-gui-darwin-<version>-arm64.dmg` | The [desktop app](../../gui/README.md) |
| `ouro-linux-kernel-sources-<version>.tar` | The sources of the kernel and its modules, before [our patches](../src/machine/kernel/patches/) |
| `ouro-linux-cuda-sources-<version>.tar` | The sources of the two GNU libraries in the CUDA extension |
| `fingerprints` and the rest | The project's public folder |

The licenses of the kernel and the GNU libraries ask for their sources
beside the images, so publish the two archives in the same place. The
CUDA extension carries its own licenses in `share/doc`.

macOS blocks a downloaded program that Apple hasn't checked. So the
terminal and the app are signed with the Developer ID in your keychain,
and the last step sends both to Apple to notarize. It signs in as the
keychain profile `NotarizationProfile`, which you save once.

```sh
xcrun notarytool store-credentials NotarizationProfile
```

If only that step fails, `make notarize` repeats it without building
again. To build without signing, add `APPLICATION_SIGNING_IDENTITY=`.

An organization takes an image only from a project it has filed. Someone
who wants yours files your project from the web address its files are
under. Give them the SHA-256 of its root certificate some other way, so
they can tell the download is yours.

```sh
ouro project add https://example.com/v0.1.0 --root sha256:<the root's SHA-256>
ouro organization ceremony lab
ouro release add https://example.com/v0.1.0/ouro-linux-qemu-v0.1.0-arm64.tar
ouro release stamp qemu
```

## Build and sign on separate machines

Use a trusted builder with the same source files as the signing checkout.
Include local edits and untracked inputs. Take `VERSION` from `tools/version`,
`SOURCE_DATE_EPOCH` from `git log -1 --format=%ct` and `COMMIT_TIME` from
`TZ=UTC git log -1 --format=%cd --date=format-local:'%a %b %e %H:%M:%S UTC %Y'`
in the original checkout. Pass those values to the builder. Keep project
and organization keys on the signing machine.

```sh
make prepare-release BOARD=spark VERSION="$VERSION" \
    SOURCE_DATE_EPOCH="$SOURCE_DATE_EPOCH" COMMIT_TIME="$COMMIT_TIME" \
    HANDOFF="$PWD/target/spark.unsigned"
```

Transfer the unsigned file and confirm its printed SHA-256 independently.
Use a trusted native `xtask` built with `make release-tool`. Verify the
tool itself before executing it. In the original checkout, give absolute
paths for the tool, handoff, project and new output file.

```sh
make check-release BOARD=spark XTASK="$XTASK" HANDOFF="$HANDOFF" SHA256="$SHA256"
make sign-release BOARD=spark XTASK="$XTASK" HANDOFF="$HANDOFF" SHA256="$SHA256" \
    PROJECT="$PROJECT" RELEASE="$RELEASE"
```

Both commands check the source version and time, board, declarations,
boot metadata and pinned extension partitions. The builder supplies file
hashes inside each extension. The digest binds the transferred bytes and
does not prove which source produced them. Only the second command uses
the project key. The resulting generic release still needs the normal
organization stamp and trial. Run `make test-handoff` to check rejection
of changed or malformed inputs without a signing key.

## Can an installed node upgrade?

A fresh boot lets one release both write and read its own records. An
upgrade asks a harder question. Can a second release still read the
request the first one accepted, prove which image ran and commit it?

Use two separate checkouts of the repository. In `os/` of the
earlier one, create a disposable baseline. This replaces
`target/baseline` and creates test signing keys. Keep them local. Leave
`XTASK_PROJECT` and `XTASK_CEREMONY` unset throughout the experiment.

```sh
make cli
XTASK_RELEASE_CLI="$PWD/target/release/ouro" XTASK_VERSION=before \
    make baseline VERSION=before
export BASELINE="$PWD/target/baseline"
```

In the same shell, go to `os/` in the newer checkout. Use a checkout
with no existing `target/baseline`. The link gives the test access to
the first release, its terminal program and its test organization.

```sh
mkdir -p target
test ! -e target/baseline && ln -s "$BASELINE" target/baseline
XTASK_VERSION=after make integration-test SCENARIOS="--alone retained-upgrade"
```

The [scenario](../tools/xtask/src/scenarios/retained_upgrade.rs) installs
the first release in A. Its disposable firmware still lists B even
though that slot has no image. A records its attempt to remove the
entry, including a failure if firmware keeps it.
The test sends the second release through the upgrade API and lets
the guest reboot on the same disk with the same TPM. B must recover
the exact removal record even though B now belongs on the menu. If
firmware kept the entry, B must use it. Both the release
names and the measured images must differ. The same installation and
attestation key must answer on both boots. The test checks each image
against its measurement, follows the exact request to a `done` result on
committed B, independently reads `node/restored` and runs `ouro verify`.
Each boot writes a checkpoint, so B's lifetime TPM write count must
increase. The first counter visible on B can still be A's saved value.
The test waits for the increase. Its key comparison uses the two verified quotes, so
it works even when the terminal has no previously filed pin.

The scenario follows the completed result back to the history change
that admitted its request. When A declares upgrade receipts, it also
opens the checkpointed change, walks its saved records tree and checks
the request ID, slot, release, measurement and transfer against the final
result. It checks each object's hash along the way. An older baseline
without receipts exercises restoration only. The test reports which
path ran. This scenario runs by name only.

### Lifecycle during an upgrade

```mermaid
flowchart LR
    A[Serving] -->|Admitted request| B[Preparing]
    B -->|Owner selects the trial| C[Quiescing]
    C -->|Marker and admission agree| D[Checkpointing]
    D -->|Read back matching TPM index| E[Checkpointed]
    E -->|Recheck selection and arm BootNext| F[Rebooting]
    F --> G[Restoring]
    G -->|Complete replay| H[Verifying]
    H -->|Healthy measured trial and verified boot order| I[Committed]
    H -->|Trial cannot qualify| J[Return to previous slot]
    D -->|Refused or unconfirmed| K[Stay on current slot]
```

Follow the [reservation](../src/state/store/src/request/transition.rs)
and the [platform policy](../src/state/config/src/handoff.rs). The
intake reserves the original request and result under the store lock.
A second transition or a new apply must wait. The caller can disconnect.
The reservation belongs to that operation on this engine, including the
writer generation. A terminal report, withdrawal, expiry or loss of the
writer releases the gate. A restored result alone cannot activate it.

While the owner prepares the checkpoint, new whole-store catalogs, marked
snapshots and remote whole-store subscriptions receive a temporary
refusal. Scoped reads, result lookups, checkpoint publication and local
recovery continue. Work already in flight can still take time. This
protects admission on a functioning store. It cannot reboot a machine
whose store has stopped executing requests.

The persisted upgrade step `rebooting` means boot selected a trial and
is seeking permission to cross into firmware. It is possible to see this
step and remain on A. To check actual progress, follow the admitted
request, then the trial that names the same source boot, request, slot,
transfer, image and measurement. A clock correction across boots cannot
invalidate a matching identity. A terminal report still needs recovery
evidence before the client updates its pin.

During B's startup, `api/connected` records that the API bound its
listener, initialized TLS and received a reply over its store channel.
Boot declares both its wait on that report and the read of
`api.Condition`. A wait identifies the dependency. Only the read
permission makes the report visible, and it leaves API grants private.
An unsuccessful observation interrupts the trial's stability checks.
This local startup evidence makes no claim about the operator's network
route or any remote client's credentials. The retained-release QEMU
test independently connects over the management API, checks that
condition and recovery, reads a fresh catalog and verifies the quote.

### Why can an upgrade roll back after a successful upload?

An upload puts bytes in a slot. The next boot also needs evidence that
this particular request authorized a trial of those bytes. Slot B might
have held a different release yesterday. Even identical bytes can arrive
in two different uploads.

Suppose history has proved changes through 46. Change 55 accepts the
upgrade and 56 stores the result that says which image to boot. If the
machine stops here, all three changes can be readable on disk while the
TPM still confirms only 46. Recovery keeps 55 and 56 for inspection and
sets them aside. Using 56 to commit B would mean acting on evidence that
recovery could not confirm. Waiting a fixed number of seconds cannot
settle that question.

```mermaid
sequenceDiagram
    participant A as Boot on A
    participant H as History
    participant T as TPM
    participant B as Boot on B
    A->>H: Running result for this request and selection
    H->>H: Sync retained result, declaration and checkpoint frame
    H->>T: Extend checkpoint with this change
    T-->>H: Read the checkpoint back
    H-->>A: Receipt naming the change and result digest
    A->>A: Recheck live result, then lock and verify the staged bytes
    A->>B: Set BootNext and reboot once
    H->>B: Submit the snapshot even if it has no saved collections
    B->>B: Recover the result and check the measured selection
    B->>B: Require node/restored and complete configuration replay
    B->>B: Require the API to complete a store read
    B->>B: Recheck the stable trial and read back the new BootOrder
    B->>H: Running slot is now the durable selection
```

[History](../src/state/config/src/bin/config/history.rs) normally batches
updates. An outgoing upgrade triggers an immediate snapshot and one
additional TPM checkpoint for that trial. History publishes
[`history.Checkpoint.v1.state/<request-id>`](../src/state/config/src/handoff.rs)
only after confirming the checkpoint. Boot can read the receipt and its
source change. It has no ability to issue a receipt or extend the index.
The receipt lives on A. B independently recovers the saved evidence.

### How does the trial know recovery finished?

A program can start and still refuse to read yesterday's records. Its
process status answers one question. The [store](../src/state/store/src/recovery.rs)
answers another with the condition `node/restored`.

| Observation on B | What boot can conclude |
| --- | --- |
| No report | History has yet to submit a complete snapshot. |
| Waiting | A saved collection still needs its writer to claim it and request persistence. |
| Refused | At least one collection failed validation. A later success elsewhere cannot clear the refusal on this boot. |
| Holds | The store accounted for the submitted collections. An authenticated empty snapshot also qualifies. |

Only the last row lets [boot](../src/boot/slots/src/staging.rs) count
the stability interval. The signed settings have their own recovery
path. Boot also checks `config.Saved.v1.state` for both
`loaded: true` and `complete: true`. A partially accepted set of
applies, an absent report or a missing saved configuration keeps the
trial from committing. Losing evidence resets the interval. If
the trial cannot qualify before its deadline, the previous slot remains
the fallback. The [management client](../src/host/client/src/upgrade.rs)
also requires that report before announcing success or changing its
pin. An older release can report a committed slot with recovery still
unverified. That warning alone says nothing about which slot is active.

On the selected node, inspect the node conditions and follow the
report's visible sources. A source identifies the collection to check.
Read its writer's `described` condition for the refusal.

```sh
ouro focus node.Program.v1.state/boot
ouro navigate why node/restored
```

Recovery covers the records in the trusted snapshot. Check a particular
retained record by its full address if it matters to the upgrade.
Attestation, DNS and other service checks have their own evidence.

### Why would an idle writer delay an upgrade?

Imagine the firmware puts a boot entry back after the node removed it.
The node needs to know it has seen this entry before so that it can
leave it alone. That is why it keeps `boot.Removed.v1.state`. A clean
menu means there is nothing new to remove. It says nothing about the
records earlier boots left behind.

A [controller](../src/state/controller/src/lib.rs) lists saved outputs
and their schemas in `persisted()`. The controller claims them when
connecting to the store, before the first reconciliation, and again on
reconnection. Boot does this for menu removals and slot trials. It waits
for confirmed recovery and a committed boot before pruning the menu.

The [TPM write counter](../src/node/trust/src/wear.rs) has two jobs
that can start at different times. When trust connects, it declares
the counter so the store can check and restore the saved record.
Once history publishes its anchor, trust can read the prior total
and add this boot's writes. Reading before the store has restored the
record could turn a pending total into a zero. Delaying the declaration
until the public change list is ready could hold up the entire trial.

### What does falling back restore?

Suppose A can read a saved memory. B reads it, rewrites it in a
different format and fails its trial. If shutdown saves B's live
records, A could boot and still lose that memory. Both slots share
the same state partition.

[Configuration and history](../src/state/config/src/persistence.rs)
keep the previous signed applies and the checkpointed application
records intact until the running slot is durably selected. During the
trial, restore and observation continue. New submissions receive an
explicit refusal. Automatic changes stay in memory. Even a clean stop
skips the ordinary final snapshot. Missing or contradictory slot
reports keep writes closed.

[The rollback path](../src/state/config/src/bin/config/history/trial.rs)
can save a single `boot.Try.v1.state` report. The outgoing release
reserves its declaration. History matches the originating boot and
request, image, transfer, measurement and slot. It starts with the
original checkpoint, including private values, salts and declarations,
and changes only the trial report. No eviction runs on this path.
The receipt follows TPM confirmation. Without a matching declaration
or a working history, fallback can still happen without a confirmed
reason. This includes an older sender that never saved that declaration.

The guarantee applies to the saved configuration and retained application
records on a failed one-shot trial with these protections, a valid
checkpoint, working firmware and intact storage. Audit frames, boot
bookkeeping and TPM indexes can advance. It does not cover independent
data volumes, external effects, a candidate that bypasses the writer,
or a manual downgrade after a successful commit. The old release must
already be able to read its own checkpoint. A rollback cannot fix an
existing refusal on A.

Run `make integration-test SCENARIOS="upgrade rollback"` to exercise
a damaged extension, a trial write refusal, return to the previous slot,
a successful trial and an image that cannot start.

If a change names a [tree of saved records](../src/contract/history/mod.rs),
history must resolve the tree and every entry before submitting it.
The store rejects a page that announces more records to come. An empty
snapshot is evidence only when the designated restorer supplies it whole.

### What if the upgrade stops?

If A receives no confirmation within 90 seconds, it fails the request
without selecting B. A new release in B cannot change the behavior of
an older sender that already runs on A.

During startup, a brief wait for the persisted request is normal. If
the node rolls back, keep the request ID printed by `ouro upgrade`.

* Look up `history.Anchor.v1.state`. Check `shutdown`, `proven`
  and `checkpoint`. Look for the request ID under `intent` in
  `history.Change.v1.state`. A change with `set-aside: yes` remains
  visible for diagnosis and cannot authorize a trial.
* Check the writers' `described` conditions. Even a proven record can
  fail to load if the new writer publishes a
  [different declaration](05-navigation.md#what-survives-an-upgrade).
* Check the booted and committed slots separately. A trial can report
  B as booted while A remains the fallback.

### What has to survive a reboot?

A request to shut down can arrive while history is still writing the
previous change. Seeing `running` proves the owner accepted the work.
Even after several seconds it tells us nothing about what a later boot
can recover. And recording the work locally cannot tell us whether the
person who asked received the answer.

Follow a [power request](../src/systems/node/src/power.rs) through the
[handoff](../src/state/config/src/handoff/transition.rs).

1. The owner reports `running`. This lets intake publish the application.
   Waiting for history before answering intake would leave each waiting
   for the other.
2. The owner writes `node.Handoff.v1.state/reboot` or `/shutdown`. This
   small marker identifies the boot, a fresh attempt, the requester,
   the request ID and a digest of the exact result address, revision
   and contents. A retry gets a new attempt even if the result repeats.
3. History may see the marker first. It waits for the exact application
   and requester. A signed envelope publishes before dispatch and is
   matched by its application number and signer. History checks what the
   snapshot actually retained, including the marker's declaration, then
   reads back the TPM checkpoint before publishing its receipt.
4. The owner follows the receipt to its change, checks the checkpoint,
   and reads the marker and result again. Only the same live revision
   can advance to `rebooting` or `shutting-down` and signal init.

Each store call during the handoff has a short timeout. A timeout
allows another observation within the operation budget. If a marker
write loses its reply, the owner reads back the original random
attempt and compares its complete identity. It cannot send another
write or switch to live-media admission. A conflicting marker, changed
source or invalid receipt stops the operation. If the CLI loses the
final recovery read, it can follow the same request again. Repeated
copies of a terminal report do not renew its wait.

The [Secure Boot update](../src/boot/slots/src/secureboot.rs) has two
such boundaries. Staging the authenticated update produces a `staged`
answer. Writing the variable on the following boot produces a `written`
observation. Each needs its own `boot.Handoff.v1.state` marker and
receipt. The second boot has no new client request. If the checkpoint
fails, the observation still says what happened to the variable and
records why a reboot could not be requested.

| Circumstance | Decision |
| --- | --- |
| An installed node cannot confirm a power or firmware handoff within 90 seconds | Report failure and withhold the signal. A late receipt cannot restart the operation. |
| The config service explicitly reports that no state partition is open on live media | Only a power request may proceed after its matching local application. The node reports that it has no durable history. A missing storage observation grants no exception. |
| The installer began with an empty generation-zero partition | Only its own admitted reboot after a completed disk write may use the [installation handoff](#can-a-replacement-disk-boot-with-the-same-tpm). |
| A trial must [roll back](../src/boot/slots/src/main.rs) | Use the existing `boot.Try.v1.state/<slot>` diagnosis as the persisted row. If history fails or the 10-second wait expires, report the diagnosis as unconfirmed and return to the committed slot for safety. |

The [proofs and tests](../proofs/README.md#what-if-power-fails-before-shutdown)
separate these policy decisions from evidence of persistence.

Next, use [the source map](03-source.md) to find the code behind a check.
