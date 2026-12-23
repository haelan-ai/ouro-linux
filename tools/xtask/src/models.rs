// SPDX-License-Identifier: MPL-2.0

//! Models, fetched once into `target/models` and checked against pinned
//! SHA-256s: the test model, llama2.c's 15M-parameter TinyStories model
//! and the tokenizer it was trained with, written as GGUF the way llama.cpp
//! lays out a Llama model, so the transformer reads it as it will read any
//! other; and published models by name, to run on a node.

use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
};

use gguf::{Data, Type, Value};

use crate::{Result, root};

/// The model, from llama2.c's release.
const MODEL: (&str, &str) = (
    "https://huggingface.co/karpathy/tinyllamas/resolve/main/stories15M.bin",
    "cd590644d963867a2b6e5a1107f51fad663c41d79c149fbecbbb1f95fa81f49a",
);

/// Its tokenizer: Llama 2's sentencepiece vocabulary, in llama2.c's format,
/// at the commit it was read at.
const TOKENIZER: (&str, &str) = (
    "https://raw.githubusercontent.com/karpathy/llama2.c/350e04fe35433e6d2941dce5a1f53308f87058eb/tokenizer.bin",
    "50a52ef822ee9e83de5ce9d0be0a025a773d019437f58b5ff9dcafb063ece361",
);

mod published;
pub use published::{PUBLISHED, SPLIT};

/// The `inference.Model.v1.configuration` document for the published model `name`, as
/// a node fetches it: its URL and SHA-256.
pub fn document(name: &str) -> Result<String> {
    if let Some((_, parts)) = SPLIT.iter().find(|(n, _)| *n == name) {
        let parts: String = parts
            .iter()
            .map(|(url, sha256)| format!("    - sha256: {sha256}\n      url: {url}\n"))
            .collect();
        return Ok(format!(
            "api:\n  namespace: inference\n  kind: Model\n  version: v1\n  facet: configuration\nspec:\n  name: {name}\n  parts:\n{parts}  placement: gpu\n"
        ));
    }
    let (_, url, sha256) = PUBLISHED
        .iter()
        .find(|(n, ..)| *n == name)
        .ok_or_else(|| format!("no model {name:?}"))?;
    Ok(format!(
        "api:\n  namespace: inference\n  kind: Model\n  version: v1\n  facet: configuration\nspec:\n  name: {name}\n  sha256: {sha256}\n  url: {url}\n"
    ))
}

/// The published model `name`, fetched if it isn't yet.
pub fn published(name: &str) -> Result<PathBuf> {
    let (_, url, sha256) = PUBLISHED.iter().find(|(n, ..)| *n == name).ok_or_else(|| {
        let names: Vec<&str> = PUBLISHED.iter().map(|(n, ..)| *n).collect();
        format!("no model {name:?}: {}", names.join(", "))
    })?;
    fs::create_dir_all(dir())?;
    let file = url.rsplit('/').next().unwrap_or(name);
    fetch((url, sha256), file)
}

pub fn dir() -> PathBuf {
    root().join("target/models")
}

/// The test model as GGUF, fetched and written if it isn't yet.
pub fn ready() -> Result<PathBuf> {
    let gguf = dir().join("stories15M.gguf");
    if gguf.exists() {
        return Ok(gguf);
    }
    fs::create_dir_all(dir())?;
    let model = fetch(MODEL, "stories15M.bin")?;
    let tokenizer = fetch(TOKENIZER, "tokenizer.bin")?;
    let partial = gguf.with_extension("partial");
    convert(&model, &tokenizer, &partial)?;
    fs::rename(&partial, &gguf)?;
    eprintln!("xtask: wrote {}", gguf.display());
    Ok(gguf)
}

/// Copy a QEMU test disk, seeding only the new copy with the cached
/// model. Print its hash for the driver that applies the Model document.
pub fn test_copy(source: &Path, copy: &Path) -> Result {
    let model = dir().join("stories15M.gguf");
    if !model.is_file() {
        return Err("the test model is missing; run make models first".into());
    }
    let (partition, hash) = partition_of(&model, source.metadata()?.len())?;
    // Never open an existing disk for writing, including the original.
    let mut output = fs::File::create_new(copy)?;
    std::io::copy(&mut fs::File::open(source)?, &mut output)?;
    drop(output);
    layout::write_models(copy, &partition)?;
    println!("{hash}");
    Ok(())
}

/// The models partition as `cargo xtask run` installs it: the test model,
/// under its SHA-256, which it returns too, in hex, for config to name.
pub fn partition() -> Result<(Vec<u8>, String)> {
    partition_of(&ready()?, crate::scenarios::TEST_DISK_SIZE)
}

