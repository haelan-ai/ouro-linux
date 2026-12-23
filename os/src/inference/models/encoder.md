# Text encoders

An encoder maps one text to a vector. The first qualified model,
[BGE Small English v1.5](https://huggingface.co/BAAI/bge-small-en-v1.5/tree/5c38ec7c405ec4b44b94cc5a9bb96e735b38267a),
produces 384 numbers. A caller can compare two normalized vectors by
taking their dot product. Use the same encoder file and text conventions
for a collection and its queries.

The inference service reads only the text supplied in the request. Calling
it grants no access to records. It does not watch changes, persist vectors
or perform searches. A caller that builds an index must respect disclosure
for the source, retained history and derived vectors, including after edits,
removals and permission changes. The machine running inference can see the
text. For a private collection, run this step where the owner trusts the
machine with plaintext.

## Reproduce the comparison

From `os/`, `make -j1 encoder` runs the tokenizer, transformer,
inference and store library tests and Clippy with cached dependencies.
The full comparison needs a separate host environment. The node uses Rust
alone. Keep the following six files from the linked revision in one directory.
The [exporter](../../../tools/xtask/src/models/fidelity/encoder.py)
checks every file against its SHA-256 before loading it.

- `model.safetensors` and `config.json`
- `tokenizer.json`, `tokenizer_config.json`, `vocab.txt` and `special_tokens_map.json`

For the Apple Silicon reference, install the [pinned host packages](../../../tools/xtask/src/models/fidelity/encoder.txt)
in a fresh Python 3.9 environment. The installation uses a package index
unless configured with a local wheel directory. The comparison runs offline.

```sh
python3 -m venv target/encoder-reference
target/encoder-reference/bin/python -m pip install --only-binary=:all: --no-deps -r tools/xtask/src/models/fidelity/encoder.txt
target/encoder-reference/bin/python -m pip check
make -j1 encoder BGE_DIR=/path/to/bge-small-en-v1.5 PYTHON="$PWD/target/encoder-reference/bin/python"
```

Add `ENCODER_NODE=1` to cross-check the API and inference binaries with
Clippy for `aarch64-unknown-linux-musl`. This requires the target toolchain,
LLVM and previously cached headers in `target/musl`.

Transformers 4.46.3 with PyTorch 2.5.1 runs on CPU in evaluation mode
with eager attention. It reads safetensors and tokenizes the original
strings independently. The [Rust comparison](../service/src/encoder_fidelity.rs)
repacks the weights, runs the node tokenizer on each string, checks every
ID and compares the embedding layer, all 12 transformer layers and the
normalized first token. It also requires the service implementation to
return the same vector as the traced Rust calculation.

| Check | Acceptance | Observed on Apple Silicon |
| --- | --- | --- |
| Token IDs | Exact | 621 of 621 across 11 texts |
| Hidden values | Absolute error ≤ `5e-4 + 1e-4 × abs(reference)` | Peak 1.931190e-5 over 3,100,032 values |
| Final vector | Absolute error ≤ 1e-5 per coordinate | Peak 3.343448e-7 |
| Euclidean distance | ≤ 1e-4 per vector | Worst 1.950150e-6 |
| Vector length | Within 1e-6 of one | Passed |

The cases include empty text, Unicode, punctuation, literal special tokens,
an unknown word and a full 512-token sequence. A 513-token input must fail.
These are measured bounds on this corpus. The [Lean and Aeneas checks](../../../proofs/README.md#what-does-transformer-fidelity-establish)
cover trace structure, indexing and integer decisions separately.

## Use a qualified file

After a successful comparison the printed directory under `target/encoder`
contains `encoder.gguf`. Two conversions of the pinned inputs gave identical
files of 133,613,984 bytes. A model document for a node that already has
that file on its models partition looks like this.

```yaml
api:
  namespace: inference
  kind: Model
  version: v1
  facet: configuration
spec:
  name: bge-small
  sha256: 476968deea5e8b98439c1dce2f6e38580a39c06e86deb2ada14fc4b8b87a55cf
  placement: cpu
  context: 512
```

To fetch the file, add a trusted HTTPS `url` for the verified GGUF.
The original safetensors file has a different digest and format. Check
`ouro get inference.Model.v1.state -o yaml` for `phase: loaded`,
`operation: embed`, `dimensions: 384` and the expected SHA-256.

The [Embed RPC](../../state/store/proto/inference.proto) requires
`x:inference.Embedding` on the API relay and the inference socket.
Generation has its own permission. With an authorized Rust
[`Client`](../../state/store/src/client.rs), pass the digest the caller
expects to use for this collection.

```rust
let vector = client.embed(store::api::inference::EmbedRequest {
    model: "bge-small".into(),
    sha256: expected_digest.clone(),
    text: passage.to_owned(),
})?;
assert_eq!(vector.sha256, expected_digest);
assert_eq!(vector.values.len(), 384);
```

The service takes one independent text at a time per encoder. It rejects
a busy encoder, a changed model, an incompatible operation, text over
64 KiB and a sequence longer than its context including CLS and SEP.
The caller chooses any query prefix and how to split longer documents.
There is no chat template, automatic truncation or stored conversation.
Store the encoder digest with derived vectors. Re-embed when changing
the file, even if the new model has the same dimensions.

## Maintain a shared index

Select fields in the signed `inference.Model.v1.configuration`. Append
these lines inside the `spec` of the pinned encoder above for a system
whose producer publishes `site.Entry.v1.state` records.

```yaml
  index:
    - site.Entry.v1.state/body
```

Each entry selects one fully qualified live type and one top-level scalar.
The model owner admits at most 32 distinct selections across single-file
models. Assign each field once. An encoder must serve the selected digest
before vectors can be computed. Removing the selection disables semantic
reads. Without any selection, word ranking and structured and literal
search remain available. Retained history uses its existing search and
authorization path. This feature does not import data.

The [store worker](../../state/store/src/server/disclosure/recall.rs) starts
with the state program's declared permissions. A mutation queues a bounded,
body-free signal. The worker reads active records through ordinary
disclosure, excluding secrets, masked scalars and empty fields. It checks
the selection and source again before sending a passage to the local
inference socket. It rebuilds the selected word indexes and reuses
features keyed by the model digest, type, field and exact passage bytes.
There is no command, network address or permission in a passage. Inference
is outside the mutation lock. A failed call leaves work pending with
bounded retry delays.

A [client](../../state/store/src/client/query.rs) supplies an ordinary
`RecallRequest` using its existing authenticated connection.

```rust
let page = client.recall(store::api::store::RecallRequest {
    collection: Some(store::Collection::new("site", "site.Entry.v1.state").into()),
    field: "body".into(),
    text: "Which IP addresses belong to our research network?".into(),
    limit: 3,
    filters: vec![],
})?;
```

For each call the node discloses the requested collection and applies
exact scalar filters before ranking. It requires `x:inference.Embedding`
through the entire delegation for semantic ranking and a separate
execution grant on the state program itself. A reader with only read
permission gets word results. After embedding the query it takes a fresh
disclosure. Only selected rows count toward scores and pending passages.
Each quoted passage requires another ordinary authorized read with the
same key, version, filter values and complete scalar. A concurrent edit
can require retry. The node returns up to 12 excerpts with byte ranges
and scores. `pending` measures missing vectors in the selected inputs.
`encoderUnavailable` reports fallback if an enabled query encoder is
busy or unavailable. An empty result cannot establish absence.

The store limits a scan to 16,384 disclosed records and 32 MiB of record
bytes, with a separate 32 MiB input budget for background indexing. The
feature table holds up to 8 MiB or 32,768 distinct vectors, with at most
16,384 values per vector. Excess passages can still match words.

### Restart and retention

Only the [local history owner](../../state/config/src/bin/config/history.rs)
can exchange the [cache](../../state/store/src/features.rs). The public API
and member relay reject that operation. After the trial gate the owner
periodically saves changed features at the end of the active encrypted
history segment. The format binds its version, length, sequence and payload
with a checksum. A full block separates it from the zero terminator. The
history owner serializes writes and may overwrite the tail on any append.
History publication ends at the committed prefix. The cache has no effect
on the proof of a checkpoint, recovery or the authority to read a record.

A missing, malformed, overwritten or incomplete cache is disposable. A
restart can repeat work since the last successful save. Addresses, word
counts and grants are rebuilt from current records. A checksum detects
corruption and does not authenticate a hostile disk. Treat saved vectors
as sensitive. Removing a record prevents further disclosure but does not
securely erase old media. This assumes a trusted node and local encoder.

### Check the boundary

`make -j1 encoder ENCODER_NODE=1 BGE_GGUF=/path/to/encoder.gguf` exercises
the signed-document rules, a file-backed segment append, malformed tails,
two authorized readers, a word-only reader, an unauthorized reader and
a second store instance restored from the first one's features. The
synthetic allocation entry has no matching query words. The test checks
that BGE retrieves it, that edits and deletion change what can be quoted
and that each original passage was embedded once across both instances.
This is a retrieval test. It does not grade a model's repair decision.

## Compatible encoders

The [reader](../lib/transformer/src/encoder/load.rs) accepts one GGUF v3
file with `general.architecture=bert`, source BERT tensor names, reversed
axis sizes for GGUF and unchanged F32 bytes. It checks tensor shapes,
alignment, nonoverlap and finite weights. The file specifies the width,
number of heads and blocks, intermediate width, context, LayerNorm epsilon
and pooling. The [CPU implementation](../lib/transformer/src/encoder.rs)
uses absolute positions, segment zero, full bidirectional attention,
post-residual LayerNorm and GELU. It L2 normalizes either the mean of all
rows (pooling 1) or the first row (pooling 2). BGE uses the first row
before the optional dense pooler. Conversion omits that unused pooler.

The [WordPiece tokenizer](../lib/tokenizer/src/wordpiece.rs) expects
`tokenizer.ggml.model=bert`, `tokenizer.ggml.pre=bert-wordpiece-v1`, the
vocabulary and five special token IDs. The exporter derives a Unicode
table from the pinned normalizer and pre-tokenizer over individual scalar
values. In `tokenizer.bert.normalization`, sorted disjoint decimal ranges
`first:last:+` isolate characters, and `first:last:=text` replaces them.
An empty replacement deletes a character. Unlisted characters pass through.
This layout is for context-independent normalization. Other tokenizers,
quantized weights, paired inputs and GPU encoding require separate support.
