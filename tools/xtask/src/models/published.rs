// SPDX-License-Identifier: MPL-2.0

/// Published GGUF files, by the name `cargo xtask models <name>` takes:
/// each at the repository commit it was read at, with its SHA-256.
pub const PUBLISHED: [(&str, &str, &str); 7] = [
    (
        "smollm2-135m",
        "https://huggingface.co/bartowski/SmolLM2-135M-Instruct-GGUF/resolve/09816acd5d99df7be770d85ea30822623dab342c/SmolLM2-135M-Instruct-Q8_0.gguf",
        "5a1395716f7913741cc51d98581b9b1228d80987a9f7d3664106742eb06bba83",
    ),
    (
        "smollm2-1.7b",
        "https://huggingface.co/bartowski/SmolLM2-1.7B-Instruct-GGUF/resolve/1f03464768bfcc0319fc50da8ff5fb20b6417ba2/SmolLM2-1.7B-Instruct-Q8_0.gguf",
        "0c6e8955788b1253f418c354a4bdc4cf507b8cfe49c48bb10c7c58ae713cfa2a",
    ),
    (
        "llama3.2-1b",
        "https://huggingface.co/bartowski/Llama-3.2-1B-Instruct-GGUF/resolve/067b946cf014b7c697f3654f621d577a3e3afd1c/Llama-3.2-1B-Instruct-Q4_K_M.gguf",
        "6f85a640a97cf2bf5b8e764087b1e83da0fdb51d7c9fab7d0fece9385611df83",
    ),
    (
        "llama3.2-3b",
        "https://huggingface.co/bartowski/Llama-3.2-3B-Instruct-GGUF/resolve/5ab33fa94d1d04e903623ae72c95d1696f09f9e8/Llama-3.2-3B-Instruct-Q4_K_M.gguf",
        "6c1a2b41161032677be168d354123594c0e6e67d2b9227c84f296ad037c728ff",
    ),
    (
        "qwen3-8b",
        "https://huggingface.co/Qwen/Qwen3-8B-GGUF/resolve/7c41481f57cb95916b40956ab2f0b139b296d974/Qwen3-8B-Q4_K_M.gguf",
        "d98cdcbd03e17ce47681435b5150e34c1417f50b5c0019dd560e4882c5745785",
    ),
    (
        "qwen3-4b",
        "https://huggingface.co/Qwen/Qwen3-4B-GGUF/resolve/bc640142c66e1fdd12af0bd68f40445458f3869b/Qwen3-4B-Q4_K_M.gguf",
        "7485fe6f11af29433bc51cab58009521f205840f5b4ae3a32fa7f92e8534fdf5",
    ),
    (
        "qwen3-30b-a3b",
        "https://huggingface.co/Qwen/Qwen3-30B-A3B-GGUF/resolve/e4d4bafdfb96a411a163846265362aceb0b9c63a/Qwen3-30B-A3B-Q4_K_M.gguf",
        "0d003f6662faee786ed5da3e31b29c978de5ae5d275c8794c606a7f3c01aa8f5",
    ),
];

/// Published GGUF files split in parts, by name: each part's URL, at the
/// repository commit it was read at, and its SHA-256, the first part
/// first. The Spark runs the first.
pub const SPLIT: [(&str, [(&str, &str); 2]); 1] = [(
    "qwen4-35b-a3b",
    [
        (
            "https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/resolve/3260a77d6f04ad2a5b227b1915b6a1d148140fad/Q8_0/Qwen4-35B-A3B-Q8_0-00001-of-00002.gguf",
            "6c05843b3969dfe5cddd363859390cbd3c945442feee71928c03a15ac539ba04",
        ),
        (
            "https://huggingface.co/unsloth/Qwen4-35B-A3B-GGUF/resolve/3260a77d6f04ad2a5b227b1915b6a1d148140fad/Q8_0/Qwen4-35B-A3B-Q8_0-00002-of-00002.gguf",
            "537fac733dd303202d4d13e517fd27eb0726b4e6452a45ae6540fa5db067ba0e",
        ),
    ],
)];
