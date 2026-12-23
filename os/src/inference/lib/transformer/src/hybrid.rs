// SPDX-License-Identifier: MPL-2.0

//! Qwen4's hybrid (llama.cpp's `qwen4exp`), on the CPU: the reference the
//! GPU's kernels are checked against, as llama.cpp computes it.
//!
//! Three of every four layers mix tokens with Gated DeltaNet, a linear
//! attention that carries a state from token to token in place of a key
//! and value cache; the fourth attends over the cache, sparsely, to the
//! blocks of four tokens an indexer scores highest, and its own unfinished
//! block. The residual is four streams, not one, each layer reading a
//! gated mix of them and adding its output back to each by a weight of its
//! own (hyper-connections), in place of the layer norms. Every
//! feed-forward is a mixture of experts with a shared expert, and one
//! layer adds an embedding of the token's last bigram and trigram, hashed
//! into a table of its own.
//!
//! A step reads the state the steps before it left, so going back to an
//! earlier position runs the sequence again from its start, from the tokens
//! it keeps.

mod blocks;

use std::{ops::Range, sync::Arc};

use gguf::{Header, Value};

use crate::{
    Config, Error, Experts, Matrix, Pool, Rotation, experts, matrix,
    ordered::{attention_softmax, direction, exp_scalar, rms_norm, route, silu},
    product::ordered_dot,
};

/// The architecture's name in a file.
pub const ARCHITECTURE: &str = "qwen4exp";

/// Its metadata, by key, under the architecture's name.
fn key(k: &str) -> String {
    format!("{ARCHITECTURE}.{k}")
}

/// A hybrid model, loaded, with its sequence so far.
pub struct Hybrid<S = Arc<Vec<u8>>> {
    pub config: Config,
    file: S,
    pool: Pool,
    sizes: Sizes,
    embedding: Matrix,
    layers: Vec<Layer>,
    ple: Ple,
    head: Mix,
    output: Matrix,
    rotary: Rotary,
    state: State,
    logits: Vec<f32>,
}

/// A hybrid's weights, found in its file and checked: each matrix's place
/// and shape, and the small vectors read out. What running one starts
/// from, on the CPU here or on an accelerator.
pub struct Weights {
    pub config: Config,
    pub sizes: Sizes,
    pub embedding: Matrix,
    pub layers: Vec<Layer>,
    pub ple: Ple,
    /// The mixer that collapses the streams before the output.
    pub head: Mix,
    pub output: Matrix,
    /// Shared by the attention heads and the indexer.
    pub rotary: Rotary,
}

/// The sizes a hybrid's metadata gives, beyond `Config`'s.
#[derive(Clone, Copy, Debug)]
pub struct Sizes {
    /// Residual streams, and the rank of the gates that mix them.
    pub streams: usize,
    pub low: usize,
    /// Gated DeltaNet: key heads, value heads, each head's width, and the
    /// convolution's length.
    pub k_heads: usize,
    pub v_heads: usize,
    pub state: usize,
    pub kernel: usize,
    /// How many of a head's values rotary embedding turns.
    pub rotated: usize,
    /// The indexer: its heads, their width, the tokens it keeps, and the
    /// tokens in a block.
    pub index_heads: usize,
    pub index_width: usize,
    pub index_keep: usize,
    pub block: usize,
    /// The shared expert's width.
    pub shared: usize,
}

/// A hyper-connection mixer: the streams' norm, then a low-rank gate (and
/// the weights each stream's residual takes the output by, its last rows,
/// where it has them).
pub struct Mix {
    pub norm: Vec<f32>,
    pub down: Matrix,
    pub up: Matrix,
}

pub enum Mixer {
    Linear(Linear),
    Full(Full),
}

/// A Gated DeltaNet layer's weights.
pub struct Linear {
    /// q, k and v, then z, the output's gate.
    pub qkvz: Matrix,
    /// The causal convolution over q, k and v: `kernel` taps a channel.
    pub conv: Vec<f32>,
    /// beta, then alpha, a value head each.
    pub beta_alpha: Matrix,
    /// -exp(A_log), and the time step's bias, a value head each.
    pub a: Vec<f32>,
    pub dt: Vec<f32>,
    pub norm: Vec<f32>,
    pub out: Matrix,
}

/// A full-attention layer's weights, with its indexer's.
pub struct Full {
    /// Each query head, then its output gate.
    pub q: Matrix,
    pub k: Matrix,
    pub v: Matrix,
    pub q_norm: Vec<f32>,
    pub k_norm: Vec<f32>,
    pub o: Matrix,
    pub index_q: Matrix,
    pub index_k: Matrix,
    pub index_q_norm: Vec<f32>,
    pub index_k_norm: Vec<f32>,
}

pub struct Ffn {
    pub router: Matrix,
    pub gate: Vec<Matrix>,
    pub up: Vec<Matrix>,
    pub down: Vec<Matrix>,
    pub shared_router: Vec<f32>,
    pub shared_gate: Matrix,
    pub shared_up: Matrix,
    pub shared_down: Matrix,
}

pub struct Layer {
    pub attention: Mix,
    pub mixer: Mixer,
    pub feed_forward: Mix,
    pub ffn: Ffn,
}

/// The n-gram embedding, on one layer.
pub struct Ple {
    pub layer: usize,
    /// One row a hashed n-gram: `width` values.
    pub table: Matrix,
    pub width: usize,
    pub key: Matrix,
    pub value: Matrix,
    pub norm_key: Vec<f32>,
    pub norm_query: Vec<f32>,
    pub norm_conv: Vec<f32>,
    /// The depthwise convolution, `kernel` taps a channel, dilated by the
    /// n-gram's length.
    pub conv: Vec<f32>,
    pub kernel: usize,
    pub ngram: usize,
    pub per_gram: usize,
    pub eos: u32,
    pub multipliers: Vec<u64>,
    pub offsets: Vec<u64>,
    pub vocabularies: Vec<u64>,
}

