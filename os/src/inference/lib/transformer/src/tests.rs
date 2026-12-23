// SPDX-License-Identifier: MPL-2.0

use std::{fs, path::PathBuf};

use gguf::{Data, Type, Value};

use super::*;

fn close(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5)
}

#[test]
fn normalizes_to_a_root_mean_square_of_one() {
    let mut out = [0.0; 2];
    rms_norm(&mut out, &[3.0, 4.0], &[1.0, 2.0], 0.0);
    // The mean square is 12.5.
    let scale = 1.0 / 12.5f32.sqrt();
    assert!(close(&out, &[3.0 * scale, 8.0 * scale]));
}

/// A head's pair frequencies at base 10000, with no factors.
fn frequencies(head: usize) -> Vec<f32> {
    (0..head / 2)
        .map(|i| 1.0 / 10000f32.powf((2 * i) as f32 / head as f32))
        .collect()
}

#[test]
fn rotates_pairs_by_position() {
    // Position 0 turns nothing.
    let mut x = [1.0, 2.0, 3.0, 4.0];
    rope(&mut x, &frequencies(4), 0);
    assert_eq!(x, [1.0, 2.0, 3.0, 4.0]);
    // The first pair turns by the position in radians, the second by
    // 10000^(-1/2) of that.
    let mut x = [1.0, 0.0, 1.0, 0.0];
    rope(&mut x, &frequencies(4), 2);
    let slow = 2.0f32 / 100.0;
    assert!(close(&x, &[2f32.cos(), 2f32.sin(), slow.cos(), slow.sin()]));
    // Each head turns the same way.
    let mut x = [1.0, 0.0, 1.0, 0.0];
    rope(&mut x, &frequencies(2), 1);
    assert!(close(&x, &[1f32.cos(), 1f32.sin(), 1f32.cos(), 1f32.sin()]));
}

#[test]
fn a_rotation_table_turns_as_rope_does() {
    // What the GPU's rope kernel does with the table: each pair turned by
    // its head's pair's cosine and sine.
    let frequencies = frequencies(4);
    let table = rotation(&frequencies, 5);
    let x = [0.3, -1.2, 2.0, 0.7, -0.4, 0.9, 1.5, -2.2];
    let mut turned = x;
    for (i, pair) in turned.chunks_exact_mut(2).enumerate() {
        let j = i % frequencies.len();
        let (cos, sin) = (table[2 * j], table[2 * j + 1]);
        let (a, b) = (pair[0], pair[1]);
        pair[0] = a * cos - b * sin;
        pair[1] = a * sin + b * cos;
    }
    let mut expected = x;
    rope(&mut expected, &frequencies, 5);
    assert!(close(&turned, &expected));
}

#[test]
fn turns_scores_into_probabilities() {
    let mut x = [1.0, 2.0, 3.0, 20.0];
    softmax(&mut x);
    assert!((x.iter().sum::<f32>() - 1.0).abs() < 1e-6);
    assert!(x[3] > 0.999 && x[0] < x[1] && x[1] < x[2]);
    // Large scores don't overflow.
    let mut x = [1000.0, 1000.0];
    softmax(&mut x);
    assert_eq!(x, [0.5, 0.5]);
}

#[test]
fn picks_the_largest() {
    assert_eq!(argmax(&[0.5, 3.0, 3.0, -1.0]), 1);
}

#[test]
fn top_p_cuts_the_unlikely_tail() {
    // Probabilities 0.5, 0.3, 0.2: top_p 0.7 keeps the first two only.
    let logits = [0.5f32.ln(), 0.3f32.ln(), 0.2f32.ln()];
    let mut sampler = Sampler::new(1.0, 0.7, 3);
    let picks: Vec<u32> = (0..3000).map(|_| sampler.sample(&logits)).collect();
    assert!(!picks.contains(&2));
    let ones = picks.iter().filter(|&&t| t == 1).count();
    // 0.3 of the 0.8 kept.
    assert!((1000..1250).contains(&ones), "{ones} of 3000");
}

#[test]
fn samples_the_likeliest_at_temperature_zero() {
    let mut sampler = Sampler::new(0.0, 1.0, 7);
    assert_eq!(sampler.sample(&[0.1, 5.0, 2.0]), 1);
}

#[test]
fn samples_by_probability_and_repeats_with_its_seed() {
    let logits = [0.0, 2f32.ln(), f32::NEG_INFINITY];
    let draw = |seed| {
        let mut sampler = Sampler::new(1.0, 1.0, seed);
        (0..3000)
            .map(|_| sampler.sample(&logits))
            .collect::<Vec<_>>()
    };
    let picks = draw(42);
    assert_eq!(picks, draw(42));
    assert_ne!(picks, draw(43));
    // Token 1 is twice as likely as token 0, and token 2 never comes.
    let ones = picks.iter().filter(|&&t| t == 1).count();
    assert!((1850..2150).contains(&ones), "{ones} of 3000");
    assert!(!picks.contains(&2));
}

