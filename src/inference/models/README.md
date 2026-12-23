# Models

The models a node may run, each pinned here in a folder named for its
Model document (`inference.Model.v1.configuration`), such as `llama3.2-3b/`, by its
`model.yaml`: the document, with its source URL and license in comments
above it. The node enforces nothing new: it already takes only the bytes a
Model document pins.

## The gates a model passes here

| # | Gate | A model passes when | Where | CI |
| --- | --- | --- | --- | --- |
| 1 | Provenance | It's pinned by SHA-256, with its source and license recorded (`model.yaml`), and the node takes no other bytes | `model.yaml`; xtask's `PUBLISHED`; the inference plugin's fetch | every change to inference |
| 2 | Loads | Its tensor types, tokenizer and chat format are supported, and on each target board it fits in memory with its context | `gguf`, the plugin's `inference.Model.v1.state` | nightly; the board |
| 3 | Correct | Following a pinned llama.cpp's greedy text on a fixed set of prompts, it picks llama.cpp's token at every step, but for near ties (under 0.5 logits apart, which the order of the arithmetic decides); on the GPU its logits match the CPU's (`gpu check`) | `cargo xtask models --check <model>` (`make qualify`); `cuda/gpu` | nightly; the board |

What a program that runs on a model asks of it beyond these, such as an
agent's judgment, its form under a grammar, its budget and its resistance
to prompt injection, that program's own repository gates and records.