impl Ple {
    /// The table's rows the last token of `tokens`, the sequence so far,
    /// gathers, in order: for each n-gram from the bigram up, each of its
    /// heads (`(n - 2) * per_gram + g`). The token, then each before it
    /// back to the n-gram's length; one missing, or the end of a text,
    /// reads as the end of a text, and so does every one before it. Each
    /// n-gram is its tokens times their multipliers, xored, then taken
    /// modulo each head's vocabulary, past its offset.
    pub fn rows(&self, tokens: &[u32]) -> Vec<usize> {
        let Some(now) = tokens.len().checked_sub(1) else {
            return Vec::new();
        };
        let mut context = vec![u64::from(tokens[now])];
        let mut cut = false;
        for back in 1..self.ngram {
            let before = now.checked_sub(back).map(|t| tokens[t]);
            cut = cut || before.is_none_or(|t| t == self.eos);
            context.push(u64::from(if cut {
                self.eos
            } else {
                before.unwrap_or(self.eos)
            }));
        }
        let mut rows = Vec::with_capacity((self.ngram - 1) * self.per_gram);
        for n in 2..=self.ngram {
            let mixed = context[..n]
                .iter()
                .zip(&self.multipliers)
                .map(|(t, m)| t.wrapping_mul(*m))
                .fold(0, |mixed, term| mixed ^ term);
            for g in 0..self.per_gram {
                let h = (n - 2) * self.per_gram + g;
                rows.push((mixed % self.vocabularies[h] + self.offsets[h]) as usize);
            }
        }
        rows
    }
}

/// What a sequence left, set aside while another runs.
pub(crate) struct Saved {
    state: State,
    logits: Vec<f32>,
}

/// What the sequence so far left: the tokens, then each layer's.
struct State {
    tokens: Vec<u32>,
    layers: Vec<LayerState>,
    /// The n-gram convolution's inputs so far, newest last, `(kernel - 1)
    /// * ngram` of them.
    ple: Vec<Vec<f32>>,
}

enum LayerState {
    /// The convolution's last inputs, oldest first, and each value head's
    /// state, `M[j][i]` (row j, a value's, then a key's i).
    Linear {
        conv: Vec<Vec<f32>>,
        heads: Vec<f32>,
    },
    /// Keys and values by position, as f16 bits; the indexer's raw keys by
    /// position, and its pooled key of each whole block.
    Full {
        keys: Vec<u16>,
        values: Vec<u16>,
        raw: Vec<f32>,
        pooled: Vec<f32>,
    },
}