/// A model of two layers with every weight drawn from a fixed sequence, so
/// tests can load it and run it.
fn tiny(kv_heads: u32, output: bool) -> (gguf::Header, Vec<u8>) {
    tiny_as("llama", kv_heads, output, 1.0)
}

/// A tiny model of `architecture`, its query weights times `scale`.
fn tiny_as(architecture: &str, kv_heads: u32, output: bool, scale: f32) -> (gguf::Header, Vec<u8>) {
    tiny_with(architecture, kv_heads, output, scale, None)
}

/// A tiny model whose 4 heads are `head` wide each, where given, saying
/// so in `attention.key_length`; else each the embedding's share.
fn tiny_with(
    architecture: &str,
    kv_heads: u32,
    output: bool,
    scale: f32,
    head: Option<u64>,
) -> (gguf::Header, Vec<u8>) {
    let (e, hidden, vocab) = (8u64, 16u64, 10u64);
    let width = head.unwrap_or(e / 4);
    let (query, kv) = (4 * width, width * u64::from(kv_heads));
    let mut seed = 1u32;
    let mut weights = |n: u64| -> Vec<u8> {
        (0..n)
            .flat_map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (((seed >> 8) as f32 / (1 << 24) as f32) - 0.5).to_le_bytes()
            })
            .collect()
    };
    let mut tensors: Vec<(String, Vec<u64>, Vec<u8>)> = vec![(
        "token_embd.weight".into(),
        vec![e, vocab],
        weights(e * vocab),
    )];
    for l in 0..2 {
        for (t, dimensions) in [
            ("attn_norm", vec![e]),
            ("attn_q", vec![e, query]),
            ("attn_k", vec![e, kv]),
            ("attn_v", vec![e, kv]),
            ("attn_output", vec![query, e]),
            ("ffn_norm", vec![e]),
            ("ffn_gate", vec![e, hidden]),
            ("ffn_up", vec![e, hidden]),
            ("ffn_down", vec![hidden, e]),
        ] {
            let n = dimensions.iter().product();
            let mut bytes = weights(n);
            if t == "attn_q" {
                bytes = bytes
                    .chunks_exact(4)
                    .flat_map(|b| (f32::from_le_bytes(b.try_into().unwrap()) * scale).to_le_bytes())
                    .collect();
            }
            tensors.push((format!("blk.{l}.{t}.weight"), dimensions, bytes));
        }
        if architecture == "qwen3" {
            for t in ["attn_q_norm", "attn_k_norm"] {
                tensors.push((format!("blk.{l}.{t}.weight"), vec![width], weights(width)));
            }
        }
    }
    tensors.push(("output_norm.weight".into(), vec![e], weights(e)));
    if output {
        tensors.push(("output.weight".into(), vec![e, vocab], weights(e * vocab)));
    }
    let key = |k: &str| format!("{architecture}.{k}");
    let metadata = vec![
        (
            "general.architecture".to_string(),
            Value::String(architecture.into()),
        ),
        (key("context_length"), Value::U32(160)),
        (key("embedding_length"), Value::U32(e as u32)),
        (key("block_count"), Value::U32(2)),
        (key("feed_forward_length"), Value::U32(hidden as u32)),
        (key("attention.head_count"), Value::U32(4)),
        (key("attention.head_count_kv"), Value::U32(kv_heads)),
    ];
    let mut metadata = metadata;
    if let Some(head) = head {
        metadata.push((key("attention.key_length"), Value::U32(head as u32)));
        metadata.push((key("attention.value_length"), Value::U32(head as u32)));
    }
    let data: Vec<Data> = tensors
        .iter()
        .map(|(name, dimensions, bytes)| Data {
            name,
            dimensions,
            r#type: Type::F32,
            bytes,
        })
        .collect();
    let mut file = Vec::new();
    gguf::write(&mut file, &metadata, &data).unwrap();
    let header = gguf::read(&file[..]).unwrap();
    (header, file)
}

