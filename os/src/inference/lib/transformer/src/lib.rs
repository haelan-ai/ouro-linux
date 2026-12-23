// SPDX-License-Identifier: MPL-2.0

//! CPU transformers. The bidirectional [encoder] reads complete sequences
//! and returns vectors. A decoder predicts the next token's logits.
//! Llama, and the models built like it, are a stack of the
//! same block: RMSNorm, attention with rotary position embedding and
//! grouped-query heads, a residual add, RMSNorm, a SwiGLU feed-forward and
//! another add. Keys and values of the tokens already seen are kept, so
//! each new token costs one pass.
//!
//! The weights come from a GGUF file laid out as llama.cpp lays out a
//! `llama` model, which the transformer holds as it came: matrices stay in
//! their file type, each row decoded as it is multiplied, so
//! an 8-bit model takes its file's size in memory, not four times that.
//! A matrix product splits its rows across the CPU's cores. Keys and
//! values are kept for at most the context asked for, which can be less
//! than the model's own, as half-precision floats (f16), as llama.cpp
//! keeps them: half the memory, which is what a long context costs.

pub mod attention;
pub mod context;
pub mod encoder;
pub mod fidelity;
pub mod hybrid;
pub mod nemochonk;
mod ordered;
mod product;
pub mod recurrent;
pub mod reuse;
pub mod routing;
#[cfg(test)]
mod tests;
pub mod timing;

use std::{fmt, ops::Range, sync::Arc, thread};

use gguf::Header;
pub use ordered::squared_relu;
pub use product::{Matrix, Pool, q8_0};

/// Why a model couldn't be loaded.
#[derive(Debug)]
pub enum Error {
    /// The file is another architecture, by its name.
    Architecture(String),
    /// A metadata key the model needs is missing or has the wrong type.
    Missing(String),
    /// A tensor the model needs is missing.
    Tensor(String),
    /// A tensor's dimensions don't fit the model's sizes.
    Shape(String),
    /// The sizes don't fit together, such as heads that don't divide the
    /// embedding.
    Config,
    /// A tensor's bytes run past the end of the data, or can't be read.
    Weights(String, gguf::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Architecture(a) => write!(f, "the {a} architecture isn't supported yet"),
            Error::Missing(key) => write!(f, "the model has no {key}"),
            Error::Tensor(name) => write!(f, "the model has no tensor {name}"),
            Error::Shape(name) => write!(f, "tensor {name} has the wrong shape"),
            Error::Config => write!(f, "the model's sizes don't fit together"),
            Error::Weights(name, err) => write!(f, "tensor {name}: {err}"),
        }
    }
}

impl std::error::Error for Error {}

/// A model's sizes, from its metadata.
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// The width of the vector each token is: `embedding_length`.
    pub embedding: usize,
    /// The feed-forward's inner width.
    pub hidden: usize,
    pub layers: usize,
    /// Query heads.
    pub heads: usize,
    /// Key and value heads, which groups of query heads share.
    pub kv_heads: usize,
    /// Each head's width: `attention.key_length`, or the embedding's
    /// share where the model doesn't say. Qwen3's needn't be that share
    /// (the 4B's embedding is 2560, and its 32 heads are 128 each).
    pub head: usize,
    pub vocabulary: usize,
    /// The most tokens a sequence can hold.
    pub context: usize,
    /// Added to the mean square in RMSNorm, so it never divides by zero.
    pub epsilon: f32,
    /// The base of the rotary embedding's frequencies.
    pub rope_base: f32,
    /// Which of a head's values rotary embedding turns together.
    pub rotation: Rotation,
    /// The feed-forward's experts, where the model is a mixture of
    /// experts; none for a dense one.
    pub experts: Option<Experts>,
}

/// A mixture of experts' feed-forward: in each layer, `count` experts,
/// each a feed-forward `hidden` wide, of which a router picks the `used`
/// likeliest for each token and adds their outputs, weighted by the
/// router's softmax over all of them, renormalized over the chosen ones
/// where `normalize`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Experts {
    pub count: usize,
    pub used: usize,
    pub hidden: usize,
    pub normalize: bool,
}

/// How rotary embedding pairs a head's values, as its architecture was
/// trained: llama.cpp's file of a Llama model reorders its query and key
/// weights so the pairs are adjacent; Qwen's keep the halves, value `i`
/// turning with value `i + head / 2`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rotation {
    Adjacent,
    Halves,
}

