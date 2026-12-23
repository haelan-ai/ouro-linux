// SPDX-License-Identifier: MPL-2.0

use super::*;
use gguf::Data;
use std::io::Cursor;

/// One recurrent block, one indexed block, two of three experts chosen.
/// The third token must exercise sparse selection even in this tiny file.
pub(super) fn example() -> Vec<u8> {
    fixture(None, 1)
}

fn fixture(header: Option<&Header>, groups: usize) -> Vec<u8> {
    let vocab = header.map(|h| tokenizer::Tokenizer::new(h).unwrap());
    let vocabulary = vocab.as_ref().map_or(4, |t| t.len());
    let context = if header.is_some() { 256 } else { 4 };
    let layout = Layout {
        embedding: 32,
        layers: 2,
        heads: 2,
        head: 32,
        vocabulary,
        context,
        epsilon: 1e-5,
        experts: 3,
        used: 2,
        blocks: vec![
            Block {
                recurrent: true,
                dense: 32,
                routed: 0,
            },
            Block {
                recurrent: false,
                dense: 0,
                routed: 32,
            },
        ],
        groups,
        state: 128,
        inner: 64 * groups,
        latent: 32,
        index_heads: 2,
        index_width: 32,
        top: 2,
        scale: 3.16,
        norm_epsilon: 1e-6,
        matrices: BTreeMap::new(),
    };
    let mut metadata = vec![
        (
            "general.architecture".into(),
            Value::String("nemochonk".into()),
        ),
        (
            "tokenizer.ggml.tokens".into(),
            Value::Array(vec![Value::String("x".into()); 4]),
        ),
    ];
    if let Some(h) = header {
        metadata.truncate(1);
        metadata.extend(
            h.metadata
                .iter()
                .filter(|(k, _)| k.starts_with("tokenizer.ggml."))
                .cloned(),
        );
        metadata.push(("general.name".into(), Value::String("tiny".into())));
        metadata.push(("nemochonk.rope.freq_base".into(), Value::F32(10000.)));
    }
    for (k, n) in [
        ("block_count", 2),
        ("nextn_predict_layers", 0),
        ("embedding_length", 32),
        ("context_length", context as u32),
        ("attention.head_count", 2),
        ("attention.key_length", 32),
        ("attention.value_length", 32),
        ("ssm.group_count", groups as u32),
        ("ssm.state_size", 128),
        ("ssm.inner_size", 64 * groups as u32),
        ("ssm.time_step_rank", groups as u32),
        ("ssm.conv_kernel", 4),
        ("hyper_connection.count", 3),
        ("expert_shared_count", 1),
        ("expert_gating_func", 2),
        ("expert_count", 3),
        ("expert_used_count", 2),
        ("attention.indexer.head_count", 2),
        ("attention.indexer.key_length", 32),
        ("attention.indexer.top_k", 2),
        ("moe_latent_size", 32),
    ] {
        metadata.push((format!("nemochonk.{k}"), Value::U32(n)));
    }
    for (k, v) in [
        ("expert_weights_norm", Value::Bool(true)),
        ("router_bias_space", Value::String("score".into())),
        ("expert_weights_scale", Value::F32(3.16)),
        ("attention.layer_norm_rms_epsilon", Value::F32(1e-5)),
        ("attention.layer_norm_epsilon", Value::F32(1e-6)),
        (
            "attention.head_count_kv",
            Value::Array(vec![Value::U32(0), Value::U32(1)]),
        ),
        (
            "feed_forward_length",
            Value::Array(vec![Value::U32(32), Value::U32(0)]),
        ),
        (
            "expert_feed_forward_length",
            Value::Array(vec![Value::U32(0), Value::U32(32)]),
        ),
    ] {
        metadata.push((format!("nemochonk.{k}"), v));
    }
    let mut table = Vec::new();
    let mut seed = 1u32;
    layout
        .tensors(|name, kind, dims| {
            let n = dims.iter().product::<usize>();
            let mut bytes = vec![0; kind.size(n as u64).unwrap() as usize];
            for b in &mut bytes {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                *b = (seed >> 24) as u8;
            }
            match kind {
                Type::Q8_0 => {
                    for block in bytes.chunks_exact_mut(34) {
                        block[..2].copy_from_slice(&gguf::to_half(0.002).to_le_bytes());
                    }
                }
                Type::MXFP4 => {
                    for block in bytes.chunks_exact_mut(17) {
                        block[0] = 123;
                    }
                }
                Type::F32 => {
                    for block in bytes.chunks_exact_mut(4) {
                        let x = if name.contains("norm.weight") {
                            1.
                        } else if name.ends_with("ssm_a.weight") {
                            -1.
                        } else {
                            (block[0] as f32 + 1.) / 256.
                        };
                        block.copy_from_slice(&x.to_le_bytes());
                    }
                }
                _ => unreachable!(),
            }
            if name == "output.weight"
                && let Some(t) = &vocab
            {
                // Greedy text can be recovered as individual token IDs
                // even if encoding the concatenated string would merge it.
                let mut rows = BTreeSet::new();
                for letter in 'A'..='Z' {
                    let ids = t.encode_plain(&letter.to_string());
                    assert_eq!(ids.len(), 1);
                    rows.insert(ids[0] as usize);
                }
                for (id, row) in bytes.chunks_exact_mut(34).enumerate() {
                    if !rows.contains(&id) {
                        row.fill(0);
                    }
                }
            }
            table.push((
                name,
                kind,
                dims.iter().map(|&d| d as u64).collect::<Vec<_>>(),
                bytes,
            ));
            Ok(())
        })
        .unwrap();
    let tensors: Vec<_> = table
        .iter()
        .map(|(name, kind, dims, bytes)| Data {
            name,
            r#type: *kind,
            dimensions: dims,
            bytes,
        })
        .collect();
    let mut file = Vec::new();
    gguf::write(&mut file, &metadata, &tensors).unwrap();
    file
}