impl Weights {
    /// The weights of the hybrid whose header is `header`, in a file of
    /// `length` bytes (parts back to back) that `bytes` reads ranges of,
    /// for at most `context` tokens: only the small vectors are read, so the
    /// file needn't be in memory.
    pub fn read(
        header: &Header,
        length: usize,
        context: usize,
        bytes: &mut dyn FnMut(Range<usize>) -> Result<Vec<u8>, gguf::Error>,
    ) -> Result<Weights, Error> {
        let data = usize::try_from(header.data).map_err(|_| Error::Config)?;
        let size = |k: &str| {
            header
                .get(&key(k))
                .and_then(Value::as_u64)
                .map(|n| n as usize)
                .ok_or_else(|| Error::Missing(key(k)))
        };
        let float = |k: &str| {
            header
                .get(&key(k))
                .and_then(Value::as_f64)
                .map(|f| f as f32)
                .ok_or_else(|| Error::Missing(key(k)))
        };
        let list = |k: &str| -> Result<Vec<u64>, Error> {
            header
                .get(&key(k))
                .and_then(Value::as_array)
                .and_then(|a| a.iter().map(Value::as_u64).collect())
                .ok_or_else(|| Error::Missing(key(k)))
        };
        let e = size("embedding_length")?;
        // The multi-token prediction layers come after the trunk's.
        let layers = size("block_count")? - size("nextn_predict_layers").unwrap_or(0);
        let heads = size("attention.head_count")?;
        let kv_heads = size("attention.head_count_kv")?;
        let head = size("attention.key_length")?;
        let vocabulary = header
            .tensor("token_embd.weight")
            .and_then(|t| t.dimensions.get(1))
            .map(|&n| n as usize)
            .ok_or_else(|| Error::Tensor("token_embd.weight".into()))?;
        let experts_ = Experts {
            count: size("expert_count")?,
            used: size("expert_used_count")?,
            hidden: size("expert_feed_forward_length")?,
            normalize: true,
        };
        let config = Config {
            embedding: e,
            hidden: experts_.hidden,
            layers,
            heads,
            kv_heads,
            head,
            vocabulary,
            context: size("context_length")?.min(context.max(1)),
            epsilon: float("attention.layer_norm_rms_epsilon")?,
            rope_base: float("rope.freq_base")?,
            rotation: Rotation::Halves,
            experts: Some(experts_),
        };
        let sizes = Sizes {
            streams: size("hyper_connection.count")?,
            low: size("hyper_connection.low_rank")?,
            k_heads: size("ssm.group_count")?,
            v_heads: size("ssm.time_step_rank")?,
            state: size("ssm.state_size")?,
            kernel: size("ssm.conv_kernel")?,
            rotated: size("rope.dimension_count")?,
            index_heads: size("attention.indexer.head_count")?,
            index_width: size("attention.indexer.key_length")?,
            index_keep: size("attention.indexer.top_k")?,
            block: 4,
            shared: size("expert_shared_feed_forward_length")?,
        };
        let recurrent: Vec<bool> = match header.get(&key("attention.recurrent_layers")) {
            Some(Value::Array(values)) => values
                .iter()
                .map(|v| matches!(v, Value::Bool(true)))
                .collect(),
            _ => {
                let interval = size("full_attention_interval")?;
                (0..layers).map(|l| (l + 1) % interval != 0).collect()
            }
        };
        let ratios = list("attention.compress_ratios")?;
        let block = ratios.iter().copied().find(|&r| r > 0).unwrap_or(4) as usize;
        let sizes = Sizes { block, ..sizes };
        let s = sizes;
        let hc = s.streams * e;
        if heads == 0
            || kv_heads == 0
            || !heads.is_multiple_of(kv_heads)
            || s.v_heads == 0
            || s.k_heads == 0
            || !s.v_heads.is_multiple_of(s.k_heads)
            || s.rotated > head
            || s.rotated > s.index_width
            || s.block == 0
        {
            return Err(Error::Config);
        }

        let matrix = |name: &str, columns: usize, rows: usize| {
            matrix(header, data, length, name, columns, rows)
        };
        let bytes = std::cell::RefCell::new(bytes);
        let floats = |m: &Matrix, name: &str| -> Result<Vec<f32>, Error> {
            let failed = |err| Error::Weights(name.into(), err);
            let mut out = vec![0.0; m.columns * m.rows];
            let read = (bytes.borrow_mut())(m.bytes.clone()).map_err(failed)?;
            m.r#type.dequantize(&read, &mut out).map_err(failed)?;
            Ok(out)
        };
        let vector = |name: &str, width: usize| floats(&matrix(name, width, 1)?, name);
        let taps =
            |name: &str, taps: usize, channels: usize| floats(&matrix(name, taps, channels)?, name);
        let mix = |prefix: &str, inject: bool| -> Result<Mix, Error> {
            let rows = s.low + if inject { s.streams } else { 0 };
            let down = if inject {
                format!("{prefix}_down_inject.weight")
            } else {
                format!("{prefix}_down.weight")
            };
            Ok(Mix {
                norm: vector(&format!("{prefix}_norm.weight"), hc)?,
                down: matrix(&down, hc, rows)?,
                up: matrix(&format!("{prefix}_up.weight"), s.low, hc)?,
            })
        };

        let qkv = 2 * s.k_heads * s.state + s.v_heads * s.state;
        let inner = s.v_heads * s.state;
        let mut built = Vec::with_capacity(layers);
        for l in 0..layers {
            let name = |t: &str| format!("blk.{l}.{t}");
            let mixer = if recurrent.get(l).copied().unwrap_or(true) {
                Mixer::Linear(Linear {
                    qkvz: matrix(&name("attn_qkv_gate.weight"), e, qkv + inner)?,
                    conv: taps(&name("ssm_conv1d.weight"), s.kernel, qkv)?,
                    beta_alpha: matrix(&name("ssm_beta_alpha.weight"), e, 2 * s.v_heads)?,
                    a: vector(&name("ssm_a"), s.v_heads)?,
                    dt: vector(&name("ssm_dt.bias"), s.v_heads)?,
                    norm: vector(&name("ssm_norm.weight"), s.state)?,
                    out: matrix(&name("ssm_out.weight"), inner, e)?,
                })
            } else {
                Mixer::Full(Full {
                    q: matrix(&name("attn_q.weight"), e, 2 * heads * head)?,
                    k: matrix(&name("attn_k.weight"), e, kv_heads * head)?,
                    v: matrix(&name("attn_v.weight"), e, kv_heads * head)?,
                    q_norm: vector(&name("attn_q_norm.weight"), head)?,
                    k_norm: vector(&name("attn_k_norm.weight"), head)?,
                    o: matrix(&name("attn_output.weight"), heads * head, e)?,
                    index_q: matrix(
                        &name("indexer.q_proj.weight"),
                        e,
                        s.index_heads * s.index_width,
                    )?,
                    index_k: matrix(&name("indexer.k_proj.weight"), e, s.index_width)?,
                    index_q_norm: vector(&name("indexer.q_norm.weight"), s.index_width)?,
                    index_k_norm: vector(&name("indexer.k_norm.weight"), s.index_width)?,
                })
            };
            let each = |t: &str, columns: usize, rows: usize| {
                experts(
                    header,
                    data,
                    length,
                    &name(t),
                    columns,
                    rows,
                    experts_.count,
                )
            };
            built.push(Layer {
                attention: mix(&format!("blk.{l}.hc_attn"), true)?,
                mixer,
                feed_forward: mix(&format!("blk.{l}.hc_ffn"), true)?,
                ffn: Ffn {
                    router: matrix(&name("ffn_gate_inp.weight"), e, experts_.count)?,
                    gate: each("ffn_gate_exps.weight", e, experts_.hidden)?,
                    up: each("ffn_up_exps.weight", e, experts_.hidden)?,
                    down: each("ffn_down_exps.weight", experts_.hidden, e)?,
                    shared_router: vector(&name("ffn_gate_inp_shexp.weight"), e)?,
                    shared_gate: matrix(&name("ffn_gate_shexp.weight"), e, s.shared)?,
                    shared_up: matrix(&name("ffn_up_shexp.weight"), e, s.shared)?,
                    shared_down: matrix(&name("ffn_down_shexp.weight"), s.shared, e)?,
                },
            });
        }

        let ple_layer = list("ple.layers")?
            .first()
            .map(|&l| l as usize)
            .ok_or_else(|| Error::Missing(key("ple.layers")))?;
        let width = size("embedding_length_per_layer_input")?;
        let ngram = size("ple.ngram_size")?;
        let per_gram = size("ple.heads_per_ngram")?;
        let ple_heads = (ngram - 1) * per_gram;
        let rows = header
            .tensor("per_layer_token_embd.weight")
            .and_then(|t| t.dimensions.get(1))
            .map(|&n| n as usize)
            .ok_or_else(|| Error::Tensor("per_layer_token_embd.weight".into()))?;
        let pname = |t: &str| format!("blk.{ple_layer}.{t}");
        let kernel = size("ple.conv_kernel")?;
        let ple = Ple {
            layer: ple_layer,
            table: matrix("per_layer_token_embd.weight", width, rows)?,
            width,
            key: matrix(&pname("ple_key.weight"), ple_heads * width, hc)?,
            value: matrix(&pname("ple_value.weight"), ple_heads * width, e)?,
            norm_key: vector(&pname("ple_norm_key.weight"), hc)?,
            norm_query: vector(&pname("ple_norm_query.weight"), hc)?,
            norm_conv: vector(&pname("ple_norm_conv.weight"), hc)?,
            conv: taps(&pname("ple_conv1d.weight"), kernel, hc)?,
            kernel,
            ngram,
            per_gram,
            eos: size("ple.eos_token_id")? as u32,
            multipliers: list("ple.layer_multipliers")?,
            offsets: list("ple.head_offsets")?,
            vocabularies: list("ple.head_vocab_sizes")?,
        };
        if ple.multipliers.len() < ngram
            || ple.offsets.len() != ple_heads
            || ple.vocabularies.len() != ple_heads
            || ple.vocabularies.contains(&0)
        {
            return Err(Error::Config);
        }

        let rotary = Rotary::new(s.rotated, config.rope_base);
        Ok(Weights {
            embedding: matrix("token_embd.weight", e, vocabulary)?,
            head: mix("output_hc", false)?,
            output: matrix("output.weight", e, vocabulary)?,
            layers: built,
            ple,
            rotary,
            sizes,
            config,
        })
    }
}

