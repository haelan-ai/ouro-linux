# Working on Ouro Linux

A from-scratch, plugin-first OS: a small Rust core, with everything else
(Kubernetes, model serving, diagnostics) as plugins on one contract.

## Rules for the code

- **Rust only on the node.** What runs on the node uses no other language,
  C libraries included. Approved exceptions: musl, the C library under
  Rust's `std` on our target, and AWS-LC (through `aws-lc-rs`), the crypto
  under rustls, which is C and assembly, chosen over ring for its ML-KEM.
  It builds with the official LLVM from Homebrew (`brew install llvm`)
  through `.cargo/cc-musl`, against musl's headers, which that script
  unpacks once from Alpine's `musl-dev` (Docker, pinned by digest) into
  `target/musl`; Apple's clang can't target Linux, and Rust's toolchain
  has musl's objects but not its headers. Host tools for building and testing can
  be anything, preferring official, well-supported projects (`protoc`,
  QEMU, Docker).
- **No external dependencies.** Programs use Rust's `std` and nothing from
  crates.io. Any crate is an exception that needs the designer's approval.
  Approved so far: the gRPC stack, which is the API, inside the node and
  out: `tonic`, `prost` and `tokio` (with `tokio-stream`, `hyper-util` and
  `tower` for the Unix-socket transport), what they pull in, and
  `tonic-prost-build` at build time, which runs the official `protoc`
  (`brew install protobuf`); and for mTLS, tonic's `tls-aws-lc` (rustls on
  aws-lc-rs) and `rustls` itself, to set its provider, with
  `tokio-rustls`, which tonic's TLS stands on, used directly in
  `store::tls` so each session's exporter value can be read; and `rcgen`,
  for the key ceremony's certificates in cli, on aws-lc-rs, which
  cli and the host-side `attest` library also use directly for
  signatures. `clap` too, for cli's command line only (features
  `std`, `derive`, `help`, `usage`, `error-context` and `env`): its
  subcommands, options and generated help; and `clap_complete` with
  `unstable-dynamic` (pulling in `clap_lex`, `shlex` and
  `is_executable`), for its shell completion. And for HTTPS GETs
  (`src/systems/network/fetch`), which the inference plugin fetches models
  with and the network plugin's `network.Fetch.v1` check probes with:
  `rustls` (on aws-lc-rs, as the API's) and `webpki-roots`, Mozilla's
  root certificates. And, inside the CUDA
  extension only, NVIDIA's CUDA userspace for the Jetson's GPU and the
  glibc it needs: nothing in the OS image links glibc. Nodes make no keys
  of their own, but one: in install mode, with no applied config, api
  makes a temporary TLS key in memory for the install call alone, and its
  self-signed certificate by hand, with no crate (approved by the
  designer, 2026-12-13). On the node, only the
  store library and api use the gRPC stack and TLS directly; everything
  else talks through `store::client::Client`, and the inference plugin
  serves its service through `store::server::serve_inference`, a
  `Generator` it implements in plain Rust. xtask names every program with its version,
  and `time@0.1.0` is our plugin.
- **Names.** Accurate to their discipline and fitting with the names
  around them, one word per concept, as the designer's `Designer/Naming.md`
  says. A name COSI, Kubernetes or systemd also uses is fine when it
  is the accurate word; check that it means the same thing there. No
  product name in any identifier: branding is a separate layer. The
  source calls each thing what it is (the library is `src/host/client`, package
  `host`), and the product's names come only from the build, in
  `../.cargo/config.toml`'s `[env]`: `CLI`, the CLI's file name, which its
  build script holds its binary to, and `DISTRIBUTION`, the name the
  consoles show. Code reads them with `env!()`, the Makefile from that
  file, and what carries the CLI's name follows from it: its home
  (`~/.<CLI>`), its variables (`<CLI>_HOME`, `host::variable`) and its
  plugins' commands (`<CLI>-<name>`).
- **Program, plugin, extension, image.** Four words, one thing each
  (agreed 2026-12-19). A *program* is anything init starts from a signed
  declaration. A *plugin* is a program that speaks to the store: its
  declaration names a type it writes or a permission, and each program's
  record (`node.Program.v1.state`, `plugin=`) says whether it is one,
  derived from its declaration. An *extension* is what is added to a
  release and never speaks to the store itself: files, drivers, firmware,
  and programs such as the GPU helper. An *image* is the signed box
  either one arrives in. Paths and `extension pack` keep their spelling.
- **American English.** Every word in the repository, in code,
  identifiers, comments, docs, messages, file names and data, is spelled
  the American way: organization, color, license, labeled, behavior.
- **Clean and small.** Prefer less code and fewer crates.
- **Generic over specific.** No mechanism names one case: a fact, a
  link, a plugin, an intent. It works from what the node publishes
  (schemas, facts, conditions, intents, marks), so the node reasons for
  itself and handles what nobody wrote down, and plugins that come later.
  Write down how to find out, not what one failure looked like.
- **The six rules.** Every design change is measured through these six
  rules, which are a loop, each handing the next what it needs: (1) each
  part describes itself; (2) each part holds only what it was given; (3)
  every change is admitted; (4) everything is data; (5) everything is
  measured (the TPM measures what runs, and trust holds that against what
  the signed release says should run); (6) everything is traceable (every
  record, change and refusal leads back to what caused it, and its
  removal leaves a trace too), and 6 leads to 1 only through a signature: a
  trace is evidence for a proposed document, and a person signs it. Not
  everything starts at 1, but everything follows the order: a thing gets
  on at the first point nobody the node can check has already done for
  it, carrying proof of the points before. Six ways on: a request (a
  config apply, an upgrade) at 1; a grant (credentials, a member's
  permissions) at 2; an observation (a lease, a link's state) at 3;
  evidence, a record made elsewhere or before (a member's result, the
  saved config at boot), at 4; a thing that runs (a plugin, a model, an
  extension) at 5, measured before it is given anything; and a finding
  (an agent's proposal, a refusal) at 6.
  Every proposal ends with a check against each rule, in this order: it
  strengthens the rule, keeps it, or bends it. Bending a rule needs the
  designer's yes.

## Layout

Start with `README.md` and the directory index in `docs/03-source.md`.
Group source by responsibility. Use `src/contract` for the interface to
portable Ouro, `src/boot` for startup and installation, `src/machine` for
machine interfaces and the kernel, `src/node` for the node's services,
`src/state` for serving and changing records, `src/systems` for the
controllers, `src/inference` for running models and `src/host` for
management from another computer. Keep a program's rationale in its
README, including its name where that needs explanation. The two starting
points on the node are `src/boot/init/src/main.rs` for starting programs
and `src/state/service/src/main.rs` for serving the store they share.

Systems sit in layers, from the bottom up: security, machine, control,
service and access. A trial for now: the node plugin's one table
(`src/systems/node/src/programs.rs`, `LAYERS`) gives each system its layer, and
it publishes each system as `node.System.v1.state/<system>` (`layer=`,
`programs=`), which the console's Programs list groups by.
These groups describe the running node. Source folders and build roles
have their own responsibilities.
Every other system on the node is a plugin, beside the responsibility it serves
(`src/boot/slots`, `src/systems/network`), named for its system, which for most
is the namespace it owns (`console`, `loader` and `tee` own none), and
installed as `/bin/plugins/<system>`; the cluster's programs are in
`src/node/cluster/`, installed as `/bin/plugins/cluster/<program>`. The
platform also holds the kernel's build (`src/machine/kernel/`) and the
boards' files (`src/machine/boards/`). A system that needs two
programs, so each holds only the privilege it needs, names them inside it
(`src/systems/storage/devices` and `src/systems/storage/volumes`, installed as
`/bin/plugins/storage/devices` and `/bin/plugins/storage/volumes`). No
program name carries a `d`. An extension belongs with the system it extends. The
CUDA extension in `src/inference/cuda` carries `src/inference/cuda/gpu`.
The test extension is assembled and packed by `tools/xtask` with the CLI.
Keep a library beside the responsibility that uses it, in the lowest
role that needs it. Use the family directories within that responsibility,
such as `src/machine/security/tpm`. The config system's program is the
config library's own binary. The terminal is a project of its own, in
`../cli`. Its Linux operations live in `src/host/client`.
Keep the proofs in `proofs`, the examples in `examples`, the test bench
in `tests/lab`, the fixtures in `tests/fixtures` and the build in `tools`.
No production package may depend on these tools, tests or examples.

## The layers

The [dependency rules](docs/04-dependencies.md) describe which packages
may import each other. The [checker](tools/xtask/src/layers/role.rs)
assigns each package one role. Every gateway is a small crate whose
`gateway.rs` explains what other roles may use.
- `src/contract/`: the record model and its contract. The records, the
  intake that changes them, the history that keeps every change, and what
  the protocol needs from whatever it runs on. Its only dependency is
  the portable Ouro library in `../lib`. That library uses `std` alone.
  `make layers` checks both boundaries, including test, build, optional
  and target-specific dependencies. Only protocol imports it directly.
- Platform (`src/machine/`, `src/boot/`, `src/node/` and the API, service and journal in `src/state/`): what the software can't step around, the boot chain, the
  kernel, the TPM, signatures and confinement. A platform satisfies the
  protocol's contract and hands it to its controllers unchanged, so
  controllers carry to any platform whose wants they produce, and it
  publishes its own wants: here, networking, storage and time. Its top
  file (`src/machine/gateway.rs`) defines storage's want, as the one who
  wants it: the conditions that, all holding, say it is met
  (`platform::Want`, `platform::Storage`, met by `storage/opened`;
  networking and time are wants in words only, since no platform program
  waits on them), and the shape of a record its programs read
  (`platform::Volume`, the fields of `storage.Volume.v1.state` they use).
  Its programs wait on those conditions and read those records through
  it, and each declaration says what it waits on (`wait`); whoever writes
  a type in a condition's namespace produces it (`plugin::satisfied`).
- `src/systems/`: what the node does. Controllers keep the contract as
  their platform hands it over and produce what their platform wants
  (here networking, storage and time).
- `src/inference/`: the reason the machine exists, the models it runs,
  served to the programs that ask. The test for what belongs there: if it were
  removed, would the node still boot and keep its conditions? Nothing below
  it depends on it in the build; the layers below still name it in places.

The law every platform and its controllers hold to: a platform may never
change the protocol. A platform may give controllers more; it may not ask
controllers for more. Controllers carry to any platform whose wants they
produce.

A direct dependency into a different role with a gateway goes through
the gateway (packages `protocol`, `platform`, `controllers`, `reasoning`
and `clients`). Name the required features explicitly. The records and
tools roles have direct access within the permitted direction. The four
other permitted destinations are listed in `PAST_THE_GATEWAY` in
`tools/xtask/src/layers/role.rs`. The compiler checks what each gateway
exports.

The direction runs from clients through reasoning, controllers, platform
and protocol to the portable library. Shared record libraries are at the
platform level. `make layers` checks that `store`, `controller`, `config`,
`envelope`, `pki` and `plugin` cannot reach a library that talks to the
machine, even indirectly. Both lists are in `tools/xtask/src/layers.rs`.
Keep the role decision and `proofs/Architecture.lean` in agreement.
Run `make foundation` to compare them.

## Build and run

Needs rustup, Docker with buildx (Colima on macOS), and
`qemu-system-aarch64`. If Docker can't connect, run `colima start`.

`make` lists every task, each a thin wrapper over the commands below
(`Makefile`); keep it in step when a command changes.

```sh
cargo xtask run        # build everything, boot in QEMU, check the console; its own keys, images and disks in target/run
XTASK_WORK=<dir> cargo xtask <task>  # keep a task's keys, the images stamped with them, their releases and disks in <dir> (CI, parallel runs)
cargo xtask kernel     # kernel only; skipped unless src/machine/kernel/ changed
cargo xtask boot       # boot without test programs and keep running; api at 127.0.0.1:50000; Ctrl-A X stops it
cargo xtask try        # boot's image on a throwaway disk and a free port
cargo xtask jetson     # boot's programs for the Jetson Orin Nano devkit, as src/machine/boards/jetson says, installed as cli node install does: target/jetson-disk.img
cargo xtask board <name>  # the same for any board, as src/machine/boards/<name> says: target/<name>-disk.img, and target/<name>.efi, its signed image alone, for UEFI HTTP boot (jetson is board jetson)
cargo xtask upgrade [release]  # upgrade that machine over api, through cli's upgrade: to a stamped release file, or to a fresh build's target/releases/boot/stamped.tar
cargo test -p xtask    # tests for the console checks
cargo xtask linux-tests     # tests that need Linux (LUKS2 and dm-crypt through its kernel; trust, which builds only for the node), in a container
cargo xtask models     # the test model, fetched and pinned, as GGUF in target/models
cargo xtask probes          # plugins' eBPF probes, built for BPF in Docker (nightly Rust, bpf-linker): target/probes; programs builds them first
cargo xtask extension cuda  # the CUDA extension, with the GPU helper built for glibc in Docker: target/extensions/cuda/cuda.{erofs,verity,roothash}; images that carry one build it to pin it
cargo test --release -p transformer -- --ignored  # the test model against llama2.c's output
cli organization ceremony [<dir>]    # the key ceremony on software keys, into the organization's folder: $CLI_HOME/organizations/<organization>/ (public/, private/); CLI_HOME is ~/.cli unless set, CLI_ORGANIZATION picks one (the only one unless set)
cli release stamp [--organization <name>] <generic release> [<stamped release>]  # stamp a release (xtask's releases/boot/generic.tar) and sign its image: <organization>/releases/boot.tar, the releases cli knows nodes by
cli upgrade <stamped release>  # send a release to a node, its image and extensions in one call, and follow it until it commits or goes back
cli organization credentials --permit all admin   # <organization>/admin.pki, from the access CA, every permission; cli reads it unless told otherwise
cli organization signer admin   # <organization>/admin.signer.pki, a signer of config from the config CA; cli signs applies with it, or --signer, or CLI_SIGNER
cli node install [--size 8GiB] <stamped release> <disk>  # a node: disk laid out for the image's board, its extensions, identity, and .auth files for its firmware
cargo xtask boot target/env/dev/node/node.img  # run an installed disk in QEMU, a developer's machine; 2 GB of memory, or NODE_MEMORY's (make boot gives 6G, and make install an 8GiB disk, room for a 3B model); NODE_FORWARD=8080:80 also forwards those ports, here to the node's (udp/ for UDP, commas between)
make node EXTENSIONS=<packed extension>…  # the same, its release stamped with those extensions, each plugin's grants shown to accept
make unit-test  # unit tests: cargo test --workspace, less the node-only crates the Makefile's NODE_ONLY names (a new crate is in unless added there), and linux-tests
make org; make node; make boot  # a development environment, target/env/<ENV> (dev), laid out as ~/.cli is (make sets CLI_HOME and CLI_ORGANIZATION): org founds its organization once (organizations/dev: the ceremony, your credentials and signer), node builds a release for it, stamps it into organizations/dev/releases and installs node/node.img; make reset forgets the node, make reset-env the environment, make env prints the settings for a shell; ENV=… keeps several side by side
make sources  # the sources a published release carries beside its images, as their licenses ask, exported from the pins the images are built from (the `sources` stage of the kernel's and the CUDA extension's Dockerfiles); `make release` at the repository's top runs it with release, the app's release and the project's public files, everything a release holds in one folder, then has Apple notarize the Mac's files (`tools/notarize`)
make release PROJECT=<folder> [BOARDS=spark]  # the CLI and every board's release, or only those BOARDS names, signed with that project's release key (refused without one), generic and unstamped, into RELEASES, the folder releases are built into (target/releases unless set; make's environment targets build into their own, target/env/<ENV>/build/releases, so a test-signed release never sits beside a real one), each named for what it is, <distribution>-<board>-<version>-arm64.tar, and the CLI beside them as <cli>-<os>-<version>-<arch> (the distribution the build's, the version tools/version's, one definition for both and for xtask: git describe of the newest v tag, or dev- and the commit's start before one, -dirty with uncommitted changes; the same name is the release's in its signed manifest; a stamped copy adds .<organization>, and the CLI picks a filed release by its board, the newest, or board-version) (boot for QEMU, each in boards/, which holds only machines; a test's own boards are tests/fixtures/boards); stamping is the person's, the CLI's release stamp: nothing make runs reads or writes the CLI's home
eval "$(make env)"; cli <command>  # this tree's CLI in that environment (ENV, ORGANIZATION; dev unless set): make env builds it and prints PATH, CLI_HOME and CLI_ORGANIZATION for the shell; the installed CLI, in any other shell, is the person's, with its own home
make smoke-test  # smoke test: make org node itself, from nothing, in a fresh environment, target/env/smoke, then that node booted (cargo xtask smoke <disk>): ready on its own signed first config, only its release's programs, an apply signed by the organization's signer, cli verify
make integration-test [SCENARIOS=…]  # integration tests: cargo xtask run, a first boot and every scenario on copies of it
make nightly  # the config harness at 50000 cases, the tests that need a real model or the internet
make qualify [QUALIFY=…]  # a model's gate here: llama.cpp's choices
make lint  # formatting (cargo fmt --check, the probes too), then clippy, warnings as errors, over the host's crates, the node's for musl, the UEFI stub and the GPU helper for glibc (rustup target add aarch64-unknown-linux-gnu aarch64-unknown-uefi); the Makefile has each list
make fmt   # format the code as lint checks it; run it before reporting a change
make node EXTENSIONS=../../<product>/target/extension/<name>.tar ACCEPT=yes  # a product reaches a node one way, as a person takes it: build this tree's cli (make cli), then in the product's repository make extension CLI=<that cli>, then make node with EXTENSIONS naming its pack and ACCEPT=yes where no one is at a terminal; xtask builds only this tree's programs, so a caller still setting the old side path gets a release without the product, and no warning
make layers # controllers to platform to protocol to Ouro to std, with no machine dependencies in the record model
make wants # every read and wait in the tree's declarations has its producer, nothing is produced twice and no waits loop (plugin::satisfied)
make boundary PRODUCTS=../../<product> # the open core stands without its products: no file names another distribution, and none names a path inside, or holds the instructions of, a product PRODUCTS names
make check # what every change must pass: lint, the boundary and test
```

## How it fits together

- The root is read-only: init remounts the initramfs read-only once its
  mounts are up, and the client checks a write to `/etc` is refused. Later
  the root becomes a signed, read-only image where only plugins change
  files. Nothing writes outside `/run/node` (and `/dev/disk`, which storage/devices owns, since `/dev` is the kernel's devtmpfs), which mirrors the root's layout (`/etc/resolv.conf` is
  `/run/node/etc/resolv.conf`, a socket in `/run` is
  `/run/node/run/<name>.sock`), and every file written there has one
  declared owner, the way a controller declares its outputs. Later each
  plugin gets a mount namespace that shows it the root read-only and only
  its own paths writable, with Landlock behind it.

- Plugin declarations: every program init starts is declared in the
  signed image, one file each at `/etc/plugins/<name>.yaml` (`plugin::Declaration`,
  `src/machine/security/plugin`), one YAML document, a key a value and a list for each
  key that may repeat (the board's lines a map): `path`, `args` (a list),
  `user`, `group` (a device's, `tpm`, `disk`, `gpu`, or another plugin's
  user), `capability` (one a line, never `plugin::REFUSED`), `type` (each type it writes, one a line, `<type>` or `<namespace>/<type>`: a type has one writer, which alone claims it and reads it without a permission; the writer of `<namespace>.Verdict.v1` judges that namespace's config, its kinds and rules; xtask refuses an image that names a type twice, and a declaration naming a `namespace` is refused),
  `writable` (its paths under `/run`), `sandbox` (a path Landlock alone lets it write, with no mount: the GPU helper's `/proc/self/task`, for its threads' names), `bind` (`tcp/<port>` or `udp/<port>`, one a line: with any, Landlock fences its network, so it binds only those ports and connects to none, over TCP, and over UDP from Landlock's ABI 10, Linux 7.3's; with none, its network is as every program's; refused with `mounts`), `memory` (`256MiB`, in KiB, MiB or GiB: its cgroup's `memory.max`), `cpu` (CPUs, to two places, such as `0.5`: its cgroup's `cpu.max`, `<quota> 100000`), `mounts=own|shared` (no Landlock;
  `shared` keeps init's mount namespace, for volumes), `start=early`
  (before the disk keys are locked), `extension` and `permission` (one a
  line, checked by `pki::valid`), `wait` (one a line, a condition it
  waits on, `<namespace>/<name>`, such as `storage/opened`: `make wants`
  (the tree's) and the stamp (with the extensions it adds) refuse a set of declarations where a
  read or a wait has no producer, a writer of a type in that namespace,
  a name is produced twice or waits loop, `plugin::satisfied`), and
  `reach` (one a line, the programs it connects to over a unix socket,
  by name, the store's program included: init holds it to them with
  Landlock, below; a name no program in the set has is a gap in `make
  wants`; boot and volumes, which mount, carry theirs too, but run
  without Landlock), and
  `kernel` (one a line, what it needs
  of the kernel: a config line as `src/machine/kernel/config` has them, or `cmdline
  <option>…[ or <config line>]`, `plugin::kernel`; init's are in
  `src/boot/init/kernel`). `cargo xtask kernel` holds the resolved config and the
  image's command line to every part's, `src/machine/kernel/kspp` (KSPP's recommended
  settings, pinned) and the board's `kconfig` list, and fails on a gap
  `src/machine/kernel/config` doesn't name under its last section, `# Away from what's
  asked.`, under a comment naming the source and why; the image carries the
  list as `/etc/kernel/requirements`, and the kernel plugin publishes each
  as `kernel.Option.v1.state/<CONFIG_NAME>` or
  `kernel.Parameter.v1.state/<option>` with the condition
  `kernel/hardened` (config options unverified at runtime: no
  `/proc/config.gz` reader). xtask packs each from
  `declaration.yaml` in the program's folder, and any `<role>.declaration.yaml`
  beside it as `<name>-<role>`, the same program as another user; init reads them in place of the
  table it had, and a program without one, or with one that doesn't hold,
  never starts. The store holds plugins to their `type` lines: state
  reads them (`server::Node.writers`), and a claim over its socket of a
  type no declaration of the caller's user names is refused, root's
  aside, by the caller's user as the kernel gives it; a plugin reads the
  types it writes, and anything else only by its `permission=` lines.
  Several plugins write into one namespace, each its own types: storage's
  devices and volumes, for example. It holds them to their `permission` lines too
  (`server::Node.permissions`): a program on the node may apply only what
  those permit, as an API client may only what its certificate does, so
  one declaring none applies nothing, config or intent. Root may do
  everything. Today config and console declare `apply`, inference
  `generate`, for its Ask, and `probe`. A program declaring `delegate=yes`
  (inference) may apply intents, never config, for someone else
  (`Client::apply_for`, metadata `server::ON_BEHALF`), but it can't say who
  or with what: it names what vouches for them (`server::OnBehalf`), each
  written by a part it isn't. A call through the API: the grant apid
  writes for each chat or generation (`api/api.Grant.v1/<random>`,
  `requester=` and `permissions=`, from the client's certificate; apid
  alone writes them, declaring namespace `api`, and removes each when its
  call ends, and any left at its start), whose ID it hands inference
  (`server::GRANT_ID`, believed only from apid, `Asker.grant`). An ask: the
  ask itself, an intent with a lifetime, which only the intake writes,
  with its `requester:` and `permissions:`; only one of the delegate's
  own (a type in a namespace its declaration owns), and only while its
  answer, `<type>.state` with the same ID, says `phase=running`. The node's own: its declared
  permissions. The intent's requester reads `<them>, through user <uid> on
  the node`. So a compromised delegate can act only for someone with an
  open call or ask, with their permissions, never more; programs' own
  certificates (zero trust) come with clustering. Intents with a lifetime record
  the requester's `permissions:` (a list, or `all`) after `requester:`,
  and applying one needs `x` on the intent, as its class and lifetime imply.
  inference's serving gets each call's permissions: apid's word for an API
  client (apid overwrites the metadata from the certificate), a program's
  declared ones, all for root (`server::Models`, `serve_inference`). `Node.Recover` is the console's alone.
  The design is the Claude Doc "Third-party plugins".
- Rootless: init alone runs as root. It starts each program as its own
  user (`syscall::identity::users`: state 1000, api 1001 and on, trust
  1014, the test programs from 1100), with only the capabilities its
  declaration names, as ambient capabilities, and `no_new_privs`
  (`process::spawn_as`, `Identity::assume`): storage/volumes
  `SYS_ADMIN` for dm-crypt, the network `NET_ADMIN`, time `SYS_TIME`,
  and so on; api, config, inference and the rest none. Devices go by
  group: the TPM's to `tpm` (900), trust alone in it; block devices to
  `disk` (901), for the storage, volume and boot plugins. init makes what
  they can't before starting them (`prepare`): `/run/node/run` sticky
  and open to all, `/run/node/etc` the network's, `/run/node/efi`
  boot's, `/dev/disk` storage's; storage/volumes hands each opened
  volume to its user (`state` to config, `pki` to trust, readable by api's group,
  `models` to inference; init gives the TEE's supplicant, user `tee`,
  `/dev/teepriv0` and the partition labeled `tee`, looking for 30 s, as
  late as OP-TEE makes them). Sockets are open to every program, and each
  server checks its caller, as trust does. `run`'s client checks no
  program of init's runs as root. Privilege follows where untrusted bytes
  are read: whoever writes a disk (someone with the machine in hand, or a
  USB stick plugged in) chooses the bytes of its partition table and
  filesystem headers, and can shape them to trip a bug in the code that
  reads them and take that program over. So the program that reads them
  holds nothing worth taking, and the one that holds `SYS_ADMIN` and asks
  for the disk key reads only what the first one found (decided for
  storage's devices and volumes, 2026-12-12). Each program but volumes
  runs in a mount namespace of its own (`Identity::writable`), a slave of
  init's, whose mounts init makes shared so volumes' reach every program,
  where `/run` is read-only but for its own paths: the sockets' directory
  for the servers (state, trust, inference, gpu), boot's staging
  directory, the network's `/run/node/etc`, nothing for the rest; boot
  mounts the EFI partition at `/run/node/efi` inside its own. Landlock
  stands behind it (`Identity::sandbox`): anything may be read and run,
  and only those paths and `/dev` written, for every program but volumes
  and boot, which mount, and Landlock forbids that; a program that
  declares `bind` lines has its network fenced in the same ruleset
  (`Identity::bind`), and one whose kernel can't fence TCP doesn't start. The client checks both:
  another program's paths are read-only, and a path its namespace leaves
  writable (`/run/node/unguarded/client`) Landlock refuses. And IMA enforces:
  init's policy (`IMA_POLICY`, written once; the kernel has no
  `IMA_WRITE_POLICY`) appraises every program run and every executable
  mapping, exempting only the signed image's rootfs and EROFS, which only
  volumes mounts, over dm-verity, once the image's pin matched; anything
  else needs an IMA signature, and none is trusted, so a program written
  anywhere else, or made in memory, is refused (the client checks a copy
  of itself in a memfd is). Each program runs in a cgroup of its own,
  `/sys/fs/cgroup/<name>`, which init makes from its declaration (after
  handing `cpu`, `memory` and `pids` down from the root, once) with
  `memory.oom.group=1`, so the kernel ending one of its processes for
  memory ends them all, and `memory.max` and `cpu.max` only where it
  declares `memory` and `cpu`; the child joins it first, while still root
  (`Identity::cgroup`), so the program never runs outside it, and one whose
  group can't be made doesn't start. The design is the Claude Doc "Rootless".
- The reach fence: each program has its own socket folder,
  `/run/node/run/<name>`, which init makes before any program starts,
  owned by its user and writable by it alone (and in its namespace and
  Landlock's rules, without a `writable` line); `/run/node/run` itself is
  root's, and every socket a program binds is in its folder (the store's
  `state/store.sock`, `trust/trust.sock`, the carrier's member sockets,
  each holder's). Staging is outside them: state stages upgrades in
  `/run/node/stage/boot` and installs in `/run/node/stage/install`, for
  boot and install to take. Landlock (`Identity::reach`, ABI 9's
  `RESOLVE_UNIX`) lets a program resolve a unix socket only in its own
  folder and those of the programs its declaration's `reach` names (a
  rule on each folder, never on a socket, since a server binds anew), and
  scopes it to its own domain for abstract sockets always, and for
  signals unless it carries `KILL` (ABI 6). Fail closed: a program whose
  fences the kernel's Landlock can't hold, any of them, doesn't start, and
  init says which (`identity::fences_missing`). The servers' own checks of
  their callers stay. A refused connect names the socket and asks whether
  its program is in the reach. `run`'s `reach` fixture, three programs of
  one user, shows the fence refusing, not the rule on users.
- The machine's programs use `std` on musl, linked statically with the
  toolchain's own `rust-lld` and copy of musl (`.cargo/config.toml`), so the
  host needs no C toolchain.
- `src/machine/linux/syscall/` holds only the syscalls `std` lacks: mount, unmount, sync,
  making a character device's node, a netlink socket,
  starting a child with no signals blocked, waiting for any child,
  power-off, signals, loading a kernel module, a TEE supplicant's device
  and shared memory, the link a socket's multicast leaves by
  (`socket::multicast_interface`), and a Unix socket's peer
  (`socket::peer`, `SO_PEERCRED`). It is the only crate with `unsafe` code
  but `src/inference/lib/cuda`, whose `unsafe` is its FFI to libcuda
  alone, and `src/boot/stub`, whose `unsafe` is its one module of firmware
  bindings (`firmware.rs`). Both libraries build for glibc too, for the
  CUDA extension's helper.
- `src/boot/stub` is the one program UEFI firmware starts, its own kind of
  program, for `aarch64-unknown-uefi`, with `core` alone and no crates.
  It is what the firmware boots: it carries the kernel's own UEFI
  program and the board's device tree, built in (`include_bytes!`, from
  `STUB_KERNEL` and `STUB_DEVICETREE` as xtask builds it), so the one
  Authenticode signature, and the one measurement into PCR 4, cover both.
  It installs the tree as the firmware's device tree table, in place of
  the firmware's, then loads and starts the kernel from its own bytes. So
  that Secure Boot doesn't refuse a kernel that isn't signed alone, it
  vouches for exactly those bytes, as systemd-stub does: while it loads
  them it stands in for the firmware's check (`EFI_SECURITY2_ARCH_PROTOCOL`
  and `EFI_SECURITY_ARCH_PROTOCOL`), approving only that buffer and
  passing everything else to the firmware's own, and puts the firmware's
  back before it starts the kernel. Later the A/B selector sits beside it.
- `src/state/store/` is the record store as a library: records in
  memory, addressed by namespace, type and ID, with a version each. Writes
  name the version they read and fail with a conflict if it moved. A watch
  gets a snapshot, then every change in order. A namespace holds only its
  own types, those whose name starts with it (`network.Link.v1` in
  `network`): the store refuses any other claim, whoever makes it, so
  nothing reaches config or an owner in another's name. Every namespace and type has
  one writer: a writer claims what it writes, the store refuses a second
  claim and any write without one, and a writer's claims are released
  when it goes. Anyone may put a finalizer on a record; deleting one
  with finalizers moves it to the deleting phase, where it can't be
  updated, and it is removed when the last finalizer is released.
  A type can be claimed as a secret (`Store::claim_secret_described`, with the
  permission a fetch needs): only `Store::fetch` serves it, which takes
  it, returning it and removing it, and reads, listings and watches never
  show it; its writer's watch of the type sees only that it went, without
  its spec. A secret goes with its writer. Over the API, `Get` refuses a
  secret type (`Error::Secret`, naming fetch), `List` gives the secrets
  waiting to be fetched without their specs (`Store::waiting`), so a
  client sees which there are and never what they hold, and `Fetch`
  refuses any other type (`Error::NotSecret`); state lets root fetch, and api's user
  (`server::Node.api`) under the `permissions` metadata api sets from the
  client's certificate, nobody else. Its tests run on the host. Specs are bytes until their schema is decided.
  The store's API is gRPC: `src/state/store/proto/` holds the
  contract, three services (`store.v1.Store`: reads, writers, claims,
  writes, finalizers, watches as server streams and conditions;
  `config.v1.Config`: apply (config and intents) and read;
  `node.v1.Node`: upgrade as a client stream, logs, attestation and
  break-glass recovery), generated by `build.rs` into
  `store::api`, which also maps the messages to the store's types and its
  refusals to gRPC statuses (the nearest code, the refusal itself in the
  details). `store::server` serves them on a Unix socket and
  `store::client::Client` calls them, blocking, on a small runtime of its
  own, so plugins stay plain threads; `Client::set_timeout` bounds each
  call. A writer is a call held open, `Store.Open`: a client opens one on
  its first write and names it in each write's `writer` metadata, and when
  the call ends, as it does when the client goes, the store releases its
  claims and conditions. A writer is its opener's: the store binds each to
  the user who opened it, and refuses another user naming it, since its ID
  is a small number anyone could guess.
  A program may narrow what it may do, never widen it: `Client::set_permissions`
  names, on each apply and fetch, permissions the store intersects with
  its declaration's (from apid's user, the client certificate's), so a
  program that means only to read can't be made to apply.
- Prerequisites (`src/state/config/src/prerequisite.rs`): what each
  system needs from the machine before a node is installed on it, each its
  owner's record, `<namespace>/<namespace>.Prerequisite.v1.state/<name>`,
  published every boot (`holds`, `needed` yes or no, `description`, `why`,
  `source`); nothing about one system is in the installer. trust's `tpm`
  (needed; why tells a TPM the firmware doesn't describe from one no driver
  took, and on a `tee: ree` board one waiting for the supplicant; on a boot
  from no disk, a warning that nothing sealed lasts) and `ima` (a warning
  while IMA measures without a TPM, PCR 10 at zeros); boot's `secure-boot`
  (a warning: the disk keys are sealed to its state, so turning it on later
  means installing again); network's `link` (needed: a signal and an
  address); storage/devices' `install-disk` (needed: a whole disk of the
  board's least size, a warning when every one holds a node; on an installed
  node, holds). state's install check lists every one,
  `prerequisite=<namespace>/<name> holds=… needed=… why=…`, and refuses an
  install, before anything is staged, while a needed one doesn't hold.
- Sensitive fields (`src/state/store/src/sensitive.rs`): a field a
  schema marks `sensitive: true` (`config::schema::Shape::Sensitive`, one
  line of text), such as a Wi-Fi key or a token, is written and never shown.
  The store keeps the real bytes, and every read it serves (get, list,
  watches, the config read back, proposals, applies, expanded and accepted
  forms, the history's blobs and objects, marks) gives `••••••`
  (`sensitive::MASK`, `config::schema::MASK`) in its place, the same for any
  value, empty or long, to everyone, root, the owner and the agent included;
  an apply holding one hides its `signature=` too, which with the rest in
  view would let a reader test guesses. Only the type's owner reads the
  real value, by explicit calls, `Client::get_sensitive` and
  `list_sensitive`, on a writer holding a claim in the namespace the record
  belongs to (a proposal's or expanded document's own; config's and the
  history's, the config program's, read them all to keep them); `Owner`
  uses them, and nothing an agent calls does; api refuses them. In an
  apply, `••••••` in a sensitive field keeps the value in force, so an edit
  of what was shown changes only what it changes, and is refused where
  there's none to keep; such an apply doesn't replace the one that set the
  value in the saved slots, so a replay restores it first. The history keeps
  each sensitive value with a random salt beside it (`<name>-salt`, masked,
  kept while the value is), so the hashes it publishes can't be used to
  test guesses; `config revert` keeps the value in force. Plugins never log
  a sensitive field. A watcher more than `WATCH_QUEUE` events behind
  is dropped and has to watch again.
- Desired state changes only through config. `src/state/config`
  holds the documents and the intake, which runs in `state`. A document is
  YAML with `api` (`namespace`, `kind`, `version`) and `spec` (`name`,
  then the fields); its ID is `<namespace>.<kind>.<version>/<name>`, such
  as `network.Link.v1/eth0`. `name` says which one of several it is, so a
  kind a node has only one of, such as `Hostname` or `Resolver`, has no
  name: its ID is the type alone, `network.Hostname.v1`, and its record
  ID is `default`. `config::yaml` parses and writes block YAML
  (no anchors, tags or flow style; `key:` with nothing after it is an
  unset field, left out), and `config::schema` checks a spec
  against a kind's schema with errors that name the field's path. A document is
  a record, one to one: `network.Link.v1/eth0` is the record
  `network/network.Link.v1/eth0`, its spec the document's spec, written
  only by the intake: config types are intents, which the namespace's
  owner (whoever claims `<namespace>/<namespace>.Verdict.v1`) claims as such,
  judges and reads. An apply changes only the documents it holds: each
  sets the one with its ID, and one that says `delete: true` (with only
  `spec.name`, or nothing for a kind without names;
  `Document::deletion`) takes it out (none there is no change, so a kept deletion
  replays the same; `cli delete` says so instead), and
  an intent is never deleted. The intake merges them into the config in
  force of each namespace they touch, and from there on that namespace's
  whole config is the apply: an apply that would leave a namespace empty
  is the emptying below, alone. `cli delete TYPE[/NAME]` sends a
  deletion; `cli apply --replace` and every edit of a whole
  namespace (the console's, the wizard's, `config revert`) send what
  they leave out as deletions, `config::replacing`, based on the config
  as read (`config revert` takes a namespace that had no config at its
  change back to none the same way, every document it holds a deletion,
  and refuses a change whose config the node no longer keeps whole; one
  that would empty a namespace and change another too the node refuses,
  as it does any such apply); an agent's fix is its one document or one deletion. So the
  text that's signed and kept says exactly what it does. The saved slots
  keep an apply until later ones have set or deleted each document it
  set (`saved::supersede`). An apply routes each document to its owner as a
  `<namespace>.Proposal.v1`, waits for every verdict, and if all accept, writes
  each namespace's documents itself (`Store::write_intents`), replacing
  that namespace's others, in one step a namespace, under the store's
  lock; owners see the change through their watch and act. Owners judge
  with `config::owner::Owner`.
  No verdict in time, and nothing is written anywhere.
  An apply edited from one namespace's config that leaves no documents
  empties that namespace: the intake proposes `config::emptied(ns)` alone,
  the owner judges the empty config against its rules, and once
  committed, removes every document; an apply of nothing otherwise is
  refused.
  An apply can name its parent, what it was edited from
  (`Client::apply_with_parent`: the text `Client::config` gave for a
  namespace, or for all of it, sent as its SHA-256, `store::parent`); the
  intake refuses it, changing nothing, when the applied config no longer
  hashes to that ("this apply was made against an older config"), so an
  edit never silently replaces one made since it was read. An intent's
  parent doesn't matter. A signed apply's signature covers its parent
  (`store::signed`: `parent <namespace or *> <hash>`, then the documents),
  and on a signing node a signed config apply must name one (a signing
  client reads the config and names it, unasked), so an old signed apply
  can't be replayed onto a later config; config keeps each apply's
  `parent=` in its record and slots and puts it back with it at boot
  (`Client::apply_kept`), when it isn't held to it (`Caller.replays`). An
  apply only of permanent kinds needs none: an owner marks a kind
  permanent (`Owner::permanent`, `permanent: yes` in its schema), and the
  intake refuses any apply that deletes or changes one of its documents
  or empties its namespace, so it can only be added to.
  An owner can hold its namespace to rules (`owner::Rule`: a name, a
  line saying what it requires, and a check over documents and the
  observed state the node has now, `owner::Observed`): once an
  apply's proposals are all in (their IDs are `<apply>.<n>.<total>`), it
  judges each document, then its namespace's documents from that apply,
  which are the namespace's whole config after it, against every rule, and
  a broken rule rejects them all as `<namespace> requires <rule>: <what>`.
  `Owner::verdicts` does the judging without a store, so it is tested on
  the host. Rules are published as `<namespace>/<namespace>.Rule.v1/<name>`,
  `description=` what it requires and `kinds=` the config types that can
  satisfy it; whether each holds now, against the applied config and
  what the node has, as `<namespace>/<namespace>.Rule.v1.state/<name>`
  (`holds=true`, or `holds=false` and `why=`), judged again each time the
  plugin reads its documents. A config kind's observed state writes what
  config can set under the schema's own field names, in a document's
  syntax (`up=true`, `via=`, a list one `nameservers=` line an item), so a
  client can turn what the node has into documents.
  The network requires `reachable`: a link the node has (its
  `network.Link.v1.state` is there), up and not lo, with DHCP, or an
  Address and a Route to default that names that link or goes through a
  router on its subnet, since the node is reached only over the network.
  `Client::config` reads the applied config back as one multi-document
  text, all of it or one namespace's, rendered from those records. The
  network plugin owns `network`: `Link` (up, MTU, DHCP), `Address` and
  `Route`, each of which names its link (a route may leave it to the
  kernel), `Hostname` and `Resolver`. The hostname is config's, or else
  the DHCP lease's (QEMU's server gives `node0`), written to
  `/proc/sys/kernel/hostname` and published as
  `network.Hostname.v1.state/default`. The plugin also writes
  `/run/node/etc/hosts`, which `/etc/hosts` links to: `localhost`, and the
  hostname, with its full name in the first search domain, at the node's
  first address off loopback. A Hostname document can ask to announce
  the name (`announce: true`, off unless set; `announce=` in its state):
  each DHCP client then says it in its requests (option 12,
  `dhcp::discover` and `dhcp::request`), for servers that keep DNS for
  their leases, and the plugin answers for `<hostname>.local` over
  multicast DNS (`src/systems/network/src/responder.rs`, the one program on
  port 5353; what it answers is `network::announce`'s, tested on the
  host), with its address on the querier's subnet, out of that link
  (`syscall::socket::multicast_interface`, `IP_MULTICAST_IF`), and
  announces it, twice, when the name or the addresses change, or says it
  gone. A `network.Service.v1` document (`name`, the instance's;
  `type`, DNS-SD's, such as `_node._tcp`; `port`; `text`, key=value
  hints) announces a service too, under that name, its host the node's
  `<hostname>.local`, so the rule `announced` needs the Hostname announced
  for any Service. For each type it announces, the plugin also asks
  every minute for others of the type, and keeps what it hears until its
  time to live runs out. It publishes both as
  `network.Service.v1.state/<instance>.<type>`: its own with
  `announced=true`, and each heard with `announced=false`, `host`,
  `address` lines and `heard`, its `source` the node's own Service of that
  type. What's heard is a hint: anything that trusts a node attests it.
  `src/systems/network/mdns/` builds and reads the messages
  (multicast DNS and DNS-SD's records), with no sockets, tested on the
  host.
- `src/state/config/ (its binary `config`)` keeps config across reboots: it finds the GPT
  partition labeled `state` through `storage.Partition.v1.state`, keeps
  the applied config there in two slots with no filesystem
  (`config::saved`: magic, generation, length, CRC-32, then the
  multi-document text; each save goes to the older slot and is flushed),
  loads the newest whole slot at boot through the intake like any client,
  and saves after every change. It publishes `config.Saved.v1.state/default`
  (`device`, `generation`, `loaded`, and `why=` while no config is in
  force: no state partition is open, it holds no saved config, or the
  node took none of it). That is install mode (the Claude Doc "Install
  mode"): with no Link document applied, the network plugin brings `lo`
  up and every link with a hardware address up with DHCP, built in and
  never saved (`settings::unconfigured`, its records'
  `source=config/config.Saved.v1.state/default`), and the console's Node
  tab says the node waits to be installed, why, the `cli trust
  install --node` command at its address, its disks by udev's `by-id`
  names, and what each system needs of the machine, every
  `<namespace>.Prerequisite.v1.state` record (`holds`, `why`,
  `description`, `needed=yes|no`), ✓ or ✗; `cli node install --node`
  shows the same from the install ask's answer (`prerequisite=` lines,
  `install::prerequisites`) and sends nothing while a needed one fails; `run`'s `install-mode` scenario boots the boot image on a disk
  with only its layout and checks the console says so. A node's first config comes from
  install: `cli node install --config FILE --signer FILE` (or, without
  `--config`, `lo` up and `eth0` up with DHCP, `install::DEFAULT_CONFIG`)
  signs it and writes it into the first slot, generation 1, at the start of
  the `state` partition, which the volume plugin keeps (its first 64 KiB)
  when it encrypts the partition at first boot; the node loads it and
  checks its signature as on any boot (`layout::write_config`,
  `install::First`). xtask installs every test disk so, signed by the
  test signer. `cargo xtask run` boots a second time on the
  same disk with `tests/fixtures/reboot`, which checks the hostname expression
  came back. `cargo xtask boot` keeps its disk, `target/boot-disk.img` (`run` uses
  `target/run/run-disk.img`; each has its firmware `.vars` and `.monitor` socket
  beside it),
  between boots; delete it to start blank. Every test disk is a node
  `cli node install` made (`host::install::install` with the work
  directory's ceremony, in xtask's `test_disk`), plus the test model on
  `models`, as an organization would put one there.
- Work directory: everything that hangs on a task's keys (the ceremony,
  the admin's credentials, the test signer, the images stamped with them,
  their releases, the disks enrolled with them) is in one directory,
  xtask's `work()`: `XTASK_WORK` names it, else `run` keeps its own,
  `target/run`, and every other task uses `target`. So a run never makes
  or reads the keys `make node`, `boot` and `try` use, and runs in other
  work directories keep their keys and disks apart, but runs take turns:
  one at a time on the computer (`target/machines.lock`), since several
  side by side have taken it down.
- Intents: what a client applies. Config is an intent kept until it's
  replaced; an intent with a lifetime, such as a reboot, asks the node to
  do something once, applied alone. State is what the node writes, and a
  secret what it hands out once. An intent with a lifetime: Its owner
  claims the type with its schema and lifetime (`Store::claim_intent`).
  The intake checks that the caller holds `x` on the intent (all permissions on the
  node, what api says the certificate permits over the API), then writes it
  as a record of the type (`Store::ask`), named `<seconds>.<apply>`, with
  `requester:` (the certificate's name, from api) in its spec. The
  owner's first answer, `<type>.state/<id>` with `phase=` (running, done,
  or failed with `reason=`), is the apply's verdict; no answer in time and
  it's withdrawn. It never joins the applied config, and the store
  removes it and its state once its lifetime is over (the intake's sweep,
  `Store::expire`). Its owner says what it does: `Client::claim_intent_described`
  publishes, after its class, `description:` and its fields
  (`config::schema::published`), as `network.Offer.v1` (link),
  `node.Reboot.v1` and `node.Shutdown.v1` do, so a client, or an agent,
  can tell what each does and how to ask for it. `r` or `x` that reaches an
  intent reads that description; neither reads what anyone asked for.
  Config documents need `apply`. Reboot and shutdown
  are intents, `node.Reboot.v1` and `node.Shutdown.v1`, which need
  `power` and are kept an hour: the node plugin takes them (`src/systems/node/src/power.rs`),
  one at a time, and signals init, SIGINT to reboot, as Ctrl-Alt-Del asks
  PID 1, and SIGTERM to power off; init runs the same shutdown for both,
  then restarts or powers off. `Client::reboot` and `Client::shutdown`
  apply them. Several of `cargo xtask run`'s scenarios end a boot with the
  host rebooting the machine over api, with QEMU's `-no-reboot`, and the run checks one
  who may apply config but not `power` is refused a reboot. The design is
  the Claude Doc "Actions and volatile records", whose actions are these intents and whose volatile records are secrets.
  The node plugin also owns one config kind, `node.Practice.v1`
  (`src/systems/node/src/practice.rs`), a singleton with one field,
  `drills`: its owner's word that the node is for practice, so a drill
  (`src/host/client/src/drill.rs`) may break one thing on it on purpose.
  The mark is there only while the document is, with `drills: true`.
  The node judges it by its schema alone and does nothing else with it;
  it keeps no drill state, and nothing it is sent names a drill.
  `cli drill start FILE` starts one only where the mark is and every
  condition holds, keeps the change it started at, and its hash, in a note
  beside the node's file (`nodes/<serial>.drill.yaml`), says the way back,
  plants one signed change and returns once the drill's condition stops
  holding; `cli drill stop` puts the config back with `config revert`'s
  own logic (`host::history::revert`), which the library holds for both.
- `src/state/api/` serves the same three gRPC services on
  `store::API_PORT` (50000) and passes each call it allows to `state`:
  reads, watches, conditions, fetches, applies (config and intents) and
  config reads, and upgrade. It refuses every direct write, opening a writer included, with
  `Error::Denied`, so `store::client::Client::connect_tcp` works off the
  node and so does any language's gRPC client. It serves only mutual TLS,
  as the Key ceremony lays out: as the node, with the server certificate
  for the name `node` (`pki::SERVER_NAME`, which clients check whatever
  address they dial) that the organization's node CA signed at install,
  kept with its key on the partition labeled `pki`
  (`src/machine/security/pki`: named PEM sections in one text, then zeros);
  and only to clients whose certificate the organization's access CA
  signed, which it reads from the trust anchors stamped into the image it
  booted (`pki::ANCHORS`), so nothing on the node's disk decides who gets
  in. A node has no CA of its own, and with no identity installed, or an
  unstamped image, api doesn't serve, but in install mode (no config in
  force, `why=` on `config.Saved.v1.state/default`): then it serves
  `node.v1.Node`'s `Install` alone (`src/state/api/src/install.rs`), over TLS
  as a temporary certificate it makes in memory and signs itself
  (`pki::install_certificate`, `store::tls::install_sessions`), the one key
  a node makes, to any client, and publishes the certificate's code
  (`pki::code`: the first 80 bits of its SHA-256, in four groups of four)
  as `api/api.Install.v1.state/default`, which the console shows. `cli
  node install --node ADDRESS <release> <disk>` (`install::install_over`)
  takes the node's certificate as it is (`store::tls::connect_install`),
  shows its code, and sends nothing until a person types yes, then pins
  it; the install is the release as an upgrade sends it, its first chunk
  also giving the identity, the signed first config and the disk's by-id
  name, which state stages in `/run/node/stage/install` as it stages an
  upgrade, `identity`, `config` and `disk` beside it (`erase` too, when
  the person confirmed it), and answers the call only once the install
  plugin has written the disk, or says why not. The install plugin
  (`src/boot/install`, user `install`, 1020) acts only while no config is
  applied: it checks each part through trust before reading anything
  else of it (`VerifyRelease`; `VerifyConfig`, now open to it, for each
  apply of the first config; `VerifyIdentity`, new, for its user alone:
  the node CA in the anchors issued the certificate and the key is its,
  `attest::verify_identity`), then writes the disk as `cli trust
  install` does (`layout::write_node`, which writes a device too), laid
  out for the board the staged image names (boards' files are the
  `layout` library's now, `layout::board`), and asks for a reboot. A disk
  that holds a node (`layout::holds_node`) whose `state` didn't open this
  boot it refuses unless the person confirmed erasing it
  (`layout::HOLDS_NODE`; cli asks them to type erase and sends again).
  It may write only the one disk it names in
  `install.Install.v1.state/default` (`phase=writing`, `disk=`), which the
  volume plugin, in install mode alone, hands it, a whole disk, owner
  `install`, 0600 (decided by the designer, 2026-12-13), as init hands the
  boot plugin only its own partitions. `run`'s `install-mode` scenario
  checks an unapproved install sends nothing, other calls are refused,
  and an approved one is written, and boots that disk to ready. A client let in may make only the
  calls its certificate permits: the access CA signs its permissions into
  it, an X.509 extension (OID 2.25.311201813172922912669569455971236974231,
  from a UUID; a SEQUENCE of UTF8Strings), `pki::PERMISSIONS`: `read` (the
  store, config, logs, attestation), `apply`, `power`, `upgrade`,
  `generate`, `recovery`, `probe` (asking the network something, such
  as what a DHCP server would offer) and `reset` (taking a link down and up
  again, `network.Reset.v1`, an intent with a lifetime of an hour, which the
  network plugin answers with the link's counters before, whether its
  carrier came back and how long it took; nothing in the node applies one
  by itself, `src/systems/network/src/reset.rs`). `apply` may carry a scope, a type
  name's first segments, matched whole, never a version: `apply:network`
  applies network's kinds, `apply:inference.Model` models alone, and bare
  `apply` any (`pki::valid`, `pki::may_apply`); the intake refuses a
  document no scope covers, so a team gets its system's config and no
  other's. api checks each call's (`permit`) and refuses
  with `PermissionDenied`, naming it; no extension, no calls. It also
  takes clients whose certificate the node CA signed, which the anchors
  name too (`pki::Anchors.node`): other nodes, which may ask it to attest,
  and do nothing else but what their signed `cluster.Member.v1` document's
  `permissions` list, while they affirm here and aren't quarantined
  (`src/state/api/src/members.rs`), whatever their certificate names; such a
  change's requester is `member <name>`. api takes each session itself
  (`store::tls::sessions`, tokio-rustls under tonic), so each call has
  its `store::tls::Peer` in its extensions: the client's certificate,
  whether the node CA signed it, and the session's exporter value
  (RFC 5705, label `tls::EXPORTER`), which both ends compute and no
  other session shares. `cli
  credentials --permit read,apply,...|all <name>` issues them (the
  certificate built by hand, `host::sign::client_certificate`, since
  rcgen's OIDs are u64 arcs). `run` checks a reader reads and is refused
  an apply and a reboot. The design is the Claude Doc "API grants".
  `Client::connect_tls(address, credentials, timeout)` connects as a
  `pki::Credentials` holder, and waits for a node that can't be reached
  yet (refused, reset or closed, as while it boots) until `timeout`, as
  gRPC's wait-for-ready does, so no client needs a retry loop of its own;
  refused credentials fail at once. The admin's credentials,
  `target/admin.pki` (`admin.pki` in the work directory,
  `tools/xtask/src/credentials.rs`), are one certificate
  the access CA signed, with the node CA to know nodes by, made once with
  the ceremony; they reach every node built from it, and cli reads
  them (or the file `--credentials` or `CLI_CREDENTIALS` names).
  `cargo xtask boot` forwards api to `127.0.0.1:50000`; `cargo xtask run`
  forwards it to a free port, checks a client without TLS is refused, and
  so is one the node CA signed instead of the access CA, and reads the
  test disk through it from the host.
- `cargo xtask run` changes the machine from outside through QEMU's
  monitor, on a Unix socket beside the initramfs: it cuts `eth0`'s carrier
  and grows the test disk, and the client checks the state follows.
- init starts only the programs its image holds. `cargo xtask boot` packs
  no test programs; its node, as `run`'s, has `lo` up and `eth0` up with
  DHCP from the first config install wrote. QEMU's DHCP server leases `10.0.2.15/24`, a route through
  `10.0.2.2` and DNS at `10.0.2.3`. In `run`, `tests/fixtures/nameserver`
  answers for `node.test` on `127.0.0.54`, and the client points the
  resolver at it and looks the name up through musl. The client checks the
  default route by asking the kernel for a route to `192.0.2.1`, outside
  the subnet, through a connected UDP socket, which sends nothing.
- `src/systems/time/` owns the `time` namespace, with one kind,
  `Sync` (`servers`, names or IPv4 addresses); without it, it asks the
  servers the DHCP leases gave (`timeserver=` lines), and without those,
  `time.cloudflare.com`, asking a server given by name only once the
  `network/resolvable` condition holds, and running again the moment it
  does (`Controller::conditions`). It polls on a thread of its own, so a slow server
  or name lookup never holds up config, over SNTP
  (`src/systems/network/ntp/`, tested on the host), steps an offset over
  128 ms and slews a smaller one with `syscall::clock` (`adjtimex`), marks
  the clock synchronized once close, so the kernel writes it back to the
  PL031 real-time clock, and publishes `time.Sync.v1.state/default`. Its
  live check, `time.Query.v1` (`server`, described as `time::QUERY`),
  asks one server once, now, and sets nothing. The
  kernel sets the clock from that RTC at boot. In `run`,
  `tests/fixtures/timeserver` answers on `127.0.0.123` 30 s ahead, and the
  client checks the clock steps forward and is marked synchronized.
- The holdout asks init to shut down once the client writes its `done`
  note, `fixture/fixture.Note.v1/done`, so the run's length follows the
  client's checks, not a fixed wait.
- `src/systems/network/dhcp/` builds DHCP messages and reads replies, with
  no sockets, so it's tested on the host. The network plugin runs a client
  thread per link whose `network.Link.v1` has `dhcp: true`, one exchange at
  a time since they share the client port, renews at half the lease, and
  publishes each lease as `network.Lease.v1.state/<link>`. Configured name
  servers win over leased ones. A lease ends when DHCP is turned off, when
  its server refuses to renew it, or when it runs out before renewal; the
  plugin then takes out its DHCP-tagged address and route, and its name
  servers leave `resolv.conf`.
- Model serving, so far its libraries, tested on the host:
  `src/inference/lib/gguf/` reads GGUF, the model file format of
  llama.cpp and ggml: `gguf::read` takes the header (magic, version 2 or
  3, typed metadata, the tensor table) and says where the tensor data
  starts, at `general.alignment` or 32; `Type::dequantize` turns F32,
  F16, Q8_0, Q4_K and Q6_K weights into `f32`, and other types are listed
  but not read yet; `gguf::write` writes a whole file. Lengths are bounded, so a damaged
  file fails instead of asking for all of memory.
  `src/inference/lib/tokenizer/` reads the vocabulary from a file's
  metadata, in either encoding `tokenizer.ggml.model` names: `llama`,
  sentencepiece's, merging the best-scoring pair first, with `▁` for
  spaces, one in front, and byte tokens for what no piece holds; or
  `gpt2`, byte-level, splitting text into words by the pattern
  `tokenizer.ggml.pre` names (GPT-2's; `smollm`'s: each digit alone,
  then GPT-2's; or `llama-bpe`, Llama 3's, which also starts every
  sequence with its `<|begin_of_text|>`), writing each byte as GPT-2's table does, and merging by
  the rank of `tokenizer.ggml.merges`. Control and added tokens written in
  the text, such as `<|im_start|>`, are those tokens; `add_bos` follows
  `tokenizer.ggml.add_bos_token`.
  `src/inference/lib/transformer/` runs a `llama` model on the CPU:
  RMSNorm, rotary embedding on adjacent pairs, grouped-query attention
  over a key and value cache kept for at most the context asked for, and
  a SwiGLU feed-forward; `forward(token, position)` gives the next token's
  logits. It owns the model's file and multiplies its matrices as state
  (F32, F16, Q8_0, Q4_K, Q6_K), so a quantized model takes its file's
  size in memory; for the quantized types the vector is quantized to Q8
  blocks of 32 first, and each block is a sum of byte products, scaled
  once (less the block's minimum times the inputs' sum, for Q4_K), as
  llama.cpp does. Rotary frequencies are worked out once, divided by
  `rope_freqs.weight` where a model gives it, as Llama 3's do. Products split their rows
  across a pool of threads, one per core, that lives as long as the model
  (`product.rs`). `prefill` runs a prompt, or a chat turn, in batches of up
  to 64 tokens, multiplying each matrix by the whole batch so its rows
  are read and unpacked once for it; it gives exactly what a token at a
  time does. Keys and values are kept as f16 (`gguf::to_half`, rounding to
  nearest even), as llama.cpp keeps them. The Model document can request an exact
  per-conversation token count with `spec.context`. When omitted, the
  [cache calculator](src/inference/lib/transformer/src/context.rs) sizes
  the window from the model, attention backend and available memory.
  A real model
  tested with it: SmolLM2-135M-Instruct, Q8_0, about 85 tokens/s on an
  M-series Mac, 45 in QEMU's 4 CPUs. `cargo xtask models` (`tools/xtask/src/models.rs`) fetches llama2.c's
  15M-parameter TinyStories model and its tokenizer into `target/models`,
  checks each against a pinned SHA-256, and writes them as GGUF the way
  llama.cpp lays out a Llama model; the transformer's ignored test tells
  its story and checks it word for word against llama2.c's own `run`.
  Model files live on the partition labeled `models`
  (`src/inference/lib/models`): no filesystem, two index slots of 64 KiB
  at its start (magic `NODEMODL`, generation, count, CRC-32, then each
  model's SHA-256, offset and length), the newest whole one winning, and
  each file from 1 MiB on, on a MiB boundary; a new model's bytes are
  written and flushed before the index naming it goes to the older slot.
  The `inference` plugin (`src/inference/service`) owns `inference`,
  with one kind, `Model` (`name`, and the `sha256` of its GGUF file, which
  names it on the partition). On a thread of its own, so a large model
  never holds up config, it reads each model from the partition (found by
  its `storage.Partition.v1.state`), checks its SHA-256 through
  trust, reads its header and builds the transformer, and
  (dm-verity, the extensions' mechanism) on that first full check makes
  the file's dm-verity tree from the very bytes trust hashed (SHA-256,
  4 KiB blocks, no salt, `verity::tree_of` from each block's hash), keeps
  it on the partition as a file of its own, named by its SHA-256, and the
  root in the file's persisted record (`inference.File.v1.state`,
  `verity=` and `tree=`; the tree's own record says `tree-of=`, and goes
  with its file, never before it); from then on a load asks the volume
  plugin to map the file (`storage.Map.v1`: `partition`, `offset`,
  `length`, `tree`, `root`; the same linear-then-verity table as an
  extension, `volumes::extension::Region`, read-only, given as the
  partition is, `/dev/dm-<n>` in its answer, kept until the node
  restarts), and the GPU helper (`offload::Request::LoadMapped`, the
  device by its number alone) or the CPU reads it through dm-verity, every
  block checked as read, with no hash pass; a file that can't be mapped,
  or doesn't load so, is forgotten and checked whole again, and
  publishes `inference.Model.v1.state/<name>` (`phase` loading, loaded or
  failed with `reason=`, `sha256`, `bytes`, `architecture`, `parameters`,
  `types`, `context`) and the condition `inference/loaded`, naming the
  models not loaded. It serves `inference.v1.Inference`
  (`src/state/store/proto/inference.proto`) on
  `store::INFERENCE_SOCKET`, `/run/node/run/inference/inference.sock`: `Generate`
  takes a model's name, a prompt, a token limit, a temperature and a seed,
  and streams each token (its ID and bytes) as the model makes it,
  stopping at end of text, the limit, the context's end, or when the
  caller goes; one call runs at a time per model, since a model holds one
  sequence's keys and values. The transformer's `Sampler` picks the
  likeliest token at temperature 0, else at random from a seed among the
  likeliest tokens whose probabilities reach top-p (the plugin's 0.9). api
  passes the service through to that socket as each call came, its own
  service so grants can name it, and `Client::generate` calls it, over
  api or on the node. The `inference.Model.v1` document can give a `url`: a file the
  partition hasn't got is fetched from it (`src/systems/network/fetch`: one HTTP/1.0
  GET, following redirects, over TLS with rustls on aws-lc-rs and
  Mozilla's roots from `webpki-roots`, or plain HTTP), kept only if its
  SHA-256 matches, then loaded; the state shows `phase=fetching` with
  `bytes` and `size`. To make room, files no document names go first.
  When a document goes, so does its file (the files named since the
  plugin started, so a file an install put there stays until room is
  needed). Models are config: there is no upload or delete call.
  `Chat` is a two-way stream: turns in (the first naming the model,
  temperature, seed and the most tokens an answer takes, 512 unless
  said), tokens out, each answer ending with a Reply that marks the end
  of the model's turn. With `chat`, `Generate` and every `Chat` turn are
  written in the model's chat format: ChatML, when the file's
  `tokenizer.chat_template` uses `<|im_start|>`, opening with the
  document's `system` turn if it gives one, else the system turn the
  template writes as a literal (`inference::default_system`), which
  models such as SmolLM2 answer poorly without; or Llama 3's, headers
  around each role and `<|eot_id|>` ending each turn, when the template
  uses `<|start_header_id|>`. Documents naming the same
  file share one loaded copy of its weights, so one file can serve several
  roles, each its own name and `system`; generation stops at
  any control token, which ends the model's turn. A conversation keeps its
  keys and values, so a turn runs only its own tokens, and holds the model
  until the call ends. api gates `Generate` and `Chat` with `generate`;
  `Client::chat` gives a `Chat`, whose `say` streams an answer. `cli
  apply <file>` applies documents; `cli model chat <model>`
  reads a turn a line until Ctrl-D or `/exit`; `make model` applies the
  pinned document `cargo xtask models --document <name>` prints, and `make
  chat` chats with it. Generate stays for programs, such as `run`'s check. `cargo xtask run`'s test disk carries the test model
  on its `models` partition (`models::partition`; `cli node install` writes
  none), and the host applies `inference.Model.v1/stories` naming its
  SHA-256 over api, waits for it to load, then asks it for 24 tokens
  after "Once upon a time" and checks the node streams exactly what the
  same model gives on the host (`models::continuation`); later boots
  load it again from the saved config.
- Guaranteed form (`src/inference/lib/grammar`): a `Matcher` reads JSON a
  byte at a time against a config kind's `Shape`, refusing any byte that
  couldn't lead to a valid spec: a field the schema doesn't name or names
  twice, a required one left out, the wrong type, a number out of range,
  text its format's check refuses (`formats.rs` knows how each format
  config uses can begin, so text never wanders past saving; a format not
  there is checked at its end). `Matcher::mask` takes every token that
  can't come next out of the logits, control tokens and the end of text
  included until the spec is whole, so even a small model writes only
  valid documents; `grammar::parse` reads the JSON back as a config
  value. On the Mac, Llama 3.2 3B asked for five network documents wrote
  five valid specs with it and none without (prose, code fences, a shell
  command); masking took under a tenth of the time.
  A `Schema` is a config `Shape`'s, or the one a kind publishes
  (`Schema::from_published`, its formats known by name), or a choice,
  ordered fields, or a tool call (`Schema::call`: the name, then that
  tool's parameters); `Matcher::reasoning_first` lets a line of the
  model's own words, which can't hold a `{`, come before the value.
- The GPU (the Jetson's): the CUDA extension (`src/inference/cuda`) brings
  NVIDIA's libcuda, the Tegra libraries it needs, glibc and GCC's
  libgcc_s, our kernels (`kernels.ptx`: add, SwiGLU, rotary embedding,
  RMSNorm, the Q8_0, Q4_K and Q6_K matrix-vector products, and
  attention), compiled for sm_87 by the `ptxas` of CUDA 13.1, the
  release the driver was built with, so the node needs no PTX compiler,
  and the GPU helper (`src/inference/cuda/gpu`), a glibc program of
  ours, which `cargo xtask extension cuda` builds in the official Rust
  image against the extension's libraries. The helper runs as its own
  user through the extension's loader (`<root>/lib/ld-linux-aarch64.so.1
  --library-path <root>/lib:<root>/lib/nvidia <root>/bin/gpu <root>`),
  serves `offload::SOCKET`, `/run/node/run/gpu/gpu.sock`, to the inference
  user alone (`syscall::socket::peer`), and speaks only the offload
  protocol (`src/inference/lib/offload`): a connection holds one model,
  which `Load` reads from the `models` partition at the offset and
  length the plugin gives, and each `Forward` runs a token at a position
  and answers the logits, step for step as the CPU transformer does
  (`transformer::Weights` finds the matrices for both). The inference
  plugin sends a model there when the socket is up, keeping only its
  tokenizer, and runs it on the CPU otherwise, or when the helper can't
  take it (F32 or F16 matrices); its state says `placement=gpu` or `cpu`.
  A document's `placement` (`cpu` or `gpu`) holds a model there: placed
  on the GPU, it fails, saying why, rather than run on the CPU. Names that
  share a file share its weights only where they're placed alike.
  The helper checks every kernel against the CPU's arithmetic on made-up
  inputs as it starts (`check.rs`), and serves only if they hold, so a GPU
  giving wrong numbers never answers and the plugin stays on the CPU;
  `gpu <root> check <sha256> [<tokens>]` also runs a model on the
  partition on both and compares their logits token by token. It copies
  a model to the GPU 64 MiB at a time, so loading holds about the file's
  size. Neither has run on a GPU yet: the board is where they're proven. The
  volume plugin mounts the extension at `/extensions/cuda`, and init starts
  the helper from its declaration, `src/inference/cuda/gpu/declaration.yaml`,
  through the extension's own loader.
- Persisted records: a type's writer can claim it to persist
  (`Client::claim_persisted_described`, the claim's `persist`, published `persist:
  yes` after its class): its records stay when their writer goes, and
  come back after a reboot, through the history. Each history change
  names the persisted records as they stood, a tree as config's
  (`records`, carried from the change before unless it changed them), so
  the newest change names them all and each segment's start holds them
  whole, outliving the segments dropped before it. config watches them and
  records a change of its own when they changed, the node's, at most once a
  minute (`RECORDS_EVERY`), so a power cut loses at most that much (each
  change extends only the history's orderly index, in the TPM's RAM); at
  boot it puts them back (`Store.Restore`,
  config's alone, `server::Node.restorer`; api refuses it), each not
  written since. When they'd take more than half a segment, the node forgets
  the least needed first (`forget`): logs, then investigations, then untested
  hypotheses, then decided ones, each oldest first, and
  what it keeps stays whole, since the history is never rewritten; taught
  and learned memories stay. So far inference's memories persist, which it
  adopts when it starts. Config keeps its A/B slots as before.
- `src/state/service/` serves the store on `store::SOCKET`,
  `/run/node/run/state/store.sock`. init mounts a tmpfs on `/run` for it.
- `src/state/controller/` is the controller runtime. A controller declares
  the records it reads and writes and has one `reconcile` step; the
  runtime watches each input and runs `reconcile` on any change. Changes
  that arrive during a run cause one more run, not one each, and a failed
  run is retried after a doubling wait. What a controller writes is the
  types it describes (`described()`, each with its schema), so an
  undescribed output can't exist, and beside them what `claims()` names,
  which aren't records of a type: its namespace alone, to set conditions,
  and its config kinds' `.schema` types (`Owner::schemas`). The runtime
  claims them on one connection it holds across runs, so a controller
  writes only those. When the store refuses something as rule 1 (a claim
  without a schema that describes it, or a record naming a field it
  doesn't), it sets its own condition, `<namespace>/described`, unmet with
  its refusal as the reason, which nothing clears: node/ready rolls it up,
  so a part that doesn't describe what it writes fails a boot loudly.
  A controller can name conditions it reads (`conditions()`, each a
  namespace and a name, such as time's `network/resolvable`): the runtime
  follows them on a watch of the whole store, the only one that sees
  conditions, and runs it again each time one is set, changes or is
  cleared.
  A controller that reports on the outside world gets a `Trigger` in
  `start` and pulls it on each outside change: the network plugin on the
  kernel's link and address notifications, storage/devices on block
  device uevents.
- The base-image plugins, in their source folders, ship inside the OS
  image, at `/bin/plugins/<name>`; `state` and `api` are in `/bin`.
  Each is a controller: `src/systems/storage/devices/` publishes each disk in
  `/sys/block` as `storage/storage.Disk.v1.state/<device>`, named the ways
  Linux users know it: `path=/dev/vda`, and udev's `by-id` and `by-path`
  names (the test disk has serial `test-disk`, so `virtio-test-disk`), each
  also a link under `/dev/disk/by-id` or `/dev/disk/by-path`, as udev makes.
  It reads each disk's GPT and the filesystem superblock at the start of
  each device (`storage/src/probe.rs`: ext2/3/4, XFS, FAT, swap; reading
  only), publishes `storage.Partition.v1.state/<name>` with blkid's names
  (`partuuid`, `partlabel`, `parttype`, `filesystem`, `uuid`, `label`), and
  keeps `/dev/disk/by-partuuid`, `by-partlabel`, `by-uuid` and `by-label`.
  A node's disk is a GPT (the `layout` library, which `cli node install` and
  xtask write): `boot`, FAT labeled `BOOT`; `pki`, 1 MiB, the
  node's identity; `state`, 256 MiB, config's slots, the first
  holding the first config, then the history, which also keeps the
  persisted records; `extensions-a` and `extensions-b`, an
  extension's EROFS image with its dm-verity tree from the next
  4 KiB after it (`layout::write_extension`); on a board whose OP-TEE keeps
  its files through Linux, `tee`, 4 MiB, raw and not under LUKS; and
  `models`, the rest, last
  on the disk so it can grow, the inference plugin's weights in the clear.
  In the GPT they're `boot`, `state`, `pki`, `models`, `extensions-a`,
  `extensions-b`, `tee`, so `state` stays `vda2`, `pki` `vda3` and `models`
  `vda4`. The sizes that differ between boards are a `layout::Layout`, from
  the board's file. Boards are data: `src/machine/boards/<name>` (`host::board`),
  one YAML document, says what a board adds to the kernel command line, its device tree, its
  out-of-tree modules and extensions, its `boot` and extensions sizes, and
  where OP-TEE keeps its files (`tee: ree` or `rpmb`), and any kernel
  options it sets over `src/machine/kernel/config`'s (its `kconfig` list, each `CONFIG_<NAME>=<y, n, m
  or a value>`, one a line; the kernel build applies them after the
  config's, and xtask checks both took: the Jetson's IMA runs without its
  fTPM this way). xtask builds a
  board's image from its file and puts the file in the initramfs as
  `/etc/board`, signed and measured with the rest; `cli node install`
  reads it out of the stamped release's image (`release::file`), lays the
  disk out by it, and writes each extension the image pins into
  `extensions-a`, once its whole dm-verity tree comes to the root hash
  both the pin and the release manifest give. QEMU's board,
  `src/machine/boards/qemu`, has 256 MiB for `boot` and 64 MiB for each extensions
  half; the Jetson's 512 MiB for each and a `tee` partition (pending the
  fTPM plan), on a 2 GiB image whose `models` partition the volume plugin
  grows to the NVMe's end on the first boot. The test disk is
  768 MiB, and `run` grows it to 1 GiB, and `models` with it; and
  `src/systems/network/` publishes each link as
  `network/network.Link.v1.state/<name>`, with the kernel's counters by
  its own names, measurements read again every 10 s (`rx_packets`,
  `tx_packets`, `rx_missed_errors`, `rx_fifo_errors`, `rx_over_errors`,
  `rx_dropped`, and `interrupts`, its lines' in `/proc/interrupts` on
  every CPU, where a line is named for it), and makes the kernel match its
  `network.Link.v1`, `network.Address.v1` and `network.Route.v1`
  records over rtnetlink; an address or route whose link isn't there
  yet waits for it. It tags what it adds with who added it (the address's protocol,
  the route's `RTPROT_STATIC` or `RTPROT_DHCP`), so when config drops one
  it takes back only config's. It publishes every IPv4 address as
  `network.Address.v1.state/<link>:<address>/<prefix>`, such as
  `eth0:10.0.2.15/24`, and every route in the main table as
  `network.Route.v1.state/<destination>:<next hop>`, such as
  `default:10.0.2.2` or `10.0.2.0/24:eth0`. DNS: it writes the name
  servers and search domains of `network.Resolver.v1/default`, or the
  leases' where the Resolver leaves them out, for the node's own resolver
  (`src/systems/network/src/forward.rs`): `/run/node/etc/resolv.conf`, which
  the initramfs links `/etc/resolv.conf` to, names `127.0.0.53`, where the
  plugin answers every lookup over UDP and TCP by passing it on unchanged
  to those servers (no cache), and publishes what they said of each name
  as `network.Lookup.v1.state/<name>` (`said` answered, no such name,
  failed or no answer, `server`, `why`, `since`, `asked`; unmarked, the 64
  asked most recently in the last hour); it publishes the servers as
  `network.Resolver.v1.state/default`. Observed specs are `key=value`
  lines, as in the kernel's uevents. Live checks, intents with a lifetime
  that change nothing and need `x:` on each, each described in the
  plugin's library (`network::live`, which a harness reads their schemas
  from) and answered in `src/systems/network/src/check.rs`:
  `network.Resolve.v1` (`host`) asks the name servers now,
  `network.Connect.v1` (`host`, `port`) tries a TCP connection,
  `network.Path.v1` (`address`) says which route the main table would
  choose for an address (the longest prefix that holds it), its router,
  link and source address, the cause its route record names
  (`route-source=`), and the kernel's last word on the neighbor it hands
  it to (`neighbor-state=`), sending nothing; `network.Solicit.v1`
  (`address`) asks that neighbor, the router or the address itself on a
  link, whether it answers now, through the kernel's own ARP (a known
  neighbor set to `probe`, an unknown or failed one marked used with
  `NTF_USE`), and says what the kernel held before (`was=`) and after
  (`state=`, `lladdr=`); `network.Fetch.v1` (`url`) makes the GETs a
  model's fetch would (`fetch::probe`, the same code), reading no body,
  and says each one's address, TLS and status, or the step that failed.
  The machinery, claiming each kind with its spec's schema and its
  answer's fields, `phase=running` at once, then `done` or `failed`, is
  `src/systems/checks`, so any plugin publishes checks one way.
- Logs: init starts every program with its stdout and stderr on pipes,
  reads each line, puts it on the console as before, and keeps it as a
  record in the program's journal (`src/state/journal`; not `log`,
  which a crate tokio pulls in is called): `/run/node/log/<program>`, one
  line per record (microseconds since boot from `syscall::clock::since_boot`,
  `o` or `e`, the text), set aside as `<program>.1` past 256 KiB, so in
  memory and bounded. init's own lines go to `init`'s journal too
  (`say!`), and the kernel's messages to `dmesg`'s: init reads
  `/dev/kmsg` from boot on and keeps each record at its own time since
  boot, priority error or worse on the error stream
  (`keep_kernel_messages`), so `Logs` merges them with the programs'. `node.v1.Node`'s `Logs` gives one program's records or every
  program's merged by time, the last N, and with `follow` each new one
  (state polls the files every 200 ms); api passes it, and
  `Client::logs` and `Client::follow_logs` call it. `run` reads init's
  journal and the last 20 records over api from the host. 
- The console is one, `src/machine/terminal/view` (`view::Console`),
  on the node and in cli: tabs, each fed from a watch of the whole
  store and a follow of the logs. The console names no type: each system
  says how its state is shown, in marks on the state schema it publishes
  (`config::schema::observed_about`, read by `view::marked`): `line:
  <label>` on a type gives each of its records a line on the Node tab
  under that label, `tab: <name>` a row of a table on a tab of that name
  (in `Tab::Marked`'s place in a console's list of tabs), and on a field
  `shown: yes` shows it, `good:`/`bad:` (values, commas between, `*` any)
  mark it ✓ or ✗, `unit:` says how it reads and `progress:` draws a bar.
  `label:` gives the words to show for a record or a field in place of its
  name. A config kind marks its documents the same way (`Kind::shown`).
  These words say nothing of what a record holds, so a type whose records
  persist may change them and keep the records (`Word::display`).
  Node (name, readiness, those lines, what each system needs of the
  machine, every condition and program), the marked tabs (today
  Hardware, the links, and Models, the models and the partition's files,
  which cli's console takes the cached ones off with P,
  `inference.Purge.v1`), Records (the store as tables, a
  level at a time, `view::Browser`), Logs (every program's records;
  ←→ pick a program) and Kernel (the program `dmesg`'s, which init
  journals). Numbers, Tab or F-keys switch; ↑↓, PgUp, PgDn scroll
  and End follows again. Each brings its terminal, its line on top
  and its keys: `cli console` has every tab, over the API, and adds
  what needs the person's credentials (editing and applying, the guided
  fix, power, the trust badge and boot chain); the node's console
  (`src/node/console`) has them all, Records read-only (it holds only
  `read`, `Client::set_permissions`, and the store masks sensitive
  values), and adds break-glass recovery. Lines are styled
  runs (`screen::Line`, `screen::Style`), drawn by `screen::frame`, and
  keys read by `screen::keys`, for both. The node's console: init starts it
  on the console, with the console as its stdin and stdout, and it draws
  one screen in place, in the alternate screen. It puts the
  terminal in raw mode (`syscall::terminal`), asks its size every 5 s
  with a cursor-position report, since a serial line can't say; init has
  set the kernel's console level to emergencies only before starting it,
  so it holds no capability. With it running, init
  keeps program output, and its own lines, off the console, in the
  journal only. `ouro.node.console=plain` on the kernel command line, which
  `run`'s images have (`Image::cmdline`), keeps today's line-by-line
  console and doesn't start it. `xtask boot` runs QEMU with its serial on
  a mux chardev with `signal=off`, so Ctrl-C goes to the machine and
  Ctrl-A X stops QEMU, and puts the host terminal back after.
- init writes how each program is doing to `/run/node/run/init/<name>`
  (`program`, `state` running or restarting, `pid`, `restarts`, last
  `exit`), plain YAML files so PID 1 never needs the store. The `node`
  plugin (`src/systems/node`) hears them change through inotify
  (`syscall::inotify`) and publishes `node.Program.v1.state/<name>`, in
  the `init` namespace since init keeps them running, and the condition
  `node/running`. The orphans fixture reads its own
  status file and stays up after three restarts, so the test node can be
  ready.
- Config values can read observed state: `${<type>/<id>#<field>}`, such as
  `hostname: node-${storage.Disk.v1.state/vda#size}` (`config::expression`,
  tested on the host). Only `.state` types can be read; `spec.name` can't
  hold one. At apply, the owner expands the document with what the store
  holds and judges the result. A reference that can't be read is refused;
  one to something not there yet, or giving a value the owner would
  refuse, holds its document: accepted, saved, and
  not acted on until it expands, so a saved config that reads a lease this
  same config asks for loads at boot. Rules count only the documents that
  can act. The config program (`src/state/config/src/bin/config/expand.rs`) watches the
  whole store and keeps each such document expanded as
  `<namespace>.Expanded.v1/<document id>`, so values follow what they read;
  `config::owner::Owner::documents` hands plugins the expanded form, and
  config reads back with the expressions as written. A document that stops
  expanding keeps its last expanded form, and `config/expanded` turns
  false, naming it; a held document is named there too. Live values are
  judged again, as at an apply, each time a plugin reads its documents,
  each document on its own: one that passes is kept as its last accepted
  form, `<namespace>/<namespace>.Accepted.v1/<document id>`; one that doesn't
  stands as it was last accepted, or waits if it never was, and the
  namespace's `accepted` condition turns false, saying why. If the rules
  break, every such document stands as last accepted. The client's hostname follows the test disk as
  it grows.
- `src/state/harness/` tests config on the host: documents drawn
  from an owner's schemas, judged by the owner itself, against a
  namespace's model of the node (`src/systems/network/src/tests.rs`
  models the kernel and checks the node stays reachable), in sequences,
  under live values that change, and replayed at boot; it fuzzes the YAML
  and expression parsers too. A failure shrinks to the fewest documents
  and prints `HARNESS_SEED`, which repeats it; `HARNESS_CASES` sets the
  cases per property. Each plugin's config side is its library, so it
  builds on the host. `harness::node` runs the real intake and an owner in
  the test process, for applies along a client's whole path. cli's
  edit warning (`console::Console::affected`) names what comes from the edited
  config by `source=` and what reads it through expressions, checked
  against a model of random causes and reads; `cargo xtask run` follows
  every observed record's `source=` on the live node, and sends 200
  fuzzed applies over api (to a namespace no plugin owns), each of which
  must be refused with a reason. `harness::node::start_plugins` makes owners
  stall or crash mid-apply; eight clients applying at once must leave one
  whole committed config.
- The `kernel` plugin (`src/systems/kernel`) publishes what the
  kernel holds, so far every process but kernel threads, as
  `kernel.Process.v1.state/<pid>`
  (`command`, `arguments`, `parent`, `user`, `started`): lifecycle only, so
  nothing changes while a process runs; CPU and memory are for on-demand
  reads, later. It reads `/proc` again on the kernel's process events
  (the proc connector, `Netlink::connector`), at most once a second. A
  program links to its process by `pid`. On the same reads it publishes
  each loaded kernel module as `kernel.Module.v1.state/<name>` (`state`,
  `size`, `references`, a `users=` line for each module using it, and
  `taint` if it taints the kernel), from `/proc/modules`; QEMU's images
  load none, the Jetson's its GPU driver. At start it keeps why the boot before
  died, when the kernel did: pstore (efi-pstore, UEFI variables) holds the
  end of the kernel's log at an oops or a panic (`PANIC_ON_OOPS`, with
  `panic=-1`), init mounts it at `/sys/fs/pstore` and gives it to the
  kernel plugin alone (`sandbox=` lets it erase there), and each dump is
  `kernel.Crash.v1.state/<when>` (`when`, `reason`, `release`, `build`,
  `sha256` of the raw dump, a `text=` line each, `src/systems/kernel/pstore`),
  persisted; once the history holds the record (its blob is a
  `history.Object.v1`), the dump is erased.
- Conditions are a namespace's own status, not records in it: named
  yes-or-no facts (`store::Condition`: `status`, `reason`, and `since`,
  which the store keeps) that a writer holding a claim in the namespace
  sets with `Client::set_condition`; a claim of `Collection::new(ns, "")`
  claims the namespace alone. `Client::conditions` reads them, and only a
  watch of the whole store sees them change (`Event::Condition`, and
  `Event::Cleared` when their writer goes, since no one stands behind them
  then). They are the network's `online` and `resolvable` (which holds
  while one of the resolver's name servers answers a query for
  `resolvable.invalid`, asked every 30 s and at once when they change,
  `network::dns`, and no name a program looked up in the last hour went
  unanswered, each such name asked again on the same 30 s;
  `network::resolve`; its reason names the servers that don't answer, or
  the names nothing answered), time's
  `synchronized`, init's `running` and config's `expanded`. Others depend
  on a condition, not the details behind it: the time plugin looks names
  up only once `network/resolvable` holds, and a controller that names a
  condition (`Controller::conditions`) runs again each time it changes. `src/systems/node` watches
  the whole store and rolls every condition up into `node/ready`, naming
  the unmet ones in its reason. The client checks the node is ready,
  and not ready, naming `network/online`, while eth0 has no carrier.
- Every observed record says what caused it, in a last line
  `source=<namespace>/<type>/<id>`, the store key of its nearest cause, or
  `source=kernel` when nothing configured it. A DHCP address points to
  `network/network.Lease.v1.state/eth0`, the lease to
  `network/network.Link.v1/eth0`; a link's state to its Link, a static
  address or route to its Address or Route, the hostname and resolver to
  their documents or else the lease, time's state to its Sync document,
  the lease that gave servers, or `kernel` for the default; a process to
  `init/node.Program.v1.state/<name>` when init runs it. Clients follow
  the chain to the config that controls a thing.
- History: every apply that took and every intent is a change, kept on
  git's model by `protocol::history` (plain Rust, the protocol's SHA-256):
  each document's spec stored once by its hash (a blob), the config after
  each change as a tree of them, and each change (number, parent's hash,
  tree, time, requester, intent if it was one, verdicts) named by its
  hash, so editing or dropping one breaks every hash after it; an apply
  that changes nothing isn't a change. The intake records each apply that
  took as `config.Applied.v1/<apply>` (requester, time, intent, verdicts,
  then the whole config after), keeping the latest 32; the config program
  turns each into a change, keeps it on the `state` partition past the
  config's two one-MiB slots, in four segments written in turn, each
  started by the change it carries on from, whole, so the oldest can be
  dropped and the rest still reads (`protocol::history::segment`), loads it at boot,
  and publishes `history.Change.v1/<number>` (`hash=`, `parent=`,
  `tree=`, `time=`, `requester=`, `intent=`, `verdict=`, and `added=`,
  `removed=`, `changed=` a document), `history.Tree.v1/<hash>`
  (`<address>=<blob>` lines) and `history.Blob.v1/<hash>` (the spec), all
  readable with `read`. The node plugin waits two seconds before asking
  init to reboot, so the history keeps the reboot's own change. `run`
  checks the first boot's changes come back after a reboot, chained, with
  eth0's change among them, and that the host's reboot is recorded as an
  intent. Each change's hash extends the TPM's NV index for the history
  (`platform::history::INDEX`, an extend-only register a reboot doesn't reset, so
  the chain runs forward from the node's first change) through trust,
  which alone lets config extend it (`ExtendHistory`); trust does it
  through what the protocol's history needs of whatever it runs on,
  `protocol::history::Platform` (extend the history, extend the
  checkpoint, reset the history), which it implements on the TPM. The index is
  orderly (`TPMA_NV_ORDERLY`, `Tpm::extend_orderly_index`): kept in the
  TPM's RAM, so a change costs the TPM's flash nothing. A reboot doesn't
  keep its value (the kernel ends with TPM2_Shutdown(CLEAR), and a TPM Reset
  drops an orderly index's value; Shutdown(STATE) would let a reflashed
  firmware resume the last boot's PCRs), so config rebuilds it every boot
  from zeros with every change kept but those set aside (`ResetHistory`,
  `Tpm::reset_index`), and a verifier replays the changes shown from the
  oldest's `anchor=`; only the checkpoint index carries proof across
  reboots. Once an hour, and at boot, the
  newest change also extends the ordinary checkpoint index
  (`platform::history::CHECKPOINT`, `ExtendCheckpoint`), recorded first as a
  `checkpointed <hash> <index after>` frame on the partition
  (`checkpointed=` on the change); one extend vouches for every change
  before it, since each change's hash names its parent's. At boot config
  reads the checkpoint (`History`, `Client::history_indexes`): the newest
  change it vouches for is the proven point (with no checkpoint ever made,
  as on a new node, every change kept), or further, the newest the orderly
  index vouches for, which in the TPM's RAM holds only what this boot
  extended since the history last started, so the config program starting
  again on the same boot sets nothing aside (`prove`, `orderly_proven`);
  and after an unclean shutdown every change after it is set aside; as the
  node goes down, config records
  the persisted records one last time, stops recording, and checkpoints the
  head, so a clean shutdown is always proven. A change set aside is so
  because nothing verifies it (an `aside <hash>` frame,
  `set-aside=yes` on the change): kept and published, left out of the
  index, never acted on (its persisted records aren't put back, a mark of
  it isn't a baseline), until the history forgets it; so a power cut and a
  rewritten disk can hide at most the hour since the last checkpoint.
  `history.Anchor.v1.state/default` says how it went (`shutdown=orderly`
  or `unclean`, `proven=`, `checkpoint=`, `checkpoint-index=`, `lost=`,
  `set-aside=`). How the boot before ended rests on the checkpoint index
  alone, never on what is proven: as the node goes down, the last thing
  the history records is a `down` frame (the boot, the newest change, the
  index before and after), which extends the checkpoint index in place of
  the last checkpoint; each boot then writes a `boot` frame with how the
  boot before ended, before it publishes the anchor, which spends that
  `down`. So `shutdown=orderly` only where the index holds the boot
  before's `down` on the newest change kept; anything else, a power cut, a
  change after `down`, a frame the TPM never took or a forged one, is
  `unclean`; a first boot, its index never extended, is `orderly` as
  before; and the config program started again on the same boot reads the
  start its boot wrote, back through the checkpoints since (`ended`,
  `Frame`). One more TPM write a boot. Each frame is published on the
  change it names, after its `checkpointed=`, as the partition keeps it
  (a `frame=` line each, the values before and after it), those written
  before the node had any change on its first, so a client replays the
  checkpoint index as the node extended it (cli's
  `trust::prove_checkpoint`; what a frame says is `history::frame`'s
  alone, which the node extends with too). The config in force is unaffected: it comes back from the
  signed applies the slots keep. Persisted records are recorded as soon as
  they change, at most once a minute, and at once as the node goes down.
  The store shows only the newest 64 changes' records (`SHOWN`), the
  oldest of them saying `anchor=`; the partition keeps the rest, the chain
  and the TPM's proof whole. trust counts its writes to the TPM, which says nothing of
  its own wear, as `trust/trust.Tpm.v1.state/default`, persisted
  (`src/node/trust/src/wear.rs`): `manufacturer`, `vendor` and `firmware` as
  the TPM says them (`Tpm::identity`, `TPM2_GetCapability`), `nv-writes`
  this boot (the checkpoint's) and `nv-writes-total` over the node's life.
  It doesn't count the history's orderly extends: they don't wear the
  flash, and as a persisted record each count would be a change the
  history records, which extends again, once a minute for good.
  init's panic hook logs the panic and powers off through the kernel, whose
  TPM2_Shutdown saves the orderly index too. Each segment keeps an anchor, what the index held before the
  change it starts with, and the oldest change kept publishes it as
  `anchor=`. Attestation carries the TPM's certificate of the index
  (`TPM2_NV_Certify`, same key and nonce as the quote,
  `Evidence::history`); `attest::verify` checks it and gives the
  certified value (`Verified::history`), and `attest::replay(anchor,
  hashes)` of the published changes not set aside must equal it. The raw objects are
  published too, `history.Object.v1/<hash>`, each the exact text its
  SHA-256 is of, so anyone can recompute every hash and follow the links.
  `run` checks the certified index equals the replay of every change the
  node publishes, and that the newest change's raw object and its
  parent's hash to their names. Known-good
  marks: once `node/ready` has held 60 s, the history records a change
  that changes no config, by `history`, its `observed=` blob every
  record of every type whose class is state, each after a line
  `--- <namespace>/<type>/<id>`, for the agent to compare a broken node
  with; a writer leaves a type out by claiming it unmarked
  (`Store::claim_unmarked_described`, `Client::claim_unmarked_described`, a controller's
  `unmarked()`), published `mark: no` after its class: kernel's processes, api's grants (each lives only as long as its call),
  and the history's own records and the intake's. The run's boots don't stay
  ready a minute, so marks are tested on the host.
- Signed config: the ceremony makes a config CA (`Ceremony::config_ca`,
  P-256, certified by the organization's root), and stamping puts it in
  the anchors (`pki::Anchors.config`). A node whose anchors name one takes
  config only signed: each apply carries an ECDSA P-256 signature over its
  parent and documents exactly as sent (`store::signed`) and the signer's certificate, which the config
  CA issued (`Ceremony::signer`; `Client::sign_as`, `apply_signed`). The
  intake asks trust (`VerifyConfig`, for state and config alone, through
  `attest::verify_config`) and refuses an unsigned or badly signed apply,
  "this node takes only signed config"; intents, such as a reboot, are
  not signed. The one exception is break-glass recovery at the console,
  once recovery was opened this boot, recorded as signed by "break-glass
  recovery at the console". `config.Applied.v1` records `signer=` and
  `signature=`, then the certificate, the documents as applied and the
  config after, each after a `=== ` line (`intake::SECTION`); each change
  in the history names its signer. config keeps each apply in its slots,
  signature and all, dropping those a later one replaces
  (`saved::supersede`), and at boot puts them back in one step
  (`Client::restore_config`, `config.v1.Config/Restore`, the store's
  restorer's alone, or root's; api refuses it): the intake checks each
  signature, with its parent, on its own, passes over an unsigned one a
  signing node refuses, saying so, merges them in order and has owners
  judge the config they make once, so no state between is ever judged,
  and records no new change; so a signing node checks the saved config
  again every boot. A save that fails leaves both slots as they were and
  sets `config/saved` false, saying why; `config.Saved.v1.state/default`
  says `kept-bytes=` and `slot-bytes=`, and the intake refuses, before it
  commits, config that wouldn't fit;
  revocation is config too, `trust.Revocation.v1` (`name`, `serial` as
  lowercase hex, `reason`), which trust owns (`src/node/trust/src/revocation.rs`)
  and `cli organization revoke FILE` writes from credentials, a signer or a
  certificate: trust refuses config a revoked signer signed
  (`verify_config`), and the API refuses a revoked client's TLS session
  (`tls::sessions`' `Refused`, kept current from a watch). It needs no
  clock, and isn't retroactive: a revoked signer's earlier saved applies
  replay before the revocation does;
  a break-glass edit, unsigned, is refused then and lasts only until the
  reboot unless it's applied again signed. On a signing node,
  `config.Saved.v1.state/default` names each namespace whose kept config
  no one signed, an `unsigned=` line each, for `cli config sign`: it
  shows that applied config, signs it and applies it based on what it
  read. A kept apply goes once later ones have set every namespace it
  set, so the signed applies replace the break-glass one in the slots.
  The history records the sign-off as its own change: an apply that
  changes nothing is a change when its signer isn't the one who signed
  the config last (`History::record`); the break-glass change stays in
  the chain. xtask adds the config CA to
  the development ceremony and keeps a test signer (`signer.pki` in the
  work directory, `test`), which it signs with over the API and packs into test images as
  `/etc/node/signer` for the client; no other image carries it. `run` checks
  an unsigned apply is refused and the changes name `signer=test`.
- Links (`src/state/store/src/links.rs`): a field whose value is
  another thing's address says so in its schema with one mark, `link`, as
  it says its unit: `link: record` (`<namespace>/<type>/<id>`, maybe
  `#<field>`; an ID of `*` is every record of the type), `link: condition`
  (`<namespace>/<name>`), or `link: <type>` (the ID of a record of that
  type). On a list the mark speaks of each item; a value that is no
  address, such as `source: kernel`, is no link; any other mark is
  refused where descriptions are checked. The store marks `source` itself.
  A writer marks its fields with `Described::linked`. One parser
  (`links::address`, `links::any`) and `links::links(shape, values)` read
  them. The store shows no reader a link to what it can't read: a field
  whose one value it can't read goes, a list loses those items, and a
  condition's source those addresses. A condition says what its verdict
  was judged from, `source`, a list of addresses
  (`Client::set_condition_from`); a change of it alone is news but doesn't
  move `since`. Nothing is enforced: no write is refused for a link, and a
  link to something gone is a link to nothing. Backlinks are the reader's:
  `host::links::Links` works them out from what it read, for the CLI and
  any client that links its library.
- Proposals (`src/state/config/src/edit.rs`): a program that finds
  something worth changing in the config says so in a persisted record of
  its own, of a type whose schema says `history: proposal`. The record
  names one document: `type` and `spec` to set it, or `remove`, its ID, to
  take it out; whatever else it says is the program's own. A person signs
  it. `host::proposal` shows what the document would change in the config
  as it is now, then sends exactly that, based on the config as read, with
  the record's address (`Client::apply_with_parent_from`). The intake
  checks the address (a proposal's type, there, and the caller may read
  it), refuses config based on a record that says `declined: yes`, and the
  history keeps it on the change, `based-on=`.
- Series (`src/state/store/src/series.rs`): the store keeps, in
  memory only, the recent past of every field a state type's schema marks
  `value: measurement` (`described::series`; a sensitive field never, a
  secret or an intent never, a value over `series::LONGEST` bytes not
  kept), and answers it at the type's address plus `.series`
  (`network.Link.v1.state.series/eth0`), for whoever may read the state
  (`series::read_as`): `window`, and `fields`, each field's points, `at`
  (Unix seconds) and `value`, oldest first. Nobody writes one: a create or
  update gives each measurement that changed a point, the same second's
  replaced, and a record that goes ends each line with a point with no
  value. Times count on the steady clock, turned into wall time as it's
  read, so a clock step can't reorder a series. How far back and how many
  points in all are the store program's declaration's (`series:` `window`
  and `points`, `Store::bound_series`); the oldest goes first, its value
  kept as its field's start, so each series begins with the value its
  field held then. `.series.schema/default` describes it, each value with
  its state field's unit and description. Kept out of list, watches,
  marks and the history; gone at a reboot. config's
  `schema::measurements` reads the mark through `described::measurements`,
  so the two can't drift.
- A state type's schema, `<type>.state.schema/default`, says what each
  field of its observed state is: after `class: state`, its fields as
  config kinds publish theirs, each with `value: fact` (what something is,
  which changes only when the thing does, so a change is news) or `value:
  measurement` (a reading that moves on its own, such as an NTP offset).
  Every type says what it is too, `description:` first: a writer gives
  both when it claims the type (`Store::claim_described`,
  `Client::claim_described` and their unmarked, persisted, secret and
  holding forms, a controller's `described()`), from one
  `config::schema::Described` (`Described::new(type, description,
  fields)`, `published`), a `const` whose `new` fails the build on a type
  or field with no description, or a field named twice. It is the only way
  to write a state schema: the builder under it is private. The controller
  runtime refuses an output that isn't described (but a namespace alone or
  a config kind's `.schema`), and an owner's own types come described
  (`Owner::described`, `Owner::claim`). The store, which can't reach
  config, keeps its audit types' schemas as text that config's tests hold
  to their `Described`. A plain claim (`Store::claim`, `Client::claim`)
  still takes no schema, for a namespace alone, a `.schema` type and the
  tests; the store refusing records of a type that isn't described is a
  later chunk. A config kind says what it is the same way: an owner
  takes each as a `config::schema::Kind` (`Kind::new(type, description,
  &shape)`, in a `const`, which fails the build on a kind with no
  description or a field of its spec, at any depth, with none), and
  publishes `description:` first in `<type>.schema`, after its class.
- A type's observed state is the type with `.state` after its version, such
  as `network.Link.v1.state`; it shares the type's version.
- Every type has a class, which its writer names when it claims it, and
  the store keeps each its own way. An intent is what a client applies:
  config, kept until replaced (`Store::claim_intent` without a lifetime,
  which the controller runtime does for a controller's `intents()`), or one
  with a lifetime, such as a reboot; only the intake writes intents, and
  a direct write is refused (`Error::Intent`, "apply it"); they stay when
  their owner goes. State is what the node writes (`Store::claim_described`).
  Only its writer writes it, and nothing applies it (the
  intake refuses, "is state: the node's to write"), and it goes when its
  writer does, since no one then keeps it true. A secret is what the node
  hands out once (`Store::claim_secret_described`). The store publishes each claimed
  type's class as `<type>.schema/default`: `class: state`, `class:
  secret`, or `class: intent` with `lifetime: <seconds>` for one that has
  one. The store checks and publishes a config kind's schema at claim,
  with `class: intent` first. Only the store writes `.schema` records.
  config saves only config, the intents without a lifetime. `run`
  checks the classes published for a state, a secret, a config type and a
  reboot, and that applying the client's notes, its state, is refused.
- A config type's schema is the type with `.schema` after its version,
  such as `network.Link.v1.schema/default`: YAML from
  `config::schema::render`, giving each field's name, type, format or
  range, whether it's required, and a one-line description. A plugin
  declares each kind's schema once and hands it to
  `config::owner::Owner::new`, which checks every proposal against it and
  publishes it, so clients such as `cli` read it instead of keeping a
  copy. A custom text check is a `config::schema::Check` with a format
  name, such as `ipv4`.
- The runtime runs a controller once at start, so one with no inputs, which
  only reports what it observes, still runs.
- A record's type is the field `r#type`: the design's word is "type",
  and Rust needs the `r#` to use a keyword as a name.
- init blocks every signal and takes them with `signal::wait`; it installs
  no handlers. std's `Command` would pass that blocked set on to every
  child, so init starts programs with `syscall::process::spawn`, which clears it
  in the child before exec.
- The machine boots as a real one does: QEMU starts EDK2's UEFI firmware
  (which ships with QEMU), the firmware finds `\EFI\BOOT\BOOTAA64.EFI` on
  the disk's `boot` partition, FAT16 written by the `layout` library (`fat.rs`), and
  starts it. That file is the kernel, made a UEFI program by its EFI stub,
  with the initramfs and the command line built in
  (`CONFIG_INITRAMFS_SOURCE`, `CONFIG_CMDLINE` with `CMDLINE_FORCE`): the
  whole OS for one version in one file, which is what gets signed later.
  `src/machine/kernel/Dockerfile` builds one per image (`run`, `boot`, `reboot`),
  relinking only when the initramfs changes. QEMU runs with `acpi=on`, so the
  firmware passes ACPI tables, as an arm64 server's does, and the kernel
  finds the console (SPCR), the interrupt controller, timers, virtio
  devices and the PCI host bridge (MCFG) through them; `run` checks the
  console says it used ACPI. Device tree support stays, for boards. Under UEFI the firmware owns the PL031, so
  the kernel reads the time through `rtc-efi`. `xtask boot` writes only the
  boot partition of its kept disk.
- A/B slots: the EFI partition (256 MiB of the 768 MiB test disk) holds
  `\EFI\NODE\A.EFI` and later `B.EFI`, each a whole OS image, and the
  fallback `\EFI\BOOT\BOOTAA64.EFI`, which is always the committed slot's
  copy. The `boot` plugin (`src/boot/slots`) mounts the partition at
  `/run/node/efi`, makes each slot a UEFI boot entry through trust (efivarfs, which init
  mounts as trust's), keeps the committed slot first in `BootOrder`, repairs the
  fallback, and publishes `boot.Slot.v1.state/<slot>` (`file`, `entry`,
  `committed`, `booted`, from `BootCurrent`, and on the slot booted `secure-boot`, read once through trust, which the console shows). QEMU keeps the firmware's
  variables in `<disk>.vars` beside each disk, made new with a new disk.
  A release is one file (see Releases). `ouro stage` and `ouro upgrade`
  use `Client::stage_selection` for an upload. It streams the boot image
  in 1 MiB chunks over `node.v1.Node`'s `Upgrade`, the first giving the
  size, then each extension the same way, its first chunk naming it
  (`Chunk.extension`). Each may be at most 512 MiB, each name used once.
  Only a separate terminal chunk marks the entire upload complete.
  `state` publishes the private directory in a single rename to
  `/run/node/stage/boot/ready`. Boot receives `staged.efi`, the signed
  metadata, each `<name>.extension` and a unique `transfer` together.
  A second upload is refused while the first is being received or consumed.
  Boot verifies the arm64 PE image, release and stamp, writes the idle
  slot and publishes its checked marker. `boot.Staged.v1.state/default`
  reports `release`, `image`, `measurement`, `transfer` and `slot` on
  success or the transfer and error on refusal. The client checks the
  transfer ID against the upload acknowledgment and the image and
  measurement against the expected composition.
  `Client::request_stage` submits that selection now or, after
  `Client::current_stage`, in a maintenance window. The
  `boot.Upgrade.v1.action` request requires `x:boot.Upgrade`.
  Boot rechecks the selected material before setting `BootNext` and
  reports progress in `boot.Upgrade.v1.result/<id>`. `Client::upgrade_with_extensions`
  combines staging and requesting. On that boot it commits the slot once
  `node/running` has held for 10 s, or reboots back after 120 s.
  `cargo xtask run` boots the first time once, then copies that node
  (disk, firmware variables, data disk, TPM state: `clone_node`) for each
  scenario after it, which run side by side, each console line led by
  `[name]`, each reported passed or failed (`cargo xtask run [scenario…]`
  picks some, `--list` lists them; `SCENARIOS`). Each starts by putting
  the `reboot` image on slot A and flipping a byte of the fixture
  extension (`prepare`). replay: the saved config, history and recovery
  come back, the new phrase is fetched once, the host reboots it, and the
  recovery shows no more. upgrade: to the `upgrade` image, `reboot`'s
  with the fixture extension built with another `/share/check` line
  (`CHANGED_FIXTURE`), so another root hash, but with a byte of that
  fixture's hash tree changed, so it isn't the extension the image pins:
  it goes to `extensions-b`, slot B on trial can't open it, never
  commits, and goes back after two minutes to slot A, its fixture from
  the untouched `extensions-a`; then the upgrade as built, and slot B
  commits once that fixture mounts from `extensions-b`. rollback: to an
  image whose init isn't a program (`Image::Broken`), which panics, and
  the firmware goes back to slot A, still committed. tamper: the upgrade
  image with one byte changed is refused, since no release names it; a
  forged release that names it, signed with the release key, installs
  as slot B, the firmware refuses it ("Access Denied") and starts A.
  insecure: Secure Boot off (below). try: the image `boot` and `try` run,
  with no test programs, on its own new node, comes to `node/ready` with
  the API answering, and powers off when the host asks; ready needs time
  from a public server, so it needs the network. organization: the cli
  binary alone, with a home of its own, as an organization runs it:
  ceremony, stamp, credentials, signer, install, boot; `get`, an unsigned
  apply refused and a signed one taken, the recovery phrase fetched once,
  nothing staged, then a release staged and upgraded to until slot B
  commits (the machine boots through its restarts, `boot_machine_through`),
  and the shutdown intent. Each example in `examples/` has one: offer
  (its intent, as it stands, hears QEMU's DHCP server). stress: eight clients apply at once over the API, with stale
  edits racing them; every apply lands whole or is refused with a reason,
  and the node stays reachable. lease-replay: a saved Resolver that reads
  the lease comes back after a reboot, held until the lease is there. clock-floor: a real-time clock that starts at 1970
  (`<disk>.rtc`) is stepped forward to when the image was made, and the
  API takes the admin's credentials before time is synchronized. second-disk:
  another node's disk beside the node's own, as its NVMe, is left alone: the
  node boots its own slot A, and not a byte of the other changes. network-boot:
  the signed image handed to the firmware (`<disk>.kernel`, QEMU's
  `-kernel`), so it boots from no partition: no boot disk, nothing
  opened, and the lock turned at once. lock-fail: the TPM
  stopped once volumes found the boot disk, so the lock can't turn: init
  says so, starts nothing after the lock, and the watchdog restarts the
  machine. reinstall: the disk installed
  again with the firmware's variables kept: slot A's stale entry is
  pointed at the new disk, and an upgrade reaches slot B and commits.
  document: a program of the fixture extension acts for a signed document
  of its own namespace with only the intents the document grants, its
  requester the document. model-fetch (nightly):
  a published model applied by its document is fetched by the node, and
  `cli model chat` says how far the download is, then starts. from-baseline: a
  node of the baseline release (`make baseline` keeps one, with its own
  organization, in target/baseline) is upgraded to this tree's build, made
  for that organization, and slot B commits, so a format change that
  strands older nodes fails the gate.
  `NIGHTLY` scenarios, model-fetch, run only by name or with `--all`;
  `PENDING` ones, written ahead of what they check, only by name. cluster:
  two nodes of the boot image, eth1 on a segment of their own (QEMU's
  `dgram` netdev, `machine::segment`), first find each other: B hears A's
  `_node._tcp` service over multicast DNS and lists A as a candidate,
  affirming, with A's key and its Member document drafted; B, a cluster of
  one, has it admitted by the cli binary (`cluster admit --via`, from
  the host); then they attest
  each other over the API as members, and the host, speaking as B with B's
  node certificate, reads on A what B's document lists and is refused the
  rest, and everything once A quarantines B (affirming
  both ways, a wrong key contraindicated and quarantined, an unsigned
  Member refused, a stopped node none); it needs the network. member-fetch:
  three nodes, only one with the test model; the other two, given its
  document with no url, fetch it from the cluster's members, load it and
  list it as a file they hold.
  Tests come in types (`Makefile`): unit (`make unit-test`), smoke (`make
  smoke-test`: the developer's own `make org node`, from nothing, in a
  fresh environment, booted and checked) and lint, which
  `make check` runs on every change; integration (`make integration-test`,
  this run) on merge; nightly (`make nightly`: the config harness at
  50000 cases, the tests that need a real model or the internet); penetration (`make penetration-test`: tamper, insecure,
  cluster and penetration, on merge; penetration: each permission alone is
  refused every call another guards, by name, a signer of another
  organization's ceremony is refused, an 8 MiB apply and an upgrade lying
  about its size are refused with the node still answering, an
  attestation fails for another nonce); and qualify (`make
  qualify`, a model's gate here). A slot being tried that
  doesn't commit says why: its programs not running, or the extensions
  its image pins not mounted; and keeps saying it, as it goes, in a
  persisted record, `boot/boot.Try.v1.state/<slot>` (`phase` trying,
  committed, went-back or failed, a `why=` line for each thing it waits
  on, `last-seen=`), so the boot after a try that went back shows why; a
  try left saying `trying`, as after a crash or a power cut, the next boot
  says failed, with what it last waited on, or that it never got far
  enough to say.
- Measured boot: each machine has a TPM 2.0, swtpm's (`brew install
  swtpm`), started by xtask per disk with its state in `<disk>.tpm/` (new
  with each new disk) and reached by QEMU's `tpm-tis-device` (`ppi=off`:
  its physical-presence memory isn't page aligned, which macOS's
  hypervisor refuses). The firmware measures what it boots into the TPM;
  since the initramfs and command line are inside the UKI, the UKI's
  measurement (its Authenticode SHA-256, in PCR 4) is the whole OS. init
  mounts securityfs, and the boot plugin reads the firmware's event log
  there (`boot/src/measured.rs`), prints it and publishes it as
  `measured=sha256:<hex>` on the slot this boot came from. `run` checks it
  equals the Authenticode hash xtask computes from the image it signed
  (`secureboot::authenticode`).
- The API's TLS (`store::tls`, installed by api and every client): TLS
  1.3 only, and one key exchange, X25519MLKEM768, the hybrid of X25519
  and ML-KEM-768 (FIPS 203), so a recorded session stays secret against a
  quantum computer as long as either half holds. `run` checks with
  Homebrew's openssl from the host that the handshake is TLS 1.3 with
  X25519MLKEM768, and that X25519 alone and TLS 1.2 are refused.
- trust (`src/node/trust`) is the node's trust in one program:
  the TPM's only user (group `tpm`), and the cryptography programs
  without privilege can't get from the kernel, since Linux 7.3 keeps its
  crypto sockets' hashes from them (`crypto/af_alg_restrict`), on
  AWS-LC. It serves `trust.v1.Trust`
  (`src/state/store/proto/trust.proto`) on `store::TRUST_SOCKET`,
  `/run/node/run/trust/trust.sock`, open to every program, and lets each call
  only to the users its table names, by the caller's user as the kernel
  gives it (`SO_PEERCRED`): `Seal` and `Unseal`, storage/volumes;
  `SealWithPassword`, `UnsealWithPassword` and `Extend`, state's
  recovery; `Attest`, state; `VerifyEvidence`, cluster; `Hash` (a
  stream) and `VerifyRelease`, anyone; `GetVariable`, anyone, and
  `SetVariable`, the boot plugin alone and only `Boot####`, `BootOrder` and
  `BootNext`: UEFI's variables, read and written under the TPM's lock, one
  at a time with its TPM commands, since on the Jetson both are served by
  one secure world (StandaloneMM and the fTPM, in OP-TEE, whose variable
  calls can't take an RPC: one holding a secure-side lock while the fTPM
  waits on it wedges the fTPM for good). efivarfs is trust's (init mounts
  it as trust's user; trust's declaration makes it writable, a path left
  out on a machine without it); boot and the console go through trust, and
  init reads the stub's two variables itself, once, before tee and trust
  start, when no TPM command can be in flight. Reads by another program
  aren't refused yet: efivarfs' files are world-readable. Root, everything. A refusal is `PermissionDenied`.
  `store::server::serve_trust` serves a `server::Trust` it implements in
  plain Rust, and `Client::connect_waiting(TRUST_SOCKET, wait)` reaches
  it while it starts. The design is the Claude Doc "trust".
- Attestation: `node.v1.Node`'s `Attest(nonce)` (state serves it, with
  evidence from trust,
  api passes it, `Client::attest` calls it) returns a TPM quote over
  PCRs 0–7, 10, 11 and 15 (`attest::PCRS`) for the verifier's nonce, bound
  to the TLS session it was asked over: the TPM quotes
  `attest::qualifying(nonce, exporter)`, SHA-256 of the nonce and the
  session's exporter value, which api puts in the request whatever the
  client sent (empty on the node's own socket), and the verifier checks
  with its own (`attest::verify(&evidence, nonce, &client.exporter())`), so
  a node in the middle, with a session to each side, can't pass one
  node's quote off as its own; signed by the
  TPM's attestation key (ECC P-256, restricted to signing what the TPM
  makes, made the same each time from the owner seed, so it can be
  pinned), the key's public area, the firmware's event log and IMA's
  list. The kernel's IMA measures every program into PCR 10: init sets
  the policy (`BPRM_CHECK` and executable `MMAP_CHECK`, everywhere) right
  after mounting securityfs, before starting any; init itself is in the
  UKI. `src/machine/security/attest` verifies on the verifier's own
  machine: the signature (aws-lc-rs), the nonce, and that replaying the
  firmware's log and IMA's gives the quoted PCRs' digest; IMA's list is
  read after the quote, so the quote covers the start of it that
  matches. It returns the key, the UKI's Authenticode SHA-256 (the last
  application in PCR 4) and each file IMA measured; tested on the host
  against swtpm, with tampered logs and a replayed nonce. `run` attests
  from the host and checks the UKI is the one it signed and IMA lists the
  plugins. Since IMA keeps extending PCR 10, a policy session can see a
  PCR move before its unseal (`TPM_RC_PCR_CHANGED`); `tpm::unseal` tries
  again with a fresh session. cli's trust badge knows an attested
  image through its release: the stamp beside it, which db signed,
  names the attested hash and its release hash, and a manifest the release
  key signed names that (`attest::verify_stamp`, `attest::verify_release`;
  see Secure Boot). Trusting the key is the verifier's: pin
  it (cli's trust badge), or check the TPM's endorsement certificate,
  later.
- Clusters (`src/node/cluster`, three programs, each in api's group to read
  the node's identity on `pki`, `cluster::identity::credentials`): a
  node's peers are its off-node verifiers. The cluster is the node's one
  way out to its members: the carrier (`src/node/cluster/carrier`, user
  `carrier`, 1023) keeps a socket for each member this node affirms and
  hasn't quarantined, `store::member_socket(<name>)` under
  `store::MEMBERS_DIR` (`cluster::reachable`), and carries the store's
  calls a program makes there, reads, watches, applies (config and
  intents) and held files, to that member's api as this node, over a
  session pinned to the certificate the member attested over
  (`store::carry::serve_carry`, with a `Carrier` it implements in plain
  Rust); writes, secrets, sensitive reads and restores never. Each call
  carries what the asking program's declaration permits
  (`carry::CARRIED`), which the member's api intersects with what this
  node's Member document grants (`pki::intersect`: a narrowing, so the
  member's word is enough), and the program's name (`carry::CARRIED_FOR`),
  so a change there reads `member <node>, for <program> on it`. A program
  reaches a member with the plain `Client::connect(store::member_socket(name))`. Its members program
  (`src/node/cluster/members`, user `cluster`) owns `cluster`, with one kind, `Member` (`name`,
  `address` of its api, `key`, its TPM's attestation key as cli pins
  it, and `permissions`, what it may do on the nodes holding the document,
  spelled as a certificate's, none unless listed), which the organization
  applies alike on every member; its rule
  `signed` refuses members on a node whose anchors name no config CA, so
  only signed config admits one, and its rule `distinct` two members with
  one key, since a node knows itself in the list by its key. A node finds itself in the list by its
  own key, from attesting to itself on the store's socket, and asks every
  other member, over mutual TLS as the node it is (`Client::connect_tls`
  with the node certificate and the anchors' node CA), to attest with a
  fresh nonce, has trust verify the evidence (`VerifyEvidence`, for the
  cluster user alone) and appraises it (`cluster::appraise`): `affirming`
  when the key is the one pinned, the image is one it vouches for (its
  own, or one its organization stamped: below), the disk keys locked and
  recovery unused; `warning` for
  recovery or unlocked keys; `contraindicated` when anything fails or
  differs; `none` with no answer (the IETF's attestation results). It
  publishes `cluster.Member.v1.state/<name>` (`tier`, `reason`, `image`,
  `release`, `history`, `appraised`, `quarantined`, `source`, and while it affirms
  `certificate=sha256:`, the digest of the certificate its quote was bound
  to), `cluster.Self.v1.state/default` (`key=` its own attestation key,
  and `name=` the Member document that pins it, when one does, its
  `source` that document), and the condition `cluster/appraising`, about
  this node alone: it
  knows its own key and image and holds its identity, so one member down
  is that member's state, never another's readiness. A member whose
  evidence proves tampering (it doesn't verify, or another key signed it)
  is quarantined by this node until its document changes; one only
  contraindicated, such as on an image this node doesn't vouch for, as a
  rolling upgrade's members are, stands as its next appraisal says. Members are
  asked at start, when the documents change, every minute, and every ten
  seconds while one doesn't answer. The design is the Claude Doc
  "Clustering fundamentals".
- Envelopes between members: the carrier's courier
  (`src/node/cluster/carrier/src/courier.rs`) passes each envelope this
  node holds on to a few members through their sockets, not to every
  one: three picked by hash over its content and the next three after
  this node in its wave order (`cluster::envelopes::neighbors`). It reads
  a neighbor's `config.Envelope.v1.state/<name>`, and to one behind sends
  each header it misses alone, oldest first (`missing`, from the
  `config.Header.v1.state` records the intake keeps), then the newest,
  with its content (`config.Content.v1.state`) only where the header
  lists the member and doesn't except it (`listed`, I8), by the same
  `Config.Apply` with `envelope` set (`Client::apply_envelope`). api names
  the calling member (`server::MEMBER`), and the intake holds a member's
  delivery to `x:config.Envelope` in this node's Member document for it,
  and checks the envelope as from the API. The members program publishes
  each member's result for each envelope as
  `cluster.Result.v1.state/<member>.<envelope>` (`member`, `envelope`,
  `serial`, `header`, `content`, `phase`, `why`, `since`, and `quote`,
  `quote-r`, `quote-s`, `quote-key`): its own from its head, or the
  serial waiting its turn (`target-*`), vouched for by its TPM
  (`x:trust.Vouch`, `attest::vouching` over `Outcome::statement`, all but
  `since`); and every other member's, read through the carrier and kept
  only once `attest::verify_vouched` finds the key that member's document
  pins signed it, so results travel from member to member and no member
  reports for another. Only checked results are written, and the intake
  takes each `phase=ready` one as proof for the next wave. A Member
  document grants what this needs explicitly: `x:config.Envelope`,
  `r:cluster.Result`, `r:config.Envelope`, `r:config.Header` and
  `r:config.Content`.
- Stamped releases, vouched for among members: stamping puts the
  organization's db certificate in the anchors (`pki::Anchors.db`), and a
  stamped release's stamp travels with it, on an install's or an
  upgrade's first chunk (`Chunk.stamp`, `stamp_signature`), staged as
  `staged.stamp` and `staged.stamp.sig`; whoever writes a slot keeps the
  release beside it, `EFI/NODE/<slot>.STM` (`release::Shown`, YAML, each value in hex: stamp, db's
  signature, manifest, the release key's signature and certificate),
  installing through `layout::Image`. The boot plugin publishes the booted
  slot's as `boot.Release.v1.state/booted`, and state adds it to every
  attestation (`Attestation.shown`), outside the quote. trust's
  `VerifyEvidence` vouches for it by its own anchors (`attest::vouch`): db
  signed the stamp, the stamp names the image the quote says booted, the
  release key (or one the release root certified, not revoked) signed a
  manifest naming the stamp's image, and every program IMA measured is in
  that release or the stamp's additions; `Verified.release` names it, or
  `unvouched` says why not. So the Jetson and the Spark, on different
  images, affirm each other, and a member that ran anything its release
  doesn't hold doesn't.
- A cluster on real machines, step by step (the QEMU scenario `cluster`
  does the same on two virtual ones). Both nodes must be one
  organization's: one ceremony, each image stamped by it.
  1. The ceremony, once: `cli organization ceremony` (for real, its keys
     made in hardware, as the Key ceremony doc lays out), then
     `cli organization credentials --permit all admin` and `cli trust
     signer admin`. Its node CA and db go into every image it stamps.
  2. A release per board: `cargo xtask board <name>` (`jetson`, `spark`)
     builds `target/releases/<image>/generic.tar`; `cli release stamp
     <generic.tar>` makes the organization's `releases/<name>.tar`, the
     image signed with db and the stamp beside it.
  3. Each machine: its firmware enrolled with the ceremony's PK, KEK and
     db (`cli media write` puts them on the stick with the steps), then
     `cli node install <release> <disk>`, or over the network to a
     node in install mode, `cli node install --node ADDRESS <release>
     <disk>`. Installing keeps the release and its stamp beside slot A
     (`EFI/NODE/A.STM`), so the node shows it its peers; a node installed
     before that shows none, and an upgrade to a stamped release
     (`cli upgrade <release>`) gives it one. The image's boot plugin
     that stages an upgrade is the one that keeps it, so a node upgraded
     onto stamp-keeping code from an image older than it needs that
     upgrade twice: the second, to the same release, keeps the stamp.
     `boot.Release.v1.state/booted` says it holds one, and
     `trust.Anchors.v1.state/default` lists `db=` once the image pins it.
  4. `cli verify --node ADDRESS` on each: every check holds, and
     its attestation key is pinned in the organization's `known_nodes`.
  5. On a subnet they share, let them find each other: a signed apply to
     each of `network.Hostname.v1` with `announce: true` and a
     `network.Service.v1` of `type: _node._tcp`, `port: 50000`. Then `cli
     cluster candidates --node FIRST` lists the second, and `cli cluster
     admit NAME --node FIRST` (`NAME` or the candidate's ID) is the one way
     to form or grow a cluster. It attests the newcomer itself and shows its
     checks; with FIRST in no cluster yet, it makes a cluster of the two,
     each node's document as the other drafted it on hearing it
     (`heard_as`), or else drafted from FIRST's own attestation. It shows
     every document it will apply, signs them once you type yes, applies
     them to both sides and waits for each to affirm the other.
  6. Permissions: each drafted document grants what the drafting node's
     image needs of a member for the cluster's own work
     (`cluster::NEEDS`, also its `need=` lines on `cluster.Self.v1.state`:
     envelopes and results), so the client names none itself and an
     older client admits for a newer image; anything more, such as
     `r:inference.File` to fetch models another member holds, comes only
     from `--permit` (once each, or with commas). To change a member
     later, read its document out (`cli get cluster.Member.v1/<name> -o
     yaml`), edit it and apply it, signed, to every member.
  7. Check from either side: `cli get cluster.Member.v1.state --node
     ADDRESS` says `tier=affirming` and `release=` the other's
     release and image, and `cluster/appraising` holds. A reason says
     what didn't: `showed no stamp` (the other node was installed before
     stamps were kept: upgrade it), `pins no db certificate` (this node's
     image was stamped before db was an anchor: upgrade it), `ran what its
     release doesn't hold`, or a key not the one its document pins, which
     quarantines it until its document changes.
- Held files, shared among members (option 1 of the Claude Doc
  "Distributed everything"): a type whose owner claims it holding
  (`Client::claim_holdings`, published `holding: yes`) has records that
  are files named by their SHA-256 in hex, `inference.File.v1.state` and
  `boot.File.v1.state` so far. Its owner serves them as `holder.v1.Holder`
  (`Chunks`, `Read`) on `store::holder_socket(<namespace>)`,
  `/run/node/run/<namespace>/holder.sock`, in its namespace's own folder,
  which its declaration makes writable, to api alone; `serve_holder` asks
  the holder's `may` before every call and bounds every range to the file.
  api serves the same protocol on the API port to another node only while
  `cluster.Member.v1.state` names its certificate's digest, affirming and
  unquarantined, for a record of a holding type that exists, that its
  Member document's `permissions` let it read (`r` on the type), and names
  the member in the call. A member's state carries those permissions,
  `permission=` lines, only while it affirms and isn't quarantined, and
  `cluster::by_certificate` reads them for api. The cluster's holdings program
  (`src/node/cluster/holdings`, user `holdings`) serves the node's own
  programs on `store::HOLDINGS_SOCKET`, each only for its own namespaces:
  it fetches from every affirming member that gives the same chunk list at
  once, checks each chunk, and reaches each member through the carrier,
  on its socket; the asker checks the whole file. A file being fetched is `coming` and served to no one. When no
  member holds a file, the nodes that want it draw (`chunks::draw_straws`,
  weighted rendezvous hashing on certificate digests, each weighted by its
  own facts, its fastest link's `speed=`); the first fetches it from its
  source, and each further one waits a grace (`holdings::turn`) per node
  ahead. Inference asks the cluster before a model's url, and falls back
  to the url when the cluster fails.
- Rolling a release out across a cluster: `boot.Upgrade.v1.action` names either
  `release` (this node's) or `releases`, a `<member>=sha256:<image hash>`
  line for each member to boot one, the hash its manifest's
  (`manifest.images[0]`), as an envelope carries one document to every
  member. Each node finds its own line by the name `cluster.Self.v1.state`
  gives it, and one not named answers `phase=done`, `why=<name> isn't
  named`, and is left alone. A release a node hasn't staged it fetches
  from the members that keep it (`src/boot/slots/src/fetch.rs`): the boot
  plugin publishes each release a slot keeps with its stamp and manifest
  (`<slot>.STM`) as held files, `boot.File.v1.state/<sha256>` (`part=`
  image, shown or `extension <name>`, `length=`, and a `release=` and a
  `slot=` line for each release and slot that keep those bytes, as two
  releases pinning one extension alike do), served on its holder socket
  (`src/boot/slots/src/held.rs`), an extension only from the partition
  whose tree's top block hashes to its pin; the fetching node waits up to
  ten minutes for a member to list the release (one that staged it a
  moment ago hashes it first), lists them on that member through the
  carrier, fetches each
  through the holdings program, checks each whole and each extension's
  tree against its image's pin, and publishes a complete upload through
  the same staging directory as the API, with its own transfer ID.
  A Member document grants it with `r:boot.File` (in `cluster::NEEDS`).
  The answer, `boot.Upgrade.v1.result/<id>`, is persisted: `phase=running`
  with `step=` fetching, staging, then `rebooting` (`slot=`, `boot=` the
  kernel's boot ID, `at=`), and on the boot after, `done` once that slot's
  try commits, or `failed` with `reason=` once it went back, or once the
  node came up on its other slot without trying it. The intake finds it by
  its `requester=` line and holds the envelope's wave on it. `run`'s
  `cluster-rollout`: two clustered nodes, a release staged on A alone; an
  upgrade not naming A leaves it alone; one naming both has B fetch it from
  A, and each boots it, commits and answers done.
- Break-glass recovery, a deliberate, audited exception to the API being
  the only way in, for a node cut off by its own config: trust
  (`src/node/trust/src/recovery.rs`) makes a phrase at first boot, 32 letters and
  digits, and never shows it on the console, the least private place a
  server has. An admin fetches it once over the API: it is the secret
  `trust/trust.Recovery.v1/default` (`phrase=`, in groups of four),
  which needs `recovery` (`cli fetch trust.Recovery.v1`),
  and writes it down; until then it waits on the
  encrypted `pki` volume, and after, the node keeps no copy: only a TPM
  object the phrase unlocks (`tpm::seal_with_password`: `PolicyPCR` on
  PCR 7 and `PolicyPassword`, without `noDA`, so wrong phrases count toward
  the TPM's lockout). At the console, R asks for it (`Node.Recover`, which
  api refuses); the right one opens the node's config to edit and apply
  through the intake and every owner's rules (`console/src/recovery.rs`),
  and nothing else (the foot of the screen names the keys: Ctrl-S applies,
  and Ctrl-Q with an edit not applied asks before throwing it away); an apply refused for a rule another document would
  keep offers the guided fix, cli's (`wizard::rule_steps`), starting
  from what the node has, such as the lease's address and route. Its
  use extends PCR 11 with `attest::recovery()` and is recorded, so each
  boot measures it again until an admin fetches the new phrase that
  replaces it, which is how an admin sees it; attestation's
  `Verified::recovered` says so meanwhile. trust publishes
  `trust/trust.Recovery.v1.state/default` (`fetched`, `used`), never
  the phrase, and the console's Node tab says when the phrase hasn't been
  fetched, or recovery was used and its new one isn't. `run`'s `tests/fixtures/recovery`
  fetches the phrase, tries a wrong one, the right one and the used one;
  the host sees the use in the next boot's attestation, fetches the new
  phrase over api (once: a second fetch gets nothing), and the boot after
  is clean. An admin who fears the written phrase was seen rotates it,
  `trust.Rotation.v1` (`secret: recovery`, needing `recovery`, kept an
  hour): trust makes a new phrase and object at once, so the old phrase
  opens nothing, and offers the new one to fetch; it isn't a use, so
  nothing is measured, and a use not yet seen stays recorded until this
  phrase is fetched. `cargo xtask try` boots `boot`'s image on a throwaway disk and
  port, to try such things without touching `boot`'s.
- Extensions: each image pins the extensions it carries in its
  initramfs, `/etc/extensions/<name>`, YAML (`hash` the dm-verity root hash,
  `size` the EROFS image's length; SHA-256, 4 KiB blocks and no salt
  are how every extension is built, so the pin doesn't say them), with an
  empty `/extensions/<name>` to mount it on. The test images' releases
  are stamped with the fixture extension, which xtask lays out and packs
  with the cli as its author would (`fixture` in `tools/xtask`:
  `/share/check`, `/share/block`, and `tests/fixtures/resident` at
  `/bin/resident`, built for musl), so the stamp pins it, and `run`'s
  disk holds it in `extensions-a`; the Jetson's carries `cuda`; `boot`'s
  none. Before it writes its done file (waiting up to 30 s for both
  extensions partitions to be published, if the image pins any), the
  volume plugin
  (`volume::extension`, tested on the host) takes, for each pin, the
  extensions partition whose tree's top block hashes to the pinned root
  (the block after veritysetup's superblock: with no salt, that digest
  is the root hash), opens it through dm-verity read-only as
  `extension-<name>` (`syscall::dm::create_read_only`), mounts its EROFS
  read-only, `nodev`, `nosuid`, at `/extensions/<name>`, and publishes
  `storage.Extension.v1.state/<name>` (`partition`, `hash`, `mount`, or
  `error` where none matches, and `source`); a failed one stops nothing
  else. Trust
  comes from the pin in the signed, measured image: a half from another
  release doesn't match, and dm-verity checks each block as it's read.
  `run`'s client reads the fixture and is refused a write there; before
  each scenario after the first boot xtask flips a byte of `/share/block` on the disk, and
  `tests/fixtures/reboot` checks reading it is an I/O error. An extension
  brings programs, but says nothing of what may run: a program an
  extension carries runs only if the signed image declares it, with
  `extension` and its path inside it (`/etc/plugins/gpu.yaml` starts the GPU
  helper through the CUDA extension's own loader), and once the lock is
  turned and that extension is mounted, init starts it and supervises it
  like its own programs (status files with `extension`,
  `node.Program.v1.state/<name>`). One an extension brings (its own
  `plugins/` or `launch`) that the image doesn't declare is said and
  never runs. A driver set says what its modules make and who may use
  it, as data beside them, `/lib/modules/devices` (`drivers::PATH`,
  `src/machine/linux/drivers`, tested on the host; each set's from
  `src/machine/kernel/<set>.devices`, YAML): `group` the group its nodes go to, `node`
  each character device init makes for a driver that makes no nodes of
  its own (its major a number or the name it registers in
  `/proc/devices`), `grant` each node, or pattern with one `*`, the
  driver makes itself, and `ready` the node that says it has; every
  path under `/dev`. `prepare` makes and gives them to that group, 0660,
  and again once the modules, loaded after the lock, are, on a thread
  that waits for `ready` (60 s at most), so nothing after the lock waits
  on a driver but the programs in that group, which start once it has given
  them (`Program.after_devices`): started sooner, they'd be refused, exit
  and restart, holding `node/running` false through an upgrade's trial;
  init names no driver itself. The Jetson's,
  `src/machine/kernel/nvgpu.devices`, gives `/dev/nvgpu/igpu0/*`, nvgpu's legacy
  `/dev/nvhost-*-gpu`, `/dev/nvmap`, `/dev/host1x-fence`,
  `/dev/dri/renderD*` and `/dev/dri/card*` to group `gpu`, once
  `/dev/nvgpu/igpu0` is there; the list is still to be confirmed on the
  board. `run`'s client checks
  `resident` runs as user 1110, and init refuses the fixture's
  undeclared `stranger`.
- The boot disk: the UEFI stub records the partition it was started
  from, `LoaderDevicePartUUID` (as systemd's stub does) and
  `NodeBootPartition` (`<number> <start> <size>` in the disk's blocks),
  volatile variables (`src/boot/stub`, `stub::partition`). The `disk` library
  (`src/machine/storage/disk`) finds the disk holding that partition through
  the kernel's `/sys` alone, never what another program published, and
  checks that partition's unique GUID in each candidate disk's GPT against
  `LoaderDevicePartUUID` (`disk::holding`), so two disks laid out alike,
  such as a second node disk or a stick cli made, are never taken for
  each other; init finds it before any program starts, reading both EFI
  variables once (no program reads them before the lock: on the Jetson
  they're served by the same secure world as the fTPM, and the two
  overlapping wedged it), and writes the answer to `/run/node/run/boot-disk`
  (the disk, or `none`, moved into place whole), which volumes and the TEE's
  supplicant read (`disk::resolved`). With no boot disk, volumes is done
  at once (on a network boot, or once `storage/scanned` holds), so the lock
  and `storage/opened` don't wait for a backstop, and
  volumes opens `state` and `pki`, grows `models` and mounts the
  extensions halves only on that disk, by the kernel's own partition names
  (`PARTNAME`); one on another disk, such as a USB stick's, is said and left
  alone, and with no boot disk known, nothing is opened. Disks are their
  group's to read, not write (0640 root:disk): the storage plugin reads;
  volumes writes the ones it opens with its capability; and only the boot
  disk's `boot` and extensions partitions are the boot plugin's own. The
  boot plugin mounts only the boot disk's EFI partition, found the same
  way (`disk::boot_disk`), so another disk's, such as an NVMe's on a
  network boot, is never mounted, and with no boot disk known, none is.
- Encrypted partitions: the `volume` plugin (`src/systems/storage/volumes`)
  keeps `state` and `pki` LUKS2, AES-256-XTS (512-bit keys). Each one's
  passphrase is 64 random bytes sealed by the TPM to PCR 7, the Secure
  Boot state (`src/machine/security/tpm`: the TPM 2.0 commands by hand, an
  ECC storage key made again each time, a `PolicyPCR` session), kept in
  the partition's LUKS2 header as a token of type `tpm2`. A signed
  upgrade opens them; Secure Boot off, another firmware or another
  machine can't. The plugin seals and unseals through trust. The keys
  are also sealed to the lock, `tpm::LOCK_PCR`
  (15), at zeros, its value at power-on (`Tpm::seal_expecting`: the
  policy names the values, which the TPM hashes, so the library hashes
  nothing itself). init starts only `state`, trust, storage/devices,
  storage/volumes and the console at first (`start=early`), the console so
  the boot's progress shows, its Node tab saying "opening disks…" until
  `storage/opened` holds (it holds no TPM call: trust's table refuses it
  everything, and its one path to the TPM, break-glass recovery through
  state, is the password-sealed object, never the disk keys); once storage/volumes has
  tried both, opened or refused, it writes `/run/node/run/volume/done`,
  which wakes init through inotify (`hear_volumes`, SIGUSR1), and init extends
  the lock with `tpm::LOCKED`, then starts everything else. If it hasn't
  within 60 s, init locks anyway and boots on with the disks shut. A machine
  with a TPM whose lock can't be turned (tried for 10 s) starts nothing
  after the lock, no network and no API, and stops petting the watchdog, so
  it restarts and tries again: a lock that may not have turned is what the
  lock exists to prevent. The boot
  waits on events, not timers: storage/devices sets `storage/scanned` once
  it has read every block device, which volumes decides on (a missing
  extensions half isn't coming; 30 s stays a backstop), and volumes sets
  `storage/opened` once it has tried every partition and published what it
  opened, which config and api wait on (`Client::wait_for_condition`)
  instead of polling for the `state` and `pki` volumes. trust waiting for
  the TPM, init giving the TEE's devices and the tee supplicant waiting for
  its device each look again as the kernel makes a node in `/dev`
  (`syscall::inotify::until`). From
  then until the machine restarts the TPM refuses the keys to anyone,
  root included, so a program compromised later can't carry a disk key
  off; a partition that appears after the lock waits for the next boot.
  Attestation's `Verified::locked` says whether the lock was turned. `run`
  checks it, and `tests/fixtures/unseal`, started after the lock, must be
  refused both keys. A Secure Boot variable the firmware measures into
  PCR 7 (db, dbx, KEK, PK) changes with no new disk keys, across two
  reboots: `boot.SecureBoot.v1` (`variable`, `update`: an .auth in base64,
  which `host::secureboot::update` signs, a whole replacement; needing
  `upgrade`; `src/boot/slots/src/secureboot.rs`) has trust stage the write on
  the pki volume (`StageSecureBoot`, `src/node/trust/src/secureboot.rs`) and
  reboots; before the lock, once every disk is open, the volume plugin has
  trust seal each passphrase ahead (`SealAhead`), to PCR 7 as the write
  will leave it (`attest::predict_pcr7`, from the firmware's log, with
  `attest::authenticated_contents`), keeps it as a second `tpm2` token
  (`luks::tokens`, `luks::set_tokens`) and says `ahead=yes` on the volume;
  once every encrypted volume does, boot has trust write the variable
  (`WriteSecureBoot`, clearing efivarfs' immutable attribute with
  `syscall::fs::clear_immutable`, trust's `LINUX_IMMUTABLE`) and reboots; the
  disks then open with whichever token holds, the other goes, and trust
  forgets the update. A write the firmware refuses ends `failed` on that
  boot, the disks on their old token. Where it stands is
  `boot/boot.SecureBoot.v1.state/held` (`phase` none, staged, written, done
  or failed, `variable`, `reason`, and `pk=`, `kek=`, `db=`, `dbx=`, each
  variable's SHA-256). The image's signer must stay in db: the authority
  PCR 7 measures is predicted unchanged. A disk encrypted before the lock existed was sealed
  without it, and can't be opened: make it again. A partition that isn't LUKS2 yet it encrypts at first
  boot, keeping its first 64 KiB, which is where xtask, as an installer
  would, put the node's API keys. It maps each through dm-crypt
  (`syscall::dm`) as `/dev/dm-N`, named for its label, and publishes
  `storage.Volume.v1.state/<label>` (`path`, `partition`, `encryption`,
  `uuid`); config and api use those paths. `src/systems/storage/luks`
  writes and opens standard LUKS2 headers (one PBKDF2 keyslot, the
  anti-forensic split, the digest) with the kernel doing every hash and
  cipher through its crypto sockets (`syscall::crypto`, AF_ALG), so the
  node carries no crypto of its own; `cargo xtask linux-tests` runs its
  tests in a privileged Linux container, where cryptsetup reads our
  headers, opens our keyslots and reads data written through our own
  dm-crypt mapping. The tpm library's tests run on the host against
  swtpm; without it they pass, saying so, except where `CI` is set, where
  they fail, since a check that didn't run mustn't pass in CI. storage/devices names a LUKS partition `crypto_LUKS`, as
  blkid does. `run` checks from the host that both partitions start with
  a LUKS2 header and hold no plaintext, and its insecure scenario boots with the
  firmware's variables blank, Secure Boot off, where the node can't open
  them. xtask installs each new disk as an installer would: it makes the
  node's server key, has the ceremony's node CA sign its certificate, and
  writes both to the `pki` partition, with openssl in the tools' image.
- Secure Boot: every machine runs EDK2 built with Secure Boot and the TPM
  (`tools/firmware/Dockerfile`: the release QEMU bundles, edk2-stable202408,
  whose own build has no Secure Boot; Debian's has, but hangs under macOS's
  hypervisor; the UEFI shell is left out). The keys are the key
  ceremony's, on software keys for development (`cli organization ceremony`,
  `src/host/client/src/ceremony.rs`, which xtask calls through
  cli's library, made once in the work directory's `ceremony`
  (`target/ceremony`; `run`'s is `target/run/ceremony`); `cargo xtask
  ceremony --again` makes new ones, and every disk's variables are made
  again). cli makes keys and certificates with rcgen on the AWS-LC it
  links, and signs with AWS-LC (`host::sign`), so the ceremony and
  stamping need no openssl or Docker: the
  project's root and release key; an organization's root, PK, KEK and db
  (RSA 2048), node CA and access CA (P-256), each certified by its root,
  in `private/` and `public/`, with `public/fingerprints` (when, the tool, each
  certificate's fingerprint) signed by both roots. The design is the Key ceremony doc;
  for real, each key is made in hardware. Every image is built generic,
  with a placeholder for its trust anchors, `pki::ANCHORS`
  (`/etc/node/anchors`, 16 KiB in the initramfs, which the kernel holds
  uncompressed), and then stamped (`tools/xtask/src/stamp.rs`, `cargo xtask
  stamp`): the release key's and access CA's certificates
  (`pki::Anchors`) written over the placeholder in place, the same bytes
  each time, then signed with db for UEFI by cli's own Authenticode
  signer (`sign::authenticode`: a PKCS #7 SignedData over the image's
  Authenticode hash, in its certificate table, eight-aligned;
  `cli release stamp`). `run` checks the
  image it boots is stamped.
  Releases (`src/machine/security/release`): a release is one file, an
  OCI image (image-spec v1.1) in an OCI image layout in a plain, same-
  bytes-each-time tar (`release::layout`, artifactType
  `application/vnd.node.release.v1`): the boot image
  (`application/efi`), each extension the image pins as it goes on an
  extensions partition (`application/vnd.node.extension.v1`,
  `<name>.extension`), the manifest
  (`application/vnd.node.release.manifest.v1`, `release::Manifest::read`,
  one YAML document: `format: release manifest v1` first, which says what
  it is so no other signed text reads as one, then `release`, `image` (a
  list of `name` and `sha256`, its release hash), `extension` (the same,
  each extension the image pins by its dm-verity root hash) and `file`
  (a list of `path` and `sha256`, each program and extension file); a key
  a node doesn't know is passed over, so a later release still installs
  on an older node, unless it is in the `critical` map, restrictions
  every node must understand, which one that doesn't refuses by name; a
  key given twice is refused; the stamp, `format: stamp v1`, and a packed
  extension's manifest, `format: extension manifest v1`, are read the same
  way),
  and the release key's signature over it (ECDSA P-256 in DER,
  `application/vnd.node.release.signature.v1`); a stamped release adds
  the stamp and db's signature over it
  (`application/vnd.node.stamp.v1`, `application/vnd.node.stamp.signature.v1`).
  xtask makes every image it builds a release, through cli's
  library, `target/releases/<image>/generic.tar`, and stamps it,
  `target/releases/<image>/stamped.tar`, and everything that needs an
  image, its manifest or its stamp reads it from there: the run's
  disks and checks, `install`, and cli's known builds
  (`layout::Release::read_signed`, which skips the image and extensions'
  bytes). `target/kernel/<image>/` keeps only what the kernel build
  makes: the generic program, `generic.efi` (the stub, carrying the
  kernel), the kernel's own program, `linux.efi`, its config, the
  fingerprint of its inputs (`src/boot/stub` among them), and a board's device
  tree. Stamping refuses a release whose manifest
  the release key didn't sign, doesn't name its image, or doesn't list
  exactly the extensions the image pins and the release holds. An
  image's release hash
  is SHA-256 over what Authenticode covers, with the anchors' file zeroed
  (found by its initramfs entry, `release::anchors`) and nothing past the
  last section, so generic, stamped and signed images share it. An
  release key's signature is checked by the project's release root the
  image pins (`pki::Anchors.release_root`, `release-root`): each release
  carries its release key's certificate with its signature, beside the
  manifest, not in it, as a signature envelope does: the signature part,
  `release.sig`, is PEM, `SIGNATURE` (DER) then `CERTIFICATE`
  (`layout::Release.certificate`; sent as `Chunk.certificate`, staged as
  `staged.pem`, `ReleaseChunk.certificate`),
  and trust checks the root issued it, its key signed the manifest and
  config hasn't revoked it (`attest::verify_release_rooted`,
  `trust.Revocation.v1`), refusing a release without one; so a new release
  key needs no reinstall, and a node on an image from before release roots
  still reads the manifest and checks it with its pinned key. trust publishes what the booted image pins as
  `trust.Anchors.v1.state/default` (each anchor's SHA-256 of its DER). A
  revocation is permanent (`Owner::permanent`), so replaying an old signed
  list can't take one back; one made in error stays, and its holder is
  reissued. An
  upgrade carries its manifest and signature (`Chunk.manifest`,
  `Chunk.signature`; `Client::upgrade_with_extensions`); state stages them beside the
  image, and the boot plugin installs it only if the release key stamped
  into the image it booted signed a manifest naming it, which trust
  checks (`VerifyRelease`).
  `run` upgrades with each image's release, sends a tampered image with
  the real manifest, which the node refuses, then with a manifest the
  release key signed for it, as a thief of that key could, which the
  node takes and the firmware refuses (`Access Denied`); each is a
  release file, `target/releases/tampered/{stamped,forged}.tar`, and
  the forged one's fixture goes to `extensions-a`, while slot B still
  mounts its own from `extensions-b`. Stamping also puts a stamp
  in the release (`release::Stamp`: the release, the image's name and
  release hash, and the signed image's Authenticode hash, which the
  firmware measures), signed with db, so a verifier that
  sees only an attested hash finds its release; `run` checks it from the
  host against the attestation. xtask makes each disk's
  firmware variables with PK, KEK and db enrolled and Secure Boot on
  (`virt-fw-vars`). The tools are official Debian packages in that image
  (`tools/xtask/src/secureboot.rs`; the firmware's code is copied to
  `target/secureboot`). The boot plugin prints whether Secure Boot is on.
- The clock never starts before the image was made: init steps it
  forward to `CLOCK_FLOOR`, the time the source was last committed
  (`SOURCE_DATE_EPOCH`, which xtask passes from git, so the same commit
  makes the same bytes), when it reads earlier, as a board whose real-time
  clock has no battery does after a power cut, where no certificate would
  be valid yet. Time's synchronizing corrects it from there.
- The hardware watchdog: with `ouro.node.watchdog=<seconds>` on the kernel
  command line (xtask sets 30), init arms `/dev/watchdog`
  (`syscall::watchdog`), pets it three times a timeout from its loop, and
  keeps it armed through shutdown to the restart or power-off, so a hang
  in the kernel's own shutdown still restarts the machine. At shutdown it
  stops every program but the TEE's supplicant, which a `tee: ree` board's
  fTPM needs to save its state when the kernel shuts the TPM down. QEMU has its i6300esb on
  virt's PCI bus, so the kernel now has PCI.
  init unmounts everything in /proc/mounts at shutdown, last first, so
  mounts plugins made inside its own go first.
- `src/machine/kernel/Dockerfile` pins the Debian base image by digest and the kernel
  tarball by SHA-256. When bumping the kernel, verify the new checksum against
  kernel.org's signed `sha256sums.asc` (autosigner key, fetched over WKD into
  a throwaway keyring), and change the cache mount's version in its id.
- The kernel build shares one object cache across images, so builds take
  turns on it, and each touches its initramfs before make: COPY keeps the
  file's own time, and make would otherwise keep the last image's packed
  copy, as it once did for `Image::Broken`.
- The kernel is a server's: SMP, NVMe, virtio on
  PCI, the common server NICs (mlx5, ice, ixgbe, bnxt), ext4 and XFS,
  cgroup v2 (init mounts it at `/sys/fs/cgroup`), namespaces and seccomp,
  all built in. Modules load only if signed (`MODULE_SIG_FORCE`) with a key
  the build makes; only a board with a driver set ships any (the Jetson's
  GPU driver, below, and the Spark's, NVIDIA's open modules), and a driver
  that can't be built in comes later as a signed extension.
  Hardening follows KSPP: KASLR, read-only kernel text and data, strong
  stack protector, BTI and pointer authentication, init-on-alloc and
  init-on-free, stack variables zeroed, array bounds checked with a trap
  (UBSAN), hardened usercopy and allocator lists, `ZERO_CALL_USED_REGS`, FORTIFY,
  KFENCE, BPF JIT only and unprivileged BPF off, Yama, Landlock, and
  lockdown in integrity mode (mainline arm64 can't tie it to Secure Boot),
  with `slab_nomerge page_alloc.shuffle=1` on the command line. QEMU gives
  the machine 4 CPUs, 2 GB and a blank 64 MiB NVMe data disk
  (`<disk>.nvme`, new with each new disk), and `run` checks the kernel
  printed that it used ACPI, brought up 4 CPUs, found the NVMe disk and
  locked down, and that every mount of init's took.
- The Jetson Orin Nano developer kit (Tegra234) runs the same kernel:
  `src/machine/kernel/config`'s Jetson section adds its SoC, the BPMP (the firmware
  processor behind every clock, reset and power domain), the combined
  UART on the button header (`ttyTCU0`), PCIe, the onboard Realtek
  Ethernet (`r8169`), the SMMU, the watchdog, the PMIC's RTC, fan control
  and CPU frequency, none of which starts on QEMU; the kernel carries one
  patch for it, `src/machine/kernel/patches/linux-tegra-platform.patch` (since 7.2 the
  kernel took Orin for a simulator, and the GPU's clocks stayed off).
  Its GPU, the GA10B, has no mainline driver, so its image carries
  NVIDIA's, from Jetson Linux 39.2.2: `nvgpu`, with NVIDIA's `host1x`,
  `nvmap`, `tegra-drm` (whose render node is how CUDA finds the GPU) and
  the modules they stand on, built against our kernel by
  `src/machine/kernel/nvgpu.sh` in the Dockerfile's build (`MODULES`, the board's
  `modules`, names the set and its script, `src/machine/kernel/<set>.sh`), signed with
  that build's key, and appended to the initramfs as a second archive with
  `/lib/modules/order` and the GPU's firmware in
  `/lib/firmware/nvidia/ga10b`. init loads what `/lib/modules/order` lists,
  in order, once the disk keys are locked and before the programs after the
  lock start (`syscall::module`), so less of the kernel runs while the disk
  keys can be unsealed; only the Jetson's image loads modules, and only its
  build's. It doesn't load them
  itself: a child does, init started again as its loader (`load-modules`),
  user 1019 with only `SYS_MODULE`, saying before each module that it's
  loading it and after how it went, so a driver that crashes inside
  `finit_module` takes down only the loader: init marks that module failed
  and starts the loader again with the rest, and one that doesn't finish
  within 60 s ends the loading, the rest passed over. How each went is in
  `/run/node/run/modules`, and the kernel plugin publishes each that failed
  as `kernel.Module.v1.state/<name>` (`state=failed`, `reason=`, `file=`). NVIDIA's sources,
  device trees and firmware are pinned by SHA-256 in the Dockerfile's
  `nvidia` stage, with our patches to them in `src/machine/kernel/patches/` (named
  for the tree). Later such drivers move out of the UKI into a signed,
  measured extension image. The device tree is NVIDIA's for the devkit
  (`nv-platform/tegra234-p3768-0000+p3767-0005-nv-super.dts`: mainline's
  with NVIDIA's additions, the GPU among them), since NVIDIA's UEFI
  passes a tree of its own make and arm64 can't build one into the
  kernel: our UEFI stub (`src/boot/stub`) carries the tree inside the signed
  image and hands it to the kernel, so it is signed and measured with
  the kernel. (Linux's own EFI stub could load one from the disk, by
  `dtb=`, but it ignores that under Secure Boot, and the file would be
  neither signed nor measured; a board file with `dtb=` is refused.)
  NVIDIA's firmware also takes the cores a module has fused off out of
  its own tree, which ours lists all twelve of, so the command line has
  `maxcpus=6`. Once the board is here, the stub may ask the firmware to
  make those fix-ups to our tree (`EFI_DT_FIXUP_PROTOCOL`) and measure
  the result into PCR 12, so `maxcpus=6` can go. Its TPM is NVIDIA's fTPM, a trusted
  application in OP-TEE, the trusted OS NVIDIA's firmware starts beside
  Linux: the kernel has OP-TEE's driver and the fTPM's (`OPTEE`,
  `TCG_FTPM_TEE`), and `src/machine/kernel/optee.dtsi` adds OP-TEE's node, which
  neither tree has, to the tree. OP-TEE keeps its files, the fTPM's state
  among them, encrypted and authenticated by itself, wherever its board
  says (`tee` in the board's file): `rpmb`, in an eMMC's replay-protected
  block, which the kernel routes for it (`RPMB`, OP-TEE built with
  `CFG_RPMB_FS` and `CFG_RPMB_ANNOUNCE_PROBE_CAP`); or `ree`, through
  Linux, as on the dev kit, which has no eMMC: our supplicant,
  `src/node/tee` (`/bin/plugins/tee`, packed only into `tee: ree` images,
  user `tee`), opens the kernel's supplicant device, `/dev/teepriv0`
  (`syscall::tee`), allocates the memory OP-TEE shares with it, and
  answers its file requests (open, create, read, write, truncate, remove,
  rename, list) from files it keeps in memory and on the boot disk's raw
  `tee` partition, found by its GPT label (decided once, before it serves:
  with no boot disk recorded, as on a network boot, or none on it, the
  files stay in memory for the boot, a fresh fTPM state with nothing sealed
  to it, and a partition that shows up later is never taken, so the
  board's real state is never written over), in two slots like config's, each
  change saved and flushed before it's answered (`tee::Files`,
  `tee::Partition`, tested on the host). Once it opens the device, the
  kernel lists the fTPM and the TPM appears; init starts it before trust,
  which waits for the TPM on a board whose file names a `tee`. Without
  replay protection, whoever can rewrite the disk can put back an older
  copy of the TPM's state, its lockout count included; `rpmb` boards
  don't have that weakness. NVIDIA's stock firmware has no fTPM: OP-TEE is
  rebuilt with it and flashed from an x86 host, with our Secure Boot
  keys. The disk is written to the board's NVMe with `dd`.
- `src/machine/kernel/config` lists options switched on over `allnoconfig`; `xtask kernel`
  fails if any of them is dropped. Delete `target/kernel` to force a rebuild.
- `../cli/` is the command-line client: what an
  organization runs in production, nothing for development only. Its
  commands: `apply` at the top level, for documents, given as a file or
  as an intent's name, which reads `~/.cli/intents/<name>.yaml` if
  it exists, and otherwise lists the names that do (cli writes none
  and knows none by name); `get` and `fetch`,
  which take the same address, a namespace or `<type>[/<id>]` (a type
  names its namespace itself, so nothing goes before it): `get` reads
  what persists (`-o yaml` prints each record as a document, `api:` then
  `spec:`, config as it would be applied, what the node observes with
  facet `state`, its fields as recorded, a repeated one a
  list; a namespace's listing gives each kind's `MODE`, the letters its
  class allows, and `YOU`, those the credentials hold there, by
  `pki::may`, and the shell's `ls -l` puts both first; `-o tree` each
  kind under its namespace and under it each login the node keeps,
  `trust.Login.v1.state`, not revoked, with its letters there), `fetch`
  takes what is handed out once, a secret; a refusal, however the node
  words it, prints as one line, `refused: <type> needs <letter>. Your
  credentials hold <…>.` (`get::refusal`); the
  `config` group, over the history (`config diff`, what changed since
  the last known-good mark, in one change or between two; `config
  revert`, the config back as it was after a change, as a new change);
  the `trust` group and the `model` group;
  `console` and `upgrade`; and `media write <stamped release> [disk]`
  (`../cli/src/media.rs`, macOS through `diskutil` so far), an
  install stick: it erases a whole external disk, only once its name is
  typed, to one FAT32 partition holding the signed image as
  `EFI/BOOT/BOOTAA64.EFI`, the ceremony's public Secure Boot keys and
  fingerprints under `keys/`, and `README.txt`, the steps the board's
  firmware setup takes to boot it (its board file's `setup` list,
  `layout::board::Board::setup`), which it also prints, and reads the
  image back before ejecting it.
  The organization's nodes are `nodes/<serial>` in its folder
  (`host::fleet`), by the serial of the certificate the node CA issued
  at install, which install writes (`address`, `disk`, `release`,
  `installed`), and `node add ADDRESS [--name NAME]` files one it didn't
  install: the organization whose credentials the node takes, its own
  hostname as its `name`, then it attests it and pins its `key` and
  `image` there (no `known_nodes`: a pin is the node's, not an address's;
  `verified=` when its checks last held). A command names a node with
  `--node` (`CLI_NODE`): `NAME` or `ORGANIZATION/NAME` from those files,
  or, for one not filed, `HOST:PORT` or a socket's path; with none, a
  person at a terminal gets the node in use (`use NAME`, the home's `use`
  file, said first on every command), and anything else this computer's
  API (`host::nodes::resolve`). A name picks its organization
  (`home::choose`), so your credentials and signer there; and before a
  call is sent the node answering at its `address` must show its serial,
  or else it's looked for as `<name>.local` and, when that one does, its
  address is saved ("moved"); otherwise nothing is sent, saying which
  node answered instead. `node list` lists them, the one in use starred;
  `node remove NAME` takes one off file. `organization rotate KEY [--node ADDRESS]... [--yes]`
  (`host::rotate`, `rotation.rs`) replaces a key on each of them: it
  shows the plan, then gives each node the change and checks it took,
  keeping each outcome in `rotations/<key>/progress`, so a rerun reaches
  only the nodes it missed; once all have it, the new file replaces the
  old and the folder is kept as `rotations/<key>.<when>`. So far `admin`
  and `signer` (issued again, each node given a signed `trust.Revocation.v1`
  of the old certificate, read back) and `recovery` (`trust.Rotation.v1`,
  `secret: recovery`, then the new phrase fetched and kept). What `fetch`
  takes is kept before it's shown, in `secrets/<node>/<type>/<id>`
  (`host::secrets`; `organization secrets` shows them). `organization
  seal` seals the organization (`host::seal`, `host::organization`):
  everything but `public/` and `releases/` into one file, `sealed`, under
  a random key (AES-256-GCM, the header bound in) that each slot wraps, a
  passphrase or the recovery key shown once (PBKDF2-HMAC-SHA256, 600,000
  rounds), read back whole before the plain copies go. `unlock` starts a
  holder, cli itself handed the key on a pipe, which keeps it open in
  memory on the folder's socket `.holder` until `lock`, 30 minutes idle,
  or the terminal closes, sealing again each change; every read and write
  of the organization's private files goes through `organization::read`
  and `write`, so a plain folder, a development environment's or xtask's,
  works as before. A YubiKey is a way in too (`host::piv`, its PIV
  commands cli's own over PC/SC through the `pcsc` crate, approved
  2026-12-15): `organization enroll` makes an ECC P-256 key on the card
  itself, in the first empty retired slot (82–95, by Yubico's metadata,
  firmware 5.3 on; never the named slots other tools use), PIN once and
  touch always, behind the card's AES management key (the factory value,
  or the person's; a 3DES one is refused, saying to switch it to AES once
  with ykman), and wraps the file's key to it (ECDH with an ephemeral key
  kept in the slot, HKDF-SHA256); it's tested against simulated cards in
  software, and on hardware by hand; `unlock` uses an enrolled card that's
  plugged in, its PIN and a touch, before falling back to a phrase;
  `organization unenroll [WAY]` takes one away, never the last, and
  with `--clear` deletes a YubiKey's key from the plugged-in card too.
  cli builds on firmware 5.7 on, which deletes one key alone (MOVE KEY
  to nowhere, `piv::delete`): enroll and both clears refuse older cards,
  naming 5.7, so no key cli makes is ever left behind; unlocking with
  a card already enrolled works on any. `organization keys` lists the
  plugged-in card's retired slots that hold a key, and which organization
  in cli's home each opens, matching the card's public key against
  each sealed file's ways, which aren't secret, so a slot needs no tag;
  `keys --clear SLOT` deletes one no organization here uses, refusing one
  still in use.
  `cluster candidates [--all-nodes]` lists each `cluster.Candidate.v1.state`
  members publish (merged by ID across the nodes asked); `cluster admit
  ID [--yes] [--via ADDRESS=WHERE]...` (where cli reaches a node the
  cluster knows at another address, as through a port forward) (`cluster.rs`) refuses one that isn't affirming or has no
  drafted document, attests the newcomer itself at its address (its key
  must be the one the cluster saw, and `verify`'s checks hold), asks,
  then applies the drafted Member document, signed, to every member, and
  to the newcomer with the members' own, and waits for each side to
  affirm the other.
  Commands cli doesn't build in (`others.rs`):
  any `cli-<name>` on `PATH` is `cli <name>`, as git's and cargo's
  are, run with the rest of the line, `CLI` its own path; `--help`
  lists them under Other commands, each by the first line of its own
  `--help`, and completing one's words is handed to it. Only `PATH` is
  looked in, never cli's folder, where cargo keeps test programs as
  `cli-<hash>`; a hash or cli itself is never one; each is told
  its depth (`CLI_DEPTH`, at most 2), and cli's tests find none,
  since a lookup that once found its own test programs ran them without
  end. cli's `endpoint`, `home`, `json` and `signer` are its library,
  for such commands to reach a node and sign as it does; a product's client, in
  its own folder, is `cli <its name>`.
  Envelopes (`host::envelope`, `envelopes.rs`): a person's
  `~/.cli/envelopes/<name>`, block YAML never signed at rest,
  `audience` (`members:` all or names, `except:` names, `where:` facts),
  optional `waves` (`size`, then twice as many, `soak`) and `documents`,
  applied on each node as one batch; `apply <name>` finds it beside the
  intents (a name that's both is refused), turns names into attestation
  keys from the node's `cluster.Member.v1` documents, takes the serial one
  above the node's `config.Envelope.v1/<name>`, shows the documents, the
  audience and the wave order (SHA-256 of the envelope's digest and each
  member's key), and signs it with the config signer once agreed
  (`--yes`); `--output FILE` writes it signed instead of sending it. Until
  nodes take envelopes, it applies the documents to the connected node
  alone, when it's in the audience.
  `apply` and `config revert` sign what they send as the signer
  `--signer FILE` or `CLI_SIGNER` names, else the organization's
  `admin.signer.pki` if there is one, which a node whose anchors name a
  config CA requires; `organization signer NAME [FILE]` makes one from the
  ceremony's config CA (`<organization>/NAME.signer.pki`), and `make org`
  makes the development environment's admin's.
  Besides talking to nodes, it does the Key
  ceremony doc's steps (`organization ceremony`, `stamp`, `install`, `credentials`;
  its library, which xtask calls, so the tests run the same process: the
  ceremony's keys and certificates on rcgen and AWS-LC, signatures and
  Authenticode in `sign`, the disk through the `layout` library, and the Secure Boot keys as
  signed `.auth` files (`EFI_VARIABLE_AUTHENTICATION_2`, db by KEK, KEK
  and PK by PK) in `secureboot`, which the ceremony signs once into
  `public/enroll/` and `install` copies to `<disk>.enroll/` for firmware
  in setup mode, so installing needs no Secure Boot private key; an older
  ceremony signs them on first use where its PK and KEK keys are). The development machine's
  firmware flash, enrolled already, is xtask's (`tests/lab/src/firmware.rs`,
  byte for byte what virt-fw-vars wrote).
  Running a machine in QEMU is a developer's, xtask's (`tests/lab/src/machine.rs`,
  `cargo xtask boot <disk>`). The runbook is the Claude Doc "Run a node by
  hand". It runs on the developer's computer too. It has no `unsafe` code: raw mode comes from running
  `stty`, and the window size from `stty size`, polled on the console's
  timer, because catching SIGWINCH needs a signal handler. It uses the
  store's client from `src/state/store`; don't copy it. An
  endpoint gives a `Client` (`endpoint::Endpoint::connect`). A person's client writes only through intents, because the store
  refuses writes to types another writer has claimed, so the console
  changes the node only by applying intents.