#[test]
fn the_streaming_reference_replays_a_sequence_and_resets_on_error() {
    let mut m = Decoder::open(Cursor::new(example())).unwrap();
    let first = m.step(1).unwrap();
    assert_eq!(first.len(), 4);
    assert!(first.iter().any(|&v| v != 0.));
    m.step(2).unwrap();
    let third = m.step(1).unwrap();
    assert_ne!(first, third);
    m.reset();
    assert_eq!(m.step(1).unwrap(), first);
    m.step(2).unwrap();
    assert_eq!(m.step(1).unwrap(), third);
    m.step(3).unwrap();
    assert!(m.step(0).is_err());
    assert_eq!(m.step(1).unwrap(), first);
    assert!(m.step(4).is_err());
    assert_eq!(m.step(1).unwrap(), first);
}

#[test]
fn resident_sequences_replay_prefixes_independently_within_their_budget() {
    let file = example();
    let layout = Layout::read(&gguf::read(&file[..]).unwrap(), file.len()).unwrap();
    let cache = crate::context::Cache::nemochonk(&layout);
    let budget = 2 * cache.bytes(3).unwrap();
    assert_eq!(cache.select(None, 4, budget, 2), Ok(3));
    assert!(cache.select(Some(4), 4, budget, 2).is_err());
    assert!(cache.bytes(usize::MAX).is_none());
    let mut reference = Decoder::open(Cursor::new(&file)).unwrap();
    let mut replay = |tokens: &[u32]| {
        reference.reset();
        let mut logits = Vec::new();
        for &id in tokens {
            logits = reference.step(id).unwrap();
        }
        logits
    };
    let mut model = Model::new(layout, Cpu::new(Cursor::new(&file)), 4).unwrap();
    assert_eq!(model.bytes_per_sequence(), cache.bytes(4).unwrap());
    model.add().unwrap();
    assert_eq!(model.prefill(&[1, 2, 1], 0).unwrap(), replay(&[1, 2, 1]));
    model.select(1).unwrap();
    assert!(model.last().is_empty());
    assert_eq!(model.prefill(&[2, 3], 0).unwrap(), replay(&[2, 3]));
    model.select(0).unwrap();
    assert_eq!(model.prefill(&[3], 3).unwrap(), replay(&[1, 2, 1, 3]));
    assert!(model.prefill(&[3], 4).is_err());
    assert!(model.prefill(&[4], 0).is_err());
    assert_eq!(model.prefill(&[2, 0], 1).unwrap(), replay(&[1, 2, 0]));
    assert_eq!(model.prefill(&[0], 2).unwrap(), replay(&[1, 2, 0]));
    assert_eq!(model.prefill(&[2], 1).unwrap(), replay(&[1, 2]));
    model.select(1).unwrap();
    assert_eq!(model.last(), replay(&[2, 3]));
    model.keep(1);
    assert!(model.select(1).is_err());
    assert_eq!(model.last(), replay(&[1, 2]));
    model.reset();
    assert!(model.last().is_empty());
    assert!(model.prefill(&[0], 1).is_err());
    assert_eq!(model.prefill(&[0], 0).unwrap(), replay(&[0]));
}