#[test]
fn the_selected_context_reaches_the_last_position_on_every_seat() {
    let (header, data) = tiny(2, false);
    let cache = context::Cache::cpu(&header, &data).unwrap();
    assert_eq!(cache.select(None, usize::MAX, usize::MAX, 2), Ok(160));
    assert!(cache.select(Some(161), usize::MAX, usize::MAX, 2).is_err());
    let length = cache.select(Some(7), usize::MAX, usize::MAX, 2).unwrap();
    let mut model = Transformer::new(&header, data, length)
        .unwrap()
        .with_sequences(2);
    assert_eq!((model.config.context, model.sequences()), (7, 2));
    for seat in 0..2 {
        model.select(seat);
        let output = model.prefill(&[3, 1, 4, 1, 5, 9, 2], 0);
        assert!(output.iter().all(|v| v.is_finite()));
    }
}

#[test]
fn runs_a_sequence_and_starts_over() {
    for (kv_heads, output) in [(4, true), (2, false), (1, true)] {
        let (header, data) = tiny(kv_heads, output);
        let mut model = Transformer::new(&header, data, 1 << 20).unwrap();
        assert_eq!(model.config.kv_heads, kv_heads as usize);
        let first: Vec<Vec<f32>> = [3, 1, 4]
            .iter()
            .enumerate()
            .map(|(p, &t)| model.forward(t, p).to_vec())
            .collect();
        assert!(first.iter().flatten().all(|v| v.is_finite()));
        assert_eq!(first[0].len(), 10);
        // The same token reads differently after others.
        assert!(!close(&first[0], model.forward(3, 3)));
        // Starting over from position 0 gives the same logits again.
        let again: Vec<Vec<f32>> = [3, 1, 4]
            .iter()
            .enumerate()
            .map(|(p, &t)| model.forward(t, p).to_vec())
            .collect();
        assert_eq!(first, again);
    }
}

#[test]
fn a_prompt_in_batches_gives_what_token_by_token_does() {
    for (kv_heads, output) in [(4, true), (2, false)] {
        let (header, data) = tiny(kv_heads, output);
        let mut model = Transformer::new(&header, data, 1 << 20).unwrap();
        // More than two batches, then a turn on top of it.
        let tokens: Vec<u32> = (0..150).map(|i| (i * 7 % 10) as u32).collect();
        let mut one_by_one = Vec::new();
        for (p, &t) in tokens.iter().enumerate() {
            one_by_one = model.forward(t, p).to_vec();
        }
        let after = model.forward(2, 150).to_vec();
        assert!(close(model.prefill(&tokens, 0), &one_by_one));
        assert!(close(model.prefill(&[2], 150), &after));
        // In two stretches, the second from where the cache leaves off.
        model.prefill(&tokens[..100], 0);
        let rest = model.prefill(&tokens[100..], 100).to_vec();
        assert!(close(&rest, &one_by_one));
    }
}

#[test]
fn refuses_models_it_cant_run() {
    let (mut header, data) = tiny(4, true);
    header.metadata[0].1 = Value::String("qwen2".into());
    assert!(
        matches!(Transformer::new(&header, data.clone(), 64), Err(Error::Architecture(a)) if a == "qwen2")
    );

    let (mut header, data) = tiny(4, true);
    header.metadata[6].1 = Value::U32(3);
    assert!(matches!(
        Transformer::new(&header, data.clone(), 64),
        Err(Error::Config)
    ));

    let (mut header, data) = tiny(4, true);
    header.tensors.retain(|t| t.name != "blk.1.ffn_up.weight");
    assert!(
        matches!(Transformer::new(&header, data.clone(), 64), Err(Error::Tensor(n)) if n == "blk.1.ffn_up.weight")
    );

    let (mut header, data) = tiny(4, true);
    header
        .tensors
        .iter_mut()
        .find(|t| t.name == "blk.0.attn_q.weight")
        .unwrap()
        .dimensions = vec![8, 4];
    assert!(matches!(
        Transformer::new(&header, data.clone(), 64),
        Err(Error::Shape(_))
    ));

    let (header, data) = tiny(4, true);
    assert!(matches!(
        Transformer::new(&header, data[..300].to_vec(), 64),
        Err(Error::Weights(..))
    ));

    let (mut header, data) = tiny(4, true);
    header.tensors[0].r#type = Type::Other(12);
    assert!(matches!(
        Transformer::new(&header, data.clone(), 64),
        Err(Error::Weights(..))
    ));
}

/// What llama2.c's own `run` (`run.c` at commit 350e04f, built with gcc 14)
/// writes for this prompt with the 15M TinyStories model, choosing the likeliest token each step (`-t 0`), in
/// 64 steps counting the prompt's.
const STORY: &str = "Once upon a time, there was a little girl named Lily. She loved to play \
    outside in the sunshine. One day, she saw a big, red ball in the sky. It was the sun! She \
    thought it was so pretty.\nLily wanted to play with the ball, but it was";