/// Where a checked hybrid reads weights. The resident decoder borrows its
/// matrices. A file-backed comparison can read only the matrices it uses.
pub trait Storage {
    fn read(&self, range: Range<usize>) -> Result<Vec<u8>, gguf::Error>;

    fn multiply(
        &self,
        pool: &Pool,
        out: &mut [f32],
        m: &Matrix,
        x: &[f32],
    ) -> Result<(), gguf::Error> {
        let bytes = self.read(m.bytes.clone())?;
        if bytes.len() != m.bytes.len() {
            return Err(gguf::Error::Size);
        }
        let local = Matrix {
            bytes: 0..bytes.len(),
            ..m.clone()
        };
        pool.multiply_ordered(out, &Arc::new(bytes), &local, x);
        Ok(())
    }
}

impl Storage for Arc<Vec<u8>> {
    fn read(&self, range: Range<usize>) -> Result<Vec<u8>, gguf::Error> {
        self.get(range).map(<[u8]>::to_vec).ok_or(gguf::Error::Size)
    }

    fn multiply(
        &self,
        pool: &Pool,
        out: &mut [f32],
        m: &Matrix,
        x: &[f32],
    ) -> Result<(), gguf::Error> {
        pool.multiply_ordered(out, self, m, x);
        Ok(())
    }
}

impl Hybrid {
    /// Loads the hybrid whose header is `header` from `file`, its whole
    /// GGUF file (parts back to back), for at most `context` tokens.
    pub fn new(header: &Header, file: Vec<u8>, context: usize) -> Result<Hybrid, Error> {
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        Self::load(header, file.len(), context, Arc::new(file), threads)
    }
}

impl<S: Storage> Hybrid<S> {
    /// Resolve the layout against the same storage used for each prediction.
    pub fn load(
        header: &Header,
        length: usize,
        context: usize,
        file: S,
        threads: usize,
    ) -> Result<Self, Error> {
        let Weights {
            config,
            sizes,
            embedding,
            layers,
            ple,
            head,
            output,
            rotary,
        } = Weights::read(header, length, context, &mut |range| file.read(range))?;
        let state = State::new(&config, &sizes, &layers, &ple);
        Ok(Hybrid {
            logits: vec![0.0; config.vocabulary],
            embedding,
            head,
            output,
            layers,
            ple,
            rotary,
            state,
            pool: Pool::new(threads),
            sizes,
            config,
            file,
        })
    }

    /// The logits the last step left.
    pub fn logits(&self) -> &[f32] {
        &self.logits
    }

    /// A sequence's state as it starts, for another sequence.
    pub(crate) fn fresh(&self) -> Saved {
        Saved {
            state: State::new(&self.config, &self.sizes, &self.layers, &self.ple),
            logits: vec![0.0; self.config.vocabulary],
        }
    }

    /// Runs in `incoming` from now, and gives what this sequence left.
    pub(crate) fn swap(&mut self, incoming: Saved) -> Saved {
        Saved {
            state: std::mem::replace(&mut self.state, incoming.state),
            logits: std::mem::replace(&mut self.logits, incoming.logits),
        }
    }
}

impl Hybrid {
    /// Runs `tokens` from `start`, a step each, and gives the logits after
    /// the last. Before the tokens kept, it runs those up to `start` again
    /// from a fresh state, since a step's state can't be taken back.
    pub fn prefill(&mut self, tokens: &[u32], start: usize) -> &[f32] {
        self.observe(tokens, start, |_, _| {})
    }

    pub(crate) fn observe(
        &mut self,
        tokens: &[u32],
        start: usize,
        mut observe: impl FnMut(usize, &[f32]),
    ) -> &[f32] {
        assert!(!tokens.is_empty(), "nothing to run");
        assert!(
            start + tokens.len() <= self.config.context,
            "position {} is past the context",
            start + tokens.len() - 1
        );
        if start != self.state.tokens.len() {
            let kept: Vec<u32> = self.state.tokens[..start.min(self.state.tokens.len())].to_vec();
            assert_eq!(kept.len(), start, "position {start} is past the sequence");
            self.state = State::new(&self.config, &self.sizes, &self.layers, &self.ple);
            for &token in &kept {
                self.step(token, |_, _| {})
                    .expect("validated resident weights");
            }
        }
        for &token in tokens {
            self.step(token, &mut observe)
                .expect("validated resident weights");
        }
        &self.logits
    }
}

impl<S: Storage> Hybrid<S> {
    /// Advance one token and observe the residual after each complete block.
    /// A failed read invalidates the prefix. Replay from zero to retry.
    pub fn step(
        &mut self,
        token: u32,
        mut observe: impl FnMut(usize, &[f32]),
    ) -> Result<&[f32], gguf::Error> {
        if token as usize >= self.config.vocabulary
            || self.state.tokens.len() >= self.config.context
        {
            return Err(gguf::Error::Size);
        }
        let layers = std::mem::take(&mut self.layers);
        let result = self.advance(token, &layers, &mut observe);
        self.layers = layers;
        if let Err(error) = result {
            self.state = State::new(&self.config, &self.sizes, &self.layers, &self.ple);
            self.logits.fill(0.);
            return Err(error);
        }
        Ok(&self.logits)
    }

