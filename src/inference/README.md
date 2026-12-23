# Running a model

Begin with [the service](service/src/main.rs). A request reaches a program
on the node. The model it names can be large enough that choosing where
to perform each operation matters.

Follow [the model description](models/) to [the file reader](lib/gguf/),
[the tokenizer](lib/tokenizer/) and [the computation](lib/transformer/).
[Grammar](lib/grammar/) constrains generated output.
[The partition library](lib/models/) describes where models live.

For a machine with an accelerator, [the offload protocol](lib/offload/)
connects the service to [the GPU helper](cuda/gpu/). The helper uses
[the driver bindings](lib/cuda/) and ships in [the CUDA extension](cuda/).

The [gateway](gateway.rs) marks this responsibility's build boundary.
Boot and state must work without model execution. Run `make layers` from
the repository root to check the direction of those imports.
