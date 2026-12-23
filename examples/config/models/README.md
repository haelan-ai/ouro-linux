# Models as config

A model is a config document like any other: it names its file by SHA-256 and says where to fetch it. There is no upload or delete command.

```sh
ouro apply --signer target/admin.signer.pki models.yaml
ouro get inference.Model.v1.state/llama3.2-3b   # fetching, loading, then loaded
ouro model chat helpdesk
```

- The node fetches the file to its `models` partition and keeps it only if its SHA-256 matches. Remove a document, and its file goes too.
- `helpdesk` names the same file, so there is one download and one copy in memory. Its `system` is the system prompt every chat with it opens with. `placement: cpu` holds it on the processor; left out, a model runs on the GPU when the node has one working.
- An apply replaces the whole `inference` namespace: if the node also runs an agent, keep its documents in the same file, as [node](../node) does.

Explained in the Language models book's Weights chapter, in the project's documentation.
