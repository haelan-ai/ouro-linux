// SPDX-License-Identifier: MPL-2.0

//! NemoChonk's text decoder. Each block reads three residual streams,
//! mixes tokens by gated delta product or multi-query attention, then
//! optionally runs a dense or routed feed-forward. The trailing lookahead
//! block belongs to speculative decoding and never predicts the next token
//! in the ordinary forward pass.

mod cpu;
pub mod schedule;
pub use crate::{q8_0, squared_relu};
pub use cpu::{Backend, Cpu, Decoder, Model, multiply};

use std::collections::{BTreeMap, BTreeSet};

use gguf::{Header, Type, Value};

use crate::{Error, Matrix};

pub const ARCHITECTURE: &str = "nemochonk";

pub fn is(header: &Header) -> bool {
    header.get("general.architecture").and_then(Value::as_str) == Some(ARCHITECTURE)
}

/// The layout of one decoder block. The three kinds of feed-forward are
/// independent of the choice of token mixer.
#[derive(Clone, Copy, Debug)]
pub struct Block {
    pub recurrent: bool,
    pub dense: usize,
    pub routed: usize,
}

/// A validated file layout. Reading it requires only the header and the
/// complete file's length. Offsets always refer to the complete file.
#[derive(Clone, Debug)]
pub struct Layout {
    pub vocabulary: usize,
    pub context: usize,
    pub embedding: usize,
    pub heads: usize,
    pub head: usize,
    pub experts: usize,
    pub used: usize,
    pub epsilon: f32,
    layers: usize,
    pub blocks: Vec<Block>,
    pub groups: usize,
    pub state: usize,
    pub inner: usize,
    pub latent: usize,
    pub index_heads: usize,
    pub index_width: usize,
    pub top: usize,
    pub scale: f32,
    pub norm_epsilon: f32,
    matrices: BTreeMap<String, Matrix>,
}

impl Layout {
    /// Validated byte ranges in the flat file, including the draft block.
    pub fn matrices(&self) -> impl Iterator<Item = (&str, &Matrix)> {
        self.matrices.iter().map(|(name, m)| (name.as_str(), m))
    }

