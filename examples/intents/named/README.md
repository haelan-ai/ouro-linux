# Named intents

Everything a person applies to a node is an intent: config, which stays until it is replaced, and one-off asks such as a reboot, which the node carries out once. `ouro` keeps the ones you use often by name, as files in `~/.ouro/intents/`, so that

```sh
ouro apply reboot
```

reads `~/.ouro/intents/reboot.yaml` and applies it like any file. `ouro apply` with a name that isn't there lists the names that are. `ouro` knows none by name itself: the folder holds whatever you put there.

## Install them

```sh
ouro intents install                         # writes reboot.yaml and shutdown.yaml
cp examples/intents/named/*.yaml ~/.ouro/intents/
```

## What's here

| Name | What it asks | Needs |
|---|---|---|
| `reboot` | reboot the node, once (`node.Reboot.v1.action`) | `power` |
| `shutdown` | power the node off, once (`node.Shutdown.v1.action`) | `power` |
| `offer` | what a DHCP server on `eth0` would offer, changing nothing (`network.Offer.v1.check`) | `probe` |
| `dhcp` | the network's whole config back to the default: `lo` up, `eth0` up with DHCP | `apply`, or `apply:network`; signed |

```sh
ouro apply offer
ouro get network.Offer.v1.result            # what the server would give
ouro apply --signer target/admin.signer.pki dhcp
```

A one-off intent's answer is its state, kept with the intent for the lifetime its owner gives it, and recorded in the node's history with who asked. Config, such as `dhcp`, is signed on a node that takes only signed config; the one-off intents aren't, and are allowed by the permissions in your credentials alone.

Explained in the Node book's Records chapter, under Classes, in the project's documentation.