impl Config {
    pub fn new(header: &Header) -> Result<Config, Error> {
        let architecture = header
            .get("general.architecture")
            .and_then(|v| v.as_str())
            .ok_or_else(|| Error::Missing("general.architecture".into()))?;
        // Qwen3 is Llama's but for its norms of each query and key head,
        // and its rotation by halves.
        // Qwen3's mixture of experts is Qwen3 with experts for its
        // feed-forward, their chosen weights renormalized; the file says
        // how many, not that.
        let (rotation, normalize) = match architecture {
            "llama" => (Rotation::Adjacent, false),
            "qwen3" => (Rotation::Halves, false),
            "qwen3moe" => (Rotation::Halves, true),
            other => return Err(Error::Architecture(other.into())),
        };
        let key = |k: &str| format!("{architecture}.{k}");
        let size = |k: &str| {
            header
                .get(&key(k))
                .and_then(|v| v.as_u64())
                .map(|n| n as usize)
                .ok_or_else(|| Error::Missing(key(k)))
        };
        let float = |k: &str, default: f32| match header.get(&key(k)) {
            Some(v) => v
                .as_f64()
                .map(|f| f as f32)
                .ok_or_else(|| Error::Missing(key(k))),
            None => Ok(default),
        };
        let heads = size("attention.head_count")?;
        let embedding = size("embedding_length")?;
        if heads == 0 {
            return Err(Error::Config);
        }
        let head = match header.get(&key("attention.key_length")) {
            Some(_) => size("attention.key_length")?,
            None if embedding.is_multiple_of(heads) => embedding / heads,
            None => return Err(Error::Config),
        };
        let vocabulary = header
            .tensor("token_embd.weight")
            .and_then(|t| t.dimensions.get(1))
            .map(|&n| n as usize)
            .ok_or_else(|| Error::Tensor("token_embd.weight".into()))?;
        let experts = match header.get(&key("expert_count")) {
            None => None,
            Some(_) => {
                let count = size("expert_count")?;
                let used = size("expert_used_count")?;
                if count == 0 || used == 0 || used > count {
                    return Err(Error::Config);
                }
                Some(Experts {
                    count,
                    used,
                    hidden: match header.get(&key("expert_feed_forward_length")) {
                        Some(_) => size("expert_feed_forward_length")?,
                        None => size("feed_forward_length")?,
                    },
                    normalize: match header.get(&key("expert_weights_norm")) {
                        Some(gguf::Value::Bool(given)) => *given,
                        _ => normalize,
                    },
                })
            }
        };
        let config = Config {
            embedding,
            hidden: match (header.get(&key("feed_forward_length")), &experts) {
                (None, Some(experts)) => experts.hidden,
                _ => size("feed_forward_length")?,
            },
            layers: size("block_count")?,
            heads,
            kv_heads: match header.get(&key("attention.head_count_kv")) {
                Some(_) => size("attention.head_count_kv")?,
                None => heads,
            },
            head,
            vocabulary,
            context: size("context_length")?,
            epsilon: float("attention.layer_norm_rms_epsilon", 1e-5)?,
            rope_base: float("rope.freq_base", 10000.0)?,
            rotation,
            experts,
        };
        if config.kv_heads == 0
            || !heads.is_multiple_of(config.kv_heads)
            || head == 0
            || !head.is_multiple_of(2)
            || config.context == 0
        {
            return Err(Error::Config);
        }
        // Values as wide as keys, and rotation over the whole head.
        for width in ["rope.dimension_count", "attention.value_length"] {
            if let Some(given) = header.get(&key(width))
                && given.as_u64() != Some(head as u64)
            {
                return Err(Error::Config);
            }
        }
        Ok(config)
    }

    /// Each head's width.
    pub fn head(&self) -> usize {
        self.head
    }

    /// The width of the queries of one token, and of what attention gives
    /// back: every query head's.
    pub fn query(&self) -> usize {
        self.heads * self.head
    }

    /// The width of the keys, or the values, of one token.
    pub fn kv(&self) -> usize {
        self.kv_heads * self.head()
    }
}

/// One block's weights: its norms read out, its matrices where they are
/// in the file.
pub struct Layer {
    pub attention_norm: Vec<f32>,
    pub q: Matrix,
    /// Each query head's RMSNorm, and each key head's, before rotary
    /// embedding, where the model has them (Qwen3).
    pub q_norm: Option<Vec<f32>>,
    pub k_norm: Option<Vec<f32>>,
    pub k: Matrix,
    pub v: Matrix,
    pub o: Matrix,
    pub ffn_norm: Vec<f32>,
    /// The feed-forward; in a layer with experts, its first expert's, so
    /// code that doesn't read `experts` must refuse a model that has them
    /// (`Config::experts`).
    pub gate: Matrix,
    pub up: Matrix,
    pub down: Matrix,
    /// Its experts, where the model has them.
    pub experts: Option<LayerExperts>,
}

/// A layer's experts: the router, scoring each expert for a token, and
/// each expert's feed-forward, an ordinary matrix each, since a file keeps
/// each expert's weights together.
pub struct LayerExperts {
    pub router: Matrix,
    pub gate: Vec<Matrix>,
    pub up: Vec<Matrix>,
    pub down: Vec<Matrix>,
}

/// A model's weights, found in its file and checked: each matrix's place
/// and shape, and the small vectors read out. What running a model starts
/// from, on the CPU here or on an accelerator.
pub struct Weights {
    pub config: Config,
    pub embedding: Matrix,
    pub layers: Vec<Layer>,
    pub output_norm: Vec<f32>,
    /// The output layer, or none when it shares the embedding's weights.
    pub output: Option<Matrix>,
    /// Each pair's rotary frequency within a head: the base's, divided by
    /// the model's own factor for it where it gives them, as Llama 3's
    /// `rope_freqs` do to reach longer contexts.
    pub frequencies: Vec<f32>,
}

impl Weights {
    /// The weights of the model whose header is `header` in `file`, its
    /// whole GGUF file, for at most `context` tokens (or the model's own
    /// context, if smaller).
    pub fn new(header: &Header, file: &[u8], context: usize) -> Result<Weights, Error> {
        Weights::read(header, file.len(), context, &mut |range| {
            Ok(file[range].to_vec())
        })
    }