    fn advance(
        &mut self,
        token: u32,
        layers: &[Layer],
        observe: &mut impl FnMut(usize, &[f32]),
    ) -> Result<(), gguf::Error> {
        let e = self.config.embedding;
        let streams = self.sizes.streams;
        let position = self.state.tokens.len();
        self.state.tokens.push(token);
        let mut x = vec![0.0; e];
        let size = self.embedding.row_bytes();
        let at = self.embedding.bytes.start + token as usize * size;
        self.embedding
            .r#type
            .dequantize(&self.file.read(at..at + size)?, &mut x)?;
        // Every stream starts as the embedding.
        let mut residual: Vec<f32> = (0..streams).flat_map(|_| x.iter().copied()).collect();
        for (l, layer) in layers.iter().enumerate() {
            if l == self.ple.layer {
                self.ple(&mut residual)?;
            }
            let (mixed, inject) = self.mix(&layer.attention, &residual)?;
            let out = match &layer.mixer {
                Mixer::Linear(linear) => self.linear(linear, l, &mixed)?,
                Mixer::Full(full) => self.full(full, l, &mixed, position)?,
            };
            combine(&mut residual, &out, &inject);
            let (mixed, inject) = self.mix(&layer.feed_forward, &residual)?;
            let out = self.ffn(&layer.ffn, &mixed)?;
            combine(&mut residual, &out, &inject);
            observe(l, &residual);
        }
        let (mixed, _) = self.mix(&self.head, &residual)?;
        self.file
            .multiply(&self.pool, &mut self.logits, &self.output, &mixed)
    }

    /// A hyper-connection mix of the streams: each normed, then gated by a
    /// low-rank map of them all, and averaged; and the weights each stream
    /// takes the block's output by, where the mixer has them.
    fn mix(&self, mix: &Mix, residual: &[f32]) -> Result<(Vec<f32>, Vec<f32>), gguf::Error> {
        let e = self.config.embedding;
        let s = self.sizes;
        let mut normed = vec![0.0; residual.len()];
        for ((out, x), w) in normed
            .chunks_exact_mut(e)
            .zip(residual.chunks_exact(e))
            .zip(mix.norm.chunks_exact(e))
        {
            rms_norm(out, x, w, self.config.epsilon);
        }
        let mut down = vec![0.0; mix.down.rows];
        self.file
            .multiply(&self.pool, &mut down, &mix.down, &normed)?;
        for d in &mut down {
            *d /= s.streams as f32;
        }
        let inject = down.split_off(s.low);
        for d in &mut down {
            *d = silu(*d);
        }
        let mut gate = vec![0.0; residual.len()];
        self.file.multiply(&self.pool, &mut gate, &mix.up, &down)?;
        let mut mixed = vec![0.0; e];
        for (x, g) in normed.chunks_exact(e).zip(gate.chunks_exact(e)) {
            // Added stream by stream, in order, as llama.cpp adds them.
            for (m, (x, g)) in mixed.iter_mut().zip(x.iter().zip(g)) {
                *m = x.mul_add(sigmoid(*g), *m);
            }
        }
        for m in &mut mixed {
            *m /= s.streams as f32;
        }
        Ok((mixed, inject))
    }

    /// A Gated DeltaNet layer on `x`.
    fn linear(&mut self, w: &Linear, l: usize, x: &[f32]) -> Result<Vec<f32>, gguf::Error> {
        let s = self.sizes;
        let epsilon = self.config.epsilon;
        let (width, k_heads, v_heads) = (s.state, s.k_heads, s.v_heads);
        let qkv = 2 * k_heads * width + v_heads * width;
        let mut qkvz = vec![0.0; w.qkvz.rows];
        self.file.multiply(&self.pool, &mut qkvz, &w.qkvz, x)?;
        let z = qkvz.split_off(qkv);
        let mut beta_alpha = vec![0.0; w.beta_alpha.rows];
        self.file
            .multiply(&self.pool, &mut beta_alpha, &w.beta_alpha, x)?;
        let LayerState::Linear { conv, heads } = &mut self.state.layers[l] else {
            unreachable!("a linear layer's state is linear")
        };
        // The causal convolution: each channel's last taps, this token's
        // last.
        conv.push(qkvz);
        let mut mixed = vec![0.0; qkv];
        for (c, m) in mixed.iter_mut().enumerate() {
            let mut sum = 0.0;
            for (k, column) in conv.iter().enumerate() {
                sum += column[c] * w.conv[k + s.kernel * c];
            }
            *m = silu(sum);
        }
        conv.remove(0);
        let (q, rest) = mixed.split_at_mut(k_heads * width);
        let (k, v) = rest.split_at_mut(k_heads * width);
        for head in q.chunks_exact_mut(width).chain(k.chunks_exact_mut(width)) {
            direction(head, epsilon);
        }
        let scale = 1.0 / (width as f32).sqrt();
        let mut out = vec![0.0; v_heads * width];
        for h in 0..v_heads {
            // Value heads are tiled over the key heads, as the file orders
            // them.
            let kh = h % k_heads;
            let (q, k, v) = (
                &q[kh * width..][..width],
                &k[kh * width..][..width],
                &v[h * width..][..width],
            );
            let beta = sigmoid(beta_alpha[h]);
            let gate = softplus(beta_alpha[v_heads + h] + w.dt[h]) * w.a[h];
            let decay = exp_scalar(gate);
            let m = &mut heads[h * width * width..][..width * width];
            for value in m.iter_mut() {
                *value *= decay;
            }
            for (j, row) in m.chunks_exact_mut(width).enumerate() {
                let sum: f32 = ordered_dot(row, k.iter().copied());
                let delta = (v[j] - sum) * beta;
                for (m, k) in row.iter_mut().zip(k) {
                    *m = delta.mul_add(*k, *m);
                }
                out[h * width + j] = ordered_dot(row, q.iter().copied()) * scale;
            }
        }

        // Each head normed, then gated by z.
        for (o, z) in out.chunks_exact_mut(width).zip(z.chunks_exact(width)) {
            let raw = o.to_vec();
            rms_norm(o, &raw, &w.norm, epsilon);
            for (o, z) in o.iter_mut().zip(z) {
                *o *= sigmoid(*z);
            }
        }
        let mut result = vec![0.0; self.config.embedding];
        self.file.multiply(&self.pool, &mut result, &w.out, &out)?;
        Ok(result)
    }