#[test]
fn fidelity_nano_resident_attention_restores_and_rewinds_a_sparse_prefix() {
    use crate::attention::{Batch, History, Rows, Shape};
    use std::{cell::RefCell, io};

    // Keep even the past queries for the oracle. Each call reconstructs the
    // full causal answer independently and returns only the requested rows.
    #[derive(Clone, Default)]
    struct Cache {
        capacity: usize,
        queries: Rows,
        keys: Rows,
        values: Rows,
        index: Rows,
        sparse: Vec<(Vec<f32>, Vec<f32>)>,
    }
    impl History for Cache {
        fn snapshot(&self, len: usize) -> io::Result<Self> {
            assert_eq!(len, self.keys.len());
            Ok(self.clone())
        }
        fn restore(&mut self, saved: &Self) -> io::Result<()> {
            self.clone_from(saved);
            Ok(())
        }
    }
    struct Resident<'a> {
        cpu: Cpu<Cursor<&'a [u8]>>,
        shape: Shape,
        calls: &'a RefCell<Vec<(usize, usize)>>,
    }
    impl Backend for Resident<'_> {
        type History = Cache;
        type Memory = ();

        fn read(&mut self, m: &Matrix) -> io::Result<Vec<u8>> {
            self.cpu.read(m)
        }
        fn product(&mut self, m: &Matrix, x: &[f32]) -> io::Result<Vec<f32>> {
            self.cpu.product(m, x)
        }
        fn history(&self, capacity: usize) -> io::Result<Option<Cache>> {
            Ok(Some(Cache {
                capacity,
                ..Cache::default()
            }))
        }
        fn attend(&mut self, cache: &mut Cache, batch: Batch<'_>) -> io::Result<Rows> {
            self.shape.validate(&batch, cache.capacity)?;
            self.calls
                .borrow_mut()
                .push((batch.start, batch.queries.len()));
            for (prior, new) in [
                (&mut cache.queries, batch.queries),
                (&mut cache.keys, batch.keys),
                (&mut cache.values, batch.values),
                (&mut cache.index, batch.index),
            ] {
                assert!(prior.len() >= batch.start);
                prior.truncate(batch.start);
                prior.extend_from_slice(new);
            }
            cache
                .sparse
                .truncate(batch.start.saturating_sub(self.shape.top));
            cache.sparse.extend_from_slice(batch.sparse);
            let mut all = self.shape.reference(&Batch {
                start: 0,
                queries: &cache.queries,
                keys: &cache.keys,
                values: &cache.values,
                index: &cache.index,
                sparse: &cache.sparse,
            })?;
            Ok(all.split_off(batch.start))
        }
    }

    let file = example();
    let layout = Layout::read(&gguf::read(&file[..]).unwrap(), file.len()).unwrap();
    let cpu = || Cpu::with_threads(Cursor::new(&file[..]), 1);
    let mut scalar = Decoder::new(layout.clone(), cpu());
    let mut replay = |ids: &[u32]| {
        scalar.reset();
        let mut logits = Vec::new();
        for &id in ids {
            logits = scalar.step(id).unwrap();
        }
        logits
    };
    let calls = RefCell::new(Vec::new());
    let backend = Resident {
        cpu: cpu(),
        shape: Shape {
            heads: layout.heads,
            width: layout.head,
            index_heads: layout.index_heads,
            index_width: layout.index_width,
            top: layout.top,
        },
        calls: &calls,
    };
    let mut model = Model::new(layout, backend, 4).unwrap();
    let prefix = [1, 2, 3];
    assert_eq!(model.prefill(&prefix, 0).unwrap(), replay(&prefix));
    assert!(model.capture_prefix(&prefix, usize::MAX));
    assert_eq!(model.prefill(&[0], 3).unwrap(), replay(&[1, 2, 3, 0]));
    // Rewind into the dense portion and overwrite the saved sparse row.
    assert_eq!(model.prefill(&[0, 1], 1).unwrap(), replay(&[1, 0, 1]));
    assert_eq!(calls.take(), [(0, 3), (3, 1), (0, 1), (1, 2)]);
    model.reset();
    assert!(model.last().is_empty());
    assert_eq!(model.prefill(&[3], 0).unwrap(), replay(&[3]));
    assert!(model.restore_prefix(&prefix));
    assert_eq!(model.last(), replay(&prefix));
    assert_eq!(model.prefill(&[2], 3).unwrap(), replay(&[1, 2, 3, 2]));
    assert_eq!(calls.take(), [(0, 1), (3, 1)]);
}