    /// The embedding is read one plain row at a time. Only whole
    /// projection matrices and routed tables can change device layout.
    pub fn products(&self) -> impl Iterator<Item = &Matrix> {
        self.matrices().filter_map(|(name, m)| {
            (name != "token_embd.weight" && matches!(m.r#type, Type::Q8_0 | Type::MXFP4))
                .then_some(m)
        })
    }

    pub fn read(h: &Header, length: usize) -> Result<Self, Error> {
        if !is(h) {
            return Err(Error::Architecture(
                h.get("general.architecture")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .into(),
            ));
        }
        let mut names = BTreeSet::new();
        if h.metadata.iter().any(|(name, _)| !names.insert(name)) {
            return Err(Error::Config);
        }
        let field = |k: &str| {
            let key = format!("nemochonk.{k}");
            h.get(&key).ok_or(Error::Missing(key))
        };
        let number = |v: &Value| {
            v.as_u64()
                .and_then(|u| u32::try_from(u).ok())
                .map(|n| n as usize)
                .ok_or(Error::Config)
        };
        let size =
            |k| number(field(k)?).and_then(|n| if n > 0 { Ok(n) } else { Err(Error::Config) });
        let positive = |k| {
            field(k)?
                .as_f64()
                .map(|n| n as f32)
                .filter(|n| n.is_finite() && *n > 0.)
                .ok_or(Error::Config)
        };
        let count = size("block_count")?;
        let draft = number(field("nextn_predict_layers")?)?;
        let heads = size("attention.head_count")?;
        let head = size("attention.key_length")?;
        let groups = size("ssm.group_count")?;
        let state = size("ssm.state_size")?;
        let inner = size("ssm.inner_size")?;
        let used = size("expert_used_count")?;
        let experts = size("expert_count")?;
        let embedding = size("embedding_length")?;
        let vocabulary = h
            .get("tokenizer.ggml.tokens")
            .and_then(Value::as_array)
            .ok_or(Error::Config)?
            .len();
        if draft > 1
            || count <= draft
            || count > h.tensors.len()
            || size("attention.value_length")? != head
            || size("ssm.conv_kernel")? != 4
            || size("ssm.time_step_rank")? != groups
            || inner != 64 * groups
            || state != 128
            || groups > 256
            || size("hyper_connection.count")? != 3
            || size("expert_shared_count")? != 1
            || size("expert_gating_func")? != 2
            || field("router_bias_space")?.as_str() != Some("score")
            || field("expert_weights_norm")? != &Value::Bool(true)
            || used > experts
            || vocabulary == 0
            || h.get("nemochonk.ssm.decay_min").is_some()
        {
            return Err(Error::Config);
        }
        let array = |key| {
            field(key)?
                .as_array()
                .filter(|a| a.len() == count)
                .ok_or(Error::Config)
        };
        let kv = array("attention.head_count_kv")?;
        let ff = array("feed_forward_length")?;
        let moe = array("expert_feed_forward_length")?;
        let mut blocks = Vec::with_capacity(count);
        for i in 0..count {
            let (kv, dense, routed) = (number(&kv[i])?, number(&ff[i])?, number(&moe[i])?);
            if kv > 1
                || (dense != 0 && routed != 0)
                || (i >= count - draft && (kv != 1 || routed == 0))
            {
                return Err(Error::Config);
            }
            blocks.push(Block {
                recurrent: kv == 0,
                dense,
                routed,
            });
        }
        let mut layout = Self {
            blocks,
            embedding,
            layers: count - draft,
            heads,
            head,
            vocabulary,
            experts,
            used,
            context: size("context_length")?,
            epsilon: positive("attention.layer_norm_rms_epsilon")?,
            groups,
            state,
            inner,
            latent: size("moe_latent_size")?,
            index_heads: size("attention.indexer.head_count")?,
            index_width: size("attention.indexer.key_length")?,
            top: size("attention.indexer.top_k")?,
            scale: positive("expert_weights_scale")?,
            norm_epsilon: positive("attention.layer_norm_epsilon")?,
            matrices: BTreeMap::new(),
        };
        let mut table = BTreeMap::new();
        for t in &h.tensors {
            if table.insert(t.name.as_str(), t).is_some() {
                return Err(Error::Shape(t.name.clone()));
            }
        }
        let mut matrices = BTreeMap::new();
        layout.tensors(|name, kind, dims| {
            let t = table
                .remove(name.as_str())
                .ok_or_else(|| Error::Tensor(name.clone()))?;
            if t.r#type != kind {
                return Err(Error::Weights(name, gguf::Error::Unsupported(t.r#type)));
            }
            if !t
                .dimensions
                .iter()
                .copied()
                .eq(dims.iter().map(|&d| d as u64))
            {
                return Err(Error::Shape(name));
            }
            let bad = || Error::Weights(name.clone(), gguf::Error::Size);
            let start = h
                .data
                .checked_add(t.offset)
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(bad)?;
            let columns = dims[0];
            let rows = dims.get(1).copied().unwrap_or(1);
            let row = kind
                .size(columns as u64)
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(bad)?;
            let size = row
                .checked_mul(rows)
                .and_then(|n| n.checked_mul(dims.get(2).copied().unwrap_or(1)))
                .ok_or_else(bad)?;
            let end = start
                .checked_add(size)
                .filter(|&n| n <= length)
                .ok_or_else(bad)?;
            matrices.insert(
                name,
                Matrix {
                    r#type: kind,
                    columns,
                    rows,
                    bytes: start..end,
                },
            );
            Ok(())
        })?;
        if let Some(name) = table.keys().next() {
            return Err(Error::Shape((*name).into()));
        }
        let mut ranges: Vec<_> = matrices.values().map(|m| &m.bytes).collect();
        ranges.sort_unstable_by_key(|r| r.start);
        if ranges.windows(2).any(|pair| pair[0].end > pair[1].start) {
            return Err(Error::Config);
        }
        layout.matrices = matrices;
        layout.blocks.truncate(count - draft);
        Ok(layout)
    }

    // One specification for both the real file and the small test fixture.
    fn tensors(
        &self,
        mut take: impl FnMut(String, Type, &[usize]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        use Type::{F32, MXFP4, Q8_0};
        let c = self;
        let e = c.embedding;
        for name in ["token_embd", "output"] {
            take(format!("{name}.weight"), Q8_0, &[e, c.vocabulary])?;
        }
        take("output_norm.weight".into(), F32, &[e])?;
        take("hc_head_read.weight".into(), F32, &[3])?;
        for (i, block) in self.blocks.iter().enumerate() {
            let draft = i >= c.layers;
            let mut t =
                |name: &str, kind, shape: &[usize]| take(format!("blk.{i}.{name}"), kind, shape);
            t("attn_norm.weight", F32, &[e])?;
            if draft {
                t("nextn.eh_proj.weight", Q8_0, &[2 * e, e])?;
                for name in [
                    "nextn.shared_head_norm.weight",
                    "nextn.enorm.weight",
                    "nextn.hnorm.weight",
                ] {
                    t(name, F32, &[e])?;
                }
            } else {
                t("hc_attn_read.weight", F32, &[3])?;
                t("hc_attn_mix.weight", F32, &[3, 3])?;
                t("hc_attn_write.weight", F32, &[3])?;
            }
            if block.recurrent {
                let q = self.groups * self.state;
                t("attn_q.weight", Q8_0, &[e, q])?;
                t("attn_k.weight", Q8_0, &[e, 3 * q])?;
                t("attn_v.weight", Q8_0, &[e, 3 * self.inner])?;
                t("attn_gate.weight", Q8_0, &[e, self.inner])?;
                t("attn_output.weight", Q8_0, &[self.inner, e])?;
                t("ssm_conv1d.weight", F32, &[4, 4 * q + 3 * self.inner])?;
                t("ssm_a.weight", F32, &[self.groups])?;
                t("ssm_dt.bias", F32, &[self.groups])?;
                t("ssm_alpha.weight", Q8_0, &[e, self.groups])?;
                t("ssm_beta.weight", Q8_0, &[e, 3 * self.groups])?;
                t("ssm_norm.weight", F32, &[self.inner])?;
            } else {
                let w = self.index_width;
                t("attn_q.weight", Q8_0, &[e, c.heads * c.head])?;
                t("attn_k.weight", Q8_0, &[e, c.head])?;
                t("attn_v.weight", Q8_0, &[e, c.head])?;
                t("attn_output.weight", Q8_0, &[c.heads * c.head, e])?;
                t("indexer.k_norm.weight", F32, &[w])?;
                t("indexer.k_norm.bias", F32, &[w])?;
                t("indexer.q_norm.weight", F32, &[e])?;
                t("indexer.q_norm.bias", F32, &[e])?;
                t("indexer.proj.weight", F32, &[e, self.index_heads])?;
                t("indexer.attn_k.weight", Q8_0, &[e, w])?;
                t("indexer.attn_q_b.weight", Q8_0, &[e, w * self.index_heads])?;
            }
            if block.dense == 0 && block.routed == 0 {
                continue;
            }
            t("ffn_norm.weight", F32, &[e])?;
            if !draft {
                t("hc_ffn_read.weight", F32, &[3])?;
                t("hc_ffn_mix.weight", F32, &[3, 3])?;
                t("hc_ffn_write.weight", F32, &[3])?;
            }
            if block.dense != 0 {
                t("ffn_up.weight", Q8_0, &[e, block.dense])?;
                t("ffn_down.weight", Q8_0, &[block.dense, e])?;
            } else {
                let (r, l, n) = (block.routed, self.latent, c.experts);
                if !draft {
                    t("hc_moe_read.weight", F32, &[3])?;
                }
                t("ffn_pre_exp_norm.weight", F32, &[e])?;
                t("ffn_up_exps.weight", MXFP4, &[l, r, n])?;
                t("ffn_down_exps.weight", MXFP4, &[r, l, n])?;
                t("ffn_gate_inp.weight", F32, &[e, n])?;
                t("exp_probs_b.bias", F32, &[n])?;
                t("ffn_latent_down.weight", Q8_0, &[e, l])?;
                t("ffn_latent_up.weight", Q8_0, &[l, e])?;
                t("ffn_routed_norm.weight", F32, &[l])?;
                t("ffn_up_shexp.weight", Q8_0, &[e, r])?;
                t("ffn_down_shexp.weight", Q8_0, &[r, e])?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