#[test]
#[ignore = "needs the test model: cargo xtask models"]
fn tells_the_story_llama2c_tells() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../../target/models/stories15M.gguf");
    let file = fs::read(&path).expect("cargo xtask models writes the test model");
    let header = gguf::read(&file[..]).unwrap();
    let mut model = Transformer::new(&header, file, 1 << 20).unwrap();
    let tokenizer = tokenizer::Tokenizer::new(&header).unwrap();

    let mut tokens = vec![tokenizer.bos];
    tokens.extend(tokenizer.encode("Once upon a time"));
    let prompt = tokens.len();
    let mut position = 0;
    while tokens.len() <= 64 {
        let next = argmax(model.forward(tokens[position], position));
        position += 1;
        if position >= prompt {
            // As llama2.c does, a new <s> ends the story.
            if next == tokenizer.bos {
                break;
            }
            tokens.push(next);
        }
    }
    let story = tokenizer.decode(&tokens);
    println!("{story}");
    assert_eq!(story, STORY);
}

/// The GPU answers only the likeliest tokens: picking from those gives
/// exactly what picking from all the logits does, for every seed, and
/// says so when they aren't enough, using no randomness then, so the
/// fallback to all of them picks the same as well.
#[test]
fn picks_the_same_from_the_likeliest_as_from_all() {
    let mut state = 0x2545_f491_4f6c_dd1du64;
    let mut random = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 40) as f32 / (1u64 << 24) as f32
    };
    let (mut decided, mut cases) = (0, 0);
    for spread in [0.5f32, 4.0, 12.0, 40.0] {
        let logits: Vec<f32> = (0..5000)
            .map(|_| (random() * spread).round() / 4.0 * 4.0 - spread / 2.0)
            .collect();
        for temperature in [0.0f32, 0.3, 0.8, 1.0, 1.7] {
            for top_p in [0.9f32, 0.5, 1.0] {
                for seed in 0..20u64 {
                    cases += 1;
                    let all = Sampler::new(temperature, top_p, seed).sample(&logits);
                    let top = select(&logits, 64, temperature);
                    let mut sampler = Sampler::new(temperature, top_p, seed);
                    let picked = match sampler.pick(&top.candidates, top.max, top.sum, false) {
                        Some(token) => {
                            decided += 1;
                            token
                        }
                        None => sampler.sample(&logits),
                    };
                    assert_eq!(
                        picked, all,
                        "spread {spread}, temperature {temperature}, top_p {top_p}, seed {seed}"
                    );
                    // And as their bytes say.
                    assert_eq!(Top::decode(&top.encode()), Some(top));
                }
            }
        }
    }
    // Every pick at temperature 0, and some above it, need only the
    // likeliest.
    let greedy = cases / 5;
    assert!(decided > greedy, "{decided} of {cases}");
}

#[test]
fn the_likeliest_come_highest_first_ties_to_the_lower_token() {
    let logits = [1.0, 5.0, 5.0, -2.0, 3.0];
    let top = select(&logits, 3, 0.0);
    assert_eq!(top.candidates, [(1, 5.0), (2, 5.0), (4, 3.0)]);
    assert_eq!(top.candidates[0].0, argmax(&logits));
    assert_eq!(top.sum, 0.0);
}

/// Qwen's rotation by halves is Llama's by adjacent pairs, on the head's
/// values reordered as llama.cpp reorders a Llama model's weights.
#[test]
fn turns_halves_as_adjacent_pairs_of_the_reordered_head() {
    let frequencies = [1.0, 0.1, 0.01];
    let x: Vec<f32> = (0..12).map(|i| i as f32 * 0.37 - 1.5).collect();
    let mut halves = x.clone();
    rope_halves(&mut halves, &frequencies, 7);
    for head in 0..2 {
        let x = &x[head * 6..][..6];
        let mut pairs: Vec<f32> = (0..3).flat_map(|i| [x[i], x[i + 3]]).collect();
        rope(&mut pairs, &frequencies, 7);
        let back: Vec<f32> = (0..3)
            .map(|i| pairs[2 * i])
            .chain((0..3).map(|i| pairs[2 * i + 1]))
            .collect();
        assert!(close(&back, &halves[head * 6..][..6]), "{back:?}");
    }
}

