// SPDX-License-Identifier: MPL-2.0

//! The small Qwen4 file used by the offline checks and by the board tests.

use gguf::{Data, Type, Value};

use super::Result;

pub fn write_hybrid(
    out: impl std::io::Write,
    vocab: u64,
    eos: u64,
    tokenizer: &[(String, Value)],
) -> Result {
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
        tokenizer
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
    gguf::write(out, &metadata, &data)?;
    Ok(())
}

/// `values` in Q8_0: blocks of 32, each its scale as f16, then the 32
/// values over it, rounded, as bytes.
pub fn q8_0(values: &[f32]) -> Vec<u8> {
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
