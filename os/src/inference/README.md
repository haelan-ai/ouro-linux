# Running a model

Begin with [the service](service/src/main.rs). A request reaches a program
on the node. The model it names can be large enough that choosing where
to perform each operation matters.

Follow [the model description](models/) to [the file reader](lib/gguf/),
[the tokenizer](lib/tokenizer/) and [the computation](lib/transformer/).
[Grammar](lib/grammar/) constrains generated output.
[The partition library](lib/models/) describes where models live.

For text embeddings, see [running and checking an encoder](models/encoder.md).
The same service can host a CPU encoder and a decoder. Each describes its
operation in model state and requires its own permission.

Use [`ouro inference verify`](models/README.md#replaying-qwen4-or-nano-on-a-node)
to compare Qwen4 or Nano on the CPU and GPU against a reusable reference trace.

For a machine with an accelerator, [the offload protocol](lib/offload/)
connects the service to [the GPU helper](cuda/gpu/). The helper uses
[the driver bindings](lib/cuda/) and ships in [the CUDA extension](cuda/).

The [gateway](gateway.rs) marks this responsibility's build boundary.
Boot and state must work without model execution. Run `make layers` from
`os/` to check the direction of those imports.

## Which reasoning settings can a client request?

Two callers can use the same loaded weights and ask for different reasoning
effort. The model state advertises the preferences recognized by the
[template adapter](lib/tokenizer/src/effort.rs). Inspect the
`reasoning-efforts` field with `ouro get inference.Model.v1.state -o yaml`.
For a supported tagged tool template the field reads `off,low,high,xhigh`.
The [Nano text template](models/README.md#mistral-5-nano-preview)
advertises `low,high,xhigh`. Its settings spell the last value `max`.
It has no `off` option. Plain chat uses high effort for that template.
A model name or the presence of a thinking token alone tells us too little.
The field is absent when the adapter cannot establish support.

The preference belongs to a conversation. The client checks the template
when it opens a seat, since the model at that name can change after reading
the state. A preference describes the requested mode. It guarantees neither
a token count nor the quality of an answer.

## How much can a conversation hold?

A model reads tokens. A conversation uses the same window for its opening
instructions, prior turns, the latest question and the tokens it generates.
If the prompt occupies 12,000 of 16,384 positions, at most 4,384 remain
for deliberation and the reply together. Rebuilding a shorter prompt can
free positions. Only loading a different capacity can enlarge the window.

Start with the [Model document](service/src/main.rs) for the file you
want to serve. Omit `spec.context` to have the node choose a capacity.
To request a particular number of tokens, add these fields under `spec`
in the complete document, keeping its name and file details. For example,
two conversations can each request 20,000 positions.

```yaml
  conversations: 2
  context: 20000
```

An explicit count must be a positive integer that fits in the 32-bit
position field. Admission checks its form. Only the loader can check the
file and device. Changing the setting reloads that model name. Two names
can share loaded weights only when their capacity policies agree.
Check what actually loaded before sending a request.

```sh
ouro get inference.Model.v1.state -o yaml
```

Look for `phase: loaded`, then read `context`, `conversations` and
`placement`. When the count cannot fit, check the failure reason and
reduce the requested size or omit it. Pin `placement: gpu` when the GPU
is required. Otherwise the service can try the CPU.

The [cache calculation](lib/transformer/src/context.rs) searches for the
largest count that fits the model file, the backend and a memory budget
divided across the requested conversations. It counts keys, values,
scores, and for a hybrid model the index, recurrent state and checkpoints.
The CPU budgets half of Linux's available memory after loading the file.
The GPU measures free memory after uploading the weights. It leaves
8 GiB for other work, or half of free memory if that is smaller and only
one conversation was requested. These are allocation estimates. Other
work can consume memory between the measurement and the allocation.

The [Lean model](../../proofs/Context.lean) proves that the search finds
the largest fitting count when smaller windows never cost more, and that
a successful explicit request keeps the requested size. The Rust tests
check block rounding, multiple conversations and the last position of a
real, small CPU transformer.

## How does Nano process a long prompt?

The [decoder](lib/transformer/src/nemochonk/batch.rs) processes up to
64 consecutive tokens at each layer. Independent projections share a
matrix. Recurrent updates follow token order. A batch can write all its
attention keys and values at once. A query can only see its own position
and earlier ones. Only the last position of a feed needs a prediction.

Each token chooses its experts independently. The [GPU helper](cuda/gpu/src/nano.rs)
groups jobs by expert and carries the original token and rank with
each job. The tiled product launches one grid for each occupied group
width, from eight jobs down to one. The helper skips empty grids.
The [activation kernel](cuda/gpu/src/activation.rs) applies the smooth
limit and Q8 conversion on the device. The down projections use the
same schedule and write to the original slots. The GPU folds these
in rank order, with a separate
multiply and add, and returns one sum per token. For 64 tokens selecting
ten experts each, this replaces 1,280 individual expert matrix launches
with at most eight projection grids. Activation, any rounding repairs, and the
weighted mix are separate operations.

### Which operations can another architecture use?

Each operation describes its inputs independently of the model file.
The decoder supplies the dimensions and chooses operations that match
the architecture's arithmetic.

* [Indexed multi-query attention](lib/transformer/src/attention.rs)
  takes projected queries, shared keys and values, normalized index keys
  and the index queries and weights for the sparse suffix. Each query
  sees exactly the prefix ending at its own position. The
  [GPU](cuda/gpu/src/attention.rs) ranks visible keys by score, breaks
  ties in favor of earlier positions and gathers selected values in
  chronological order. Dots and value reductions keep the scalar
  16-lane order. Softmax adds groups of four in order using a double
  precision accumulator. A row outside the vector exponential's domain
  goes through scalar softmax before the value reduction.
* [Recurrent memory](lib/transformer/src/recurrent.rs) takes the decay,
  corrections and query in order. One [device update](cuda/gpu/src/recurrent.rs)
  owns eight rows per block and 128 cells per row. The caller specifies
  the number of heads, rows and corrections. The kernel keeps each row
  in registers for up to 64 tokens. For each token it applies decay,
  then every correction, then reads the query before the next decay.
  Nano supplies three corrections. The Rust decoder computes the
  convolution, normalization, gates and decay.
* Dense and routed layers share the smooth positive square and Q8_0
  conversion. The device encloses the smooth limit between two rounding
  bounds. If their binary32 results differ, the host recomputes all 32
  values and the Q8 scale for that block before the next projection.
  This assumes a relative error of at most `2^-45` in the host's
  binary64 `tanh`. The [numerical argument](cuda/gpu/src/activation.rs)
  states the assumptions. The scheduling proofs do not establish this
  library bound.

### Which products can share work?

The [ordered GPU products](cuda/gpu/src/ordered.rs) select work by
weight format, shape and routing. A decoder can use them when its
reference uses the [same arithmetic](lib/transformer/src/product.rs).
Nano is the first caller. Other decoders keep their current reductions.

* For one through seven inputs, a packed Q8_0 product uses four rows
  per warp and handles one input at a time. At eight or more inputs
  a warp processes two rows and up to 16 inputs together. Untiled
  matrices keep their existing kernels,
  including the scalar tail reduction for an odd block count.
* [Expert jobs](lib/transformer/src/routing.rs) carry their original
  token and rank in the slot number. A single sort groups jobs by expert.
  Within an expert the scheduler forms complete groups of eight, four,
  two and one. The up product reads the slot's token. The down product
  reads its individual activation. Both scatter back to the same slot,
  so the mix always reads ranks in the original order.
* A [projection group](lib/transformer/src/nemochonk/batch.rs) borrows
  one immutable batch. The GPU helper packs the rows once, then uploads
  once per representation. F32 needs the original values. Q8_0 and
  MXFP4 consume the same Q8 input bytes and scales. Reuse ends with
  the group, even if the next input has the same address and dimensions.
  For Nano's 32 recurrent and eight attention layers, the initial
  projections require 40 Q8 preparations per batch instead of 224.

#### Ordered Q8 products

The [loader](cuda/gpu/src/ordered.rs) packs only whole, disjoint
products. A decoder must exclude any tensor whose individual rows it
reads directly, such as the embedding. A Q8_0 matrix needs a 16-byte
aligned start, complete groups of eight rows and a multiple of 64
columns. Eight complete rows must fit in 48 KiB of shared memory.
The layout belongs to the device allocation. A mismatched or partial
view of packed storage fails before use.

Eight blocks of 32 weights occupy 272 bytes in both layouts. The eight
binary16 scales come first. Each group of four neighboring bytes in a
row sits beside the corresponding four in its second half. Two packed
signed dot instructions recover the original eight-product subtotal.
The warp keeps even and odd blocks in separate halves. It rounds the
scale product and the scaled integer separately, then adds to that
group's accumulator. Each half folds the four groups as
`(0 + 1) + (2 + 3)` before the two halves are added. Combining all 32
integers before scaling can change the last bit. See the
[rounding fixtures](lib/transformer/src/product.rs).

The [batch kernel](cuda/kernels.ptx) assigns one eight-row stripe to
four warps. Within each half-warp, four lanes work on one input.
Each lane visits four inputs spaced four tokens apart. One block
index per input addresses both its codes and its scale. The two
adjacent rows share that input, and their scales arrive in one
aligned word. Each lane carries eight running sums. The last tile
clamps missing reads to the final input so every lane participates
in the fold. Only a real token gets an output, written by the first
lane of its four-lane group in the even half.

#### Keeping projection results on the device

The [output planner](lib/transformer/src/reuse.rs) reserves consecutive
ranges of floats in existing device scratch. It checks the available
room before multiplying rows by jobs. Products using the same encoding
run together on one stream. A read returns all pending results, which
the caller splits back into the original matrix order. If the next
matrix would exceed capacity, the helper reads the completed prefix
and starts at zero. An individual result too large for scratch fails.
No pending range survives the call.

The [backend](lib/transformer/src/nemochonk/cpu.rs) can also return the
sum of a dense branch and an independent projection. The [GPU helper](cuda/gpu/src/nano.rs)
finishes the dense branch in the first range, projects into the adjacent
range, adds the second into the first with one binary32 addition per
element and reads only the sum. When two results cannot fit together,
the decoder uses separate products and adds in the same order. An error
after submission is returned to the caller. Other backends can decline
the combined operation. Neither operation changes the model format,
memory reservation or checkpoint contents.

#### Causal batches and immutable coefficients

The resident backend keeps one immutable F32 slice per validated
coefficient range. Embedding rows bypass that cache. The streaming
reader still releases coefficients after use. A model shares scratch
across calls, while each conversation owns its last three input rows
and recurrent cells. The [convolution](lib/transformer/src/recurrent/prepare.rs)
visits the available taps from oldest to newest, including across a
batch boundary. [SiLU](lib/transformer/src/ordered.rs) checks 64 independent
values at a time. A block with an exceptional input and the remaining
tail take the scalar path. The [extension builder](../../tools/xtask/src/extensions.rs)
optimizes the Rust GPU helper and its transformer for throughput. On
ARM64 this lets the compiler evaluate four lanes at once with fused
multiply-add and division. The reference polynomial, direction scales
and normalization order stay the same.

The [decoder](lib/transformer/src/nemochonk/batch.rs) prepares one
sequence of steps for each recurrent layer. The GPU reads the packed
inputs once and returns all the query rows in one copy. On a 512-token
prompt with 32 recurrent layers that means 256 submissions instead of
16,384. The projection results still return to the host for preparation.
Batching reduces submissions without reducing the number of input values.
The shared [CUDA buffer](lib/cuda/src/lib.rs) copies little-endian
floats directly from their borrowed slice on all decoder paths.

Only a complete readback makes the state live. A failed operation
invalidates the sequence before reuse. Checkpoints include the causal
history and memory together. The [proofs](../../proofs/README.md)
cover the layout and sequence order. Device checks compare the actual
bytes, queries and state cells against the scalar implementation.

#### Routed MXFP4 products

The caller supplies disjoint tables of experts. The helper checks that the
table fits its allocation and has the declared number of matrices. Tiling
requires a 32-byte aligned start, a multiple of eight rows and a multiple
of 128 columns. Eight complete rows must fit in 48 KiB of shared memory,
and the stripe count must fit the grid. Each projection qualifies separately.
Plain tables can use the previous pair and single kernels, including a
single leftover job. Tiled bytes are bound to their device allocation,
type, range and shape. A partial or mismatched view is refused.

After upload, one block stages eight complete rows before any thread
writes them back. Each 8 × 128 tile uses exactly 544 bytes, the size of
32 GGUF blocks. The first 32 bytes hold the exponents. The remaining
512 hold four sets of 32 words. Each word collects the low nibbles of
four bytes followed by their high nibbles. This rearrangement needs no
second copy of the model and leaves the verified source file unchanged.

One warp computes eight rows. Four lanes per row decode the signed
E2M1 half units once and share them across all jobs in that group.
Each lane uses two signed four-byte dot products. The 32-element sum
has magnitude at most 49,152 and is exactly representable in binary32.
Only integer work changes order. For each job the kernel rounds the
scale product and the scaled dot separately, adds adjacent blocks,
then accumulates the pairs in order. Even a single job uses this layout.
The [proofs](../../proofs/README.md) describe the indexing, arithmetic
and schedule. The [device checks](models/README.md) exercise the actual
instructions before a model can serve.

### Where did the time go?

Run `ouro logs gpu --node ORG/NAME`. Nano reports exclusive elapsed
milliseconds for each prompt feed and samples the first token of each
64-token decode interval. The [stage clock](lib/transformer/src/timing.rs)
includes host computation, transfers and waits for device results.
Entering a nested stage pauses its caller. For example, `memory update`
measures the device operation and transfers separately from the rest
of `recurrence`. Stage timings stop before sampling and reply encoding.
Compare equal token counts, context lengths and prefix reuse. Elapsed
prompt time and generation rate answer different questions.

The `dense sum` interval includes both branches and their final read.
When comparing with a build that reads each result separately, sum
`dense`, `projections` and `dense sum` per request. Moving the final
wait can change the individual timers even when the same work is done.

In a Spark comparison with the same Nano weights, 25,312-token context
and 64-token batches, the 512-token prompt median fell from 6.58 to
4.88 seconds. A second set measured 4.91 seconds. Recurrence together
with the memory update fell from 2.00 to 0.65 seconds on average.
Projection time rose from 1.61 to 1.74 seconds. The 32 individual calls
improved from 11.05 to 15.33 tokens per second. Each set used one warmup
and three measured runs. All changes ran together, so compare the short
and long Q8 paths separately before attributing a gain to packing.

On the same Spark, the batch kernel that pairs rows and shares inputs
used 40 registers per thread, down from 96. With this kernel and the
grouped reads and sums on the device, the projection and dense stages
together averaged 1.209 and 1.245 seconds per 512-token prompt in two
sets, down from 2.372 seconds on a fresh baseline. Each set used the
same warmup and sample count.

| Nano workload | Baseline median | New median | Repeat median |
| --- | ---: | ---: | ---: |
| 512 prompt tokens | 5.006 s | 3.655 s | 3.758 s |
| 32 single-token calls | 2.210 s | 2.048 s | 1.994 s |
| Keep 128 tokens and replace 384 | 3.613 s | 2.741 s | 2.816 s |
| Complete run | 10.781 s | 8.454 s | 8.587 s |

The complete median uses each run's own total. All 128 predictions
matched the independent llama.cpp CPU trace with zero reported logit
error. All 35 full score vectors matched the previous release, and a
rewind matched a fresh prompt bit for bit. These measurements cover
Nano on this workload. The three changes were measured together.

A new operator conversation can reuse an [exact opening](service/README.md#reusing-nanos-opening).
Only an acknowledged restore advances the new seat. An ordinary miss
processes the same input from the beginning. The operator can report
confirmed prompt tokens between batches, independently of total context
occupancy. The same cancellation boundary applies with and without progress.

Each GPU conversation owns its attention history and recurrent cells.
A checkpoint copies only populated history and the current cells. A
failed capture leaves the live sequence alone. A failed restore clears
the affected seat so a later call cannot read a partly restored prefix.
The [proofs](../../proofs/README.md) cover the schedule and ownership.
The [Spark checks](models/README.md#testing-on-a-spark) exercise the
actual device arithmetic.

## How does Nano handle a changed prompt?

The [NemoChonk decoder](lib/transformer/src/nemochonk/cpu.rs) shares
weights across conversations. Each conversation keeps its tokens,
recurrent state, attention keys and values, selection index and last
logits. An append continues from the saved state. A request for the same
last token can reuse the logits, for example when a client wants the
entire probability distribution.

A recurrent update can depend on every earlier token. When a suffix
changes, the GPU helper looks for the longest [checkpoint](lib/transformer/src/nemochonk/prefix.rs)
owned by this conversation whose token IDs match the retained prefix
exactly. It restores attention, convolution and recurrent state together,
replays any gap and processes the new suffix. For example, retaining
150 tokens with a checkpoint at 128 requires replaying 22. The helper
discards later checkpoints. A miss or failed copy resets every layer
and replays the retained prefix from zero. A failed calculation clears
the affected conversation.

The helper can save a checkpoint when a completed feed crosses a power
of two starting at one full batch. Only populated rows are copied. A
capture must leave the 8 GiB safety margin and the full reservations
for all seats intact. A failed capture skips that opportunity. Growing
the seat pool releases optional rewind checkpoints first. A reset or
restoring a service-authorized opening clears that seat's rewind history.
The service's separate opening cache still checks caller and grant.
In the stage log, `checkpoint` measures a capture attempt,
`checkpoint restore` measures a copy and `checkpoint miss` marks a
failed copy. The absence of a saved prefix needs no copy.

With GPU placement the [helper](cuda/gpu/src/nano.rs) keeps the file on the
device and computes matrix products there. Both backends use the same
[Q8_0 input conversion](lib/transformer/src/product.rs) for Nano's Q8_0
and MXFP4 weights. Each group of 32 uses the unrounded scale to encode
signed bytes with ties to even. The product uses the scale rounded to
binary16. A difference in rounding can change which experts run.

The Rust product and the [GPU kernel](cuda/kernels.ptx) also agree on
the order of operations. F32 accumulates into 16 lanes, Q8_0 keeps even
and odd blocks separate, and MXFP4 adds the scaled products in pairs.
The kernel check exercises two pairs with and without a final unpaired
block. Agreement on these products is only one check. The independent
reference still needs to agree across a complete sequence of predictions.

The Rust decoder computes routing on the host. Dense, shared and routed feed-forward layers
apply a smooth limit before squaring the positive part. For example,
an input of 16 gives `(16 × tanh(1))²`, about 148.49.

Before a recurrent update, each query and key vector is
divided by `sqrt(sum(x²) + 1e-6)`. The addition inside the square root
keeps very small inputs weak. For example, a vector of length 0.001
has length about 0.707 after normalization. Prefill processes tokens
in order and skips the output projection on intermediate tokens of
each batch. A long rewind can be expensive. See the
[qualification procedure](models/README.md#testing-on-a-spark) before
timing a new model on a board.

## How much conversation fits on the GPU?

A model with a 16,384-token context must be able to process the last
token as well as the first. For each query head, the hybrid model's
[`attention_kept` kernel](cuda/kernels.ptx) uses one four-byte score per
position in the conversation. The last token needs 65,536 dynamic bytes
of shared memory per thread block. The kernel also uses a fixed amount
of shared memory for its sums.

The [GPU helper](cuda/gpu/src/hybrid.rs) checks the full context before
uploading model weights. The [driver bindings](lib/cuda/src/lib.rs)
read the compiled kernel's fixed allocation and its current dynamic
allowance. When more space is needed, they request it within the device's
[opt-in limit](https://docs.nvidia.com/cuda/archive/13.0.0/cuda-driver-api/group__CUDA__EXEC.html)
and read back the grant. The grant bounds automatic sizing. The helper
refuses an explicit context above the grant and reports how many positions
fit. Both a batch of
input tokens and an individual generated token use this same kernel.

Run `cargo test -p cuda --test shared` from `os/` to check
the [sizing decision](lib/cuda/tests/shared.rs) without a GPU. On the
node, `ouro logs gpu` shows the [startup check](cuda/gpu/src/check/hybrid.rs)
for `attention_kept`. It tests the last position granted by the device by
giving only that position a nonzero value and checking its contribution
to the output.
The helper also reports the kernel, grid, threads per block and dynamic
shared bytes when a launch returns an error. A driver can report earlier
asynchronous failures at that point, so those details identify where the
error surfaced.