    /// A full-attention layer on `x` at `position`: over the blocks the
    /// indexer picks, and the token's own unfinished block.
    fn full(
        &mut self,
        w: &Full,
        l: usize,
        x: &[f32],
        position: usize,
    ) -> Result<Vec<f32>, gguf::Error> {
        let c = &self.config;
        let s = self.sizes;
        let (head, heads, kv) = (c.head, c.heads, c.kv_heads * c.head);
        let mut qg = vec![0.0; w.q.rows];
        self.file.multiply(&self.pool, &mut qg, &w.q, x)?;
        let mut k = vec![0.0; kv];
        self.file.multiply(&self.pool, &mut k, &w.k, x)?;
        let mut v = vec![0.0; kv];
        self.file.multiply(&self.pool, &mut v, &w.v, x)?;
        let mut index_q = vec![0.0; w.index_q.rows];
        self.file
            .multiply(&self.pool, &mut index_q, &w.index_q, x)?;
        let mut raw = vec![0.0; s.index_width];
        self.file.multiply(&self.pool, &mut raw, &w.index_k, x)?;
        // Each query head and its gate, side by side.
        let mut q = vec![0.0; heads * head];
        let mut gate = vec![0.0; heads * head];
        for (h, both) in qg.chunks_exact(2 * head).enumerate() {
            q[h * head..][..head].copy_from_slice(&both[..head]);
            gate[h * head..][..head].copy_from_slice(&both[head..]);
        }
        let angles = self.rotary.table(position);
        for one in q.chunks_exact_mut(head) {
            let raw = one.to_vec();
            rms_norm(one, &raw, &w.q_norm, c.epsilon);
            rope_part(one, &angles);
        }
        for one in k.chunks_exact_mut(head) {
            let raw = one.to_vec();
            rms_norm(one, &raw, &w.k_norm, c.epsilon);
            rope_part(one, &angles);
        }
        for one in index_q.chunks_exact_mut(s.index_width) {
            let raw = one.to_vec();
            rms_norm(one, &raw, &w.index_q_norm, c.epsilon);
            rope_part(one, &angles);
        }
        let LayerState::Full {
            keys,
            values,
            raw: raws,
            pooled,
        } = &mut self.state.layers[l]
        else {
            unreachable!("a full layer's state is full")
        };
        for (cache, new) in [(&mut *keys, &k), (&mut *values, &v)] {
            for (h, f) in cache[position * kv..][..kv].iter_mut().zip(new) {
                *h = gguf::to_half(*f);
            }
        }
        raws[position * s.index_width..][..s.index_width].copy_from_slice(&raw);
        // A block whole at this token: its pooled key, the mean of its
        // raw keys, normed and turned to its first member's position.
        if (position + 1).is_multiple_of(s.block) {
            let b = position / s.block;
            let mut mean = vec![0.0; s.index_width];
            for t in b * s.block..(b + 1) * s.block {
                for (m, r) in mean
                    .iter_mut()
                    .zip(&raws[t * s.index_width..][..s.index_width])
                {
                    *m += r;
                }
            }
            for m in &mut mean {
                *m /= s.block as f32;
            }
            let key = &mut pooled[b * s.index_width..][..s.index_width];
            rms_norm(key, &mean, &w.index_k_norm, c.epsilon);
            rope_part(key, &self.rotary.table(b * s.block));
        }
        // The blocks whole so far, and the indexer's pick of them.
        let (whole, keep) = blocks::counts(position + 1, s.block, s.index_keep);
        let mut picked: Vec<usize> = (0..whole).collect();
        if keep < whole {
            let scale = 1.0 / (s.index_width as f32).sqrt();
            let scores: Vec<f32> = (0..whole)
                .map(|b| {
                    let key = &pooled[b * s.index_width..][..s.index_width];
                    index_q
                        .chunks_exact(s.index_width)
                        .map(|q| {
                            q.iter().zip(key).map(|(q, k)| q * k).sum::<f32>().max(0.0) * scale
                        })
                        .sum()
                })
                .collect();
            picked.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]).then(a.cmp(&b)));
            picked.truncate(keep);
        }
        let mut cells: Vec<usize> = picked
            .iter()
            .flat_map(|&b| b * s.block..(b + 1) * s.block)
            .collect();
        // The token's own block, while it's unfinished.
        if !(position + 1).is_multiple_of(s.block) {
            cells.extend(position / s.block * s.block..=position);
        }
        let group = heads / c.kv_heads;
        let scale = 1.0 / (head as f32).sqrt();
        let mut attended = vec![0.0; heads * head];
        let mut scores = vec![0.0; cells.len()];
        for h in 0..heads {
            let q = &q[h * head..][..head];
            let offset = (h / group) * head;
            for (score, &t) in scores.iter_mut().zip(&cells) {
                let key = &keys[t * kv + offset..][..head];
                *score = cached_dot(q, key.iter().copied()) * scale;
            }

            attention_softmax(&mut scores);
            let out = &mut attended[h * head..][..head];
            for (col, o) in out.iter_mut().enumerate() {
                *o = cached_dot(
                    &scores,
                    cells.iter().map(|&t| values[t * kv + offset + col]),
                );
            }
        }

        for (a, g) in attended.iter_mut().zip(&gate) {
            *a *= sigmoid(*g);
        }
        let mut result = vec![0.0; c.embedding];
        self.file
            .multiply(&self.pool, &mut result, &w.o, &attended)?;
        Ok(result)
    }

    /// The mixture of experts, with the shared expert added by its gate.
    fn ffn(&self, w: &Ffn, x: &[f32]) -> Result<Vec<f32>, gguf::Error> {
        let ex = self.config.experts.expect("a hybrid has experts");
        let e = self.config.embedding;
        let swiglu = |gate: &Matrix, up: &Matrix, down: &Matrix| {
            let mut g = vec![0.0; gate.rows];
            let mut u = vec![0.0; up.rows];
            self.file.multiply(&self.pool, &mut g, gate, x)?;
            self.file.multiply(&self.pool, &mut u, up, x)?;
            for (g, u) in g.iter_mut().zip(&u) {
                *g = silu(*g) * u;
            }
            let mut out = vec![0.0; e];
            self.file.multiply(&self.pool, &mut out, down, &g)?;
            Ok::<_, gguf::Error>(out)
        };
        let mut scores = vec![0.0; ex.count];
        self.file.multiply(&self.pool, &mut scores, &w.router, x)?;
        let mut mixed = vec![0.0; e];
        for (expert, weight) in route(&mut scores, ex.used, ex.normalize) {
            let out = swiglu(&w.gate[expert], &w.up[expert], &w.down[expert])?;
            for (m, o) in mixed.iter_mut().zip(&out) {
                *m += weight * o;
            }
        }
        let shared = swiglu(&w.shared_gate, &w.shared_up, &w.shared_down)?;
        let gate = sigmoid(ordered_dot(x, w.shared_router.iter().copied()));
        for (m, s) in mixed.iter_mut().zip(&shared) {
            *m += s * gate;
        }
        Ok(mixed)
    }

    /// The n-gram embedding's layer: the token's bigram and trigram, each
    /// hashed into rows of the table, gated by how well they match each
    /// stream, through a causal convolution, added to the streams.
    fn ple(&mut self, residual: &mut [f32]) -> Result<(), gguf::Error> {
        let e = self.config.embedding;
        let p = &self.ple;
        let mut embedding = Vec::with_capacity((p.ngram - 1) * p.per_gram * p.width);
        let size = p.table.row_bytes();
        let mut row_values = vec![0.0; p.width];
        for row in p.rows(&self.state.tokens) {
            let at = p.table.bytes.start + row * size;
            p.table
                .r#type
                .dequantize(&self.file.read(at..at + size)?, &mut row_values)?;
            embedding.extend_from_slice(&row_values);
        }
        let mut key = vec![0.0; residual.len()];
        self.file
            .multiply(&self.pool, &mut key, &p.key, &embedding)?;
        let mut value = vec![0.0; e];
        self.file
            .multiply(&self.pool, &mut value, &p.value, &embedding)?;
        let epsilon = self.config.epsilon;
        let grouped = |x: &[f32], w: &[f32]| -> Vec<f32> {
            let mut out = vec![0.0; x.len()];
            for ((o, x), w) in out
                .chunks_exact_mut(e)
                .zip(x.chunks_exact(e))
                .zip(w.chunks_exact(e))
            {
                rms_norm(o, x, w, epsilon);
            }
            out
        };
        let key = grouped(&key, &p.norm_key);
        let query = grouped(residual, &p.norm_query);
        let mut gated = vec![0.0; residual.len()];
        for ((g, k), q) in gated
            .chunks_exact_mut(e)
            .zip(key.chunks_exact(e))
            .zip(query.chunks_exact(e))
        {
            let s = k.iter().zip(q).map(|(k, q)| f64::from(k * q)).sum::<f64>() as f32
                * (e as f32).sqrt().recip();
            // A signed square root, its sign ggml's: none for zero.
            let sign = if s > 0.0 {
                1.0
            } else if s < 0.0 {
                -1.0
            } else {
                0.0
            };
            let gate = sigmoid(sign * s.abs().max(1e-6).sqrt());
            for (g, v) in g.iter_mut().zip(&value) {
                *g = v * gate;
            }
        }
        let normalized = grouped(&gated, &p.norm_conv);
        // The causal convolution, its taps `ngram` tokens apart.
        let history = &mut self.state.ple;
        history.push(normalized);
        let span = history.len();
        for (c, r) in residual.iter_mut().enumerate() {
            let mut sum = 0.0;
            for k in 0..p.kernel {
                let back = (p.kernel - 1 - k) * p.ngram;
                sum = p.conv[k + p.kernel * c].mul_add(history[span - 1 - back][c], sum);
            }
            *r += gated[c] + silu(sum);
        }
        history.remove(0);
        Ok(())
    }
}

