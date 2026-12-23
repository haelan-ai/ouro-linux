# A whole node's config

One file with everything a node is set to: its links, its hostname, and the model it runs. Every field a kind has is listed, and a field left empty is unset, so the file shows what could be set as well as what is.

```sh
ouro apply --signer target/admin.signer.pki node.yaml
```

An apply replaces the config of every namespace the file has documents for (`network` and `inference` here), so this file is the whole of both. To change one thing, edit it here and apply the file again: the history keeps each version, and `ouro config diff` shows what changed.

The model needs a node with room for it: `make node` gives an 8 GiB disk, and `make boot` 6 GB of memory.

Explained in the Node book's Config chapter, in the project's documentation.
