// SPDX-License-Identifier: MPL-2.0

//! GGUF v3 with the source BERT names, F32 weights and fastest axis first.
//! Retain only the file and its checked matrix views. The same offsets and
//! dimensions supply every forward pass.

use super::{Affine, Encoder, Layer, bounds, floats};
use gguf::{Header, Type, Value};
use std::{
    collections::BTreeSet,
    io::{Error, Result},
    sync::Arc,
};

impl Encoder {
    /// Accept the absolute-position, post-normalized BERT layout. Model
    /// selection and verification of the file's identity belong to the host.
    pub fn new(header: &Header, file: Arc<Vec<u8>>) -> Result<Self> {
        if header.version != 3
            || header.get("general.architecture").and_then(Value::as_str) != Some("bert")
        {
            return Err(Error::other("expected a GGUF v3 BERT encoder"));
        }
        let mut keys = BTreeSet::new();
        if header.metadata.iter().any(|(key, _)| !keys.insert(key)) {
            return Err(Error::other("duplicate encoder metadata"));
        }
        let size = |name: &str, max: usize| {
            let key = format!("bert.{name}");
            header
                .get(&key)
                .and_then(Value::as_u64)
                .and_then(|v| usize::try_from(v).ok())
                .filter(|&v| v > 0 && v <= max)
                .ok_or_else(|| Error::other(format!("missing or invalid {key}")))
        };
        // These admission bounds also bound products used for allocations.
        let context = size("context_length", 512)?;
        let width = size("embedding_length", 4096)?;
        let expanded = size("feed_forward_length", 16384)?;
        let count = size("block_count", 64)?;
        let heads = size("attention.head_count", width)?;
        let head = bounds::head_width(width, heads);
        let pooling = size("pooling_type", usize::MAX)?;
        if head == 0 || bounds::pool_rows(pooling, context) == 0 {
            return Err(Error::other("invalid head partition or pooling mode"));
        }
        let epsilon = header
            .get("bert.attention.layer_norm_epsilon")
            .and_then(Value::as_f64)
            .map(|e| e as f32)
            .filter(|e| e.is_finite() && *e > 0.)
            .ok_or_else(|| Error::other("invalid encoder normalization epsilon"))?;
        let vocab = header
            .get("tokenizer.ggml.tokens")
            .and_then(Value::as_array)
            .filter(|v| !v.is_empty() && v.iter().all(|token| token.as_str().is_some()))
            .ok_or_else(|| Error::other("invalid encoder vocabulary"))?;
        let types = "embeddings.token_type_embeddings.weight";
        let segments = header
            .tensor(types)
            .and_then(|t| t.dimensions.get(1))
            .and_then(|&d| usize::try_from(d).ok())
            .filter(|&n| n > 0)
            .ok_or_else(|| Error::other("missing encoder segment table"))?;

        // Every expected name below occurs exactly once. Reject unsupported
        // weights, overlapping tensors and out-of-file offsets before use.
        if header.tensors.len() != 5 + 16 * count {
            return Err(Error::other("unexpected encoder tensor count"));
        }
        let data = usize::try_from(header.data).map_err(Error::other)?;
        let alignment = match header.get("general.alignment") {
            Some(value) => value.as_u64().unwrap_or(0),
            None => gguf::ALIGNMENT,
        };
        if !alignment.is_power_of_two()
            || header.data == 0
            || !header.data.is_multiple_of(alignment)
        {
            return Err(Error::other("invalid encoder tensor alignment"));
        }
        let mut spans = Vec::new();
        let mut tensor = |name: &str, columns: usize, rows: Option<usize>| {
            let t = header
                .tensor(name)
                .ok_or_else(|| Error::other(format!("missing {name}")))?;
            if t.r#type != Type::F32
                || t.dimensions.len() != 1 + usize::from(rows.is_some())
                || !t.offset.is_multiple_of(alignment)
            {
                return Err(Error::other(format!("invalid encoder tensor {name}")));
            }
            let m = crate::matrix(header, data, file.len(), name, columns, rows.unwrap_or(1))
                .map_err(Error::other)?;
            spans.push(m.bytes.clone());
            Ok(m)
        };
        let words = tensor(
            "embeddings.word_embeddings.weight",
            width,
            Some(vocab.len()),
        )?;
        let positions = tensor(
            "embeddings.position_embeddings.weight",
            width,
            Some(context),
        )?;
        let segments = tensor(types, width, Some(segments))?;
        let mut affine = |prefix: &str, input, output: Option<usize>| -> Result<Affine> {
            Ok(Affine {
                weight: tensor(&format!("{prefix}.weight"), input, output)?,
                bias: tensor(&format!("{prefix}.bias"), output.unwrap_or(input), None)?,
            })
        };
        let norm = affine("embeddings.LayerNorm", width, None)?;
        let mut layers = Vec::with_capacity(count);
        for i in 0..count {
            let mut pair = |name: &str, input, output| {
                affine(&format!("encoder.layer.{i}.{name}"), input, output)
            };
            layers.push(Layer {
                query: pair("attention.self.query", width, Some(width))?,
                key: pair("attention.self.key", width, Some(width))?,
                value: pair("attention.self.value", width, Some(width))?,
                attention: pair("attention.output.dense", width, Some(width))?,
                attention_norm: pair("attention.output.LayerNorm", width, None)?,
                intermediate: pair("intermediate.dense", width, Some(expanded))?,
                output: pair("output.dense", expanded, Some(width))?,
                output_norm: pair("output.LayerNorm", width, None)?,
            });
        }
        spans.sort_unstable_by_key(|span| span.start);
        if spans.windows(2).any(|pair| pair[0].end > pair[1].start) {
            return Err(Error::other("overlapping encoder tensors"));
        }
        for span in spans {
            if !floats(&file[span]).all(f32::is_finite) {
                return Err(Error::other("nonfinite encoder weights"));
            }
        }
        Ok(Self {
            file,
            words,
            positions,
            segments,
            norm,
            layers,
            head,
            pooling,
            epsilon,
        })
    }
}