/// Qwen3 norms each query head, so scaling its query weights changes
/// nothing, where a Llama model's answer moves; and it needs its norms.
#[test]
fn runs_qwen3_with_each_heads_norm() {
    let run = |architecture: &str, scale: f32| {
        let (header, data) = tiny_as(architecture, 2, true, scale);
        let mut model = Transformer::new(&header, data, 64).unwrap();
        assert_eq!(
            model.config.rotation == Rotation::Halves,
            architecture == "qwen3"
        );
        [3, 1, 4]
            .iter()
            .enumerate()
            .map(|(p, &t)| model.forward(t, p).to_vec())
            .last()
            .unwrap()
    };
    assert!(close(&run("qwen3", 1.0), &run("qwen3", 3.0)));
    assert!(!close(&run("llama", 1.0), &run("llama", 3.0)));
    // Without its norms, a Qwen3 file is refused.
    let (header, data) = tiny_as("qwen3", 2, true, 1.0);
    let mut header = header;
    header
        .tensors
        .retain(|t| !t.name.contains("_norm.weight") || !t.name.contains("attn_q_norm"));
    assert!(Transformer::new(&header, data, 64).is_err());
}

/// A head's width can differ from the embedding's share, as Qwen3's do
/// (the 4B: embedding 2560, 32 heads of 128): the queries are every head's
/// width, and attention's output maps them back. A width a model states
/// that is the share changes nothing; and a batch still gives what a token
/// at a time does.
#[test]
fn heads_as_wide_as_the_model_says() {
    let run = |head: Option<u64>| {
        let (header, data) = tiny_with("qwen3", 2, true, 1.0, head);
        let mut model = Transformer::new(&header, data, 64).unwrap();
        let tokens = [3, 1, 4, 1, 5];
        let one: Vec<Vec<f32>> = tokens
            .iter()
            .enumerate()
            .map(|(p, &t)| model.forward(t, p).to_vec())
            .collect();
        let batched = model.prefill(&tokens, 0).to_vec();
        assert!(close(&batched, one.last().unwrap()));
        (model.config.clone(), batched)
    };
    let (config, shared) = run(None);
    assert_eq!((config.head(), config.query()), (2, 8));
    assert!(close(&run(Some(2)).1, &shared));
    let (config, wide) = run(Some(4));
    assert_eq!(
        (config.embedding, config.head(), config.query()),
        (8, 4, 16)
    );
    assert!(wide.iter().all(|x| x.is_finite()));
}

/// Weights for `name`, the same each time for the same name.
fn named_weights(name: &str, n: usize) -> Vec<f32> {
    let mut seed = name.bytes().fold(2_166_136_261u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(16_777_619)
    });
    (0..n)
        .map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            ((seed >> 8) as f32 / (1 << 24) as f32) - 0.5
        })
        .collect()
}

/// A tiny Qwen3 model, dense, or with experts: `experts` gives each
/// expert's feed-forward (gate, up, down) and the router's rows, and
/// `used`; every other weight is the same as the dense model's.
#[allow(clippy::type_complexity)]
fn tiny_qwen(
    experts: Option<(&[(Vec<f32>, Vec<f32>, Vec<f32>)], &[Vec<f32>], u32)>,
) -> (gguf::Header, Vec<u8>) {
    let (e, hidden, vocab, kv) = (8u64, 16u64, 10u64, 4u64);
    let mut tensors: Vec<(String, Vec<u64>, Vec<f32>)> = Vec::new();
    let mut add = |name: String, dimensions: Vec<u64>| {
        let n = dimensions.iter().product::<u64>() as usize;
        let values = named_weights(&name, n);
        tensors.push((name, dimensions, values));
    };
    add("token_embd.weight".into(), vec![e, vocab]);
    for l in 0..2 {
        for (t, dimensions) in [
            ("attn_norm", vec![e]),
            ("attn_q", vec![e, e]),
            ("attn_q_norm", vec![2]),
            ("attn_k", vec![e, kv]),
            ("attn_k_norm", vec![2]),
            ("attn_v", vec![e, kv]),
            ("attn_output", vec![e, e]),
            ("ffn_norm", vec![e]),
        ] {
            add(format!("blk.{l}.{t}.weight"), dimensions);
        }
    }
    add("output_norm.weight".into(), vec![e]);
    for l in 0..2 {
        let name = |t: &str| format!("blk.{l}.{t}.weight");
        match experts {
            None => {
                for (t, dimensions) in [
                    ("ffn_gate", vec![e, hidden]),
                    ("ffn_up", vec![e, hidden]),
                    ("ffn_down", vec![hidden, e]),
                ] {
                    let n = dimensions.iter().product::<u64>() as usize;
                    tensors.push((name(t), dimensions, named_weights(&format!("{l}.{t}"), n)));
                }
            }
            Some((each, router, _)) => {
                let count = each.len() as u64;
                let join = |pick: fn(&(Vec<f32>, Vec<f32>, Vec<f32>)) -> &Vec<f32>| {
                    each.iter()
                        .flat_map(|x| pick(x).iter().copied())
                        .collect::<Vec<f32>>()
                };
                tensors.push((
                    name("ffn_gate_exps"),
                    vec![e, hidden, count],
                    join(|x| &x.0),
                ));
                tensors.push((name("ffn_up_exps"), vec![e, hidden, count], join(|x| &x.1)));
                tensors.push((
                    name("ffn_down_exps"),
                    vec![hidden, e, count],
                    join(|x| &x.2),
                ));
                tensors.push((
                    name("ffn_gate_inp"),
                    vec![e, count],
                    router.iter().flatten().copied().collect(),
                ));
            }
        }
    }
    let architecture = if experts.is_some() {
        "qwen3moe"
    } else {
        "qwen3"
    };
    let key = |k: &str| format!("{architecture}.{k}");
    let mut metadata = vec![
        (
            "general.architecture".to_string(),
            Value::String(architecture.into()),
        ),
        (key("context_length"), Value::U32(160)),
        (key("embedding_length"), Value::U32(e as u32)),
        (key("block_count"), Value::U32(2)),
        (key("feed_forward_length"), Value::U32(hidden as u32)),
        (key("attention.head_count"), Value::U32(4)),
        (key("attention.head_count_kv"), Value::U32(2)),
    ];
    if let Some((each, _, used)) = experts {
        metadata.push((key("expert_count"), Value::U32(each.len() as u32)));
        metadata.push((key("expert_used_count"), Value::U32(used)));
        metadata.push((key("expert_feed_forward_length"), Value::U32(hidden as u32)));
    }
    let bytes: Vec<Vec<u8>> = tensors
        .iter()
        .map(|(_, _, v)| v.iter().flat_map(|f| f.to_le_bytes()).collect())
        .collect();
    let data: Vec<Data> = tensors
        .iter()
        .zip(&bytes)
        .map(|((name, dimensions, _), bytes)| Data {
            name,
            dimensions,
            r#type: Type::F32,
            bytes,
        })
        .collect();
    let mut file = Vec::new();
    gguf::write(&mut file, &metadata, &data).unwrap();
    let header = gguf::read(&file[..]).unwrap();
    (header, file)
}

