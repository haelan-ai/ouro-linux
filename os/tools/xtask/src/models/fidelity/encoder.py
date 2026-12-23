# SPDX-License-Identifier: MPL-2.0
"""Produce a local BERT reference and conversion inputs. No network calls."""
import hashlib
import importlib.metadata
import json
import os
from pathlib import Path
import struct
import sys


# BAAI/bge-small-en-v1.5, revision 5c38ec7c405ec4b44b94cc5a9bb96e735b38267a.
FILES = {
    "config.json": "094f8e891b932f2000c92cfc663bac4c62069f5d8af5b5278c4306aef3084750",
    "tokenizer.json": "d241a60d5e8f04cc1b2b3e9ef7a4921b27bf526d9f6050ab90f9267a1f9e5c66",
    "tokenizer_config.json": "9261e7d79b44c8195c1cada2b453e55b00aeb81e907a6664974b4d7776172ab3",
    "special_tokens_map.json": "b6d346be366a7d1d48332dbc9fdf3bf8960b5d879522b7799ddba59e76237ee3",
    "vocab.txt": "07eced375cec144d27c900241f3e339478dec958f92fddbc551f295c992038a3",
    "model.safetensors": "3c9f31665447c8911517620762200d2245a2518d6e7208acc78cd9db317e21ad",
}

# Include a complete 512-token sequence, partial WordPiece matches, unknown
# words, adjacent added tokens, punctuation, accents, CJK and cleaned controls.
CASES = [
    "",
    "The greenhouse needs water.",
    "Where did the gardener put the orchids?",
    "An uninterruptible power supply.",
    "DNS: 1.1.1.1/32 via eth0\n\tlookup failed!",
    "Café CAFÉ cafe\u0301 — Αθήνα, 中文, 안녕!",
    "One[MASK]two [CLS] [SEP] [PAD] [UNK]",
    "A\x00b\ufffdC\u00a0! 🪴",
    "x" * 101 + " word",
    "Represent this sentence for searching relevant passages: who owns the notes?",
    "test " * 510,
]


def prepare(source, out):
    # Isolate the verified files from extra modules or tokenizer overrides.
    for name, digest in FILES.items():
        data = (source / name).read_bytes()
        if hashlib.sha256(data).hexdigest() != digest:
            raise ValueError(f"wrong BGE input: {name}")
        (out / name).write_bytes(data)
    # Expose the safe tensor ranges to the existing Rust GGUF writer.
    # CLS uses the final hidden state, bypassing BERT's optional pooler.
    with (out / "model.safetensors").open("rb") as f:
        length, = struct.unpack("<Q", f.read(8))
        tables = json.loads(f.read(length))
    with (out / "tensors.tsv").open("w", encoding="ascii") as manifest:
        for name, t in sorted(tables.items()):
            if name in ("__metadata__", "embeddings.position_ids",
                        "pooler.dense.weight", "pooler.dense.bias"):
                continue
            if t["dtype"] != "F32":
                raise ValueError(name)
            start, end = (8 + length + v for v in t["data_offsets"])
            print(name, start, end, *reversed(t["shape"]), sep="\t", file=manifest)


def normalization(tokenizer, out):
    # Compile this tokenizer's context-free BertNormalizer + BertPreTokenizer
    # into scalar ranges. Sentinels preserve leading and trailing boundaries.
    # This table is a property of the model, independent of the test inputs.
    norm = tokenizer.backend_tokenizer.normalizer.normalize_str
    split = tokenizer.backend_tokenizer.pre_tokenizer.pre_tokenize_str
    ranges = []
    for code in range(0x110000):
        if 0xD800 <= code <= 0xDFFF:
            continue
        c = chr(code)
        parts = split("a" + norm(c) + "a")
        cleaned = " ".join(word for word, _ in parts)[1:-1]
        if cleaned == c:
            continue
        rule = "+" if cleaned == " " + c + " " else "=" + cleaned
        if ranges and ranges[-1][1] + 1 == code and ranges[-1][2] == rule:
            ranges[-1][1] = code
        else:
            ranges.append([code, code, rule])
    with (out / "normalization").open("w", encoding="utf-8") as table:
        for first, last, rule in ranges:
            print(first, last, rule, sep=":", file=table)


def reference(out):
    import torch
    from transformers import AutoModel, AutoTokenizer
    torch.set_num_threads(1)
    tokenizer = AutoTokenizer.from_pretrained(out, local_files_only=True, use_fast=True)
    normalization(tokenizer, out)
    model = AutoModel.from_pretrained(out, local_files_only=True, use_safetensors=True,
                                     attn_implementation="eager").eval()
    with torch.inference_mode(), (out / "trace").open("wb") as trace:
        trace.write(b"BGE1" + struct.pack("<I", len(CASES)))
        for text in CASES:
            inputs = tokenizer(text, return_tensors="pt", truncation=False)
            states = model(**inputs, output_hidden_states=True).hidden_states
            vector = torch.nn.functional.normalize(states[-1][:, 0], dim=1)
            data = text.encode()
            ids = inputs["input_ids"].numpy().astype("<u4")
            trace.write(struct.pack("<III", len(data), ids.size, len(states)))
            trace.write(data)
            trace.write(ids.tobytes())
            for state in (*states, vector):
                trace.write(state.numpy().astype("<f4").tobytes())


if __name__ == "__main__":
    os.environ["HF_HUB_OFFLINE"] = "1"
    os.environ["TRANSFORMERS_OFFLINE"] = "1"
    for dep in Path(__file__).with_suffix(".txt").read_text().splitlines():
        package, version = dep.split("==")
        if importlib.metadata.version(package) != version:
            raise ValueError(f"expected {dep}")
    source, output = map(Path, sys.argv[1:])
    prepare(source, output)
    reference(output)