#[test]
fn a_failed_product_invalidates_only_the_current_sequence() {
    use std::{cell::Cell, io};
    struct Fault<'a>(Cpu<Cursor<&'a [u8]>>, &'a Cell<bool>);
    impl Backend for Fault<'_> {
        type History = ();
        type Memory = ();
        fn read(&mut self, matrix: &Matrix) -> io::Result<Vec<u8>> {
            self.0.read(matrix)
        }
        fn product(&mut self, matrix: &Matrix, input: &[f32]) -> io::Result<Vec<f32>> {
            if self.1.replace(false) {
                return Err(io::Error::other("device lost"));
            }
            self.0.product(matrix, input)
        }
    }
    let file = example();
    let layout = Layout::read(&gguf::read(&file[..]).unwrap(), file.len()).unwrap();
    let fail = Cell::new(false);
    let backend = Fault(Cpu::new(Cursor::new(&file[..])), &fail);
    let mut model = Model::new(layout, backend, 4).unwrap();
    let saved = model.prefill(&[1, 2], 0).unwrap().to_vec();
    model.add().unwrap();
    model.select(1).unwrap();
    model.prefill(&[3], 0).unwrap();
    fail.set(true);
    assert!(model.prefill(&[1], 1).is_err());
    assert!(model.last().is_empty());
    assert!(model.prefill(&[1], 1).is_err());
    assert_eq!(model.prefill(&[1, 2], 0).unwrap(), saved);
    model.select(0).unwrap();
    assert_eq!(model.last(), saved);
}

#[test]
fn refuse_bad_shapes_offsets_and_routing_before_running_a_token() {
    let file = example();
    let mut h = gguf::read(&file[..]).unwrap();
    let check = |h: &Header| Layout::read(h, file.len());
    check(&h).unwrap();
    assert!(Layout::read(&h, file.len() - 1).is_err());
    let first = h.tensors[0].clone();
    h.tensors[0].offset = u64::MAX;
    assert!(check(&h).is_err());
    h.tensors[0].offset = h.tensors[1].offset;
    assert!(check(&h).is_err());
    h.tensors[0] = first.clone();
    h.tensors[0].dimensions.swap(0, 1);
    assert!(check(&h).is_err());
    h.tensors[0] = first;
    let used = h
        .metadata
        .iter_mut()
        .find(|(k, _)| k == "nemochonk.expert_used_count")
        .unwrap();
    used.1 = Value::U32(4);
    assert!(check(&h).is_err());
}

