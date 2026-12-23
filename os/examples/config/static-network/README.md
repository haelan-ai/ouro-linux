# A static network

A node with a fixed address instead of DHCP, a router and name server of its own choosing, and a hostname worked out from its disk.

```sh
ouro apply --signer target/admin.signer.pki network.yaml
ouro get network
```

- The network's owner judges the whole namespace against its rule `reachable` before anything changes: a link that is up, with an address and a default route through a router on its subnet. Leave out the Route, and the apply is refused, naming the rule, and nothing changes.
- `${storage.Disk.v1.state/vda#serial}` reads a field of the disk's published state. On the test machine, whose disk's serial is `test-disk`, the hostname is `node-test-disk`. If the disk isn't published yet, the Hostname waits for it, accepted but not acted on.
- The addresses here are QEMU's network; change them to your own.

Explained in the Node book's Records and Config chapters, in the project's documentation.