    /// The weights of the model whose header is `header`, in a file of
    /// `length` bytes that `bytes` reads ranges of: only the small vectors
    /// are read, so the file needn't be in memory.
    pub fn read(
        header: &Header,
        length: usize,
        context: usize,
        bytes: &mut dyn FnMut(Range<usize>) -> Result<Vec<u8>, gguf::Error>,
    ) -> Result<Weights, Error> {
        let mut config = Config::new(header)?;
        config.context = config.context.min(context.max(1));
        let c = &config;
        let (e, kv, hidden) = (c.embedding, c.kv(), c.hidden);
        let data = usize::try_from(header.data).map_err(|_| Error::Config)?;
        let matrix = |name: &str, columns: usize, rows: usize| {
            matrix(header, data, length, name, columns, rows)
        };
        let mut floats = |m: &Matrix, name: &str| -> Result<Vec<f32>, Error> {
            let failed = |err| Error::Weights(name.into(), err);
            let mut out = vec![0.0; m.columns * m.rows];
            let read = bytes(m.bytes.clone()).map_err(failed)?;
            m.r#type.dequantize(&read, &mut out).map_err(failed)?;
            Ok(out)
        };
        let head = c.head();
        let mut vector = |name: &str, width: usize| floats(&matrix(name, width, 1)?, name);
        let layers = (0..c.layers)
            .map(|l| {
                let name = |t: &str| format!("blk.{l}.{t}.weight");
                // A head's norm, where the model has one: each of its
                // architecture's layers has, or none does.
                let has = |t: &str| match (header.tensor(&name(t)), c.rotation) {
                    (Some(_), _) => Ok(true),
                    (None, Rotation::Adjacent) => Ok(false),
                    (None, Rotation::Halves) => Err(Error::Tensor(name(t))),
                };
                // Its experts, where the model has them: the router, and
                // each expert's slice of the three tensors that hold them.
                let experts = match c.experts {
                    None => None,
                    Some(ex) => {
                        let each = |t: &str, columns: usize, rows: usize| {
                            experts(header, data, length, &name(t), columns, rows, ex.count)
                        };
                        Some(LayerExperts {
                            router: matrix(&name("ffn_gate_inp"), e, ex.count)?,
                            gate: each("ffn_gate_exps", e, ex.hidden)?,
                            up: each("ffn_up_exps", e, ex.hidden)?,
                            down: each("ffn_down_exps", ex.hidden, e)?,
                        })
                    }
                };
                // A dense layer's feed-forward, or its first expert's.
                let (gate, up, down) = match &experts {
                    Some(ex) => (ex.gate[0].clone(), ex.up[0].clone(), ex.down[0].clone()),
                    None => (
                        matrix(&name("ffn_gate"), e, hidden)?,
                        matrix(&name("ffn_up"), e, hidden)?,
                        matrix(&name("ffn_down"), hidden, e)?,
                    ),
                };
                Ok(Layer {
                    attention_norm: vector(&name("attn_norm"), e)?,
                    q: matrix(&name("attn_q"), e, c.query())?,
                    q_norm: match has("attn_q_norm")? {
                        true => Some(vector(&name("attn_q_norm"), head)?),
                        false => None,
                    },
                    k_norm: match has("attn_k_norm")? {
                        true => Some(vector(&name("attn_k_norm"), head)?),
                        false => None,
                    },
                    k: matrix(&name("attn_k"), e, kv)?,
                    v: matrix(&name("attn_v"), e, kv)?,
                    o: matrix(&name("attn_output"), c.query(), e)?,
                    ffn_norm: vector(&name("ffn_norm"), e)?,
                    gate,
                    up,
                    down,
                    experts,
                })
            })
            .collect::<Result<_, Error>>()?;
        let output = match header.tensor("output.weight") {
            Some(_) => Some(matrix("output.weight", e, c.vocabulary)?),
            None => None,
        };
        let embedding = matrix("token_embd.weight", e, c.vocabulary)?;
        let output_norm = vector("output_norm.weight", e)?;
        let factors = match header.tensor("rope_freqs.weight") {
            Some(_) => floats(
                &matrix("rope_freqs.weight", head / 2, 1)?,
                "rope_freqs.weight",
            )?,
            None => vec![1.0; head / 2],
        };
        let frequencies = factors
            .iter()
            .enumerate()
            .map(|(i, factor)| 1.0 / c.rope_base.powf((2 * i) as f32 / head as f32) / factor)
            .collect();
        Ok(Weights {
            config,
            embedding,
            layers,
            output_norm,
            output,
            frequencies,
        })
    }

    /// The cosine and sine of each pair's angle at `position`, in turn:
    /// what rotary embedding turns a head's pairs by there.
    pub fn rotation(&self, position: usize) -> Vec<f32> {
        rotation(&self.frequencies, position)
    }
}

/// A model, loaded, with what each of its sequences so far left: a
/// Llama-family one's keys and values, or a hybrid's (Qwen4's) state. Its
/// weights are one, whatever the sequences: each is a conversation of its
/// own, and `select` picks the one the next steps run in.
pub struct Transformer {
    pub config: Config,
    model: Model,
    /// The sequences not running now, each what it left, by number: the
    /// one running is in the model itself.
    others: Vec<Option<Saved>>,
    current: usize,
}

/// What a sequence left, set aside while another runs.
enum Saved {
    Dense {
        keys: Vec<u16>,
        values: Vec<u16>,
        logits: Vec<f32>,
    },
    Hybrid(Box<hybrid::Saved>),
}

enum Model {
    Dense(Box<Dense>),
    Hybrid(Box<hybrid::Hybrid>),
}

impl Transformer {
    /// Loads the model whose header is `header` from `file`, its whole
    /// GGUF file, keeping what its sequence leaves for at most `context`
    /// tokens (or the model's own context, if smaller).
    pub fn new(header: &Header, file: Vec<u8>, context: usize) -> Result<Transformer, Error> {
        Self::with_threads(
            header,
            file,
            context,
            thread::available_parallelism().map_or(1, usize::from),
        )
    }

    /// Choose the CPU parallelism explicitly for reproducible comparisons.
    pub fn with_threads(
        header: &Header,
        file: Vec<u8>,
        context: usize,
        threads: usize,
    ) -> Result<Transformer, Error> {
        let threads = threads.max(1);
        if hybrid::is(header) {
            let model = hybrid::Hybrid::load(header, file.len(), context, Arc::new(file), threads)?;
            return Ok(Transformer {
                config: model.config.clone(),
                model: Model::Hybrid(Box::new(model)),
                others: vec![None],
                current: 0,
            });
        }
        let model = Dense::new(header, file, context, threads)?;
        Ok(Transformer {
            config: model.config.clone(),
            model: Model::Dense(Box::new(model)),
            others: vec![None],
            current: 0,
        })
    }