/// Same greedy comparison as the hybrid check. This needs only the
/// pinned vocabulary and a local reference image. Isolate the reference
/// from both the network and every file except the generated fixture.
#[test]
fn compare_with_the_local_reference_when_requested() {
    use std::{fs, io::BufReader, process::Command};
    if std::env::var_os("NANO_COMPARE").is_none() {
        return;
    }
    const REFERENCE: &str = "ghcr.io/ggml-org/llama.cpp@sha256:662364e4d019a5a4a45b919b870da79bd6fd46c25e417715f693a725bb9339a7";
    let file =
        fs::File::open(std::env::var_os("NANO_GGUF").expect("Nano's header or weights")).unwrap();
    let h = gguf::read(BufReader::new(file)).unwrap();
    let t = tokenizer::Tokenizer::new(&h).unwrap();
    for groups in [1, 2] {
        let bytes = fixture(Some(&h), groups);
        let dir =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../target/models");
        fs::create_dir_all(&dir).unwrap();
        let path = dir
            .canonicalize()
            .unwrap()
            .join(format!("tiny-nemochonk-{groups}.gguf"));
        fs::write(&path, &bytes).unwrap();
        let mut model = Decoder::open(Cursor::new(bytes)).unwrap();
        let mut exact = 0;
        let mut worst = 0f32;
        for prompt in [
            "The capital of France is",
            "Once upon a time",
            "def fibonacci(n):",
            "A router forwards a packet by",
        ] {
            let output = Command::new("docker")
                .args([
                    "run",
                    "--rm",
                    "--pull=never",
                    "--network=none",
                    "--platform",
                    "linux/arm64",
                    "-v",
                ])
                .arg(format!("{}:/tiny.gguf:ro", path.display()))
                .args([
                    "--entrypoint",
                    "/app/llama-completion",
                    REFERENCE,
                    "-m",
                    "/tiny.gguf",
                    "-p",
                    prompt,
                    "-n",
                    "32",
                    "--temp",
                    "0",
                    "--top-k",
                    "1",
                    "--seed",
                    "1",
                    "-c",
                    "256",
                    "--no-display-prompt",
                    "-no-cnv",
                    "--simple-io",
                    "--no-warmup",
                    "-t",
                    "4",
                ])
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            let text = stdout.trim();
            assert!(
                output.status.success()
                    && text.len() == 32
                    && text.bytes().all(|b| b.is_ascii_uppercase()),
                "reference {} returned {text:?}: {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
            model.reset();
            let mut ids = vec![t.bos];
            ids.extend(t.encode_plain(prompt));
            let mut logits = model.prompt_observed(&ids, |_, _| {}).unwrap();
            for (i, c) in text.chars().enumerate() {
                let expected = t.encode_plain(&c.to_string())[0];
                let best = crate::argmax(&logits);
                let gap = logits[best as usize] - logits[expected as usize];
                worst = worst.max(gap);
                exact += usize::from(best == expected);
                if i < 31 {
                    logits = model.prompt_observed(&[expected], |_, _| {}).unwrap();
                }
            }
        }
        eprintln!("Nano reference ({groups} groups): {exact}/128 exact, largest gap {worst}");
        assert!(worst < 0.5, "{exact}/128 exact, largest gap {worst}");
    }
}

#[test]
fn fidelity_observation_preserves_every_nano_stream() {
    let bytes = example();
    let header = gguf::read(&bytes[..]).unwrap();
    let layout = Layout::read(&header, bytes.len()).unwrap();
    let (layers, width) = (layout.blocks.len(), layout.embedding);
    let mut decoder = Decoder::new(layout, Cpu::with_threads(Cursor::new(bytes), 1));
    let tokens = [1, 2, 1, 3];
    let ordinary: Vec<_> = tokens.iter().map(|&id| decoder.step(id).unwrap()).collect();
    decoder.reset();
    for (token, expected) in tokens.into_iter().zip(ordinary) {
        let mut seen = 0;
        let actual = decoder
            .step_observed(token, |layer, streams| {
                assert_eq!(layer, seen);
                assert_eq!(streams.len(), 3);
                assert!(
                    streams
                        .iter()
                        .all(|s| s.len() == width && s.iter().all(|x| x.is_finite()))
                );
                seen += 1;
            })
            .unwrap();
        assert_eq!(seen, layers);
        assert_eq!(actual, expected);
    }
}

#[test]
fn fidelity_nano_known_stream_mixing_and_scores() {
    let mut bytes = example();
    let header = gguf::read(&bytes[..]).unwrap();
    let layout = Layout::read(&header, bytes.len()).unwrap();
    // Leave the block outputs disconnected. The first mixer maps
    // [x,x,x] to [x,-x,2x]. The other mixers are identities and the
    // prediction head reads stream 1. This catches a stream permutation.
    bytes[header.data as usize..].fill(0);
    for t in &header.tensors {
        let at = (header.data + t.offset) as usize;
        let weights = &mut bytes[at..at + t.size().unwrap() as usize];
        if t.name == "token_embd.weight" || t.name == "output.weight" {
            for (row, sign) in weights.chunks_exact_mut(34).zip([1i8, -1, 0, 0]) {
                row[..2].copy_from_slice(&0x3c00u16.to_le_bytes());
                row[2..].fill(sign as u8);
            }
        } else if t.r#type == Type::F32 {
            for (i, value) in weights.chunks_exact_mut(4).enumerate() {
                let weight: f32 = match t.name.as_str() {
                    "output_norm.weight" => 1.,
                    "hc_head_read.weight" if i == 1 => 1.,
                    "blk.0.hc_attn_mix.weight" if i % 4 == 0 => [1., -1., 2.][i / 4],
                    name if name.ends_with("_mix.weight") && i % 4 == 0 => 1.,
                    _ => 0.,
                };
                value.copy_from_slice(&weight.to_le_bytes());
            }
        }
    }
    let mut decoder = Decoder::new(layout, Cpu::with_threads(Cursor::new(bytes), 1));
    let logits = decoder
        .step_observed(0, |_, streams| {
            assert_eq!(streams[0], [1.; 32]);
            assert_eq!(streams[1], [-1.; 32]);
            assert_eq!(streams[2], [2.; 32]);
        })
        .unwrap();
    // The head's unit vector is quantized once at Q8_0 precision.
    assert!((logits[0] + 32.).abs() < 0.02);
    assert!((logits[1] - 32.).abs() < 0.02);
    assert_eq!(logits[2..], [0.; 2]);
}