impl State {
    fn new(config: &Config, s: &Sizes, layers: &[Layer], ple: &Ple) -> State {
        let context = config.context;
        let kv = config.kv_heads * config.head;
        let qkv = 2 * s.k_heads * s.state + s.v_heads * s.state;
        State {
            tokens: Vec::new(),
            layers: layers
                .iter()
                .map(|layer| match layer.mixer {
                    Mixer::Linear(_) => LayerState::Linear {
                        conv: vec![vec![0.0; qkv]; s.kernel - 1],
                        heads: vec![0.0; s.v_heads * s.state * s.state],
                    },
                    Mixer::Full(_) => LayerState::Full {
                        keys: vec![0; context * kv],
                        values: vec![0; context * kv],
                        raw: vec![0.0; context * s.index_width],
                        pooled: vec![0.0; context.div_ceil(s.block) * s.index_width],
                    },
                })
                .collect(),
            ple: vec![vec![0.0; s.streams * config.embedding]; (ple.kernel - 1) * ple.ngram],
        }
    }
}

/// Each stream's residual plus the block's output, by its weight,
/// 2·sigmoid of its injection: a plain residual add where that is zero.
fn combine(residual: &mut [f32], out: &[f32], inject: &[f32]) {
    for (stream, weight) in residual.chunks_exact_mut(out.len()).zip(inject) {
        let weight = 2.0 * sigmoid(*weight);
        for (r, o) in stream.iter_mut().zip(out) {
            *r += o * weight;
        }
    }
}