    /// Holds `sequences` sequences in all, each with all it needs for the
    /// whole context, set aside now, so running one never runs out of room.
    pub fn with_sequences(mut self, sequences: usize) -> Transformer {
        while self.others.len() < sequences.max(1) {
            let fresh = match &self.model {
                Model::Dense(model) => Saved::Dense {
                    keys: vec![0; model.keys.len()],
                    values: vec![0; model.values.len()],
                    logits: vec![0.0; model.logits.len()],
                },
                Model::Hybrid(model) => Saved::Hybrid(Box::new(model.fresh())),
            };
            self.others.push(Some(fresh));
        }
        self
    }

    /// How many sequences it holds.
    pub fn sequences(&self) -> usize {
        self.others.len()
    }

    /// Makes sequence `sequence` the one the next steps run in, setting
    /// the one that was aside, where it waits as it was. Panics past
    /// `sequences`.
    pub fn select(&mut self, sequence: usize) {
        if sequence == self.current {
            return;
        }
        let incoming = self.others[sequence]
            .take()
            .expect("a sequence not running is set aside");
        let outgoing = match (&mut self.model, incoming) {
            (
                Model::Dense(model),
                Saved::Dense {
                    keys,
                    values,
                    logits,
                },
            ) => Saved::Dense {
                keys: std::mem::replace(&mut model.keys, keys),
                values: std::mem::replace(&mut model.values, values),
                logits: std::mem::replace(&mut model.logits, logits),
            },
            (Model::Hybrid(model), Saved::Hybrid(saved)) => {
                Saved::Hybrid(Box::new(model.swap(*saved)))
            }
            _ => unreachable!("a model's sequences are its own kind"),
        };
        self.others[self.current] = Some(outgoing);
        self.current = sequence;
    }

    /// Runs `token` at `position` in the sequence and returns the logits of
    /// the token after it, one per token in the vocabulary. Positions go
    /// 0, 1, 2…; going back to an earlier one starts the sequence over from
    /// there. Panics past the context or the vocabulary.
    pub fn forward(&mut self, token: u32, position: usize) -> &[f32] {
        self.prefill(&[token], position)
    }

    /// One ordinary step, observing the residual after each complete block.
    pub fn forward_observed(
        &mut self,
        token: u32,
        position: usize,
        mut observe: impl FnMut(usize, &[f32]),
    ) -> &[f32] {
        match &mut self.model {
            Model::Dense(m) => {
                m.batch(&[token], position, &mut observe);
                &m.logits
            }
            Model::Hybrid(m) => m.observe(&[token], position, observe),
        }
    }

    /// The logits the last `forward` or `prefill` left.
    pub fn logits(&self) -> &[f32] {
        match &self.model {
            Model::Dense(model) => &model.logits,
            Model::Hybrid(model) => model.logits(),
        }
    }

    /// Runs `tokens` at positions `start`, `start + 1`…, as `forward` does
    /// each, and returns the logits after the last. Panics if `tokens` is
    /// empty, or past the context or the vocabulary.
    pub fn prefill(&mut self, tokens: &[u32], start: usize) -> &[f32] {
        match &mut self.model {
            Model::Dense(model) => model.prefill(tokens, start),
            Model::Hybrid(model) => model.prefill(tokens, start),
        }
    }
}

/// A Llama-family model, with the keys and values of the sequence so far.
struct Dense {
    config: Config,
    /// The model's file, which the matrices point into.
    /// Shared with the product's threads; an `Arc<Vec>` takes the file as
    /// it is, where an `Arc<[u8]>` would copy all of it.
    file: Arc<Vec<u8>>,
    embedding: Matrix,
    layers: Vec<Layer>,
    output_norm: Vec<f32>,
    /// Each pair's rotary frequency within a head: the base's, divided by
    /// the model's own factor for it where it gives them, as Llama 3's
    /// `rope_freqs` do to reach longer contexts.
    frequencies: Vec<f32>,
    /// The output layer, or none when it shares the embedding's weights.
    output: Option<Matrix>,
    /// The threads matrix products split across.
    pool: Pool,
    /// How many threads attention splits across: one a core.
    threads: usize,
    /// Keys and values, by layer, then position, as f16 bits.
    keys: Vec<u16>,
    values: Vec<u16>,
    // Working space, kept between tokens.
    k: Vec<f32>,
    v: Vec<f32>,
    x: Vec<f32>,
    normed: Vec<f32>,
    q: Vec<f32>,
    attended: Vec<f32>,
    scores: Vec<f32>,
    gate: Vec<f32>,
    up: Vec<f32>,
    logits: Vec<f32>,
}

impl Dense {
    /// Loads the model whose header is `header` from `file`, its whole
    /// GGUF file, keeping keys and values for at most `context` tokens (or
    /// the model's own context, if smaller).
    fn new(header: &Header, file: Vec<u8>, context: usize, threads: usize) -> Result<Dense, Error> {
        let Weights {
            config,
            embedding,
            layers,
            output_norm,
            output,
            frequencies,
        } = Weights::new(header, &file, context)?;
        let c = &config;
        let (e, kv, hidden) = (c.embedding, c.kv(), c.hidden);
        let cache = c.layers * c.context * kv;
        Ok(Dense {
            embedding,
            layers,
            output_norm,
            frequencies,
            output,
            pool: Pool::new(threads),
            threads,
            keys: vec![0; cache],
            values: vec![0; cache],
            k: Vec::new(),
            v: Vec::new(),
            x: vec![0.0; e],
            normed: vec![0.0; e],
            q: vec![0.0; c.query()],
            attended: vec![0.0; c.query()],
            scores: vec![0.0; c.context],
            gate: vec![0.0; hidden],
            up: vec![0.0; hidden],
            logits: vec![0.0; c.vocabulary],
            file: Arc::new(file),
            config,
        })
    }