#[test]
fn fidelity_nano_batch_matches_each_scalar_stream_across_boundaries() {
    let bytes = example();
    let mut layout = Layout::read(&gguf::read(&bytes[..]).unwrap(), bytes.len()).unwrap();
    // A tail beyond the device's batch size and dense to sparse transition.
    layout.context = 130;
    let decoder = || Decoder::new(layout.clone(), Cpu::with_threads(Cursor::new(&bytes), 1));
    let mut scalar = decoder();
    let mut batch = decoder();
    let tokens = (0..130).map(|i| (i * 3 + i / 7) % 4).collect::<Vec<_>>();
    for part in [&tokens[..65], &tokens[65..129], &tokens[129..]] {
        let mut residuals = Vec::new();
        let mut expected = Vec::new();
        for &id in part {
            residuals.clear();
            expected = scalar
                .step_observed(id, |i, s| residuals.push((i, s.to_vec())))
                .unwrap();
        }
        let mut seen = Vec::new();
        let got = batch
            .prompt_observed(part, |i, s| seen.push((i, s.to_vec())))
            .unwrap();
        assert_eq!(seen, residuals);
        assert_eq!(got, expected);
    }
    assert!(batch.prompt_observed(&[2], |_, _| {}).is_err());
    scalar.reset();
    assert_eq!(
        batch.prompt_observed(&[1], |_, _| {}).unwrap(),
        scalar.step(1).unwrap()
    );
}

