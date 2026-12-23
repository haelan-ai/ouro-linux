# The inference service

A model can take a while to load. A person who asks for a model needs to
know both that the machine accepted the request and whether the model is
ready for a generation. Those questions have separate answers.

Start with [the declaration](declaration.yaml). Then follow [the service](src/main.rs)
from the configuration for a model to the reported state. It finds the
models partition through storage records, checks the requested file and
prepares the model. A program asking for a generation can observe the
result independently.

For a [Qwen4 or Nano verification](../models/README.md#replaying-qwen4-or-nano-on-a-node),
the [declaration and result fields](src/verification.rs) bind one check to
its report. The [worker](src/verify.rs) uses the existing model and a free
conversation. It releases the disk lock before hashing and keeps the files
reserved against eviction. Ordinary generation can use the other seats.

## Reusing Nano's opening

The [seat protocol](../../state/store/proto/inference.proto) lets a client
offer the complete opening of a Nano prompt before sending the first turn.
The GPU service advertises this capability only when the loaded tokenizer
defines the expected controls. Older peers, other models and the ordinary
Chat and Generate calls keep their usual paths.

The [opening](../../state/store/src/client/prefix.rs) starts with the
beginning-of-sequence token, followed by system instructions, optional tool
descriptions and the model settings. It ends immediately before `[INST]`.
Only template controls delimit those sections. A caller should offer only
material it intends to reuse. The operator places observations, the question
and subsequent tool results outside that boundary.

On a miss the client feeds from position zero. The service checks the
incoming tokens against the offer and splits a batch if the opening ends
inside it. A rewind, mismatch or incomplete feed cancels capture. Once the
entire opening has run, the [decoder](../lib/transformer/src/nemochonk/prefix.rs)
can keep one in-memory copy of its token IDs, logits, recurrent state,
convolution history and attention rows. It checks the space for the
populated rows and fixed state after setting aside the GPU helper's 8 GiB
reserve and the full capacity promised to every seat. Insufficient space
skips capture. A replacement drops the previous copy. Unloading the model
discards it. No checkpoint is written to disk.

For a hit the [service](src/prefix.rs) requires a fresh seat on the same
loaded model, the same configured name, requester, permissions and grant,
and an exact match of every opening token. For a local operator, the
requester identifies the program's user on the node. The helper checks the
saved sequence again and copies it into the selected seat. Only an exact
acknowledgement lets the client skip any tokens. Each seat processes its
own remaining input, including the first user turn.

The small decoder test compares restored logits and several continuations
with a fresh replay. The service tests exercise changed callers, failed
captures and a boundary inside a batch. Set `NANO_GGUF` to also exercise
the tokenizer against the model header.

## Why model execution lives here

The node needs working storage to load a model. Storage must be able to
open even when a model is missing. [The dependency rules](../../../docs/04-dependencies.md)
keep that direction explicit in the build. The [inference guide](../README.md)
shows how computation can move to a GPU helper.