/// Expert `n` of layer 0's feed-forward weights (gate, up, down); layer 1's
/// are the same, which the tests don't need to differ.
fn expert(n: usize) -> (Vec<f32>, Vec<f32>, Vec<f32>) {
    (
        named_weights(&format!("0.ffn_gate.{n}"), 8 * 16),
        named_weights(&format!("0.ffn_up.{n}"), 8 * 16),
        named_weights(&format!("0.ffn_down.{n}"), 16 * 8),
    )
}

fn logits_of((header, data): (gguf::Header, Vec<u8>)) -> Vec<f32> {
    let mut model = Transformer::new(&header, data, 64).unwrap();
    let tokens = [3, 1, 4, 1, 5];
    let one: Vec<Vec<f32>> = tokens
        .iter()
        .enumerate()
        .map(|(p, &t)| model.forward(t, p).to_vec())
        .collect();
    // A batch gives what a token at a time does.
    let batched = model.prefill(&tokens, 0).to_vec();
    assert!(close(&batched, one.last().unwrap()));
    batched
}

/// The router's choice: the likeliest after a softmax, the lowest first
/// among equals, renormalized where asked.
#[test]
fn routes_to_the_likeliest_experts() {
    let mut scores = [1.0, 3.0, 2.0, 3.0];
    let chosen = route(&mut scores, 2, false);
    assert_eq!(chosen.iter().map(|c| c.0).collect::<Vec<_>>(), [1, 3]);
    assert!((chosen[0].1 - scores[1]).abs() < 1e-7);
    let mut scores = [1.0, 3.0, 2.0, 0.0];
    let chosen = route(&mut scores, 2, true);
    assert_eq!(chosen.iter().map(|c| c.0).collect::<Vec<_>>(), [1, 2]);
    assert!((chosen[0].1 + chosen[1].1 - 1.0).abs() < 1e-6);
    assert!((chosen[0].1 / chosen[1].1 - 1f32.exp()).abs() < 1e-4);
}

/// A mixture of one expert, always chosen with all the weight, is the
/// dense model with that expert's feed-forward, exactly.
#[test]
fn one_expert_is_the_dense_model() {
    let only = [expert(0)];
    let router = [named_weights("router", 8)];
    let (header, data) = tiny_qwen(Some((&only, &router, 1)));
    assert_eq!(
        Config::new(&header).unwrap().experts,
        Some(crate::Experts {
            count: 1,
            used: 1,
            hidden: 16,
            normalize: true
        })
    );
    // Every layer of both holds the same expert's feed-forward.
    let mixed = logits_of((header, data));
    let dense_same = logits_of(tiny_qwen_dense_from(&only[0]));
    assert!(close(&mixed, &dense_same), "{mixed:?}\n{dense_same:?}");
}