    /// Runs `tokens` at positions `start`, `start + 1`…, as `forward` does
    /// each, and returns the logits after the last. A prompt goes through
    /// this way in batches of up to `BATCH`: each matrix's weights are
    /// read once for the batch rather than once a token, which is what a
    /// token's time goes on. Panics if `tokens` is empty, or past the
    /// context or the vocabulary.
    fn prefill(&mut self, tokens: &[u32], start: usize) -> &[f32] {
        assert!(!tokens.is_empty(), "nothing to run");
        for (n, batch) in tokens.chunks(BATCH).enumerate() {
            self.batch(batch, start + n * BATCH, |_, _| {});
        }
        &self.logits
    }

    /// One batch of `tokens` from `start`, leaving the last one's logits.
    fn batch(&mut self, tokens: &[u32], start: usize, mut observe: impl FnMut(usize, &[f32])) {
        let c = &self.config;
        let (e, kv, head, hidden) = (c.embedding, c.kv(), c.head(), c.hidden);
        let query = c.query();
        let n = tokens.len();
        assert!(
            start + n <= c.context,
            "position {} is past the context",
            start + n - 1
        );
        for buffer in [&mut self.x, &mut self.normed] {
            buffer.resize(n * e, 0.0);
        }
        for buffer in [&mut self.q, &mut self.attended] {
            buffer.resize(n * query, 0.0);
        }
        self.k.resize(n * kv, 0.0);
        self.v.resize(n * kv, 0.0);
        self.gate.resize(n * hidden, 0.0);
        self.up.resize(n * hidden, 0.0);
        let size = self.embedding.row_bytes();
        for (&token, x) in tokens.iter().zip(self.x.chunks_exact_mut(e)) {
            let at = self.embedding.bytes.start + token as usize * size;
            self.embedding
                .r#type
                .dequantize(&self.file[at..at + size], x)
                .expect("the embedding's rows are whole blocks");
        }
        let (file, pool) = (&self.file, &self.pool);
        let norm = |out: &mut [f32], x: &[f32], weight: &[f32]| {
            for (out, x) in out.chunks_exact_mut(e).zip(x.chunks_exact(e)) {
                rms_norm(out, x, weight, c.epsilon);
            }
        };

        for (l, layer) in self.layers.iter().enumerate() {
            norm(&mut self.normed, &self.x, &layer.attention_norm);

            pool.multiply(&mut self.q, file, &layer.q, &self.normed);
            pool.multiply(&mut self.k, file, &layer.k, &self.normed);
            pool.multiply(&mut self.v, file, &layer.v, &self.normed);
            // Each head of the queries and keys normed on its own, where
            // the model does, then turned for its position.
            for (x, norm) in [(&mut self.q, &layer.q_norm), (&mut self.k, &layer.k_norm)] {
                if let Some(norm) = norm {
                    for one in x.chunks_exact_mut(head) {
                        let raw = one.to_vec();
                        rms_norm(one, &raw, norm, c.epsilon);
                    }
                }
            }
            for b in 0..n {
                let (q, k) = (
                    &mut self.q[b * query..][..query],
                    &mut self.k[b * kv..][..kv],
                );
                for x in [q, k] {
                    match c.rotation {
                        Rotation::Adjacent => rope(x, &self.frequencies, start + b),
                        Rotation::Halves => rope_halves(x, &self.frequencies, start + b),
                    }
                }
            }
            // The batch's keys and values go to their positions, which
            // follow one another in the cache.
            let at = (l * c.context + start) * kv;
            for (cache, new) in [(&mut self.keys, &self.k), (&mut self.values, &self.v)] {
                for (h, f) in cache[at..at + n * kv].iter_mut().zip(new) {
                    *h = gguf::to_half(*f);
                }
            }

            // Each query head attends over every position up to its own,
            // through the key and value head its group shares: a head of a
            // token at a time, split across the cores once the positions
            // make it worth it, since a long context is most of the work.
            let group = c.heads / c.kv_heads;
            let cache = l * c.context * kv;
            let scale = 1.0 / (head as f32).sqrt();
            let (q, keys, values) = (&self.q, &self.keys, &self.values);
            let attend = |first: usize, out: &mut [f32], scores: &mut [f32]| {
                for (i, out) in (first..).zip(out.chunks_exact_mut(head)) {
                    let (b, h) = (i / c.heads, i % c.heads);
                    let q = &q[b * query + h * head..][..head];
                    let offset = cache + (h / group) * head;
                    let scores = &mut scores[..=start + b];
                    for (t, score) in scores.iter_mut().enumerate() {
                        let k = &keys[offset + t * kv..][..head];
                        *score = q
                            .iter()
                            .zip(k)
                            .map(|(q, &k)| q * gguf::half(k))
                            .sum::<f32>()
                            * scale;
                    }
                    softmax(scores);
                    out.fill(0.0);
                    for (t, &weight) in scores.iter().enumerate() {
                        let v = &values[offset + t * kv..][..head];
                        for (o, &v) in out.iter_mut().zip(v) {
                            *o += weight * gguf::half(v);
                        }
                    }
                }
            };
            let heads = n * c.heads;
            if heads * (start + n) * head < ATTENTION_SPLIT || self.threads == 1 {
                attend(0, &mut self.attended, &mut self.scores);
            } else {
                let per = heads.div_ceil(self.threads);
                let context = c.context;
                thread::scope(|scope| {
                    for (part, out) in self.attended.chunks_mut(per * head).enumerate() {
                        let attend = &attend;
                        scope.spawn(move || attend(part * per, out, &mut vec![0.0; context]));
                    }
                });
            }
            pool.multiply(&mut self.normed, file, &layer.o, &self.attended);
            add(&mut self.x, &self.normed);

            norm(&mut self.normed, &self.x, &layer.ffn_norm);
            // A mixture of experts: each token through the experts its
            // router chose, their outputs weighted and added.
            if let (Some(experts), Some(ex)) = (&layer.experts, c.experts) {
                let mut mixed = vec![0.0; n * e];
                let (mut scores, mut gate, mut up, mut out) = (
                    vec![0.0; ex.count],
                    vec![0.0; ex.hidden],
                    vec![0.0; ex.hidden],
                    vec![0.0; e],
                );
                for (x, mixed) in self.normed.chunks_exact(e).zip(mixed.chunks_exact_mut(e)) {
                    pool.multiply(&mut scores, file, &experts.router, x);
                    for (expert, weight) in route(&mut scores, ex.used, ex.normalize) {
                        pool.multiply(&mut gate, file, &experts.gate[expert], x);
                        pool.multiply(&mut up, file, &experts.up[expert], x);
                        for (g, u) in gate.iter_mut().zip(&up) {
                            *g = *g / (1.0 + (-*g).exp()) * u;
                        }
                        pool.multiply(&mut out, file, &experts.down[expert], &gate);
                        for (m, o) in mixed.iter_mut().zip(&out) {
                            *m += weight * o;
                        }
                    }
                }
                add(&mut self.x, &mixed);
                observe(l, &self.x);
                continue;
            }
            pool.multiply(&mut self.gate, file, &layer.gate, &self.normed);
            pool.multiply(&mut self.up, file, &layer.up, &self.normed);
            for (g, u) in self.gate.iter_mut().zip(&self.up) {
                *g = *g / (1.0 + (-*g).exp()) * u;
            }
            pool.multiply(&mut self.normed, file, &layer.down, &self.gate);
            add(&mut self.x, &self.normed);
            observe(l, &self.x);
        }

        // Only the last token's next is wanted.
        let last = &self.x[(n - 1) * e..];
        rms_norm(&mut self.normed[..e], last, &self.output_norm, c.epsilon);
        let output = self.output.as_ref().unwrap_or(&self.embedding);
        pool.multiply(&mut self.logits, file, output, &self.normed[..e]);
    }
}