/// The `models` partition of a QEMU node's disk of `disk_size` bytes,
/// holding the GGUF file at `gguf`, and that file's SHA-256.
pub fn partition_of(gguf: &Path, disk_size: u64) -> Result<(Vec<u8>, String)> {
    let sha256 = sha256(gguf)?;
    let bytes = fs::read(gguf)?;
    let mut image = std::io::Cursor::new(vec![0; 2 * models::SLOT]);
    let digest: Vec<u8> = (0..32)
        .map(|i| u8::from_str_radix(&sha256[2 * i..2 * i + 2], 16))
        .collect::<std::result::Result<_, _>>()?;
    models::add(
        &mut image,
        crate::image::board("qemu")?.1.layout.models_size(disk_size),
        digest.try_into().map_err(|_| "a SHA-256 is 32 bytes")?,
        bytes.len() as u64,
        &mut &bytes[..],
    )?;
    Ok((image.into_inner(), sha256))
}

/// What the test model writes after `prompt` in `tokens` tokens, choosing
/// the likeliest each time, run here on the host: what the node must send
/// back for the same request.
pub fn continuation(prompt: &str, tokens: usize) -> Result<Vec<u8>> {
    let file = fs::read(ready()?)?;
    let header = gguf::read(&file[..])?;
    let vocabulary = tokenizer::Tokenizer::new(&header)?;
    let mut model = transformer::Transformer::new(&header, file, 2048)?;
    let mut ids = vec![vocabulary.bos];
    ids.extend(vocabulary.encode(prompt));
    let given = ids.len();
    let mut text = Vec::new();
    for position in 0..given + tokens - 1 {
        let next = transformer::argmax(model.forward(ids[position], position));
        if position + 1 < given {
            continue;
        }
        if next == vocabulary.eos || next == vocabulary.bos {
            break;
        }
        text.extend(vocabulary.piece(next));
        ids.push(next);
    }
    Ok(text)
}

/// The reference a model's output is checked against (qualification's
/// gate 3, `src/inference/models/README.md`): llama.cpp's own image, pinned by digest,
/// build 13235 (commit 6790357d4).
const REFERENCE: &str = "ghcr.io/ggml-org/llama.cpp@sha256:d2010d6ef149d290c77039e3e91fb4731d236ed52aad093807a0c828de9a801a";

/// The prompts the check runs, as plain text, no chat around them.
const PROMPTS: [&str; 4] = [
    "The capital of France is",
    "Once upon a time",
    "def fibonacci(n):",
    "A router forwards a packet by",
];

/// How many tokens of each the check compares.
const CHECKED: usize = 32;

/// Checks the published model `name` chooses what llama.cpp chooses, the
/// likeliest token at each step, after each of `PROMPTS`, here on the
/// host. The two compute in different orders, so where two tokens are
/// nearly as likely either may win, and from there the texts part: so
/// it follows llama.cpp's text, a step at a time, and at each step where
/// ours would choose another token, takes how far ahead ours puts it, in
/// logits. Fails if any is `TIE` or more: not a near tie, but a different
/// answer.
pub fn check(name: &str) -> Result {
    check_file(&published(name)?, name)
}

/// `check` for the model file at `path`, called `name` in what it says.
pub fn check_file(path: &Path, name: &str) -> Result {
    let path = path.to_path_buf();
    let file = fs::read(&path)?;
    let header = gguf::read(&file[..])?;
    let vocabulary = tokenizer::Tokenizer::new(&header)?;
    let mut model = transformer::Transformer::new(&header, file, 2048)?;
    let mut worst: f32 = 0.0;
    for prompt in PROMPTS {
        let theirs = reference(&path, prompt)?;
        let start = |text: &str| {
            let mut ids = Vec::new();
            if vocabulary.add_bos {
                ids.push(vocabulary.bos);
            }
            ids.extend(vocabulary.encode(text));
            ids
        };
        let given = start(prompt);
        let ids = start(&format!("{prompt}{theirs}"));
        if !ids.starts_with(&given) {
            return Err(format!(
                "{prompt:?} and llama.cpp's text don't split where the prompt ends"
            )
            .into());
        }
        // Each prompt starts again at position 0, over the last one's keys
        // and values, which attention never reads past its position.
        let mut steps = 0;
        let mut parted = Vec::new();
        for position in 0..ids.len() - 1 {
            let logits = model.forward(ids[position], position);
            if position + 1 < given.len() {
                continue;
            }
            steps += 1;
            let ours = transformer::argmax(logits);
            let wanted = ids[position + 1];
            if ours != wanted {
                let ahead = logits[ours as usize] - logits[wanted as usize];
                worst = worst.max(ahead);
                parted.push(format!(
                    "step {}: {:?} over {:?} by {ahead:.3}",
                    position + 1 - given.len(),
                    String::from_utf8_lossy(&vocabulary.piece(ours)),
                    String::from_utf8_lossy(&vocabulary.piece(wanted)),
                ));
            }
        }
        eprintln!(
            "xtask: {name}: {prompt:?}: chose llama.cpp's token at {} of {steps} steps{}{}",
            steps - parted.len(),
            if parted.is_empty() {
                ""
            } else {
                "; elsewhere "
            },
            parted.join("; ")
        );
    }
    if worst < TIE {
        eprintln!(
            "xtask: {name} chooses what llama.cpp chooses, but for near ties (at most {worst:.3} apart)"
        );
        Ok(())
    } else {
        Err(format!(
            "{name} chose another token than llama.cpp by {worst:.3} logits, more than a near tie ({TIE})"
        )
        .into())
    }
}

