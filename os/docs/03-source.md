# Source map

To follow a running machine, open [init](../src/boot/init/src/main.rs)
and [the state service](../src/state/service/src/main.rs). To follow a
particular decision, start with one row below. The final column names the
model of the decision. Each model states which facts it takes as inputs.

| Question | Where the code answers it | Where to read the reasoning |
| --- | --- | --- |
| Which definitions can the node accept? | [Bootstrap](../src/state/service/src/bootstrap.rs) and [the inventory](../src/machine/security/plugin/src/inventory/) | [Admission](../proofs/Admission.lean) |
| Who may see this record? | [Disclosure](../src/state/store/src/server/disclosure/) | [Confidentiality](../proofs/Confidentiality.lean) |
| How can readers share passage vectors? | [Live recall](../src/state/store/src/server/disclosure/recall.rs) | [Indexing](../src/inference/models/encoder.md#maintain-a-shared-index) and [the shared model](../../lib/proofs/Client/Recall.lean) |
| What supports this judgment? | [Navigation](../src/state/store/src/server/disclosure/navigation.rs) | [Evidence and changes](05-navigation.md) and [the shared model](../../lib/proofs/Client/Routes.lean) |
| Does an answer belong to this request? | [Request tracking](../src/state/store/src/request.rs) | [Requests](../proofs/Requests.lean) |
| Can a controller pull in the terminal? | [The build's dependency check](../tools/xtask/src/layers.rs) | [Architecture](../proofs/Architecture.lean) |

## Find a part by responsibility

The first link opens the directory or file. The second takes you to a
Rust entry point where one exists. For the package list in buildable form,
see [Cargo.toml](../Cargo.toml).

### Contract

| Path | Where to start | Responsibility |
| --- | --- | --- |
| [`src/contract`](../src/contract) | [gateway.rs](../src/contract/gateway.rs) | The distribution's gateway to the portable Foundation, Ring and Engine |

### Boot and installation

| Path | Where to start | Responsibility |
| --- | --- | --- |
| [`src/boot/init`](../src/boot/init) | [main.rs](../src/boot/init/src/main.rs) | Check the inventory, start programs under their assigned identities and supervise them |
| [`src/boot/install`](../src/boot/install) | [main.rs](../src/boot/install/src/main.rs) | In install mode, writes the node's disk from the install the API took, each part checked through trust first, then reboots into it |
| [`src/boot/slots`](../src/boot/slots) | [main.rs](../src/boot/slots/src/main.rs) | The A/B slots: boot entries, upgrades, commit or fall back |
| [`src/boot/stub`](../src/boot/stub) | [main.rs](../src/boot/stub/src/main.rs) | Start the signed kernel with the device tree supplied for this board |

To follow an upgrade, start at [`take`](../src/boot/slots/src/upgrade.rs).
It publishes the answer that must survive the reboot.
[History](../src/state/config/src/bin/config/history.rs) confirms the
[saved answer](../src/state/config/src/handoff.rs) against the TPM.
Only then can [`boot_once`](../src/boot/slots/src/staging.rs) consume a
`Checkpointed` selection. In that same file, `trial` checks what survived
the reboot. See [the QEMU exercise](02-building.md#can-an-installed-node-upgrade)
and [the recovery proof](../proofs/README.md#what-if-power-fails-before-shutdown).

### Records and changes

| Path | Where to start | Responsibility |
| --- | --- | --- |
| [`src/state/api`](../src/state/api) | [main.rs](../src/state/api/src/main.rs) | Authenticate remote clients and carry their requests to local services |
| [`src/state/config`](../src/state/config) | [lib.rs](../src/state/config/src/lib.rs) | Collect owner verdicts and admit configuration changes and individual requests |
| [`src/state/controller`](../src/state/controller) | [lib.rs](../src/state/controller/src/lib.rs) | React to records and reconcile a system with its requested configuration |
| [`src/state/envelope`](../src/state/envelope) | [lib.rs](../src/state/envelope/src/lib.rs) | Compute the next state and results of an envelope event on one node |
| [`src/state/harness`](../src/state/harness) | [lib.rs](../src/state/harness/src/lib.rs) | Exercise configuration changes against generated inputs |
| [`src/state/journal`](../src/state/journal) | [lib.rs](../src/state/journal/src/lib.rs) | Programs' logs as the node keeps them: a bounded file of records per program, read and followed |
| [`src/state/service`](../src/state/service) | [main.rs](../src/state/service/src/main.rs) | Serves the record store on `/run/node/run/store.sock`, with the config intake, logs, upgrade staging and attestation |
| [`src/state/store`](../src/state/store) | [lib.rs](../src/state/store/src/lib.rs) | Present local records to the Engine, install decisions and deliver authorized observations |
| [`src/state/yaml`](../src/state/yaml) | [lib.rs](../src/state/yaml/src/lib.rs) | Reading and writing documents in the supported subset of YAML |

### Node services

| Path | Where to start | Responsibility |
| --- | --- | --- |
| [`src/node/cluster/carrier`](../src/node/cluster/carrier) | [main.rs](../src/node/cluster/carrier/src/main.rs) | Exchange data with authenticated cluster members |
| [`src/node/cluster/chunks`](../src/node/cluster/chunks) | [lib.rs](../src/node/cluster/chunks/src/lib.rs) | Identify file chunks and verify their contents during transfer |
| [`src/node/cluster/holdings`](../src/node/cluster/holdings) | [main.rs](../src/node/cluster/holdings/src/main.rs) | Fetch and check chunks of requested files from members that hold them |
| [`src/node/cluster/members`](../src/node/cluster/members) | [main.rs](../src/node/cluster/members/src/main.rs) | Maintain membership and check the identities and evidence of peers |
| [`src/node/console`](../src/node/console) | [main.rs](../src/node/console/src/main.rs) | The node's console: the shared console (`src/machine/terminal/view`) on the node's terminal, with break-glass recovery |
| [`src/node/loader`](../src/node/loader) | [main.rs](../src/node/loader/src/main.rs) | Load the probes a program is allowed to use |
| [`src/node/tee`](../src/node/tee) | [main.rs](../src/node/tee/src/main.rs) | Store files for OP-TEE, including firmware TPM state, on boards that require it |
| [`src/node/trust`](../src/node/trust) | [main.rs](../src/node/trust/src/main.rs) | Mediate access to the TPM and verify signed releases, configuration and evidence |

### Machine interfaces

| Path | Where to start | Responsibility |
| --- | --- | --- |
| [`src/machine`](../src/machine) | [gateway.rs](../src/machine/gateway.rs) | Types and operations the machine provides to the other parts of the distribution |
| [`src/machine/boards`](../src/machine/boards) | — | Describe the hardware, drivers and image requirements for each supported board |
| [`src/machine/kernel/Dockerfile`](../src/machine/kernel/Dockerfile) | — | Kernel build in stages (toolchain, source, build), pinned to a base image digest and the kernel.org tarball SHA-256 |
| [`src/machine/kernel/config`](../src/machine/kernel/config) | — | Kernel options switched on over `allnoconfig` |
| [`src/machine/kernel/kspp`](../src/machine/kernel/kspp) | — | Record the kernel hardening recommendations checked alongside board and program requirements |
| [`src/machine/linux/drivers`](../src/machine/linux/drivers) | [lib.rs](../src/machine/linux/drivers/src/lib.rs) | The device inventory that tells init which nodes to create, which groups to assign and which devices to wait for |
| [`src/machine/linux/syscall`](../src/machine/linux/syscall) | [lib.rs](../src/machine/linux/syscall/src/lib.rs) | Call Linux operations that the Rust standard library does not expose |
| [`src/machine/security/attest`](../src/machine/security/attest) | [lib.rs](../src/machine/security/attest/src/lib.rs) | Verifies a node's attestation: its TPM's quote, and the firmware's and IMA's logs replayed to it |
| [`src/machine/security/efi`](../src/machine/security/efi) | [lib.rs](../src/machine/security/efi/src/lib.rs) | The firmware's variables and how the machine reads and writes them |
| [`src/machine/security/pki`](../src/machine/security/pki) | [lib.rs](../src/machine/security/pki/src/lib.rs) | The node's PKI as it is kept on the `pki` partition, and the credentials file clients hold |
| [`src/machine/security/plugin`](../src/machine/security/plugin) | [lib.rs](../src/machine/security/plugin/src/lib.rs) | A plugin's declaration: what it runs, as whom, and what it may do, as init reads it from the signed image. |
| [`src/machine/security/release`](../src/machine/security/release) | [lib.rs](../src/machine/security/release/src/lib.rs) | Read and assemble release archives, manifests and image hashes |
| [`src/machine/security/tpm`](../src/machine/security/tpm) | [lib.rs](../src/machine/security/tpm/src/lib.rs) | A TPM 2.0 client: seals a secret to PCR values and unseals it, tested against swtpm |
| [`src/machine/storage/disk`](../src/machine/storage/disk) | [lib.rs](../src/machine/storage/disk/src/lib.rs) | Which disk the node booted from, by what the firmware and the kernel say, and whether a partition is on it. |
| [`src/machine/storage/layout`](../src/machine/storage/layout) | [lib.rs](../src/machine/storage/layout/src/lib.rs) | Calculate partition locations and sizes for a board |
| [`src/machine/terminal/screen`](../src/machine/terminal/screen) | [lib.rs](../src/machine/terminal/screen/src/lib.rs) | Drawing a text screen and reading keys, with no terminal of its own: for cli and the console |
| [`src/machine/terminal/view`](../src/machine/terminal/view) | [lib.rs](../src/machine/terminal/view/src/lib.rs) | Render the console from the records it receives |
| [`src/machine/terminal/wizard`](../src/machine/terminal/wizard) | [lib.rs](../src/machine/terminal/wizard/src/lib.rs) | The guided fix: the documents an edit or a broken rule needs, one step each. cli's and the console's recovery view |

### Controllers

| Path | Where to start | Responsibility |
| --- | --- | --- |
| [`src/systems`](../src/systems) | [gateway.rs](../src/systems/gateway.rs) | Shared interfaces to the controllers |
| [`src/systems/checks`](../src/systems/checks) | [lib.rs](../src/systems/checks/src/lib.rs) | Live checks: intents a plugin answers once, now, changing nothing, each described by its own schema and answered in its own state record. |
| [`src/systems/kernel`](../src/systems/kernel) | [main.rs](../src/systems/kernel/src/main.rs) | Report kernel settings, modules, processes and faults |
| [`src/systems/kernel/pstore`](../src/systems/kernel/pstore) | [lib.rs](../src/systems/kernel/pstore/src/lib.rs) | Read crash evidence left by a previous boot |
| [`src/systems/network`](../src/systems/network) | [main.rs](../src/systems/network/src/main.rs) | Observe interfaces, apply settings and answer network requests |
| [`src/systems/network/dhcp`](../src/systems/network/dhcp) | [lib.rs](../src/systems/network/dhcp/src/lib.rs) | DHCP for IPv4: the client's messages and the server's replies, as bytes. Tested on the host |
| [`src/systems/network/fetch`](../src/systems/network/fetch) | [lib.rs](../src/systems/network/fetch/src/lib.rs) | HTTP/1.0 GETs over TLS or plain TCP, following redirects: a file read as it comes, or what each step of a fetch found. |
| [`src/systems/network/mdns`](../src/systems/network/mdns) | [lib.rs](../src/systems/network/mdns/src/lib.rs) | Resolve and announce local names using multicast DNS |
| [`src/systems/network/ntp`](../src/systems/network/ntp) | [lib.rs](../src/systems/network/ntp/src/lib.rs) | SNTP: the client's request, the server's reply, and the clock's offset and delay from them, as bytes. Tested on the host |
| [`src/systems/node`](../src/systems/node) | [main.rs](../src/systems/node/src/main.rs) | Report readiness and supervise requests to restart or shut down the machine |
| [`src/systems/storage/devices`](../src/systems/storage/devices) | [main.rs](../src/systems/storage/devices/src/main.rs) | Report disks and partitions as the kernel sees them |
| [`src/systems/storage/gpt`](../src/systems/storage/gpt) | [lib.rs](../src/systems/storage/gpt/src/lib.rs) | Read and write GUID partition tables |
| [`src/systems/storage/luks`](../src/systems/storage/luks) | [lib.rs](../src/systems/storage/luks/src/lib.rs) | LUKS2 headers, written and opened, with the kernel doing the crypto |
| [`src/systems/storage/verity`](../src/systems/storage/verity) | [lib.rs](../src/systems/storage/verity/src/lib.rs) | dm-verity hash trees, as `veritysetup format` writes them for an extension: the tree and its root hash. |
| [`src/systems/storage/volumes`](../src/systems/storage/volumes) | [main.rs](../src/systems/storage/volumes/src/main.rs) | Open encrypted volumes and mount filesystems and extensions |
| [`src/systems/time`](../src/systems/time) | [main.rs](../src/systems/time/src/main.rs) | Use network time sources to keep the clock in step |

### Model execution

| Path | Where to start | Responsibility |
| --- | --- | --- |
| [`src/inference`](../src/inference) | [gateway.rs](../src/inference/gateway.rs) | The public boundary around model execution |
| [`src/inference/cuda`](../src/inference/cuda) | — | The GPU extension, with pinned driver libraries, kernels and the helper that uses them |
| [`src/inference/cuda/gpu`](../src/inference/cuda/gpu) | [main.rs](../src/inference/cuda/gpu/src/main.rs) | Execute the operations requested by the model server on the GPU |
| [`src/inference/lib/cuda`](../src/inference/lib/cuda) | [lib.rs](../src/inference/lib/cuda/src/lib.rs) | Call the GPU driver from inside the accelerator extension |
| [`src/inference/lib/gguf`](../src/inference/lib/gguf) | [lib.rs](../src/inference/lib/gguf/src/lib.rs) | Read model metadata and weight layouts in GGUF files |
| [`src/inference/lib/grammar`](../src/inference/lib/grammar) | [lib.rs](../src/inference/lib/grammar/src/lib.rs) | Constrain generated output to a grammar |
| [`src/inference/lib/models`](../src/inference/lib/models) | [lib.rs](../src/inference/lib/models/src/lib.rs) | Locate models on the models partition |
| [`src/inference/lib/offload`](../src/inference/lib/offload) | [lib.rs](../src/inference/lib/offload/src/lib.rs) | Transfer computation requests and results between the service and the GPU helper |
| [`src/inference/lib/tokenizer`](../src/inference/lib/tokenizer) | [lib.rs](../src/inference/lib/tokenizer/src/lib.rs) | Convert text to model tokens and decode them |
| [`src/inference/lib/transformer`](../src/inference/lib/transformer) | [lib.rs](../src/inference/lib/transformer/src/lib.rs) | Compute [text embeddings](../src/inference/models/encoder.md) or next-token scores from tokens and weights |
| [`src/inference/models`](../src/inference/models) | [README.md](../src/inference/models/README.md) | Pin model sources and describe the checks a candidate must pass |
| [`src/inference/service`](../src/inference/service) | [main.rs](../src/inference/service/src/main.rs) | Load configured models and answer generation requests |

### Managing a machine

| Path | Where to start | Responsibility |
| --- | --- | --- |
| [`src/host`](../src/host) | [gateway.rs](../src/host/gateway.rs) | The public boundary for tools that run on the managing computer |
| [`src/host/client`](../src/host/client) | [lib.rs](../src/host/client/src/lib.rs) | Shared identity, review, signing and outcome tracking for off-node clients |
| [`src/host/erofs`](../src/host/erofs) | [lib.rs](../src/host/erofs/src/lib.rs) | EROFS images, as an extension is made: an uncompressed, read-only filesystem written from a directory tree, the same bytes every time. |

### Examples

| Path | Where to start | Responsibility |
| --- | --- | --- |
| [`examples`](../examples) | [lib.rs](../examples/src/lib.rs) | The examples, and their own check: every config document in `examples/` is one its owner accepts |
| [`examples/plugins/facts`](../examples/plugins/facts) | [main.rs](../examples/plugins/facts/src/main.rs) | Example plugin: facts about machines from an outside system, such as an inventory, published as state that config and agents read. |
| [`examples/plugins/hello`](../examples/plugins/hello) | [main.rs](../examples/plugins/hello/src/main.rs) | Example plugin: the smallest whole plugin, which owns a namespace with one config kind and publishes its state. |
| [`examples/plugins/lookup`](../examples/plugins/lookup) | [main.rs](../examples/plugins/lookup/src/main.rs) | Example plugin: one thing a node can be asked to do once, offered as an intent that a person applies and an agent can be given as a tool. |

### Testing a distribution

| Path | Where to start | Responsibility |
| --- | --- | --- |
| [`tests/fixtures`](../tests/fixtures) | — | Test programs, never shipped |
| [`tests/fixtures/boards`](../tests/fixtures/boards) | — | Describe boards used exclusively for testing |
| [`tests/fixtures/churn`](../tests/fixtures/churn) | [main.rs](../tests/fixtures/churn/src/main.rs) | Test program for cli: serves a store on the developer's computer and changes it every second |
| [`tests/fixtures/client`](../tests/fixtures/client) | [main.rs](../tests/fixtures/client/src/main.rs) | Exercise the record store from inside the guest and report each observation to the console |
| [`tests/fixtures/crash`](../tests/fixtures/crash) | [main.rs](../tests/fixtures/crash/src/main.rs) | Trigger a program exit and observe how init responds |
| [`tests/fixtures/duty`](../tests/fixtures/duty) | [main.rs](../tests/fixtures/duty/src/main.rs) | Check what a program may do on behalf of a signed request |
| [`tests/fixtures/fence`](../tests/fixtures/fence) | [main.rs](../tests/fixtures/fence/src/main.rs) | Test program: binds a port its declaration doesn't name, which Landlock must refuse. |
| [`tests/fixtures/holdout`](../tests/fixtures/holdout) | [main.rs](../tests/fixtures/holdout/src/main.rs) | Test program: once the client is done, asks init to shut down, then ignores SIGTERM, so init has to kill it |
| [`tests/fixtures/mirror`](../tests/fixtures/mirror) | [main.rs](../tests/fixtures/mirror/src/main.rs) | Test program: a controller that writes an upper-cased output for each input, and holds a finalizer on each input until its output is gone |
| [`tests/fixtures/nameserver`](../tests/fixtures/nameserver) | [main.rs](../tests/fixtures/nameserver/src/main.rs) | Test program: a DNS server on `127.0.0.53` that knows one name, `node.test` |
| [`tests/fixtures/orphans`](../tests/fixtures/orphans) | [main.rs](../tests/fixtures/orphans/src/main.rs) | Test program: starts three children and exits first, so init inherits them and restarts it |
| [`tests/fixtures/reach`](../tests/fixtures/reach) | [main.rs](../tests/fixtures/reach/src/main.rs) | Separate the access of three programs that share a user |
| [`tests/fixtures/reboot`](../tests/fixtures/reboot) | [main.rs](../tests/fixtures/reboot/src/main.rs) | Test program for `run`'s scenarios after the first boot: checks the config saved on the first came back |
| [`tests/fixtures/recovery`](../tests/fixtures/recovery) | [main.rs](../tests/fixtures/recovery/src/main.rs) | Test program: uses break-glass recovery as the console does: a wrong phrase, the right one, the used one |
| [`tests/fixtures/resident`](../tests/fixtures/resident) | [main.rs](../tests/fixtures/resident/src/main.rs) | Run a program carried by the fixture extension |
| [`tests/fixtures/timeserver`](../tests/fixtures/timeserver) | [main.rs](../tests/fixtures/timeserver/src/main.rs) | Test program: an SNTP server on `127.0.0.123` whose clock runs 30 seconds ahead |
| [`tests/fixtures/unseal`](../tests/fixtures/unseal) | [main.rs](../tests/fixtures/unseal/src/main.rs) | Test program: tries to unseal the disk keys after init has locked them, which the TPM must refuse |
| [`tests/lab`](../tests/lab) | [lib.rs](../tests/lab/src/lib.rs) | The tools that run scenarios and check a node from the outside |

### Building and checking the distribution

Read [the build guide](../tools/README.md) to follow a binary from its declaration into a boot image.

| Path | Where to start | Responsibility |
| --- | --- | --- |
| [`tools/Makefile`](../tools/Makefile) | — | Build and test targets |
| [`tools/firmware/Dockerfile`](../tools/firmware/Dockerfile) | — | The machine's UEFI firmware, EDK2 built with Secure Boot and the TPM, and the host's Secure Boot tools: key making, signing and enrolling |
| [`tools/notarize`](../tools/notarize) | — | Signing the Mac's programs and having Apple notarize them |
| [`tools/proofs.mk`](../tools/proofs.mk) | — | Lean replay and comparison with the Rust implementation |
| [`tools/version`](../tools/version) | — | Distribution version information |
| [`tools/xtask`](../tools/xtask) | [main.rs](../tools/xtask/src/main.rs) | Dispatch build tasks, check declarations and run scenarios |

### Proofs

| Path | Where to start | Responsibility |
| --- | --- | --- |
| [`proofs`](../proofs) | [README.md](../proofs/README.md) | Formal models, assumptions and examples to compare with Rust |

### Reading guides

| Path | Where to start | Responsibility |
| --- | --- | --- |
| [`docs`](../docs) | — | The concepts, build instructions and source map |

Next, read [why the build checks dependencies](04-dependencies.md).