/// Fewest multiply-adds in a batch's attention worth splitting across
/// threads; the tests split far less, so the tiny model's do.
const ATTENTION_SPLIT: usize = if cfg!(test) { 1 << 10 } else { 1 << 18 };

/// The most tokens `prefill` runs through each matrix at once.
const BATCH: usize = 64;

/// The tensor `name` as a matrix of `rows` rows of `columns`, checked to
/// have those dimensions, a type it can multiply, and its bytes within a
/// file of `length` bytes whose tensor data starts at `data`.
/// The `count` matrices of a tensor holding one per expert, each
/// `columns` by `rows`: a file keeps each expert's whole, one after the
/// other, so each is an ordinary matrix at its own place.
fn experts(
    header: &Header,
    data: usize,
    length: usize,
    name: &str,
    columns: usize,
    rows: usize,
    count: usize,
) -> Result<Vec<Matrix>, Error> {
    let tensor = header
        .tensor(name)
        .ok_or_else(|| Error::Tensor(name.into()))?;
    let dimensions: Vec<usize> = tensor.dimensions.iter().map(|&d| d as usize).collect();
    if dimensions != [columns, rows, count] {
        return Err(Error::Shape(name.into()));
    }
    let unsupported = || Error::Weights(name.into(), gguf::Error::Unsupported(tensor.r#type));
    let row = tensor.r#type.size(columns as u64).ok_or_else(unsupported)? as usize;
    let each = row.checked_mul(rows).ok_or(Error::Config)?;
    let start = usize::try_from(tensor.offset)
        .ok()
        .and_then(|offset| data.checked_add(offset))
        .ok_or_else(|| Error::Weights(name.into(), gguf::Error::Size))?;
    // All of them within the file.
    each.checked_mul(count)
        .and_then(|all| start.checked_add(all))
        .filter(|end| *end <= length)
        .ok_or_else(|| Error::Weights(name.into(), gguf::Error::Size))?;
    Ok((0..count)
        .map(|n| Matrix {
            r#type: tensor.r#type,
            rows,
            columns,
            bytes: start + n * each..start + (n + 1) * each,
        })
        .collect())
}

fn matrix(
    header: &Header,
    data: usize,
    length: usize,
    name: &str,
    columns: usize,
    rows: usize,
) -> Result<Matrix, Error> {
    let tensor = header
        .tensor(name)
        .ok_or_else(|| Error::Tensor(name.into()))?;
    let dimensions: Vec<usize> = tensor.dimensions.iter().map(|&d| d as usize).collect();
    if dimensions != [columns, rows] && !(rows == 1 && dimensions == [columns]) {
        return Err(Error::Shape(name.into()));
    }
    let unsupported = || Error::Weights(name.into(), gguf::Error::Unsupported(tensor.r#type));
    let row = tensor.r#type.size(columns as u64).ok_or_else(unsupported)?;
    let start = usize::try_from(tensor.offset)
        .ok()
        .and_then(|offset| data.checked_add(offset));
    let end = start.and_then(|start| start.checked_add((row as usize).checked_mul(rows)?));
    match (start, end) {
        (Some(start), Some(end)) if end <= length => Ok(Matrix {
            r#type: tensor.r#type,
            rows,
            columns,
            bytes: start..end,
        }),
        _ => Err(Error::Weights(name.into(), gguf::Error::Size)),
    }
}

fn add(x: &mut [f32], y: &[f32]) {
    for (x, y) in x.iter_mut().zip(y) {
        *x += y;
    }
}

/// `x` scaled to a root mean square of 1, then by `weight`.
fn rms_norm(out: &mut [f32], x: &[f32], weight: &[f32], epsilon: f32) {
    let mean = x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32;
    let scale = 1.0 / (mean + epsilon).sqrt();
    for ((o, x), w) in out.iter_mut().zip(x).zip(weight) {
        *o = w * (scale * x);
    }
}

/// Rotary position embedding: each head's adjacent pairs turned by an
/// angle that grows with the position, faster for earlier pairs.
fn rope(x: &mut [f32], frequencies: &[f32], position: usize) {
    for head in x.chunks_exact_mut(2 * frequencies.len()) {
        for (pair, frequency) in head.chunks_exact_mut(2).zip(frequencies) {
            let (sin, cos) = (position as f32 * frequency).sin_cos();
            let (a, b) = (pair[0], pair[1]);
            pair[0] = a * cos - b * sin;
            pair[1] = a * sin + b * cos;
        }
    }
}

/// Rotary position embedding as Qwen turns it: each head's value `i`
/// with value `i + head / 2`, by the angle adjacent pairs turn by.
fn rope_halves(x: &mut [f32], frequencies: &[f32], position: usize) {
    let half = frequencies.len();
    for head in x.chunks_exact_mut(2 * half) {
        let (first, second) = head.split_at_mut(half);
        for ((a, b), frequency) in first.iter_mut().zip(second).zip(frequencies) {
            let (sin, cos) = (position as f32 * frequency).sin_cos();
            let (x, y) = (*a, *b);
            *a = x * cos - y * sin;
            *b = x * sin + y * cos;
        }
    }
}

/// The cosine and sine of each pair's angle at `position`, in turn.
fn rotation(frequencies: &[f32], position: usize) -> Vec<f32> {
    frequencies
        .iter()
        .flat_map(|frequency| {
            let (sin, cos) = (position as f32 * frequency).sin_cos();
            [cos, sin]
        })
        .collect()
}

/// Scores to probabilities, in place.
/// The experts a router's `scores` choose: the `used` likeliest after a
/// softmax over all of them, the lowest-numbered first among equals, each
/// with its weight, renormalized to sum to one over those chosen where
/// `normalize`. `scores` is left as the softmax.
pub fn route(scores: &mut [f32], used: usize, normalize: bool) -> Vec<(usize, f32)> {
    softmax(scores);
    let chosen = most_likely(scores, used);
    if !normalize {
        return chosen;
    }
    let sum: f32 = chosen.iter().map(|(_, w)| w).sum();
    chosen
        .into_iter()
        .map(|(expert, w)| (expert, w / sum))
        .collect()
}

fn most_likely(scores: &[f32], used: usize) -> Vec<(usize, f32)> {
    let mut order: Vec<usize> = (0..scores.len()).collect();
    order.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]).then(a.cmp(&b)));
    order
        .into_iter()
        .take(used)
        .map(|expert| (expert, scores[expert]))
        .collect()
}

fn softmax(x: &mut [f32]) {
    let max = x.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let mut sum = 0.0;
    for v in x.iter_mut() {
        *v = (*v - max).exp();
        sum += *v;
    }
    for v in x.iter_mut() {
        *v /= sum;
    }
}

/// The index of the largest value: the most likely next token.
pub fn argmax(logits: &[f32]) -> u32 {
    let mut best = 0;
    for (i, &v) in logits.iter().enumerate() {
        if v > logits[best] {
            best = i;
        }
    }
    best as u32
}

/// The likeliest tokens of a vocabulary's logits, with what the softmax
/// over the whole vocabulary needs: each candidate's probability at the
/// temperature is exp((logit - max) / temperature) / sum. The GPU helper
/// answers one for the plugin to pick from, as `offload` encodes it.
#[derive(Clone, Debug, PartialEq)]
pub struct Top {
    /// (token, logit), the highest first, ties to the lower token, as
    /// [`argmax`] takes the first.
    pub candidates: Vec<(u32, f32)>,
    /// The highest logit.
    pub max: f32,
    /// The sum over the whole vocabulary of exp((logit - max) /
    /// temperature); 0 at temperature 0.
    pub sum: f32,
}

impl Top {
    /// Its bytes, as the GPU helper answers it: the count (u32), each
    /// candidate's token (u32) and logit (f32), then `max` and `sum`, all
    /// little-endian.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(12 + 8 * self.candidates.len());
        out.extend((self.candidates.len() as u32).to_le_bytes());
        for (token, logit) in &self.candidates {
            out.extend(token.to_le_bytes());
            out.extend(logit.to_le_bytes());
        }
        out.extend(self.max.to_le_bytes());
        out.extend(self.sum.to_le_bytes());
        out
    }

    pub fn decode(bytes: &[u8]) -> Option<Top> {
        let u32_at = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
        let n = u32_at(0)? as usize;
        if bytes.len() != 12 + 8 * n {
            return None;
        }
        let candidates = (0..n)
            .map(|i| Some((u32_at(4 + 8 * i)?, f32::from_bits(u32_at(8 + 8 * i)?))))
            .collect::<Option<Vec<_>>>()?;
        Some(Top {
            candidates,
            max: f32::from_bits(u32_at(4 + 8 * n)?),
            sum: f32::from_bits(u32_at(8 + 8 * n)?),
        })
    }
}