/// For mixed binary16/binary32 products the ARM64 reference reduces
/// each group of 64 in binary32 and accumulates those results in binary64.
/// The same order applies to the keys and to each column of values.
fn cached_dot(x: &[f32], mut cache: impl Iterator<Item = u16>) -> f32 {
    x.chunks(64)
        .map(|group| {
            f64::from(ordered_dot(
                group,
                cache.by_ref().take(group.len()).map(gguf::half),
            ))
        })
        .sum::<f64>() as f32
}

/// Partial rotary embedding. Each successive angle is rounded from
/// the preceding angle, starting at the token position. Computing powers
/// first and multiplying by position later changes the cache.
#[derive(Clone, Copy, Debug)]
pub struct Rotary {
    pairs: usize,
    ratio: f32,
}

impl Rotary {
    fn new(width: usize, base: f32) -> Self {
        let pairs = width / 2;
        Self {
            pairs,
            ratio: base.powf(-1. / pairs.max(1) as f32),
        }
    }

    /// Interleaved cosines and sines for both the CPU and CUDA.
    pub fn table(self, position: usize) -> Vec<f32> {
        let mut angle = position as f32;
        let mut table = Vec::with_capacity(2 * self.pairs);
        for _ in 0..self.pairs {
            let (sin, cos) = phase(angle);
            table.extend([cos, sin]);
            angle *= self.ratio;
        }
        table
    }
}

// Match the ARM64 reference's binary32 sine and cosine. Reduce to the
// nearest quadrant, then evaluate odd and even polynomials on [-π/4, π/4]
// in double precision. Rounding the exact double-precision sine instead
// can shift an attention score enough to change a quantized byte.
fn phase(angle: f32) -> (f32, f32) {
    let x = f64::from(angle);
    let n = (x * std::f64::consts::FRAC_2_PI).round_ties_even();
    // Split π/2 so the low term survives cancellation for long contexts.
    let high = (-n).mul_add(std::f64::consts::FRAC_PI_2, x);
    let a = (-n).mul_add(6.123233995736766e-17, high);
    let z = a * a;
    let odd = -0.16666654943701084 + z * (0.008332178146138854 - z * 0.00019517298981385725);
    let even = -0.49999999725108224
        + z * (0.041666623324344516 + z * (-0.001388676379437604 + z * 2.439044879627741e-5));
    let s = (a + a * z * odd) as f32;
    let c = (1. + z * even) as f32;
    match n as u64 & 3 {
        0 => (s, c),
        1 => (c, -s),
        2 => (-s, -c),
        _ => (-c, s),
    }
}

fn rope_part(head: &mut [f32], table: &[f32]) {
    let pairs = table.as_chunks::<2>().0;
    let (first, second) = head[..table.len()].split_at_mut(pairs.len());
    for ((a, b), &[cos, sin]) in first.iter_mut().zip(second).zip(pairs) {
        let (x, y) = (*a, *b);
        *a = (-y).mul_add(sin, x * cos);
        *b = x.mul_add(sin, y * cos);
    }
}

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + exp_scalar(-x))
}

/// log(1 + e^x), as ggml computes it: x itself past 20.
fn softplus(x: f32) -> f32 {
    // Round the scalar exponential first. Compute log1p in double
    // precision and round once at the boundary of the recurrent step.
    if x > 20.0 {
        x
    } else {
        f64::from(exp_scalar(x)).ln_1p() as f32
    }
}

/// Whether `header` is a hybrid's.
pub fn is(header: &Header) -> bool {
    header.get("general.architecture").and_then(Value::as_str) == Some(ARCHITECTURE)
}

#[test]
fn fidelity_rotary_advances_the_position_and_preserves_the_tail() {
    let rotation = Rotary::new(64, 10_000_000.);
    let mut head = [0.; 80];
    // A pair from the reference at position 12. Both components are
    // needed to distinguish separate products from a fused subtraction.
    head[2] = f32::from_bits(0xc0357d36);
    head[34] = f32::from_bits(0xbfedae93);
    head[64..].fill(3.);
    let original = head;
    rope_part(&mut head, &rotation.table(0));
    assert_eq!(head, original);
    rope_part(&mut head, &rotation.table(12));
    assert_eq!(head[2].to_bits(), 0xbf56389b);
    assert_eq!(head[34].to_bits(), 0x405238d7);
    assert_eq!(head[64..], original[64..]);
}

#[test]
fn fidelity_softplus_rounds_the_exponential_before_the_logarithm() {
    // Layer 24 of the routing prompt, including the component at
    // position 31 where a different rounding changed the projection.
    for (input, expected) in [(0xc0c0a2f3, 0x3b1f0e13), (0xc02d91ac, 0x3d83ab0f)] {
        assert_eq!(softplus(f32::from_bits(input)).to_bits(), expected);
    }
    assert_eq!(softplus(100.), 100.);
}

#[test]
fn fidelity_rotary_matches_arm_binary32_rounding() {
    // Independent sinf/cosf pairs from the pinned ARM64 reference image.
    // Position 13, pair 3 changed a quantized input in layer 15.
    let rotary = Rotary::new(64, 10_000_000.);
    for (position, pair, sin, cos) in [
        (1, 3, 0x3e6023d9, 0x3f79cac5),
        (6, 3, 0x3f783ee8, 0x3e7a1f2d),
        (13, 3, 0x3e89f774, 0xbf7687d1),
        (21, 1, 0x3dfd00cd, 0x3f7e09ff),
        (34, 0, 0x3f0771f6, 0xbf593be7),
    ] {
        let table = rotary.table(position);
        assert_eq!(table[2 * pair].to_bits(), cos);
        assert_eq!(table[2 * pair + 1].to_bits(), sin);
    }
}

#[test]
fn fidelity_cached_products_keep_the_small_group_between_large_groups() {
    let mut x = [0.; 192];
    x[0] = 1e10;
    x[64] = 1.;
    x[128] = -1e10;
    assert_eq!(cached_dot(&x, std::iter::repeat(gguf::to_half(1.))), 1.);
    assert_eq!(
        cached_dot(&x[..130], std::iter::repeat(gguf::to_half(1.))),
        1.
    );
}