/// How far apart, in logits, two tokens may be for either to count as the
/// likeliest: a near tie, which the order of the arithmetic decides.
const TIE: f32 = 0.5;

/// What llama.cpp writes after `prompt` with the model at `path`, greedy,
/// in its pinned image.
fn reference(path: &Path, prompt: &str) -> Result<String> {
    let dir = path.parent().ok_or("the model isn't in a folder")?;
    let file = path
        .file_name()
        .ok_or("the model has no name")?
        .to_string_lossy();
    let output = Command::new("docker")
        .args(["run", "--rm", "--platform", "linux/arm64", "-v"])
        .arg(format!("{}:/models:ro", dir.display()))
        .args(["--entrypoint", "/app/llama-completion", REFERENCE])
        .args(["-m", &format!("/models/{file}"), "-p", prompt])
        .args([
            "-n",
            &CHECKED.to_string(),
            "--temp",
            "0",
            "--top-k",
            "1",
            "--seed",
            "1",
        ])
        .args([
            "-c",
            "2048",
            "--no-display-prompt",
            "-no-cnv",
            "--simple-io",
            "--no-warmup",
            "-t",
            "4",
        ])
        .output()?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let said: Vec<&str> = stderr
            .lines()
            .filter(|line| {
                let line = line.to_lowercase();
                line.contains("error") || line.contains("fail") || line.contains("unknown")
            })
            .collect();
        return Err(format!(
            "llama.cpp ended with {}: {}",
            output.status,
            if said.is_empty() {
                stderr.lines().last().unwrap_or("").to_owned()
            } else {
                said.join("; ")
            }
        )
        .into());
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    Ok(text
        .trim_end_matches(" [end of text]")
        .trim_end_matches('\n')
        .to_owned())
}

/// A file's SHA-256 in hex, from the host's `shasum`.
pub fn sha256(path: &Path) -> Result<String> {
    let output = Command::new("shasum")
        .args(["-a", "256"])
        .arg(path)
        .output()?;
    let digest = String::from_utf8_lossy(&output.stdout);
    match digest.split_whitespace().next() {
        Some(hex) if hex.len() == 64 => Ok(hex.to_owned()),
        _ => Err(format!("shasum couldn't hash {}", path.display()).into()),
    }
}

/// Downloads `url` to `name` in the models folder, unless it's there, and
/// checks its SHA-256.
fn fetch((url, sha256): (&str, &str), name: &str) -> Result<PathBuf> {
    let path = dir().join(name);
    if !path.exists() {
        eprintln!("xtask: fetching {url}");
        let partial = path.with_extension("partial");
        let status = Command::new("curl")
            .args([
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--output",
            ])
            .arg(&partial)
            .arg(url)
            .status()?;
        if !status.success() {
            return Err(format!("fetching {url} failed").into());
        }
        fs::rename(&partial, &path)?;
    }
    if self::sha256(&path)? != sha256 {
        fs::remove_file(&path)?;
        return Err(format!("{name} isn't the file pinned ({sha256}); removed it").into());
    }
    Ok(path)
}