/// Highest first, ties to the lower token.
fn highest_first(logits: &[f32], a: &u32, b: &u32) -> std::cmp::Ordering {
    logits[*b as usize]
        .total_cmp(&logits[*a as usize])
        .then(a.cmp(b))
}

/// The `top` likeliest of `logits`, and the whole vocabulary's softmax
/// terms at `temperature` (none at 0), as `Top` says. The GPU helper and
/// the CPU both pick from what this gives, so they pick alike.
pub fn select(logits: &[f32], top: usize, temperature: f32) -> Top {
    let mut tokens: Vec<u32> = (0..logits.len() as u32).collect();
    let top = top.min(tokens.len());
    if top > 0 && top < tokens.len() {
        tokens.select_nth_unstable_by(top - 1, |a, b| highest_first(logits, a, b));
    }
    tokens.truncate(top);
    tokens.sort_unstable_by(|a, b| highest_first(logits, a, b));
    let max = logits.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let sum = if temperature > 0.0 {
        let (max, temperature) = (f64::from(max), f64::from(temperature));
        logits
            .iter()
            .map(|&l| ((f64::from(l) - max) / temperature).exp())
            .sum::<f64>() as f32
    } else {
        0.0
    };
    Top {
        candidates: tokens.iter().map(|&t| (t, logits[t as usize])).collect(),
        max,
        sum,
    }
}