/// The dense Qwen3 model whose every layer's feed-forward is `expert`'s.
fn tiny_qwen_dense_from(expert: &(Vec<f32>, Vec<f32>, Vec<f32>)) -> (gguf::Header, Vec<u8>) {
    let (header, file) = tiny_qwen(None);
    // Write the expert's weights over each layer's dense feed-forward.
    let mut file = file;
    for l in 0..2 {
        for (t, values) in [
            ("ffn_gate", &expert.0),
            ("ffn_up", &expert.1),
            ("ffn_down", &expert.2),
        ] {
            let tensor = header.tensor(&format!("blk.{l}.{t}.weight")).unwrap();
            let at = header.data as usize + tensor.offset as usize;
            for (i, v) in values.iter().enumerate() {
                file[at + 4 * i..at + 4 * i + 4].copy_from_slice(&v.to_le_bytes());
            }
        }
    }
    let header = gguf::read(&file[..]).unwrap();
    (header, file)
}

/// Which expert is where in the file changes nothing, so long as the
/// router's rows move with them: each expert is read from its own place.
#[test]
fn experts_are_read_from_their_own_places() {
    let each = [expert(0), expert(1), expert(2)];
    let router = [
        named_weights("router.0", 8),
        named_weights("router.1", 8),
        named_weights("router.2", 8),
    ];
    let mixed = logits_of(tiny_qwen(Some((&each, &router, 2))));
    let order = [2, 0, 1];
    let moved: Vec<_> = order.iter().map(|&i| each[i].clone()).collect();
    let rows: Vec<_> = order.iter().map(|&i| router[i].clone()).collect();
    let again = logits_of(tiny_qwen(Some((&moved, &rows, 2))));
    assert!(close(&mixed, &again), "{mixed:?}\n{again:?}");
    // And choosing two of three is not choosing one.
    let one = logits_of(tiny_qwen(Some((&each, &router, 1))));
    assert!(!close(&mixed, &one));
}

/// Prints the hybrid's top log-probabilities after each of `HYBRID_IDS`
/// (`target/models/hybrid.gguf`), to set beside llama.cpp's.
#[test]
#[ignore = "prints the synthetic hybrid's choices"]
fn prints_the_hybrids_choices() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../../target/models/hybrid.gguf"
    );
    let file = std::fs::read(path).unwrap();
    let header = gguf::read(&file[..]).unwrap();
    let mut model = Transformer::new(&header, file, 512).unwrap();
    let ids: Vec<u32> = std::env::var("HYBRID_IDS")
        .unwrap()
        .split(',')
        .map(|t| t.trim().parse().unwrap())
        .collect();
    for (position, &id) in ids.iter().enumerate() {
        let logits = model.forward(id, position).to_vec();
        let max = logits.iter().copied().fold(f32::MIN, f32::max);
        let sum: f32 = logits.iter().map(|l| (l - max).exp()).sum();
        let mut order: Vec<usize> = (0..logits.len()).collect();
        order.sort_by(|&a, &b| logits[b].total_cmp(&logits[a]));
        let top: Vec<String> = order[..5]
            .iter()
            .map(|&t| format!("({t}, {:.4})", logits[t] - max - sum.ln()))
            .collect();
        println!("after {id} at {position}: {}", top.join(" "));
    }
}

/// Sequences on one copy of the weights: each keeps its own place, so two
/// conversations taking turns a token at a time each get what they'd get
/// alone.
#[test]
fn sequences_taking_turns_each_get_what_they_would_alone() {
    let (header, data) = tiny(2, true);
    let alone = |tokens: &[u32]| -> Vec<Vec<f32>> {
        let mut model = Transformer::new(&header, data.clone(), 1 << 20).unwrap();
        tokens
            .iter()
            .enumerate()
            .map(|(p, &t)| model.forward(t, p).to_vec())
            .collect()
    };
    let (a, b) = ([3, 1, 4, 1], [2, 7, 1, 8]);
    let mut model = Transformer::new(&header, data.clone(), 1 << 20)
        .unwrap()
        .with_sequences(2);
    assert_eq!(model.sequences(), 2);
    let mut turns = (Vec::new(), Vec::new());
    for p in 0..a.len() {
        model.select(0);
        turns.0.push(model.forward(a[p], p).to_vec());
        model.select(1);
        turns.1.push(model.forward(b[p], p).to_vec());
    }
    assert_eq!(turns.0, alone(&a));
    assert_eq!(turns.1, alone(&b));
}

