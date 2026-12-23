// SPDX-License-Identifier: MPL-2.0

//! Host-only, offline qualification of a complete BGE Small artifact.
//! The independent exporter verifies the source hashes and reports byte
//! ranges. Reuse the GGUF writer without transposing or quantizing weights.

use crate::encoder::EmbeddingModel;
use gguf::{Data, Type, Value};
use std::{fs, io::Read, path::Path, sync::Arc};
use tokenizer::WordPiece;
use transformer::encoder::Encoder;

const WIDTH: usize = 384;
const LAYERS: usize = 12;

fn convert(dir: &Path) -> Vec<u8> {
    let original = fs::read(dir.join("model.safetensors")).unwrap();
    let manifest = fs::read_to_string(dir.join("tensors.tsv")).unwrap();
    let mut tensors = Vec::new();
    for line in manifest.lines() {
        let (name, fields) = line.split_once('\t').unwrap();
        let mut values = fields.split('\t').map(|v| v.parse::<u64>().unwrap());
        let start = values.next().unwrap() as usize;
        let end = values.next().unwrap() as usize;
        let dims = values.collect::<Vec<_>>();
        assert_eq!(end - start, 4 * dims.iter().product::<u64>() as usize);
        tensors.push((name, dims, &original[start..end]));
    }
    let data = tensors
        .iter()
        .map(|(name, dims, bytes)| Data {
            name,
            dimensions: dims,
            bytes,
            r#type: Type::F32,
        })
        .collect::<Vec<_>>();
    let vocab = fs::read_to_string(dir.join("vocab.txt")).unwrap();
    let tokens = vocab
        .lines()
        .map(|s| Value::String(s.to_owned()))
        .collect::<Vec<_>>();
    assert_eq!(tokens.len(), 30522);
    // BAAI/bge-small-en-v1.5 config.json and tokenizer.json, pinned by
    // tools/xtask/src/models/fidelity/encoder.py. CLS pooling before the pooler.
    let metadata = [
        ("general.architecture", Value::String("bert".into())),
        (
            "general.name",
            Value::String("BAAI/bge-small-en-v1.5".into()),
        ),
        ("bert.context_length", Value::U32(512)),
        ("bert.embedding_length", Value::U32(WIDTH as u32)),
        ("bert.block_count", Value::U32(LAYERS as u32)),
        ("bert.feed_forward_length", Value::U32(1536)),
        ("bert.attention.head_count", Value::U32(12)),
        ("bert.attention.layer_norm_epsilon", Value::F32(1e-12)),
        ("bert.pooling_type", Value::U32(2)),
        ("tokenizer.ggml.model", Value::String("bert".into())),
        (
            "tokenizer.ggml.pre",
            Value::String("bert-wordpiece-v1".into()),
        ),
        ("tokenizer.ggml.tokens", Value::Array(tokens)),
        ("tokenizer.ggml.padding_token_id", Value::U32(0)),
        ("tokenizer.ggml.unknown_token_id", Value::U32(100)),
        ("tokenizer.ggml.cls_token_id", Value::U32(101)),
        ("tokenizer.ggml.separator_token_id", Value::U32(102)),
        ("tokenizer.ggml.mask_token_id", Value::U32(103)),
        (
            "tokenizer.bert.normalization",
            Value::String(fs::read_to_string(dir.join("normalization")).unwrap()),
        ),
    ]
    .map(|(name, v)| (name.to_owned(), v));
    let mut file = Vec::new();
    gguf::write(&mut file, &metadata, &data).unwrap();
    file
}

fn word(trace: &mut &[u8]) -> u32 {
    let mut b = [0; 4];
    trace.read_exact(&mut b).unwrap();
    u32::from_le_bytes(b)
}

