# Ouro Linux

Ouro Linux is a Linux distribution that, with its operator, continuously watches itself, investigates its own failures and proposes fixes. The operator is an agent whose model runs on the machine. Nothing changes until you sign it.

```text
      ┌──► observe ──► investigate ──► propose ──┐
      │                                          │
      └─────── verify ◄── apply ◄── you sign ◄───┘
```

- **Observe.** Every program reports what it sees as it works. Probes in the kernel add telemetry, sampled every second: network traffic, memory pressure, disk activity, crashes and the system calls a program was refused.
- **Investigate.** When something the machine depends on fails, or keeps failing and recovering, the operator looks for the cause. It compares the machine with the last time it was known to work.
- **Propose.** You get an edit to review, with the evidence behind it. It can also propose a reflex, a response that you sign once and the machine repeats whenever the same conditions return.
- **Verify.** After you sign, the operator keeps watching. If the failure returns, it investigates again, with the earlier attempt as evidence.

Everything in this loop is a record: what was observed, what was asked, who allowed it and what happened next. The operator reads those records to find a cause, and you can read the same ones to check its answer.

An agent also needs a machine you can trust it on. Ouro Linux keeps the Linux kernel and [replaces everything above it](#a-new-user-space).

[Install Ouro Linux](#install), then [add the operator](#add-the-operator), a separate, proprietary product that needs an NVIDIA DGX Spark. Ouro Linux is open source and works without it. To see how records work before you build anything, [start with one machine and one setting](os/Start.md).

## A new user space

On most Linux systems, the user space is thousands of files from many projects: a shell, a service manager, a package manager, an SSH server and the libraries they share. Ouro Linux has none of these. The system image for a Spark holds about twenty programs, all written in Rust for this system, with no shared libraries. This is most of the list:

```text
/init                      starts and confines every other program
/bin/state                 keeps the records and decides who may change them
/bin/plugins/api           answers you, over the network
/bin/plugins/trust         the only program that uses the TPM
/bin/plugins/network       links, addresses, routes and names
/bin/plugins/time          the clock
/bin/plugins/storage/...   disks and encrypted volumes
/bin/plugins/inference     runs models
```

There is no shell to log in to. You manage the machine through its API, with a certificate that says what you may read and change.

| If someone | What stands in the way |
| --- | --- |
| takes over a program | Only init runs as root. Every other program has its own user and only the privileges [its declaration](os/src/systems/time/declaration.yaml) names. |
| leaves a program on the disk | The kernel runs only programs from the signed image and its verified extensions. |
| changes the settings | A change needs a certificate that permits it, and settings need a signature from a key your organization trusts. |
| steals the disk | The machine's settings and keys are encrypted, and its TPM releases the disk keys only to that machine in the boot state it was installed in. |
| swaps the system image | With Secure Boot on, the firmware refuses an image your organization didn't sign. The TPM measures what started, and `ouro` checks that against the signed release. |

The operator lives under the same rules. It is one more confined program, and it can propose a change but can't sign one.

These protections have limits. Every program still shares one Linux kernel. A few programs need broad privileges to do their work, such as mounting disks. To use an NVIDIA GPU, the machine adds an extension that carries NVIDIA's own libraries and the GNU libraries they need, apart from the system image. Secure Boot has to be turned on in the machine's firmware before you install, because the disk keys are tied to its state.

[From boot to a decision](os/docs/01-architecture.md) follows the machine from its first program, and [init](os/src/boot/init/README.md) explains how it decides what may run.

## Install

You need a Mac with Apple silicon, a USB stick, a network cable, and either an NVIDIA DGX Spark or a Jetson Orin Nano developer kit. The commands below install a Spark. For the Jetson, write `jetson` where they say `spark`. Without either machine, [try it in QEMU](#try-it-in-qemu).

1. Get the `ouro` command.

   ```sh
   sudo mkdir -p /usr/local/bin
   sudo curl -fL -o /usr/local/bin/ouro https://downloads.haelan.inc/ouro-linux/ouro-darwin-v0.1.0-alpha.0-arm64
   sudo chmod +x /usr/local/bin/ouro
   ```

2. Trust this project's releases, by the hash of its root certificate. Then make an organization of your own, here named `lab`. Your machines will answer only to its keys, which stay in `~/.ouro` on your Mac.

   ```sh
   ouro project add https://downloads.haelan.inc/ouro-linux --root sha256:454a96632913f1ca9398eee0ddb6d6fd5c440ef055d5068036d6485e5cbd379b
   ouro organization ceremony lab
   ```

3. Download the release and stamp it with your organization's keys.

   ```sh
   ouro release add https://downloads.haelan.inc/ouro-linux/ouro-linux-spark-v0.1.0-alpha.0-arm64.tar
   ouro release stamp spark
   ```

4. Write it to a USB stick. This erases the stick you pick, then says how to start the machine from it.

   ```sh
   ouro media write spark
   ```

5. Turn on Secure Boot with your organization's keys, which are on the stick. The stick's `README.txt` gives the order to follow and, for the Spark, each firmware menu to open. Do this before you install: the disk keys are tied to Secure Boot's state, so turning it on later means installing again.

6. Start the machine from the stick. Its console, on the Spark's screen or the Jetson's serial port, shows its address and a code. Run this on your Mac with that address, check that it shows the same code, then pick the disk to erase and install on.

   ```sh
   ouro node install --node 192.168.1.20 spark
   ```

7. The machine restarts from its own disk. When its console shows `ready`, add it, which also checks what it is running. `ouro console` then opens that console on your Mac.

   ```sh
   ouro node add 192.168.1.20:50000
   ouro console
   ```

The [desktop app](https://downloads.haelan.inc/ouro-linux/ouro-gui-darwin-v0.1.0-alpha.0-arm64.dmg) manages the same machines.

### Add the operator

The operator needs a Spark: its model is a 60 GB download that the machine makes for itself.

1. Get its command, which runs as `ouro operator`.

   ```sh
   sudo curl -fL -o /usr/local/bin/ouro-operator https://downloads.haelan.inc/ouro-linux/ouro-operator-darwin-dev-3aacf3ac-arm64
   sudo chmod +x /usr/local/bin/ouro-operator
   ```

2. Add the operator to your release, then upgrade the machine to it. `stamp` shows what each of its programs may do and asks you to accept it.

   ```sh
   ouro extension add https://downloads.haelan.inc/ouro-linux/ouro-linux-operator-dev-3aacf3ac-arm64.tar
   ouro release stamp spark --extension operator
   ouro upgrade spark
   ```

3. Give the machine [the model](os/src/inference/models/qwen4-35b-a3b/model.yaml) and the document that starts the operator. It can answer once the model has loaded, and the **Models** tab of `ouro console` shows how far that is.

   ```sh
   curl -fLO https://downloads.haelan.inc/ouro-linux/model.yaml
   curl -fLO https://downloads.haelan.inc/ouro-linux/operator.yaml
   ouro apply model.yaml
   ouro apply operator.yaml
   ```

4. Select **Operator** in the desktop app to ask it something and review what it proposes. In a terminal, this follows an investigation while it runs.

   ```sh
   ouro operator agent watch
   ```

### Try it in QEMU

This starts Ouro Linux as a virtual machine on your Mac. It needs this repository and [the tools that build it](os/docs/02-building.md#requirements). Do steps 1 and 2 above, then run these in the `os` folder. The first start takes a while, because it builds the virtual machine's firmware.

```sh
ouro release add https://downloads.haelan.inc/ouro-linux/ouro-linux-qemu-v0.1.0-alpha.0-arm64.tar
ouro release stamp qemu
ouro node install qemu node.img
make boot DISK=node.img CEREMONY="$HOME/.ouro/organizations/lab"
```

The machine's console opens in that terminal. Ctrl-A, then X, stops the machine. When the console shows `ready`, run these in a second terminal.

```sh
ouro node add 127.0.0.1:50000
ouro console
```

## What is here

| Folder | What it is |
| --- | --- |
| [lib](lib/README.md) | Ouro, a library for building systems that can describe themselves and govern how they change |
| [os](os/README.md) | Ouro Linux, the operating system that connects Ouro to a real machine |
| [cli](cli/README.md) | `ouro`, the command you run on your own computer to manage a machine |
| [gui](gui/README.md) | The desktop app for the same machine, which shows the `ouro` command behind each thing on the screen |
| [mcp](mcp/README.md) | `ouro-mcp`, a server that lets an agent search and quote a machine's records, and change nothing |

Each folder builds from its own lockfile. An arrow points to what a project builds on.

```text
cli ──┬──► os ──► lib
gui ──┘    ▲      ▲
mcp ───────┴──────┘
```

## Build

[Building Ouro Linux](os/docs/02-building.md) lists the tools to install first. The desktop app also needs [Node.js](https://nodejs.org/) 22.12 or newer. Then, from this folder, run

```sh
make -C cli      # build the command, cli/target/release/ouro
make -C os       # list everything the OS's Makefile can do
make -C gui      # list what the app's Makefile can do
make check       # check every project
make release     # build everything a release holds, into target/releases
```

[Publish a release](os/docs/02-building.md#publish-a-release) says what the last one needs and what it makes.

## License

The original source code, examples, proofs and documentation are licensed under the [Mozilla Public License 2.0](LICENSE). The operator is a separate, proprietary product, which this license doesn't cover.

The [kernel patches](os/src/machine/kernel/patches/) include upstream code licensed under the [GNU General Public License version 2](os/LICENSES/GPL-2.0-only.txt). The Linux kernel, drivers, firmware and other third-party components keep their own licenses.

The sources those licenses ask for are published beside the images: [the kernel and its modules](https://downloads.haelan.inc/ouro-linux/ouro-linux-kernel-sources-v0.1.0-alpha.0.tar), and [the GNU libraries in the CUDA extension](https://downloads.haelan.inc/ouro-linux/ouro-linux-cuda-sources-v0.1.0-alpha.0.tar).