/// The same for a hybrid (Qwen4's layers), whose sequences keep a linear
/// layer's state as well as keys and values.
#[test]
#[ignore = "needs the hybrid test model: cargo xtask models --hybrid"]
fn a_hybrids_sequences_taking_turns_each_get_what_they_would_alone() {
    let file = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../../target/models/hybrid.gguf"
    ))
    .unwrap();
    let header = gguf::read(&file[..]).unwrap();
    let alone = |tokens: &[u32]| -> Vec<Vec<f32>> {
        let mut model = Transformer::new(&header, file.clone(), 256).unwrap();
        tokens
            .iter()
            .enumerate()
            .map(|(p, &t)| model.forward(t, p).to_vec())
            .collect()
    };
    let (a, b) = ([3, 1, 4, 1, 5, 9], [2, 7, 1, 8, 2, 8]);
    let mut model = Transformer::new(&header, file.clone(), 256)
        .unwrap()
        .with_sequences(2);
    let mut turns = (Vec::new(), Vec::new());
    for p in 0..a.len() {
        model.select(0);
        turns.0.push(model.forward(a[p], p).to_vec());
        model.select(1);
        turns.1.push(model.forward(b[p], p).to_vec());
    }
    assert_eq!(turns.0, alone(&a));
    assert_eq!(turns.1, alone(&b));
}

#[test]
fn fidelity_observation_preserves_llama_and_both_qwen3_decoders() {
    let experts = [expert(0), expert(1)];
    let router = [named_weights("a", 8), named_weights("b", 8)];
    for (header, bytes) in [
        tiny_as("llama", 2, true, 1.0),
        tiny_as("qwen3", 2, true, 1.0),
        tiny_qwen(Some((&experts, &router, 2))),
    ] {
        let mut ordinary = Transformer::with_threads(&header, bytes.clone(), 16, 1).unwrap();
        let mut observed = Transformer::with_threads(&header, bytes, 16, 1).unwrap();
        let (layers, width) = (ordinary.config.layers, ordinary.config.embedding);
        let tokens = [3, 1, 4, 1, 5];
        for (position, &token) in tokens.iter().enumerate() {
            let mut seen = 0;
            let actual = observed.forward_observed(token, position, |layer, state| {
                assert_eq!(layer, seen);
                assert_eq!(state.len(), width);
                assert!(state.iter().all(|x| x.is_finite()));
                seen += 1;
            });
            assert_eq!(seen, layers);
            assert_eq!(actual, ordinary.forward(token, position));
        }
        assert!(close(observed.logits(), ordinary.prefill(&tokens, 0)));
    }
}

#[test]
fn fidelity_uniform_attention_has_known_residuals_and_scores() {
    // Q and K vanish, so each attention weight is 1 / prefix length.
    // V reads the sign of the input, rounded through the f16 cache.
    // For [+1, -1] the first attention contribution is +1 and the
    // second is zero. The second block and both FFNs add nothing.
    let experts = [expert(0), expert(1)];
    let router = [named_weights("a", 8), named_weights("b", 8)];
    for (header, mut bytes) in [
        tiny_as("llama", 2, true, 1.0),
        tiny_as("qwen3", 2, true, 1.0),
        tiny_qwen(Some((&experts, &router, 2))),
    ] {
        for t in &header.tensors {
            let start = (header.data + t.offset) as usize;
            let data = &mut bytes[start..start + t.size().unwrap() as usize];
            for (i, value) in data.chunks_exact_mut(4).enumerate() {
                let weight: f32 = match t.name.as_str() {
                    "token_embd.weight" | "output.weight" => match i / 8 {
                        0 => 1.,
                        1 => -1.,
                        _ => 0.,
                    },
                    "blk.0.attn_norm.weight" | "output_norm.weight" => 1.,
                    "blk.0.attn_v.weight" | "blk.0.attn_output.weight" if i % 8 == 0 => 1.,
                    _ => 0.,
                };
                value.copy_from_slice(&weight.to_le_bytes());
            }
        }
        let mut model = Transformer::with_threads(&header, bytes, 4, 1).unwrap();
        for (position, expected) in [2f32, -1.].into_iter().enumerate() {
            let logits = model.forward_observed(position as u32, position, |_, states| {
                assert_eq!(states, &[expected; 8]);
            });
            let score = 8. * f64::from(expected) / (f64::from(expected).powi(2) + 0.00001).sqrt();
            assert!((f64::from(logits[0]) - score).abs() < 1e-5);
            assert!((f64::from(logits[1]) + score).abs() < 1e-5);
            assert_eq!(logits[2..], [0.; 8]);
        }
    }
}