fn differences(trace: &mut &[u8], values: &[f32], layer: Option<usize>) -> (f64, f64) {
    let (mut peak, mut squared) = (0.0_f64, 0.0_f64);
    for (index, &v) in values.iter().enumerate() {
        let expected = f32::from_bits(word(trace)) as f64;
        let delta = (v as f64 - expected).abs();
        let tolerance = if layer.is_some() {
            5e-4 + 1e-4 * expected.abs()
        } else {
            1e-5
        };
        assert!(
            expected.is_finite() && delta <= tolerance,
            "stage {layer:?}, coordinate {index}: {v} vs {expected}, error {delta}"
        );
        peak = peak.max(delta);
        squared += delta * delta;
    }
    (peak, squared.sqrt())
}

#[test]
#[ignore = "make encoder BGE_DIR=... verifies inputs and generates an independent trace"]
fn transformers() {
    let out = std::env::var_os("BGE_OUT").unwrap();
    let dir = Path::new(&out);
    let bytes = Arc::new(convert(dir));
    let header = gguf::read(&bytes[..]).unwrap();
    let tokenizer = WordPiece::new(&header).unwrap();
    let encoder = Encoder::new(&header, bytes.clone()).unwrap();
    let service = EmbeddingModel::new(&header, bytes.clone(), None).unwrap();
    assert_eq!((service.context(), service.dimension()), (512, WIDTH));
    assert!(service.embed(&"test ".repeat(511)).is_err());

    let reference = fs::read(dir.join("trace")).unwrap();
    let mut trace = &reference[..];
    assert_eq!(word(&mut trace), u32::from_le_bytes(*b"BGE1"));
    let cases = word(&mut trace);
    assert_eq!(cases, 11);
    let (mut peak_state, mut peak_vector, mut peak_distance) = (0.0_f64, 0.0_f64, 0.0_f64);
    let mut tokens = 0;
    for case in 0..cases {
        let len = word(&mut trace) as usize;
        let count = word(&mut trace) as usize;
        let stages = word(&mut trace) as usize;
        assert_eq!(stages, LAYERS + 1);
        let text = std::str::from_utf8(&trace[..len]).unwrap();
        trace = &trace[len..];
        let ids = tokenizer.encode(text).unwrap();
        assert_eq!(ids.len(), count, "case {case}");
        assert!((2..=512).contains(&count));
        if case + 1 == cases {
            assert_eq!(count, 512);
        }
        for id in &ids {
            assert_eq!(*id, word(&mut trace), "case {case}");
        }
        tokens += count;
        let mut seen = 0;
        let vector = encoder
            .trace(&ids, |stage, rows| {
                assert_eq!(stage, seen);
                assert_eq!(rows.len(), count * WIDTH);
                peak_state = peak_state.max(differences(&mut trace, rows, Some(stage)).0);
                seen += 1;
            })
            .unwrap();
        assert_eq!(seen, stages);
        assert_eq!(vector.len(), WIDTH);
        let (peak, distance) = differences(&mut trace, &vector, None);
        peak_vector = peak_vector.max(peak);
        peak_distance = peak_distance.max(distance);
        assert!(distance <= 1e-4);
        let norm = vector
            .iter()
            .map(|v| (*v as f64).powi(2))
            .sum::<f64>()
            .sqrt();
        assert!((1.0 - norm).abs() < 1e-6);
        assert_eq!(service.embed(text).unwrap(), vector, "case {case}");
        eprintln!(
            "BGE case {case}, {count} tokens, max |delta| {peak:.3e}, L2 error {distance:.3e}"
        );
    }
    assert!(trace.is_empty());
    eprintln!(
        "BGE {cases} cases, {tokens} IDs, {} hidden coordinates, peak hidden {peak_state:.6e}, peak embedding {peak_vector:.6e}, worst L2 {peak_distance:.6e}",
        tokens * (LAYERS + 1) * WIDTH
    );
    fs::write(dir.join("encoder.gguf"), &bytes[..]).unwrap();
    let sha = protocol::sha256(&bytes);
    eprintln!(
        "GGUF {} bytes sha256={}",
        bytes.len(),
        sha.map(|v| format!("{v:02x}")).join("")
    );
}
