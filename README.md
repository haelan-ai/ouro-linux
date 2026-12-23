# Ouro Linux

Ouro Linux is a Linux distribution built around records. Ask a machine to set its clock and you can see what was asked, who allowed it and what the clock did next.

[Start with one machine and one setting](os/Start.md). You can follow the whole example before you build anything.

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

5. Start the machine from the stick. Its console, on the Spark's screen or the Jetson's serial port, shows its address and a code. Run this on your Mac with that address, check that it shows the same code, then pick the disk to erase and install on.

   ```sh
   ouro node install --node 192.168.1.20 spark
   ```

6. The machine restarts from its own disk. When its console shows `ready`, add it, which also checks what it is running. `ouro console` then opens that console on your Mac.

   ```sh
   ouro node add 192.168.1.20:50000
   ouro console
   ```

The [desktop app](https://downloads.haelan.inc/ouro-linux/ouro-gui-darwin-v0.1.0-alpha.0-arm64.dmg) manages the same machines.

### Add the operator

The operator is an agent that runs on the machine itself. When something stops working, it investigates and proposes a fix, and nothing changes until you sign it. It needs a Spark: its model is a 60 GB download that the machine makes for itself.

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