/// A token's probability at `temperature`, from its logit and the whole
/// vocabulary's `max` and `sum`, as `Top` says: one rule, wherever its
/// terms were worked out.
fn probability(logit: f32, max: f32, temperature: f32, sum: f32) -> f32 {
    (((f64::from(logit) - f64::from(max)) / f64::from(temperature)).exp() as f32) / sum
}

/// Tokens less likely than this share of the likeliest are never picked.
const TAIL: f32 = 1e-4;

/// Picks each next token from the logits: the likeliest at temperature 0,
/// or at random from the distribution the temperature sharpens (below 1)
/// or flattens (above 1), among the likeliest tokens whose probabilities
/// add up to `top_p` (nucleus sampling: the long tail of unlikely tokens,
/// where nonsense starts, is cut), from a seed, so the same seed picks the
/// same.
pub struct Sampler {
    temperature: f32,
    top_p: f32,
    /// xorshift64*'s state, never zero.
    state: u64,
}

impl Sampler {
    /// `top_p` of 1 or more, or 0, keeps every token.
    pub fn new(temperature: f32, top_p: f32, seed: u64) -> Sampler {
        Sampler {
            temperature: temperature.max(0.0),
            top_p: if top_p > 0.0 && top_p < 1.0 {
                top_p
            } else {
                1.0
            },
            // Any seed but this constant gives a state other than zero.
            state: (seed ^ 0x9e37_79b9_7f4a_7c15).max(1),
        }
    }

    /// Its temperature: 0 picks the likeliest.
    pub fn temperature(&self) -> f32 {
        self.temperature
    }

    /// The next token from all of `logits`: exactly what [`Sampler::pick`]
    /// takes from the likeliest of them, as [`select`] gives them.
    pub fn sample(&mut self, logits: &[f32]) -> u32 {
        if self.temperature == 0.0 {
            return argmax(logits);
        }
        // Only tokens within a ten-thousandth of the likeliest can be in
        // the nucleus: sorting those, not the whole vocabulary, keeps each
        // pick cheap. Without a nucleus, all of them.
        let top = select(logits, 0, self.temperature);
        let most = probability(top.max, top.max, self.temperature, top.sum);
        let mut tokens: Vec<u32> = (0..logits.len() as u32)
            .filter(|&t| {
                self.top_p >= 1.0
                    || probability(logits[t as usize], top.max, self.temperature, top.sum)
                        >= most * TAIL
            })
            .collect();
        tokens.sort_unstable_by(|a, b| highest_first(logits, a, b));
        let candidates: Vec<(u32, f32)> = tokens.iter().map(|&t| (t, logits[t as usize])).collect();
        self.pick(&candidates, top.max, top.sum, true)
            .expect("all the tokens that can be picked decide")
    }

    /// The next token from `candidates`, the likeliest tokens, highest
    /// first, ties to the lower token, with the whole vocabulary's highest
    /// logit `max` and `sum`, as [`select`] gives them: what [`Sampler::sample`]
    /// picks from all the logits. `None` when these few can't say, without
    /// using any randomness, so the caller asks for the logits whole; unless
    /// `complete`, every token that could be picked.
    pub fn pick(
        &mut self,
        candidates: &[(u32, f32)],
        max: f32,
        sum: f32,
        complete: bool,
    ) -> Option<u32> {
        let &(first, _) = candidates.first()?;
        if self.temperature == 0.0 {
            return Some(first);
        }
        let temperature = self.temperature;
        let p = |logit: f32| probability(logit, max, temperature, sum);
        let most = p(max);
        // The likeliest first, as many as it takes to reach top_p, none in
        // the long tail.
        let mut kept = None;
        if self.top_p < 1.0 {
            let mut reached = 0.0;
            for (at, &(_, logit)) in candidates.iter().enumerate() {
                if p(logit) < most * TAIL {
                    kept = Some(at);
                    break;
                }
                reached += p(logit);
                if reached >= self.top_p {
                    kept = Some(at + 1);
                    break;
                }
            }
        }
        let kept = match kept {
            Some(kept) => kept,
            None if complete => candidates.len(),
            None => return None,
        };
        let nucleus = &candidates[..kept];
        let total: f32 = nucleus.iter().map(|&(_, logit)| p(logit)).sum();
        let mut left = self.uniform() * total;
        for &(token, logit) in nucleus {
            left -= p(logit);
            if left <= 0.0 {
                return Some(token);
            }
        }
        // Rounding left a sliver past the last.
        Some(nucleus[kept - 1].0)
    }

    /// A float in [0, 1).
    fn uniform(&mut self) -> f32 {
        self.state ^= self.state >> 12;
        self.state ^= self.state << 25;
        self.state ^= self.state >> 27;
        let bits = self.state.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 40;
        bits as f32 / (1u64 << 24) as f32
    }
}