#[test]
fn fidelity_nano_replay_uses_the_partition_extent_and_every_stream() {
    use crate::fidelity::{Coverage, Prediction, Shape, Verdict, compare, nano_residual};

    let bytes = example();
    let layout = Layout::read(&gguf::read(&bytes[..]).unwrap(), bytes.len()).unwrap();
    let shape = Shape::nano(&layout, layout.vocabulary).unwrap();
    assert_eq!(shape.width, 3 * layout.embedding);
    assert!(Shape::nano(&layout, layout.vocabulary + 1).is_err());

    // The scalar oracle reads a plain file. Replay uses the node's decoder
    // adapter and a bounded view with unrelated bytes on either side.
    let mut scalar = Decoder::new(layout.clone(), Cpu::with_threads(Cursor::new(&bytes), 1));
    let prompt = [1, 0, 2];
    for &id in &prompt[..2] {
        scalar.step(id).unwrap();
    }
    let mut input = prompt[2];
    let mut trace = Vec::new();
    for _ in 0..2 {
        let mut layers = Vec::new();
        let logits = scalar
            .step_observed(input, |_, streams| layers.push(nano_residual(streams)))
            .unwrap();
        input = crate::argmax(&logits);
        trace.push(Prediction {
            layers,
            logits,
            next: input,
        });
    }
    let disk = [&[0xff; 17][..], &bytes, &[0x7f; 8]].concat();
    let replay = |expected: &[Prediction]| {
        let cpu = Cpu::extent(Cursor::new(&disk), 17, bytes.len(), 1);
        let mut model = Decoder::new(layout.clone(), cpu);
        compare(&mut model, Coverage::LayersAndLogits, &prompt, expected, 2)
    };
    let report = replay(&trace).unwrap();
    assert_eq!(report.verdict, Verdict::Agree);
    assert_eq!((report.max_layer, report.max_score), (0., 0.));
    trace[0].layers[1][2] += 100.;
    assert!(replay(&trace).unwrap_err().to_string().contains("layer 1"));
}

#[test]
fn fidelity_nano_embedding_remains_row_addressable() {
    let bytes = example();
    let layout = Layout::read(&gguf::read(&bytes[..]).unwrap(), bytes.len()).unwrap();
    let embedding = &layout.matrices["token_embd.weight"].bytes;
    let output = &layout.matrices["output.weight"].bytes;
    assert!(layout.products().all(|m| &m.bytes != embedding));
    assert!(layout.products().any(|m| &m.bytes == output));
}

#[test]
fn fidelity_nano_schedule_covers_only_the_supplied_tokens() {
    for n in 0..=257 {
        let mut remaining = n;
        while remaining > 0 {
            let take = schedule::portion(remaining);
            assert!((1..=64).contains(&take) && take <= remaining);
            remaining -= take;
        }
        assert_eq!(schedule::portion(remaining), 0);
    }
    for width in 1..=10 {
        for slot in 0..64 * width {
            let (row, rank) = schedule::owner(slot, width);
            assert!(row < 64 && rank < width);
            assert_eq!(row * width + rank, slot);
        }
    }
    for mask in 0..16 {
        assert_eq!(
            schedule::reuse(mask & 1 != 0, mask & 2 != 0, mask & 4 != 0, mask & 8 != 0),
            mask == 15
        );
    }
}
