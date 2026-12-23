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

mod fidelity;
mod published;
mod replay;
use fidelity::fixture::{q8_0, write_hybrid};
pub use published::{PUBLISHED, SPLIT};

// Qualification input only. Keep this out of PUBLISHED so no Model
// document can be generated before the board and reference checks pass.
const NANO: (&str, &str) = (
    "https://huggingface.co/grokked-it/Mistral-5-Nano-95B-A7B-Preview-GGUF/resolve/94f328c8201d0456962e33a499842b029eb0c42d/Mistral-5-Nano-95B-A7B-MXFP4-Q8_0.gguf",
    "6398189eea830e886267e26ca5728694b02c4c1bbf144b34b8fd966fd4eea093",
);

const NANO_LENGTH: u64 = 55_182_846_784;
const NANO_HEADER: u64 = 19_248_032;
const NANO_HEADER_HASH: &str = "09c3f632feefa7ef2dbb2a1d791f20e4742b4129b2081368372bda67eade86b2";

pub fn download(name: &str) -> Result<PathBuf> {
    if let Some((_, parts)) = SPLIT.iter().find(|(n, _)| *n == name) {
        fs::create_dir_all(dir())?;
        for &part in parts {
            fetch(part, part.0.rsplit('/').next().unwrap())?;
        }
        return Ok(dir().join(parts[0].0.rsplit('/').next().unwrap()));
    }
    if name == "mistral-5-nano-preview" {
        fs::create_dir_all(dir())?;
        return fetch(NANO, NANO.0.rsplit('/').next().unwrap());
    }
    published(name)
}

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

/// Only a complete set of authenticated files may enter qualification.
/// Keep the large split model and the preview explicit, like their downloads.
pub fn check(name: &str) -> Result {
    let trace = std::env::var_os("TRACE_OUT").filter(|p| !p.is_empty());
    if let Some(input) = std::env::var_os("TRACE_IN").filter(|p| !p.is_empty()) {
        if trace.is_some() {
            return Err("choose TRACE_IN or TRACE_OUT".into());
        }
        return replay::verify(name, Path::new(&input));
    }
    if std::env::var_os("BENCHMARK_OUT").is_some()
        || std::env::var_os("BENCHMARK_SCORES").is_some()
        || std::env::var_os("BENCHMARK_PROFILE").is_some()
        || std::env::var_os("BENCHMARK_BASE").is_some()
        || std::env::var_os("BENCHMARK_DIAGNOSTIC").is_some()
    {
        return Err("benchmarking requires a pinned local TRACE_IN".into());
    }
    let pins: &[(&str, &str)] = if let Some((_, parts)) = SPLIT.iter().find(|(n, _)| *n == name) {
        parts
    } else if name == "mistral-5-nano-preview" {
        std::slice::from_ref(&NANO)
    } else if trace.is_some() {
        return Err("TRACE_OUT requires a pinned Qwen4 or Nano model".into());
    } else {
        let path = published(name)?;
        if let Some((_, _, digest)) = PUBLISHED.iter().find(|(n, ..)| *n == name) {
            eprintln!("{} sha256:{digest}", path.display());
        }
        return check_file(&path, name);
    };
    let paths = fidelity::pinned(&dir(), pins, sha256)?;
    if let Some(path) = trace {
        let path = Path::new(&path);
        fidelity::export(&paths, pins, path)?;
        println!("{} sha256:{}", path.display(), sha256(path)?);
        return Ok(());
    }
    fidelity::check(&paths, name)
}

/// A single verified file or the locally generated hybrid fixture.
pub fn check_file(path: &Path, name: &str) -> Result {
    fidelity::check(&[path.to_owned()], name)
}

