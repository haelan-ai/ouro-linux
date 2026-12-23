# Models

The models a node may run, each pinned here in a folder named for its
Model document (`inference.Model.v1.configuration`), such as `llama3.2-3b/`, by its
`model.yaml`: the document, with its source URL and license in comments
above it. The node enforces nothing new: it already takes only the bytes a
Model document pins.

For BGE Small and the BERT file layout, see [Text encoders](encoder.md).
The offline comparison produces a verified file from local inputs. A
published model URL is a separate release decision.

## The gates a model passes here

| # | Gate | A model passes when | Where | CI |
| --- | --- | --- | --- | --- |
| 1 | Provenance | It's pinned by SHA-256, with its source and license recorded (`model.yaml`), and the node takes no other bytes | `model.yaml`; xtask's `PUBLISHED`; the inference plugin's fetch | every change to inference |
| 2 | Loads | Its tensor types, tokenizer and chat format are supported, and on each target board it fits in memory with its context | `gguf`, the plugin's `inference.Model.v1.state` | nightly; the board |
| 3 | Correct | Both engines consume the same token IDs. The Rust residuals and logits meet the [comparison criteria](#transformer-fidelity), and the GPU separately agrees with the CPU on the board. | `make qualify QUALIFY=<model>` and `gpu check` | nightly and on the board |

What a program that runs on a model asks of it beyond these, such as an
agent's judgment, its form under a grammar, its budget and its resistance
to prompt injection, that program's own repository gates and records.

## Transformer fidelity

Start with `make -j1 fidelity` in `os/`. This is the small,
offline check. It uses synthetic weights, one CPU worker and the
[Lean and Aeneas checks](../../../proofs/README.md#what-does-transformer-fidelity-establish).
It requires the local Rust and Lean toolchains, Python 3 and the isolated
Aeneas installation. It uses neither Docker nor model downloads. Its output
directory under `target/fidelity` contains the split fixtures, extracted
Lean sources and axiom reports.

| Decoder | What the small test can detect |
| --- | --- |
| Qwen4 (`qwen4exp`) | Wrong shard offsets, missing or duplicated parts, a tensor that runs off its part, an incorrect four-stream projection, or following the wrong token after a near tie. Twelve tokens pass through eight blocks with both resident and streamed weights, crossing the sparse attention cutoff. An interrupted output read must discard the incomplete sequence. |
| Llama, Qwen3 and Qwen3 MoE | An incorrect causal average of two opposite values, an incorrect output projection or any change in scores when observing the ordinary decoder. |
| Mistral 5 Nano (`nemochonk`) | A swapped residual stream, incorrect signed scores, an activation that clips abruptly, or a change during observed replay. |

These examples have answers that can be calculated by hand. For example,
in the [Qwen4 case](../../../tools/xtask/src/models/fidelity/tests.rs),
each of four streams holds 64 ones. A zero gate halves the normalized
values. A row of ones therefore scores about 32. Two rows tie. Giving the
reference a 0.125 advantage on the second row makes it choose a token whose
embedding reverses the sign. A decoder that replays its own choice will
fail at the next step. A separate test perturbs one residual before the
final projection and checks that the report identifies its block and index.

### Replaying Qwen4 or Nano on a node

The reference machine computes expected values once. A Spark can compare a
new release with exactly those values without loading a second GPU model
or installing the reference runtime. The CLI signs the check and follows its
receipt. No local model runs on the computer issuing the command.

On a separate, adequately provisioned ARM64 development machine, cache the
GGUF files for the chosen model and the pinned reference image described
below. Choose the matching command and a new output path.

```sh
make qualify QUALIFY=qwen4-35b-a3b TRACE_OUT=target/qwen4.oqv
make qualify QUALIFY=mistral-5-nano-preview TRACE_OUT=target/nano.oqv
```

This mode verifies every GGUF hash before starting the reference. It
checks the layout, tokenization and all four frames before creating a
new file and printing its SHA-256. It skips native inference. A failure,
a partial file or a missing digest leaves no usable qualification result.
The full reference run is resource intensive.

#### Private Nano GPU replay

Keep the exported trace and its digest on the workstation. This path
requires the authenticated inference permission on a registered node
and one free Nano conversation. Supply either the GGUF or its pinned
19,248,032-byte header. Use the digest from the independent exporter.
By default the Makefile uses the development environment's registrations.
For a physical node, pass the home that holds its registration on the
Make command line and name its organization. For example, for a node
filed in the usual CLI home, run

```sh
make -j1 qualify QUALIFY=mistral-5-nano-preview \
  OURO_HOME="${OURO_HOME:-$HOME/.ouro}" ORGANIZATION=haelan \
  NANO_GGUF=/path/to/nano-header.gguf TRACE_IN=/path/to/nano.oqv \
  TRACE_SHA256="$NANO_TRACE_SHA256" VERIFY_NODE=haelan/conception
```

The [host](../../../tools/xtask/src/models/replay.rs) checks the trace
digest, model identity, input IDs, shapes and frame boundaries before
opening a seat. It checks that the seat reports the pinned model on the
GPU and verifies its tokenization of the four public prompts. It sends
the prompt and reference continuation IDs, one prompt at a time, and
compares all returned scores locally. The node never needs a URL.
The reference vectors, model file and private conversations stay where
they were. Closing the stream releases the seat.

This measures GPU logits over 128 predictions. The private Nano replay
requires every prediction, zero ties and zero measured relative error.
It rejects even a small bounded difference with the same winning token.
It produces a host report.
The CPU layer comparison runs separately with `make qualify` on the
reference machine. When a signed, paired report on the node itself is
required, use the following path.

#### How fast is the qualified model?

Add `BENCHMARK_OUT=/path/to/new.tsv` to the private replay command above.
The [Rust client](../../../tools/xtask/src/models/replay/benchmark.rs)
keeps the same seat after all 128 predictions pass the strict check.
Reserve an idle GPU for the run. One seat stays occupied until the
client disconnects. Use a fresh file for each measurement.

The input stream alternates each public prompt with its reference
continuation in trace order, cycling through the resulting IDs. No live
conversation enters the file. A reset token distinct from the first prompt
token breaks the previous prefix outside the timed region. One full warmup
precedes three measured runs. Each uses the following calls.

| `BENCHMARK_PROFILE` | Prompt from position 0 | Forced single-token calls | Rewind to position | New tokens sent | Final length |
| --- | ---: | ---: | ---: | ---: | ---: |
| `short` (default) | 512 | 32 | 128 | 384 | 512 |
| `investigation` | 4,705 | 32 | 3,405 | 16,038 | 19,443 |

The second profile reproduces the lengths of a long investigation with
synthetic content. The expert choices and cache behavior can differ from a
real conversation. Each decode call supplies a predetermined token even
if the engines predict different winners. On rewind the first new token
differs from the displaced token. The service may have to rebuild more
than the supplied suffix. Use rewind latency to see that cost.

For an untimed check of those same inputs, replace `BENCHMARK_OUT`
with `BENCHMARK_SCORES=/path/to/new.scores`. On the installed release,
omit `BENCHMARK_BASE`. On the candidate, point `BENCHMARK_BASE` to
that first score report. Both runs require exact agreement with the
independent trace. The client records the input digest and SHA-256 of
every complete vector of little-endian binary32 scores, including the
reset, prompt, 32 decode replies and rewind. It rejects missing or
nonfinite values. It then starts fresh, feeds the retained prefix and
replacement together and checks the final vector against the rewind
byte for byte. The two score reports must match exactly. This compares
the longer sequence against the prior engine and a fresh replay. The
independent reference covers the four shorter prompts.

The clock measures request through acknowledged top-one response on an
open inference connection, including transport, service batching and
selection. Loading, tokenization, full-logit checks and the reset are
outside the measurement. The prompt supplies the first prediction.
Rates divide supplied tokens by the median elapsed time for that phase.
Row zero records the warmup. The raw nanoseconds and all 34 winning IDs
per run allow inspection of variance and disagreements.

Pair only runs with identical input records and SHA-256, including model,
trace, context, batch size, positions and token IDs. On a second run set
`BENCHMARK_BASE=/path/to/first.tsv` and choose a new `BENCHMARK_OUT`.
The client checks the entire input transcript and all four baseline
rows. An incomplete baseline or variation in predicted tokens across
repetitions fails the check. A difference between the two runs saves
the second file for diagnosis and fails the comparison. Only matching
winners produce a percentage change in median time. Negative values
mean less time per phase. The TSV is a local measurement. Record the hardware,
release and extension measurements alongside each file. Hold hardware,
driver, placement, concurrency and client path constant for an engine
comparison. A CPU reference trace establishes numerical expectations.
It carries no GPU timing. A run on a different machine measures that
system and cannot establish a Spark speedup. See the
[schedule proofs](../../../proofs/README.md).

#### Comparing the two GPU engines on one Spark

The [reference build](../cuda/benchmark/Dockerfile) uses the CPU
exporter's llama.cpp source revision `1d113fe07aaf9ab8cd2348b386df10c6df711374`
with CUDA 13.0 for SM 121. It replaces the GPU helper in a separate
CUDA extension. The [Rust listener](../cuda/gpu/src/listener.rs) checks
the same inference user on the same local socket. There is no llama.cpp
server. The [adapter](../cuda/gpu/src/reference.rs) accepts one GPU
conversation with an explicit context through 25,312 and the pinned
Nano extent on the models partition. Both helpers reserve 8 GiB using
the [same device memory reading](../lib/cuda/src/lib.rs). On an integrated
GPU the driver counts reclaimable page cache as used. The kernel also
reports how much memory it can supply without swapping. The helper takes
the larger of these two available-byte counts, never their sum. The
reference logs raw driver readings around loading and advises Linux that
clean pages of the exact model extent can be reclaimed after eager loading.
Admission runs before loading and again with the allocated context.
It declines snapshot capture and replays a retained prefix when the
backend cannot trim a sequence. While booted, this helper serves **every**
GPU request. Keep the node idle and reserve it for the comparison.

1. Build the unsigned reference with
   `make cuda BOARD=spark CUDA_BENCHMARK=llama.cpp` on the build host.
   Keep its reported root separately. Transfer the four `cuda.*` files
   in `target/extensions/nvidia-reference/cuda/` together. Check them
   with `make cuda BOARD=spark BENCHMARK_ROOT="$root"`. This recomputes
   the integrity tree and checks the required files. Both package builds
   run the loader as the GPU user so a restrictive host umask cannot
   silently break directory access. Adding
   `BENCHMARK_NODE=ORG/NAME` checks for a local drill note in the selected
   Ouro home. Check the live node for active work separately.
2. Prepare and verify the ordinary Rust release first. With an authorized
   signing session, build the reference separately with
   `make board BOARD=spark XTASK_PROJECT="$project" XTASK_WORK="$separate" BENCHMARK_ROOT="$root"`.
   Stamp each with the same operator. Compare both measurements, the
   distinct CUDA pins and the unchanged operator pin before upgrading.
   The verifier looks for stamped archives in the organization's
   `releases/` directory. If stamping to a private build directory,
   file an exact copy for verification and retire the benchmark copy
   from that directory after restoring Rust.
   Verify the [receiving limits](../../state/service/README.md) and
   actual slot space including the operator. Repeat the root check with
   `STAGING_RELEASE=/path/to/stamped.tar` for each archive to rehearse
   its boot image and extension lengths through the receiver. Sparse
   files stand in for the extension contents. Use the ordinary release
   first if the running receiver cannot admit the larger extension.
3. Use the regular trial upgrade and require a committed slot, the expected
   measurement, successful attestation and an idle GPU model before testing.
   Repeat the private replay with the same inputs and baseline. Restore the
   signed ordinary release through the same upgrade path even if the
   reference fails. Verify its pins, attestation and strict replay again.

The default replay stops on a fidelity failure. To investigate a different
CUDA arithmetic path, set `BENCHMARK_DIAGNOSTIC=1` with a qualified
`BENCHMARK_BASE` and fresh `BENCHMARK_OUT`. This measures all forced
predictions and reports winner agreement and peak normalized logit error.
It always exits unsuccessfully, labels the file diagnostic-only, refuses
that file as a baseline and suppresses speedup claims. A CUDA timing
sample cannot replace the independent CPU trace.

#### Signed CPU and GPU replay

Make the artifact available at a direct HTTPS address that the node can
read. Keep the digest from the trusted exporter separately. The address
appears in history, so choose a path without secrets. Redirects, userinfo,
queries and fragments are refused. Set `TRACE_URL` to that address and
`TRACE_SHA256` to the 64 lowercase hexadecimal digits. On a release
containing the [worker](../service/src/verify.rs), with the matching model
loaded on the GPU, use its configured name and the matching trace

```sh
ouro inference verify qwen4-35b-a3b --node haelan/conception \
  --trace "$TRACE_URL" --sha256 "$TRACE_SHA256"
# For a Nano release, supply the Nano URL and digest.
ouro inference verify mistral-5-nano-preview --node haelan/conception \
  --trace "$NANO_TRACE_URL" --sha256 "$NANO_TRACE_SHA256"
```

The [check](../service/src/verification.rs) uses
`inference.Verify.v1.check` and `inference.Verify.v1.result` with the
same request ID. It needs the ordinary signing and execution rights for
the check and read access to its result. Each reservation lasts
up to 24 hours. Expiry or a lost receipt cannot establish success. The
CLI prints the result address, so the latest report can also be inspected
with `ouro get inference.Verify.v1.result/<id> --node haelan/conception -o yaml`.
Closing the CLI leaves the admitted work on the node.

The node fetches up to 512 MiB, checks the supplied digest before decoding
and checks all part digests in order against the loaded model. It reserves
the files against eviction, hashes their disk ranges and streams the CPU
matrices from those ranges with one worker. A single idle GPU conversation
is reserved for the comparison. If none is free the check fails. The
other conversations remain available and share compute. This is a
substantial disk and compute workload. Only one verification runs at once.
The result records the digest, model files, progress, worst relative
errors and near-tie counts. Model weights, trace vectors and conversations
stay out of the result. Reuse the URL and pin for another release. Each
check fetches a fresh copy into memory and discards it afterward.

A pass requires all 128 predictions on **each** engine against the same
reference and the same loaded model. CPU coverage includes every residual
and the full logit vector. For Nano, both engines process the prompt in
a batch, then follow the reference one token at a time. On the GPU the
worker reads all logits after prefill and at each prediction. Qwen4
continues to run one token at a time. The four short prompts do not test
a full 64-token batch, checkpoint reuse, intermediate GPU states, sampling
or operator judgment. A discrepancy
stops the run at its first failing comparison. An accepted near tie is
reported separately. The trace asserts its origin. Its SHA-256 binds the
approved bytes, and establishing who exported them remains the signer's job.

#### Reference format

[OQV1](../lib/transformer/src/fidelity/bundle.rs) consists of the four
magic bytes, the exact ASCII reference image identifier pinned in the
[reader](../lib/transformer/src/fidelity/mod.rs), the part count, one
64-byte lowercase hexadecimal SHA-256 per ordered GGUF part, then four
length-prefixed OFR1 frames in the fixed prompt order. All counts, lengths,
indices and IDs are little-endian unsigned 32-bit integers. Scores and
residuals are little-endian binary32. Each frame starts with `OFR1`,
vocabulary size, prompt length, prompt IDs and prediction count. Each
prediction contains its input ID, block count, each block's index, width
and residual values, then the winning ID and every vocabulary logit.
Extra bytes fail validation. A change to the suite or encoding needs a
new format version. A reference image change requires new traces.

The optional `make -j1 fidelity VERIFY_CHECK=node` also type-checks the
exporter and ARM64 Linux service and exercises the request against a
local store. The tiny split-file fixture tests the replay loop with a
stand-in for the GPU. Neither check runs a published model.

### Comparing a complete model

This is a separate, resource-intensive run. A small fixture result does
not qualify a published weight file or its GPU implementation. The host
needs the pinned ARM64 image below already installed. To exercise Qwen4
with its two published GGUF parts, use the following commands. The
first can download both large parts. Skip it when they are cached.

```sh
make models NAME=qwen4-35b-a3b
make qualify QUALIFY=qwen4-35b-a3b
```

The [host checker](../../../tools/xtask/src/models/fidelity/mod.rs)
checks the pinned inputs and opens each part in declared order. A matrix
read must fit entirely inside its own part. Qwen4 and Nano read matrices
as needed. Llama and Qwen3 load resident weights after the reference exits.
For single-file published models the usual fetch-on-miss behavior applies.
Nano and split Qwen4 require an explicit download before qualification.

The [adapter](../../../tools/xtask/src/models/fidelity/reference.py)
runs inside the pinned image on the host with networking disabled and
only the model files mounted read-only. Its structure layouts and tensor
labels depend on the pinned [libllama interface](https://github.com/ggml-org/llama.cpp/blob/1d113fe07aaf9ab8cd2348b386df10c6df711374/include/llama.h).
For Qwen4 the adapter captures each numbered block output exactly once.
For example, `l_last-0` is the first residual. The graph also labels a
view `l_last-0 (reshaped)`. Counting it again would duplicate that block.
The reader checks block order, count and width on every prediction.
Review those mappings whenever the digest changes. Nothing in the adapter
runs on a node.

1. Both tokenizers encode each of four plain prompts from scratch. All IDs,
   including any beginning-of-sequence token, must match. Generated text
   is never tokenized again.
2. For each of 32 predictions, the reference emits the consumed ID, every
   block's final residual, its greedy choice and every vocabulary score.
   The reference choice becomes the next input for both engines. The first
   comparison follows the last prompt token. Earlier prompt tokens build
   the initial state.
3. The reader rejects missing, out-of-order, extra or nonfinite data,
   a mismatch in shape, or a choice inconsistent with the reference scores.
   A tied maximum takes the lowest token ID.
4. For each vector, divide the largest absolute element error by the larger
   of `1e-6` and the largest absolute reference value. A value over 2% fails
   even when both engines choose the same token. This uses the
   [GPU logit check](../cuda/gpu/src/check.rs)'s scale and applies it to
   residuals as a conservative diagnostic threshold. The threshold is an
   engineering choice. Its value is independent of the Lean proofs.
5. If the top IDs differ, compare those two scores in each engine. Both
   gaps must be strictly below 0.5 logits. Report those disagreements as
   `NearTie` separately from `Agree`. A close call does not establish its
   cause. An incomplete run cannot pass.

Keep the model digests, reference digest and output with the qualification
result. On failure, start with the earliest reported position, layer and
element. A residual mismatch locates a boundary where the discrepancy is
visible. Earlier differences within tolerance may have contributed.
Check the CPU against the reference before interpreting CPU/GPU agreement.
The board check is separate and can detect errors specific to CUDA.

### Tracing the first difference

The first vector over the limit may be many layers past the first
rounding difference. Compare the same prompt prefix and cache position
with the pinned ARM64 reference. Start with the embedding, then compare
the normalized inputs, products, attention and expert weights on each
side of the first differing residual. Check layout before comparing values.
Keep the intermediate tensors local.
When a later layer or logit fails the comparison, the error also
identifies the first measured residual that differed within the bound.
Its peak index is the largest absolute difference in that vector.
The trace starts at prediction zero, after the prompt prefix. A cache
entry can already differ before that first measured residual.

* **Qwen4** matched the embedding and first normalization on the first
  prompt. The first differing product was the layer-zero Q8 projection
  feeding the stream gates and injection weights. A later difference
  appeared at position 12 in layer 23. A change in attention moved one
  activation across a quantization boundary, from byte 30 to 29.
  [The hybrid decoder](../lib/transformer/src/hybrid.rs) advances rotary
  angles from the position and shares its table with the GPU helper.
  At position 13 in layer 15, substituting the reference queries and
  keys eliminated the remaining mismatch. A one-bit difference in the
  last place of a rotary coefficient changed a score and the rounded
  projection input. The table follows the ARM64 reference’s single-precision
  sine and cosine rounding, including quadrant reduction.
  Products with the half-precision cache reduce 64 terms at a time in
  single precision, then sum the partial results in double precision.
  The fourth prompt also exposed a recurrent difference at layer 24.
  Rounding the scalar exponential before evaluating `log1p` in double
  precision reproduced the reference update and its projected input.
* **Nano** matched the initial embedding. Its first stream read rounded
  the multiplication before the addition. One component of the scaled
  input crossed 57.5, changing the quantized query input. The decoder
  now fuses each read contribution and rounds the smooth limit before
  squaring the positive activation. The host compares three streams per
  feature in reference order. Concatenating the three arrays compares
  unrelated components even if the underlying values agree.

  The fourth prompt exposed a separate recurrence error. Layer 4,
  head 8 already retained different state on the second input. The
  first residual mismatch appeared at prediction 22, with layer 17
  exceeding the bound. For a positive step, adding the step to
  `log1p(exp(-step))` rounded the memory multiplier one unit lower in
  its last place. [Nano](../lib/transformer/src/nemochonk/cpu.rs) now
  uses `log1p(exp(step))` through 20 and the linear branch above 20.
  Compare the saved state from the first input onward when a late
  mismatch follows many apparently identical outputs.

For both models, the [matrix products](../lib/transformer/src/product.rs)
keep the two Q8 block accumulators separate. Each scaled integer group
rounds before addition. A fused operation is appropriate for the stream
read and would change this product. [Normalization and attention](../lib/transformer/src/ordered.rs)
also preserve the order of their reductions. Later quantization or
expert selection can amplify a difference in any of these operations.
The proof scope and the numerical qualification remain separate.
A CPU replay cannot qualify a CUDA kernel.

## Mistral 5 Nano Preview

This [text GGUF](https://huggingface.co/grokked-it/Mistral-5-Nano-95B-A7B-Preview-GGUF/tree/94f328c8201d0456962e33a499842b029eb0c42d)
is a qualification candidate. The [original model](https://huggingface.co/mistralai/NemoChonk-Nano-95B-A7B-Preview)
identifies the Mistral 5 Ecosystem Open-Weight License. The
[host tool](../../../tools/xtask/src/models.rs) pins the conversion and
checks the file's SHA-256. It stays outside the published model list
until both the reference and board checks pass.

The first 19,248,032 bytes hold the padded header. To check a local copy
of that prefix alone, run `NANO_GGUF=/path/to/header.gguf make unit-test`.
The test checks the prefix digest, all 1,075 tensor shapes, types and
byte ranges against the published length, and examples from the actual
Tekken vocabulary. A prefix cannot authenticate the remaining bytes.

For the independent CPU check, use the pinned ARM64
[llama.cpp reference](https://github.com/ggml-org/llama.cpp/commit/1d113fe07aaf9ab8cd2348b386df10c6df711374)
on the host. The test never pulls an image itself. With the image available,
run the following commands from `os/`.

```sh
docker pull --platform linux/arm64 ghcr.io/ggml-org/llama.cpp@sha256:662364e4d019a5a4a45b919b870da79bd6fd46c25e417715f693a725bb9339a7
NANO_GGUF=/path/to/header.gguf NANO_COMPARE=1 make unit-test
```

Two deterministic small files exercise one and two recurrent groups,
indexed attention, dense layers, routed experts and the real vocabulary.
The output projection restricts the winners to individual ASCII capital
letters so each generated character identifies one token. For each file
the test feeds back the reference token on every step of four 32-token
continuations. It checks the native gap against 0.5 logits. Only the synthetic
file is mounted read-only in the container, with networking disabled.

To fetch and check all 55,182,846,784 bytes, run from `os/`

```sh
make models NAME=mistral-5-nano-preview
NANO_GGUF="$PWD/target/models/Mistral-5-Nano-95B-A7B-MXFP4-Q8_0.gguf" make unit-test
```

With the full file the test also runs the first standard prompt through
the [Rust CPU decoder](../lib/transformer/src/nemochonk/cpu.rs). It reads one matrix at a
time, including only the selected experts. The 40 prediction blocks use
32 recurrent mixers and eight indexed attention mixers. The reader checks
the extra speculative block but ordinary prediction skips it. Each step
must produce finite, nonconstant logits that differ from the previous step.
The word the model chooses is diagnostic. The same run checks the
real template and vocabulary against chat boundaries. Markers supplied
in a user or system message remain ordinary text.

For a separate check of the complete model, run
`make qualify QUALIFY=mistral-5-nano-preview` on an ARM64 host with
the file and pinned reference image already present. The command
verifies the digest, mounts only that file read-only for the reference
with networking disabled and reads selected matrices from disk for
the Rust computation. The reference needs enough memory for its working
set. It runs one token at a time with F32 keys and values, flash attention
disabled and the original weight layout, matching the Rust decoder.

The complete Nano comparison uses the same
[reference ID and vector checks](#comparing-a-complete-model) as Qwen4.
The older synthetic ASCII test exercises the vocabulary and greedy
choices only. For coverage of longer inputs, `make -j1 fidelity`
runs a 130-token fixture through the scalar decoder and the batched
path. It compares every observed layer and all scores at the end of
each feed of 65, 64 and one token. This crosses both the sparse
attention cutoff and a batch boundary. Other tests replay a prefix
with a different suffix and compare it to a fresh conversation.
Use `make -j1 fidelity VERIFY_CHECK=node NANO_GGUF=/path/to/header.gguf`
to include the real control tokens in the opening-boundary test.
This target reads the header only and never runs the full model.

### Testing on a Spark

Use a release containing the matching inference service and CUDA
extension. `make board BOARD=spark` builds a development image with the
GB10 kernels. Compilation alone cannot check execution on a GPU.

The [trial document](../../../tests/fixtures/models/mistral-5-nano-preview.yaml)
adds a separate model with one 8,192-token conversation on the GPU.
Review its license, the download size and the available storage and memory
alongside existing models before applying it. It leaves the current agent
and other Model documents alone. Applying it can fetch 55,182,846,784
bytes. The host copy in `target/models` does not populate the board.

After each model loads, `ouro logs gpu --node ORG/NAME` reports the
available bytes with all requested conversations reserved. For this
Nano file and one 8,192-token conversation, the admission check needs
55,182,846,784 bytes for the file, 200,638,464 bytes for the
[conversation cache](../lib/transformer/src/context.rs) and the
[8 GiB reserve](../cuda/gpu/src/sequences.rs). That totals 63,973,419,840
available bytes before scratch space. The log is a snapshot. The helper
checks again after allocating the weights and shared work buffers,
before it reserves each conversation's private memory. A request can
fail at this point if the cache and reserve no longer fit.
Resizing an existing model reloads it. Check its `in-use` count first.

On load the GPU helper compares F32, Q8_0 and MXFP4 products with CPU
results before uploading the weights. It checks Q8 tiles across partial
and full batches, including a case where fusing two operations changes
the answer. A mixed-format projection group changes the row contents
between calls. Grouped experts run at one, three, ten, 13, 25 and 64 input
rows. Fixtures cover all four group widths, unaligned starts, small
exponents, odd block counts and each combination of tiled and plain
projections. They compare the entire device layout with a host packing,
including untouched bytes, and reject a partial view of a tiled table.
The helper checks both projections, the activation codes and scales,
and the weighted sum against the scalar path bit for bit. The
activation check compares Q8 codes and scales, including a block that
straddles a rounding midpoint. Recurrent fixtures compare all cells
and query results across capture, reset and restore. Attention fixtures
cover dense and sparse queries in one batch, equal scores across a long
prefix, a partial final group and a restored suffix. These tests exercise
operations that a short reference prompt can miss.

Next it compares every next-token score for exact numerical equality
after the beginning-of-sequence token, a second token when it fits, and
a fresh prefill of that prefix. A mismatch refuses this model. The
helper clears the check's history before serving a conversation. The
service also requires the pinned bytes to pass its usual integrity checks.

Inspect `ouro get inference.Model.v1.state/mistral-5-nano-preview --node ORG/NAME -o yaml`
and `ouro logs gpu --node ORG/NAME`. Check the digest against the
trial document, GPU placement, the requested context, and the model's
reported reasoning efforts. Compare the GPU and CPU check lines before
starting a trial. A successful load covers this short prefix. Long
conversations, operator decisions and latency need separate measurements.