/// Writes llama2.c's model and tokenizer as one GGUF file of F32 tensors.
fn convert(model: &Path, tokenizer: &Path, out: &Path) -> Result<()> {
    let bytes = fs::read(model)?;
    let int = |i: usize| i32::from_le_bytes(bytes[i * 4..i * 4 + 4].try_into().unwrap());
    let [dim, hidden, layers, heads, kv_heads, vocab, context] = std::array::from_fn(int);
    // A negative vocabulary size says the output layer has its own weights.
    let shared = vocab > 0;
    let [dim, hidden, layers, heads, kv_heads, vocab, context] =
        [dim, hidden, layers, heads, kv_heads, vocab.abs(), context].map(|n| n as u64);
    let head = dim / heads;
    let kv = kv_heads * head;

    // The weights follow the header in this order, each layer's together.
    let mut at = 7 * 4;
    let mut take = |weights: u64| {
        let slice = &bytes[at..at + weights as usize * 4];
        at += slice.len();
        slice
    };
    let embedding = take(vocab * dim);
    let attention_norm = take(layers * dim);
    let q = take(layers * dim * dim);
    let k = take(layers * dim * kv);
    let v = take(layers * dim * kv);
    let o = take(layers * dim * dim);
    let ffn_norm = take(layers * dim);
    let gate = take(layers * hidden * dim);
    let down = take(layers * dim * hidden);
    let up = take(layers * hidden * dim);
    let output_norm = take(dim);
    // Rotary tables an older export kept, which the model recomputes.
    take(context * head);
    let output = (!shared).then(|| take(vocab * dim));

    // ggml's dimensions run fastest first: a matrix of rows of `n` inputs
    // is [n, rows], which is how llama2.c stores them, row by row.
    let per_layer: [(&str, &[u8], Vec<u64>); 9] = [
        ("attn_norm", attention_norm, vec![dim]),
        ("attn_q", q, vec![dim, dim]),
        ("attn_k", k, vec![dim, kv]),
        ("attn_v", v, vec![dim, kv]),
        ("attn_output", o, vec![dim, dim]),
        ("ffn_norm", ffn_norm, vec![dim]),
        ("ffn_gate", gate, vec![dim, hidden]),
        ("ffn_down", down, vec![hidden, dim]),
        ("ffn_up", up, vec![dim, hidden]),
    ];
    let names: Vec<Vec<String>> = (0..layers)
        .map(|l| {
            per_layer
                .iter()
                .map(|(t, ..)| format!("blk.{l}.{t}.weight"))
                .collect()
        })
        .collect();
    let embedding_shape = [dim, vocab];
    let output_norm_shape = [dim];
    let mut tensors = vec![Data {
        name: "token_embd.weight",
        dimensions: &embedding_shape,
        r#type: Type::F32,
        bytes: embedding,
    }];
    for (l, names) in names.iter().enumerate() {
        for ((_, all, dimensions), name) in per_layer.iter().zip(names) {
            let size = all.len() / layers as usize;
            tensors.push(Data {
                name,
                dimensions,
                r#type: Type::F32,
                bytes: &all[l * size..(l + 1) * size],
            });
        }
    }
    tensors.push(Data {
        name: "output_norm.weight",
        dimensions: &output_norm_shape,
        r#type: Type::F32,
        bytes: output_norm,
    });
    if let Some(output) = output {
        tensors.push(Data {
            name: "output.weight",
            dimensions: &embedding_shape,
            r#type: Type::F32,
            bytes: output,
        });
    }

    let (tokens, scores) = vocabulary(tokenizer, vocab as usize)?;
    // Sentencepiece's kinds: <unk> unknown, <s> and </s> control, then the
    // 256 byte tokens, then ordinary pieces.
    let kinds = (0..vocab)
        .map(|id| {
            Value::I32(match id {
                0 => 2,
                1 | 2 => 3,
                3..259 => 6,
                _ => 1,
            })
        })
        .collect();
    let key = |k: &str| format!("llama.{k}");
    let metadata = vec![
        ("general.architecture".into(), Value::String("llama".into())),
        ("general.name".into(), Value::String("stories15M".into())),
        (key("context_length"), Value::U32(context as u32)),
        (key("embedding_length"), Value::U32(dim as u32)),
        (key("block_count"), Value::U32(layers as u32)),
        (key("feed_forward_length"), Value::U32(hidden as u32)),
        (key("attention.head_count"), Value::U32(heads as u32)),
        (key("attention.head_count_kv"), Value::U32(kv_heads as u32)),
        (key("attention.layer_norm_rms_epsilon"), Value::F32(1e-5)),
        (key("rope.dimension_count"), Value::U32(head as u32)),
        (key("rope.freq_base"), Value::F32(10000.0)),
        ("tokenizer.ggml.model".into(), Value::String("llama".into())),
        ("tokenizer.ggml.tokens".into(), Value::Array(tokens)),
        ("tokenizer.ggml.scores".into(), Value::Array(scores)),
        ("tokenizer.ggml.token_type".into(), Value::Array(kinds)),
        ("tokenizer.ggml.unknown_token_id".into(), Value::U32(0)),
        ("tokenizer.ggml.bos_token_id".into(), Value::U32(1)),
        ("tokenizer.ggml.eos_token_id".into(), Value::U32(2)),
    ];
    gguf::write(fs::File::create(out)?, &metadata, &tensors)?;
    Ok(())
}