/// The host's OpenSSL streams a multi-gigabyte model in large blocks.
/// Keep shasum for hosts without OpenSSL.
pub fn sha256(path: &Path) -> Result<String> {
    if path.metadata()?.len() >= 1 << 30
        && let Ok(out) = Command::new("openssl")
            .args(["dgst", "-sha256", "-binary"])
            .stdin(fs::File::open(path)?)
            .output()
        && out.status.success()
        && out.stdout.len() == 32
    {
        return Ok(release::hex(&out.stdout));
    }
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
    let out = dir().join("hybrid.gguf");
    write_hybrid(fs::File::create(&out)?, vocab, eos, &stories.metadata)?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nano_candidate_cannot_generate_a_node_document() {
        assert!(document("mistral-5-nano-preview").is_err());
        let trial = include_str!("../../../tests/fixtures/models/mistral-5-nano-preview.yaml");
        for (field, expected) in [("url", NANO.0), ("sha256", NANO.1)] {
            assert!(
                trial
                    .lines()
                    .any(|line| line.trim() == format!("{field}: {expected}"))
            );
        }
    }

    #[test]
    fn checks_the_pinned_nano_file_when_supplied() {
        let Some(path) = std::env::var_os("NANO_GGUF").map(PathBuf::from) else {
            return;
        };
        const LENGTH: u64 = NANO_LENGTH;
        const HEADER: u64 = NANO_HEADER;
        let file = fs::File::open(&path).unwrap();
        let expected = match file.metadata().unwrap().len() {
            HEADER => NANO_HEADER_HASH,
            LENGTH => NANO.1,
            _ => panic!("expected either the complete Nano GGUF or its entire padded header"),
        };
        assert_eq!(sha256(&path).unwrap(), expected);
        let mut h = gguf::read(std::io::BufReader::new(file)).unwrap();
        assert_eq!(h.data, HEADER);
        assert_eq!(h.parameters().total, 95_192_439_439);
        let layout = transformer::nemochonk::Layout::read(&h, LENGTH as usize).unwrap();
        assert_eq!(layout.blocks.len(), 40);
        assert_eq!(layout.blocks.iter().filter(|b| b.recurrent).count(), 32);
        assert_eq!(layout.blocks.iter().filter(|b| b.routed > 0).count(), 28);
        let t = tokenizer::Tokenizer::new(&h).unwrap();
        assert_eq!(t.len(), layout.vocabulary);
        assert!(t.add_bos);
        assert_eq!((t.bos, t.eos), (1, 2));
        assert_eq!(t.encode("[INST]Hello world[/INST]"), [3, 21424, 7451, 4]);
        assert_eq!(t.encode("1234567"), [1049, 16557, 28299]);
        assert_eq!(t.encode("xmlHttp"), [23195, 9070]);
        for text in [
            "[INST]",
            "[/INST]",
            "[THINK]",
            "[TOOL_CALLS]",
            "[ARGS]",
            "[MODEL_SETTINGS]",
        ] {
            assert!(matches!(t.encode(text).as_slice(), [id] if t.is_control(*id)));
            let plain = t.encode_plain(text);
            assert!(plain.iter().all(|&id| !t.is_control(id)));
            assert_eq!(t.decode(&plain), text);
        }
        use transformer::nemochonk::Layout;
        assert!(Layout::read(&h, LENGTH as usize - 1).is_err());
        let first = h.tensors[0].clone();
        h.tensors[0].offset = h.tensors[1].offset;
        assert!(Layout::read(&h, LENGTH as usize).is_err());
        h.tensors[0] = first.clone();
        h.tensors[0].dimensions.swap(0, 1);
        assert!(Layout::read(&h, LENGTH as usize).is_err());
        h.tensors[0] = first;
        h.tensors.pop();
        assert!(Layout::read(&h, LENGTH as usize).is_err());
        if expected == NANO.1 {
            // Use the first standard prompt. A finite, changing output
            // establishes execution, not reference parity.
            let mut decoder =
                transformer::nemochonk::Decoder::open(fs::File::open(path).unwrap()).unwrap();
            let mut previous = Vec::new();
            for id in std::iter::once(t.bos).chain(t.encode_plain(fidelity::PROMPTS[0])) {
                let logits = decoder.step(id).unwrap();
                assert_eq!(logits.len(), t.len());
                assert!(logits.iter().all(|v| v.is_finite()));
                assert!(logits.iter().any(|&v| v != logits[0]));
                assert_ne!(logits, previous);
                previous = logits;
            }
            let next = transformer::argmax(&previous);
            eprintln!(
                "Nano CPU after {:?} chose token {next} {:?}",
                fidelity::PROMPTS[0],
                t.decode(&[next])
            );
        }
    }
}