/// llama2.c's tokenizer: the longest piece's length, then each piece's
/// score, length and bytes. It wrote sentencepiece's `▁` as a space;
/// GGUF keeps the `▁`, as sentencepiece does.
fn vocabulary(path: &Path, size: usize) -> Result<(Vec<Value>, Vec<Value>)> {
    let mut file = fs::File::open(path)?;
    let mut word = [0u8; 4];
    file.read_exact(&mut word)?;
    let (mut tokens, mut scores) = (Vec::with_capacity(size), Vec::with_capacity(size));
    for _ in 0..size {
        file.read_exact(&mut word)?;
        scores.push(Value::F32(f32::from_le_bytes(word)));
        file.read_exact(&mut word)?;
        let mut piece = vec![0; u32::from_le_bytes(word) as usize];
        file.read_exact(&mut piece)?;
        let piece = String::from_utf8(piece).map_err(|_| "a token isn't UTF-8")?;
        tokens.push(Value::String(piece.replace(' ', "\u{2581}")));
    }
    Ok((tokens, scores))
}

/// A tiny mixture of experts, `target/models/experts.gguf`: Qwen3's
/// architecture with 8 experts, 2 chosen per token, random weights in
/// Q8_0, which the GPU runs, and the test model's tokenizer. It says
/// nothing sensible; it's for checking the GPU runs experts as the CPU
/// does, on a board too small for a real one.
pub fn experts() -> Result<PathBuf> {
    let stories = gguf::read(fs::File::open(ready()?)?)?;
    let vocab = stories
        .tensor("token_embd.weight")
        .and_then(|t| t.dimensions.get(1).copied())
        .ok_or("the test model has no embedding")?;
    let (e, heads, kv_heads, head, hidden, count, used, layers) =
        (64u64, 4u64, 2u64, 16u64, 64u64, 8u64, 2u64, 2u64);
    let (query, kv) = (heads * head, kv_heads * head);
    let mut seed = 1u32;
    let mut random = |n: u64| -> Vec<f32> {
        (0..n)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((seed >> 8) as f32 / (1 << 24) as f32) - 0.5
            })
            .collect()
    };
    // Each tensor: its name, dimensions, type and bytes.
    let mut tensors: Vec<(String, Vec<u64>, Type, Vec<u8>)> = Vec::new();
    let mut add = |name: String, dimensions: Vec<u64>, quantized: bool| {
        let values = random(dimensions.iter().product());
        let (r#type, bytes) = if quantized {
            (Type::Q8_0, q8_0(&values))
        } else {
            (
                Type::F32,
                values.iter().flat_map(|v| v.to_le_bytes()).collect(),
            )
        };
        tensors.push((name, dimensions, r#type, bytes));
    };
    add("token_embd.weight".into(), vec![e, vocab], true);
    for l in 0..layers {
        let name = |t: &str| format!("blk.{l}.{t}.weight");
        add(name("attn_norm"), vec![e], false);
        add(name("attn_q"), vec![e, query], true);
        add(name("attn_q_norm"), vec![head], false);
        add(name("attn_k"), vec![e, kv], true);
        add(name("attn_k_norm"), vec![head], false);
        add(name("attn_v"), vec![e, kv], true);
        add(name("attn_output"), vec![query, e], true);
        add(name("ffn_norm"), vec![e], false);
        add(name("ffn_gate_inp"), vec![e, count], false);
        add(name("ffn_gate_exps"), vec![e, hidden, count], true);
        add(name("ffn_up_exps"), vec![e, hidden, count], true);
        add(name("ffn_down_exps"), vec![hidden, e, count], true);
    }
    add("output_norm.weight".into(), vec![e], false);
    let key = |k: &str| format!("qwen3moe.{k}");
    let mut metadata = vec![
        (
            "general.architecture".into(),
            Value::String("qwen3moe".into()),
        ),
        ("general.name".into(), Value::String("experts".into())),
        (key("context_length"), Value::U32(256)),
        (key("embedding_length"), Value::U32(e as u32)),
        (key("block_count"), Value::U32(layers as u32)),
        (key("feed_forward_length"), Value::U32(hidden as u32)),
        (key("attention.head_count"), Value::U32(heads as u32)),
        (key("attention.head_count_kv"), Value::U32(kv_heads as u32)),
        (key("attention.key_length"), Value::U32(head as u32)),
        (key("attention.value_length"), Value::U32(head as u32)),
        (key("attention.layer_norm_rms_epsilon"), Value::F32(1e-6)),
        (key("rope.freq_base"), Value::F32(10000.0)),
        (key("expert_count"), Value::U32(count as u32)),
        (key("expert_used_count"), Value::U32(used as u32)),
        (key("expert_feed_forward_length"), Value::U32(hidden as u32)),
    ];
    metadata.extend(
        stories
            .metadata
            .iter()
            .filter(|(k, _)| k.starts_with("tokenizer."))
            .cloned(),
    );
    let data: Vec<Data> = tensors
        .iter()
        .map(|(name, dimensions, r#type, bytes)| Data {
            name,
            dimensions,
            r#type: *r#type,
            bytes,
        })
        .collect();
    let out = dir().join("experts.gguf");
    gguf::write(fs::File::create(&out)?, &metadata, &data)?;
    Ok(out)
}

/// A tiny hybrid, `target/models/hybrid.gguf`: Qwen4's architecture
/// (`qwen4exp`), two rounds of three Gated DeltaNet layers and a sparse
/// attention layer whose indexer keeps two blocks of four, four streams,
/// four experts with two chosen and a shared one, and an n-gram table, in
/// random weights, Q8_0 where the real file is, and the test model's
/// tokenizer. It says nothing sensible; it's for checking the CPU runs it
/// as llama.cpp does (`models --hybrid --check`), and the GPU as the CPU.
pub fn hybrid() -> Result<PathBuf> {
    // Its tokenizer, from the test model or the file `HYBRID_VOCABULARY`
    // names (only its header is read), such as a real Qwen4's.
    let stories = match std::env::var_os("HYBRID_VOCABULARY") {
        Some(path) => gguf::read(std::io::BufReader::new(fs::File::open(path)?))?,
        None => gguf::read(fs::File::open(ready()?)?)?,
    };
    let vocab = stories
        .tensor("token_embd.weight")
        .and_then(|t| t.dimensions.get(1).copied())
        .ok_or("the test model has no embedding")?;
    let eos = stories
        .get("tokenizer.ggml.eos_token_id")
        .and_then(Value::as_u64)
        .ok_or("the test model names no end of text")?;
    let (e, heads, kv_heads, head, rotated, layers) = (64u64, 4u64, 2u64, 32u64, 16u64, 8u64);
    let (streams, low) = (4u64, 32u64);
    let (k_heads, v_heads, state, kernel) = (2u64, 4u64, 32u64, 4u64);
    let (index_heads, index_width, keep, block) = (2u64, 32u64, 8u64, 4u64);
    let (count, used, hidden, shared) = (4u64, 2u64, 32u64, 32u64);
    // The n-gram rows of a token, together, are as wide as the embedding,
    // as llama.cpp sizes the layer that reads them.
    let (ple_layer, ngram, per_gram, width, ple_kernel) = (1u64, 3u64, 1u64, 32u64, 4u64);
    let vocabularies: Vec<u64> = vec![97, 101];
    let offsets: Vec<u64> = vocabularies
        .iter()
        .scan(0, |at, v| {
            let here = *at;
            *at += v;
            Some(here)
        })
        .collect();
    let rows: u64 = vocabularies.iter().sum();
    let multipliers: Vec<u64> = vec![23_703_573_157_769, 20_109_073_645_365, 8_052_911_324_071];
    let hc = streams * e;
    let qkv = 2 * k_heads * state + v_heads * state;
    let inner = v_heads * state;
    let ple_in = (ngram - 1) * per_gram * width;
    let full = |l: u64| (l + 1).is_multiple_of(4);
    let mut seed = 7u32;
    let mut random = |n: u64| -> Vec<f32> {
        (0..n)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((seed >> 8) as f32 / (1 << 24) as f32) - 0.5
            })
            .collect()
    };
    let mut tensors: Vec<(String, Vec<u64>, Type, Vec<u8>)> = Vec::new();
    let mut add = |name: String, dimensions: Vec<u64>, r#type: Type| {
        let mut values = random(dimensions.iter().product());
        // A decay, as -exp(A_log) is: below zero.
        if name.ends_with(".ssm_a") {
            for v in &mut values {
                *v = -(0.1 + v.abs());
            }
        }
        let bytes = match r#type {
            Type::Q8_0 => q8_0(&values),
            Type::F16 => values
                .iter()
                .flat_map(|v| gguf::to_half(*v).to_le_bytes())
                .collect(),
            Type::BF16 => values
                .iter()
                .flat_map(|v| ((v.to_bits() >> 16) as u16).to_le_bytes())
                .collect(),
            _ => values.iter().flat_map(|v| v.to_le_bytes()).collect(),
        };
        tensors.push((name, dimensions, r#type, bytes));
    };
    add("token_embd.weight".into(), vec![e, vocab], Type::Q8_0);
    add(
        "per_layer_token_embd.weight".into(),
        vec![width, rows],
        Type::Q8_0,
    );
    for l in 0..layers {
        let name = |t: &str| format!("blk.{l}.{t}");
        for mix in ["hc_attn", "hc_ffn"] {
            add(name(&format!("{mix}_norm.weight")), vec![hc], Type::F32);
            add(
                name(&format!("{mix}_down_inject.weight")),
                vec![hc, low + streams],
                Type::Q8_0,
            );
            add(name(&format!("{mix}_up.weight")), vec![low, hc], Type::Q8_0);
        }
        if full(l) {
            add(name("attn_q.weight"), vec![e, 2 * heads * head], Type::Q8_0);
            add(name("attn_k.weight"), vec![e, kv_heads * head], Type::Q8_0);
            add(name("attn_v.weight"), vec![e, kv_heads * head], Type::Q8_0);
            add(name("attn_q_norm.weight"), vec![head], Type::F32);
            add(name("attn_k_norm.weight"), vec![head], Type::F32);
            add(
                name("attn_output.weight"),
                vec![heads * head, e],
                Type::Q8_0,
            );
            add(
                name("indexer.q_proj.weight"),
                vec![e, index_heads * index_width],
                Type::BF16,
            );
            add(
                name("indexer.k_proj.weight"),
                vec![e, index_width],
                Type::BF16,
            );
            add(name("indexer.q_norm.weight"), vec![index_width], Type::F32);
            add(name("indexer.k_norm.weight"), vec![index_width], Type::F32);
        } else {
            add(
                name("attn_qkv_gate.weight"),
                vec![e, qkv + inner],
                Type::Q8_0,
            );
            add(name("ssm_conv1d.weight"), vec![kernel, qkv], Type::F32);
            add(
                name("ssm_beta_alpha.weight"),
                vec![e, 2 * v_heads],
                Type::Q8_0,
            );
            add(name("ssm_a"), vec![v_heads], Type::F32);
            add(name("ssm_dt.bias"), vec![v_heads], Type::F32);
            add(name("ssm_norm.weight"), vec![state], Type::F32);
            add(name("ssm_out.weight"), vec![inner, e], Type::Q8_0);
        }
        add(name("ffn_gate_inp.weight"), vec![e, count], Type::F32);
        add(
            name("ffn_gate_exps.weight"),
            vec![e, hidden, count],
            Type::Q8_0,
        );
        add(
            name("ffn_up_exps.weight"),
            vec![e, hidden, count],
            Type::Q8_0,
        );
        add(
            name("ffn_down_exps.weight"),
            vec![hidden, e, count],
            Type::Q8_0,
        );
        add(name("ffn_gate_inp_shexp.weight"), vec![e], Type::F32);
        add(name("ffn_gate_shexp.weight"), vec![e, shared], Type::Q8_0);
        add(name("ffn_up_shexp.weight"), vec![e, shared], Type::Q8_0);
        add(name("ffn_down_shexp.weight"), vec![shared, e], Type::Q8_0);
        if l == ple_layer {
            add(name("ple_key.weight"), vec![ple_in, hc], Type::Q8_0);
            add(name("ple_value.weight"), vec![ple_in, e], Type::Q8_0);
            for norm in ["ple_norm_key", "ple_norm_query", "ple_norm_conv"] {
                add(name(&format!("{norm}.weight")), vec![hc], Type::F32);
            }
            add(name("ple_conv1d.weight"), vec![ple_kernel, hc], Type::F16);
        }
    }
    add("output_hc_norm.weight".into(), vec![hc], Type::F32);
    add("output_hc_down.weight".into(), vec![hc, low], Type::Q8_0);
    add("output_hc_up.weight".into(), vec![low, hc], Type::Q8_0);
    add("output.weight".into(), vec![e, vocab], Type::Q8_0);
    let key = |k: &str| format!("qwen4exp.{k}");
    let u32s =
        |values: Vec<u64>| Value::Array(values.into_iter().map(|v| Value::U32(v as u32)).collect());
    let u64s = |values: &[u64]| Value::Array(values.iter().map(|&v| Value::U64(v)).collect());
    let mut metadata = vec![
        (
            "general.architecture".into(),
            Value::String("qwen4exp".into()),
        ),
        ("general.name".into(), Value::String("hybrid".into())),
        (key("block_count"), Value::U32(layers as u32)),
        (key("context_length"), Value::U32(256)),
        (key("embedding_length"), Value::U32(e as u32)),
        (key("attention.head_count"), Value::U32(heads as u32)),
        (key("attention.head_count_kv"), Value::U32(kv_heads as u32)),
        (key("rope.dimension_sections"), u32s(vec![3, 3, 2, 0])),
        (key("rope.freq_base"), Value::F32(10_000_000.0)),
        (key("attention.layer_norm_rms_epsilon"), Value::F32(1e-6)),
        (key("expert_count"), Value::U32(count as u32)),
        (key("expert_used_count"), Value::U32(used as u32)),
        (key("attention.key_length"), Value::U32(head as u32)),
        (key("attention.value_length"), Value::U32(head as u32)),
        (key("expert_feed_forward_length"), Value::U32(hidden as u32)),
        (
            key("expert_shared_feed_forward_length"),
            Value::U32(shared as u32),
        ),
        (key("nextn_predict_layers"), Value::U32(0)),
        (key("ssm.conv_kernel"), Value::U32(kernel as u32)),
        (key("ssm.state_size"), Value::U32(state as u32)),
        (key("ssm.group_count"), Value::U32(k_heads as u32)),
        (key("ssm.time_step_rank"), Value::U32(v_heads as u32)),
        (key("ssm.inner_size"), Value::U32(inner as u32)),
        (
            key("attention.recurrent_layers"),
            Value::Array((0..layers).map(|l| Value::Bool(!full(l))).collect()),
        ),
        (key("full_attention_interval"), Value::U32(4)),
        (key("rope.dimension_count"), Value::U32(rotated as u32)),
        (key("hyper_connection.count"), Value::U32(streams as u32)),
        (key("hyper_connection.low_rank"), Value::U32(low as u32)),
        (
            key("attention.indexer.head_count"),
            Value::U32(index_heads as u32),
        ),
        (
            key("attention.indexer.key_length"),
            Value::U32(index_width as u32),
        ),
        (key("attention.indexer.top_k"), Value::U32(keep as u32)),
        (
            key("attention.compress_ratios"),
            u32s(
                (0..layers)
                    .map(|l| if full(l) { block } else { 0 })
                    .collect(),
            ),
        ),
        (key("ple.layers"), u32s(vec![ple_layer])),
        (key("ple.ngram_size"), Value::U32(ngram as u32)),
        (key("ple.heads_per_ngram"), Value::U32(per_gram as u32)),
        (key("ple.conv_kernel"), Value::U32(ple_kernel as u32)),
        (key("ple.eos_token_id"), Value::U32(eos as u32)),
        (
            key("embedding_length_per_layer_input"),
            Value::U32(width as u32),
        ),
        (key("ple.layer_multipliers"), u64s(&multipliers)),
        (key("ple.head_offsets"), u64s(&offsets)),
        (key("ple.head_vocab_sizes"), u64s(&vocabularies)),
    ];
    metadata.extend(
        stories
            .metadata
            .iter()
            .filter(|(k, _)| k.starts_with("tokenizer."))
            .cloned(),
    );
    let data: Vec<Data> = tensors
        .iter()
        .map(|(name, dimensions, r#type, bytes)| Data {
            name,
            dimensions,
            r#type: *r#type,
            bytes,
        })
        .collect();
    let out = dir().join("hybrid.gguf");
    gguf::write(fs::File::create(&out)?, &metadata, &data)?;
    Ok(out)
}

/// `values` in Q8_0: blocks of 32, each its scale as f16, then the 32
/// values over it, rounded, as bytes.
fn q8_0(values: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(values.len() / 32 * 34);
    for block in values.chunks(32) {
        let most = block.iter().fold(0f32, |m, v| m.max(v.abs()));
        let scale = most / 127.0;
        let inverse = if scale == 0.0 { 0.0 } else { 1.0 / scale };
        out.extend_from_slice(&gguf::to_half(scale).to_le_bytes());
        out.extend(
            block
                .iter()
                .map(|v| (v * inverse).round().clamp(-127.0, 127.0) as i8 as u8),
        );
    }
    out
}

#[cfg(test)]
mod tests {}
