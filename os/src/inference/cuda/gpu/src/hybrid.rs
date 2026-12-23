// SPDX-License-Identifier: MPL-2.0

//! A hybrid model on the GPU (Qwen4's, `transformer::hybrid` on the CPU):
//! its file in the GPU's memory as it is, its small vectors beside it,
//! each layer's state (Gated DeltaNet's convolution and heads, or the
//! attention's keys, values and the indexer's keys), and working space; a
//! token runs through it with our kernels, step for step as the CPU runs
//! it. Like the CPU's, a step reads what the steps before it left, so
//! going back to an earlier position runs the sequence again from its
//! start.

use cuda::{Buffer, Context};
use gguf::Type;
use transformer::{
    Matrix,
    hybrid::{Ffn, Full, Linear, Mix, Mixer, Weights},
};

use crate::model::{Kernels, Source, Stopwatch};

/// `values` on the GPU.
fn floats(context: &Context, values: &[f32]) -> Result<Buffer, String> {
    let buffer = Buffer::new(context, 4 * values.len().max(1)).map_err(gpu)?;
    buffer.write_floats(0, values).map_err(gpu)?;
    Ok(buffer)
}

/// Room for `n` floats on the GPU.
fn space(context: &Context, n: usize) -> Result<Buffer, String> {
    Buffer::new(context, 4 * n.max(1)).map_err(gpu)
}

/// Rows `which` of `m`, a matrix of their own: each row is whole blocks, so
/// a product of them is that product's rows.
fn rows(m: &Matrix, which: std::ops::Range<usize>) -> Matrix {
    let bytes = m.row_bytes();
    Matrix {
        r#type: m.r#type,
        rows: which.len(),
        columns: m.columns,
        bytes: m.bytes.start + which.start * bytes..m.bytes.start + which.end * bytes,
    }
}

fn gpu(err: cuda::Error) -> String {
    format!("the GPU: {err}")
}

/// A hyper-connection mixer's norms, on the GPU.
struct MixNorm {
    norm: Buffer,
}

/// One layer's small vectors, and the state its mixer keeps.
enum LayerGpu {
    Linear {
        conv: Buffer,
        a: Buffer,
        dt: Buffer,
        norm: Buffer,
        /// The convolution's last inputs, oldest first, and each value
        /// head's state.
        state: Buffer,
        heads: Buffer,
    },
    Full {
        q_norm: Buffer,
        k_norm: Buffer,
        index_q_norm: Buffer,
        index_k_norm: Buffer,
        /// Keys and values by position, as f16; the indexer's raw keys
        /// by position, and its pooled key of each whole block.
        keys: Buffer,
        values: Buffer,
        raw: Buffer,
        pooled: Buffer,
    },
}

struct LayerBuffers {
    attention: MixNorm,
    feed_forward: MixNorm,
    mixer: LayerGpu,
    shared_router: Buffer,
}

/// Working space, a batch's: each buffer holds a row a token, and a token
/// on its own takes the first.
struct Work {
    residual: Buffer,
    normed: Buffer,
    down: Buffer,
    gate: Buffer,
    mixed: Buffer,
    out: Buffer,
    a: Buffer,
    b: Buffer,
    c: Buffer,
    d: Buffer,
    e: Buffer,
    f: Buffer,
    g: Buffer,
    scores: Buffer,
    keep: Buffer,
    ids: Buffer,
    weights: Buffer,
    scalar: Buffer,
    rows: Buffer,
    bytes8: Buffer,
    scales8: Buffer,
    sums8: Buffer,
    logits: Buffer,
    rotation: Buffer,
    block_rotation: Buffer,
    /// The weights each stream takes a block's output by, a row a token.
    inject: Buffer,
    /// Attention's scores, each query head's for every position.
    kept: Buffer,
    /// A batch's chosen experts: each expert's tokens and their slots, one
    /// expert after another; the tokens it has, gathered, and its outputs
    /// for them; and every slot's output.
    rows_of: Buffer,
    slots_of: Buffer,
    grouped: Buffer,
    expert_out: Buffer,
    slots: Buffer,
}

/// How far apart the steps' state is kept, in tokens.
const CHECKPOINT_EVERY: usize = 256;
/// The most checkpoints a sequence keeps.
const CHECKPOINTS: usize = 8;
/// The most tokens of a prompt that go through each layer together: a
/// checkpoint's spacing, so a batch never crosses one.
const BATCH: usize = CHECKPOINT_EVERY;

/// The state steps carry forward, as it stood after `position` tokens:
/// each DeltaNet layer's convolution inputs and heads, then the n-gram
/// embedding's history, one after another. Keys and values are kept by
/// position, so going back needs only this.
struct Checkpoint {
    position: usize,
    state: Buffer,
}

pub struct Model {
    weights: Weights,
    kernels: Kernels,
    file: Buffer,
    layers: Vec<LayerBuffers>,
    head: MixNorm,
    ple_norms: (Buffer, Buffer, Buffer),
    ple_conv: Buffer,
    ple_history: Buffer,
    work: Work,
    /// The tokens so far, which a step's state follows.
    tokens: Vec<u32>,
    /// Where going back can start from, by position, and the buffers
    /// free for more.
    checkpoints: Vec<Checkpoint>,
    spare: Vec<Buffer>,
    row: Vec<u8>,
    embedded: Vec<f32>,
    out: Vec<f32>,
    /// Each sequence's own state, the active one's in the fields above.
    sequences: crate::sequences::Sequences<Parked>,
}

/// A sequence's own state, while another's is in the model's buffers: each
/// layer's (a DeltaNet layer's convolution inputs and heads; a full
/// layer's keys, values and the indexer's keys), then the n-gram
/// embedding's history; its tokens, checkpoints and last logits.
pub struct Parked {
    buffers: Vec<Buffer>,
    tokens: Vec<u32>,
    checkpoints: Vec<Checkpoint>,
    spare: Vec<Buffer>,
    out: Vec<f32>,
}

impl Model {
    /// The hybrid in `source`, whose header is `header`, on the GPU,
    /// keeping state for `context` tokens.
    pub fn load(
        context: &Context,
        cubin: &[u8],
        (mut source, header): (Source, &gguf::Header),
        window: crate::sequences::Window,
    ) -> Result<Model, String> {
        let length = source.length;
        let mut weights = Weights::read(header, length, usize::MAX, &mut |range| {
            Ok(source.read(range.start as u64, range.len())?)
        })
        .map_err(|err| err.to_string())?;
        let c = &weights.config;
        let s = &weights.sizes;
        let ex = c.experts.ok_or("a hybrid has experts")?;
        if s.state > 128 || !s.state.is_multiple_of(32) || s.index_width > 128 {
            return Err(format!(
                "the GPU's hybrid takes DeltaNet heads and indexer keys of at most 128, a multiple of 32, and these are {} and {}",
                s.state, s.index_width
            ));
        }
        if ex.count > 256 {
            return Err("the GPU's router takes at most 256 experts".to_owned());
        }
        let kernels = Kernels::load(context, cubin).map_err(gpu)?;
        // Both single-token and batched attention use this kernel.
        // Check the entire context before uploading weights or accepting
        // a conversation. The prefill bounds check protects every later
        // launch, including calls that resume from a checkpoint.
        let capacity = kernels
            .hybrid
            .attention_capacity(context, c.context)
            .map_err(gpu)?;
        window.check(c.context, capacity)?;
        let file = source.upload(context)?;
        weights.config.context = window.select(
            context,
            transformer::context::Cache::hybrid(&weights, CHECKPOINTS),
            capacity,
        )?;
        let c = &weights.config;
        let e = c.embedding;
        let hc = s.streams * e;
        let qkv = 2 * s.k_heads * s.state + s.v_heads * s.state;
        let inner = s.v_heads * s.state;
        let kv = c.kv_heads * c.head;
        let mix = |m: &Mix| -> Result<MixNorm, String> {
            Ok(MixNorm {
                norm: floats(context, &m.norm)?,
            })
        };
        let mut layers = Vec::with_capacity(weights.layers.len());
        for layer in &weights.layers {
            let mixer = match &layer.mixer {
                Mixer::Linear(w) => LayerGpu::Linear {
                    conv: floats(context, &w.conv)?,
                    a: floats(context, &w.a)?,
                    dt: floats(context, &w.dt)?,
                    norm: floats(context, &w.norm)?,
                    state: space(context, (s.kernel - 1) * qkv)?,
                    heads: space(context, s.v_heads * s.state * s.state)?,
                },
                Mixer::Full(w) => LayerGpu::Full {
                    q_norm: floats(context, &w.q_norm)?,
                    k_norm: floats(context, &w.k_norm)?,
                    index_q_norm: floats(context, &w.index_q_norm)?,
                    index_k_norm: floats(context, &w.index_k_norm)?,
                    keys: Buffer::new(context, 2 * c.context * kv).map_err(gpu)?,
                    values: Buffer::new(context, 2 * c.context * kv).map_err(gpu)?,
                    raw: space(context, c.context * s.index_width)?,
                    pooled: space(context, c.context.div_ceil(s.block) * s.index_width)?,
                },
            };
            layers.push(LayerBuffers {
                attention: mix(&layer.attention)?,
                feed_forward: mix(&layer.feed_forward)?,
                mixer,
                shared_router: floats(context, &layer.ffn.shared_router)?,
            });
        }
        let p = &weights.ple;
        let ple_rows = (p.ngram - 1) * p.per_gram;
        // The widest of any product's inputs, in the CPU's Q8 blocks.
        let widest = [
            hc,
            e,
            inner,
            c.heads * c.head,
            ex.used * ex.hidden,
            ple_rows * p.width,
            s.shared,
            s.low,
        ]
        .into_iter()
        .max()
        .unwrap_or(e);
        // The largest of the products' outputs a token's work holds.
        let largest = [
            weights
                .layers
                .iter()
                .map(|l| match &l.mixer {
                    Mixer::Linear(w) => w.qkvz.rows.max(w.beta_alpha.rows),
                    Mixer::Full(w) => w.q.rows.max(w.index_q.rows),
                })
                .max()
                .unwrap_or(0),
            hc,
            ple_rows * p.width,
            ex.used * ex.hidden,
            c.heads * c.head,
            s.shared,
        ]
        .into_iter()
        .max()
        .unwrap_or(e);
        let blocks = c.context.div_ceil(s.block);
        let n = BATCH;
        let work = Work {
            residual: space(context, n * hc)?,
            normed: space(context, n * hc)?,
            down: space(context, n * s.low)?,
            gate: space(context, n * hc)?,
            mixed: space(context, n * e)?,
            out: space(context, n * e)?,
            a: space(context, n * largest)?,
            b: space(context, n * largest)?,
            c: space(context, n * largest)?,
            d: space(context, n * largest)?,
            e: space(context, n * largest)?,
            f: space(context, n * largest)?,
            g: space(context, n * largest)?,
            scores: space(context, blocks.max(n * ex.count))?,
            keep: space(context, blocks)?,
            ids: space(context, n * ex.used)?,
            weights: space(context, n * ex.used)?,
            scalar: space(context, n)?,
            rows: space(context, ple_rows)?,
            bytes8: Buffer::new(context, n * widest).map_err(gpu)?,
            scales8: space(context, n * widest / 32)?,
            sums8: space(context, n * widest / 32)?,
            logits: space(context, c.vocabulary)?,
            rotation: space(context, n * s.rotated)?,
            block_rotation: space(context, (n / s.block + 1) * s.rotated)?,
            inject: space(context, n * s.streams)?,
            kept: space(context, c.heads * c.context)?,
            rows_of: space(context, n * ex.used)?,
            slots_of: space(context, n * ex.used)?,
            grouped: space(context, n * e)?,
            expert_out: space(context, n * e)?,
            slots: space(context, n * ex.used * e)?,
        };
        let ple_history = space(context, (p.kernel - 1) * p.ngram * hc)?;
        let carried = layers
            .iter()
            .map(|l| match &l.mixer {
                LayerGpu::Linear { state, heads, .. } => state.len() + heads.len(),
                LayerGpu::Full { .. } => 0,
            })
            .sum::<usize>()
            + ple_history.len();
        let spare = (0..CHECKPOINTS)
            .map(|_| Buffer::new(context, carried))
            .collect::<cuda::Result<Vec<_>>>()
            .map_err(gpu)?;
        Ok(Model {
            head: mix(&weights.head)?,
            ple_norms: (
                floats(context, &p.norm_key)?,
                floats(context, &p.norm_query)?,
                floats(context, &p.norm_conv)?,
            ),
            ple_conv: floats(context, &p.conv)?,
            ple_history,
            row: vec![0; weights.embedding.row_bytes()],
            embedded: vec![0.0; e],
            out: vec![0.0; c.vocabulary],
            tokens: Vec::new(),
            checkpoints: Vec::new(),
            spare,
            sequences: Default::default(),
            layers,
            work,
            file,
            kernels,
            weights,
        })
    }

    pub fn vocabulary(&self) -> usize {
        self.weights.config.vocabulary
    }

    /// The most tokens a prefill runs through the layers together.
    pub fn batch_size(&self) -> usize {
        BATCH
    }

    /// The state a sequence keeps, in `Parked`'s order.
    fn state(&mut self) -> Vec<&mut Buffer> {
        let mut buffers = Vec::new();
        for layer in &mut self.layers {
            match &mut layer.mixer {
                LayerGpu::Linear { state, heads, .. } => buffers.extend([state, heads]),
                LayerGpu::Full {
                    keys,
                    values,
                    raw,
                    pooled,
                    ..
                } => buffers.extend([keys, values, raw, pooled]),
            }
        }
        buffers.push(&mut self.ple_history);
        buffers
    }

    /// The GPU's bytes each sequence takes: its state and its checkpoints'
    /// room.
    pub fn bytes_per_sequence(&mut self) -> u64 {
        let state: usize = self.state().iter().map(|b| b.len()).sum();
        let spare = self.spare.first().map_or(0, |b| b.len());
        (state + CHECKPOINTS * spare) as u64
    }

    /// Adds sequences up to `wanted`, while the GPU keeps `ROOM` free after
    /// each, and says how many it keeps.
    pub fn grow(&mut self, context: &Context, wanted: usize) -> usize {
        let bytes = self.bytes_per_sequence() as usize;
        let lengths: Vec<usize> = self.state().iter().map(|b| b.len()).collect();
        let spare = self.spare.first().map_or(0, |b| b.len());
        while self.sequences.count() < wanted {
            let fits = context
                .memory()
                .is_ok_and(|(free, _)| free >= bytes + crate::sequences::ROOM);
            let made = fits
                .then(|| {
                    Some(Parked {
                        buffers: lengths
                            .iter()
                            .map(|&n| Buffer::new(context, n).ok())
                            .collect::<Option<_>>()?,
                        tokens: Vec::new(),
                        checkpoints: Vec::new(),
                        spare: (0..CHECKPOINTS)
                            .map(|_| Buffer::new(context, spare).ok())
                            .collect::<Option<_>>()?,
                        out: vec![0.0; self.out.len()],
                    })
                })
                .flatten();
            match made {
                Some(parked) => self.sequences.add(parked),
                None => break,
            }
        }
        self.sequences.count()
    }

    /// Keeps `count` sequences, as many as fit when more (see `grow`), the
    /// highest-numbered going when fewer; says how many it keeps.
    pub fn keep_sequences(&mut self, context: &Context, count: usize) -> usize {
        let mut sequences = std::mem::take(&mut self.sequences);
        sequences.keep(count, |parked| {
            for (mine, theirs) in self.state().into_iter().zip(&mut parked.buffers) {
                std::mem::swap(mine, theirs);
            }
            std::mem::swap(&mut self.tokens, &mut parked.tokens);
            std::mem::swap(&mut self.checkpoints, &mut parked.checkpoints);
            std::mem::swap(&mut self.spare, &mut parked.spare);
            std::mem::swap(&mut self.out, &mut parked.out);
        });
        self.sequences = sequences;
        self.grow(context, count)
    }

    /// Makes `sequence` the one the next calls run in.
    pub fn select(&mut self, sequence: u32) -> Result<(), String> {
        let mut sequences = std::mem::take(&mut self.sequences);
        let done = sequences.select(sequence, |parked| {
            for (mine, theirs) in self.state().into_iter().zip(&mut parked.buffers) {
                std::mem::swap(mine, theirs);
            }
            std::mem::swap(&mut self.tokens, &mut parked.tokens);
            std::mem::swap(&mut self.checkpoints, &mut parked.checkpoints);
            std::mem::swap(&mut self.spare, &mut parked.spare);
            std::mem::swap(&mut self.out, &mut parked.out);
        });
        self.sequences = sequences;
        done
    }

    pub fn context(&self) -> usize {
        self.weights.config.context
    }

    /// The last token's logits.
    pub fn last(&self) -> &[f32] {
        &self.out
    }

    /// Runs `token` at `position`, and gives the next token's logits.
    pub fn forward(
        &mut self,
        token: u32,
        position: u32,
        watch: &mut Stopwatch,
    ) -> Result<&[f32], String> {
        self.prefill(&[token], position, watch)
    }

    /// Runs `tokens` from `start`, a step each, and gives the logits after
    /// the last. A step's state can't be taken back, so going back to
    /// `start` puts back the latest checkpoint at or before it and runs the
    /// tokens from there again.
    pub fn prefill(
        &mut self,
        tokens: &[u32],
        start: u32,
        watch: &mut Stopwatch,
    ) -> Result<&[f32], String> {
        let c = &self.weights.config;
        let start = start as usize;
        if tokens.is_empty() {
            return Err("nothing to run".to_owned());
        }
        if let Some(&token) = tokens.iter().find(|&&t| t as usize >= c.vocabulary) {
            return Err(format!("token {token} is past the vocabulary"));
        }
        if start + tokens.len() > c.context {
            return Err(format!(
                "position {} is past the context",
                start + tokens.len() - 1
            ));
        }
        if start > self.tokens.len() {
            return Err(format!("position {start} is past the sequence"));
        }
        if start == 0 {
            // A sequence afresh: no state, and no checkpoints to go back to.
            self.reset().map_err(gpu)?;
            self.spare.extend(
                self.checkpoints
                    .drain(..)
                    .map(|checkpoint| checkpoint.state),
            );
        } else if start != self.tokens.len() {
            self.back(start).map_err(gpu)?;
        }
        let mut rest = tokens;
        while !rest.is_empty() {
            let at = self.tokens.len();
            if at.is_multiple_of(CHECKPOINT_EVERY) {
                self.keep().map_err(gpu)?;
            }
            // Up to the next checkpoint's position, at most a batch.
            let n = rest.len().min(CHECKPOINT_EVERY - at % CHECKPOINT_EVERY);
            let (these, after) = rest.split_at(n);
            if n == 1 {
                self.step(these[0], watch).map_err(gpu)?;
            } else {
                self.batch(these, watch).map_err(gpu)?;
            }
            rest = after;
        }
        if tokens.len() > 1 {
            self.keep().map_err(gpu)?;
        }
        self.work
            .logits
            .read_floats(0, &mut self.out)
            .map_err(gpu)?;
        Ok(&self.out)
    }

    /// The state steps carry, each piece in order, with its length in
    /// floats.
    fn carried(&self) -> Vec<(u64, usize)> {
        let mut pieces = Vec::new();
        for layer in &self.layers {
            if let LayerGpu::Linear { state, heads, .. } = &layer.mixer {
                pieces.push((state.at(0), state.len() / 4));
                pieces.push((heads.at(0), heads.len() / 4));
            }
        }
        pieces.push((self.ple_history.at(0), self.ple_history.len() / 4));
        pieces
    }

    /// Keeps the state as it stands, as a checkpoint at this position; when
    /// every buffer is in use, the one closest after another goes, so the
    /// checkpoints left spread out. The first, and the newest, stay.
    fn keep(&mut self) -> cuda::Result<()> {
        let position = self.tokens.len();
        if self
            .checkpoints
            .last()
            .is_some_and(|c| c.position == position)
        {
            return Ok(());
        }
        let state = match self.spare.pop() {
            Some(state) => state,
            None => {
                let closest = (1..self.checkpoints.len().saturating_sub(1))
                    .min_by_key(|&i| {
                        self.checkpoints[i].position - self.checkpoints[i - 1].position
                    })
                    .unwrap_or(0);
                self.checkpoints.remove(closest).state
            }
        };
        let mut at = 0;
        for (piece, n) in self.carried() {
            self.kernels.hybrid.copy(state.at(at), piece, n)?;
            at += 4 * n;
        }
        self.checkpoints.push(Checkpoint { position, state });
        Ok(())
    }

    /// The state back as it stood after `position` tokens: the latest
    /// checkpoint at or before it put back, or a fresh state, and the
    /// tokens from there run again. Checkpoints past it go.
    fn back(&mut self, position: usize) -> cuda::Result<()> {
        while self
            .checkpoints
            .last()
            .is_some_and(|c| c.position > position)
        {
            let gone = self.checkpoints.pop().expect("checked");
            self.spare.push(gone.state);
        }
        let kept: Vec<u32> = self.tokens[..position].to_vec();
        let from = match self.checkpoints.last() {
            Some(checkpoint) => {
                let mut at = 0;
                for (piece, n) in self.carried() {
                    self.kernels
                        .hybrid
                        .copy(piece, checkpoint.state.at(at), n)?;
                    at += 4 * n;
                }
                self.tokens.truncate(checkpoint.position);
                checkpoint.position
            }
            None => {
                self.reset()?;
                0
            }
        };
        for &token in &kept[from..] {
            self.step(token, &mut Stopwatch::default())?;
        }
        Ok(())
    }

    /// Every layer's state back to a fresh sequence's.
    fn reset(&mut self) -> cuda::Result<()> {
        let h = &self.kernels.hybrid;
        for layer in &self.layers {
            if let LayerGpu::Linear { state, heads, .. } = &layer.mixer {
                h.fill(state.at(0), 0.0, state.len() / 4)?;
                h.fill(heads.at(0), 0.0, heads.len() / 4)?;
            }
        }
        h.fill(self.ple_history.at(0), 0.0, self.ple_history.len() / 4)?;
        self.tokens.clear();
        Ok(())
    }

    /// `w x` into `out`, as the CPU multiplies `w`'s type: Q8_0 over x in
    /// the CPU's Q8 blocks, BF16 and F32 over x as it is.
    fn product(&self, out: u64, m: &Matrix, x: u64) -> cuda::Result<()> {
        let k = &self.kernels;
        let w = self.file.at(m.bytes.start);
        let q8 = (
            self.work.bytes8.at(0),
            self.work.scales8.at(0),
            self.work.sums8.at(0),
        );
        match m.r#type {
            Type::Q8_0 => {
                k.quantize_q8(q8.0, q8.1, q8.2, x, m.columns)?;
                k.multiply_q8_0_q8(out, w, q8, m.rows, m.columns, 1)
            }
            Type::BF16 => k.hybrid.multiply_bf16(out, w, x, m.rows, m.columns),
            Type::F32 => k.multiply_f32(out, w, x, m.rows, m.columns, 1),
            other => k.multiply(out, other, w, x, m.rows, m.columns),
        }
    }

    /// A hyper-connection mix of the streams into `mixed`, and the
    /// weights each stream takes the block's output by, at `down` after
    /// its low rows, where the mixer has them.
    fn mix(&self, m: &Mix, norm: &MixNorm, n: usize) -> cuda::Result<()> {
        let c = &self.weights.config;
        let s = &self.weights.sizes;
        let (h, w) = (&self.kernels.hybrid, &self.work);
        let e = c.embedding;
        let divisor = s.streams as f32;
        h.rms_norm_rows(
            w.normed.at(0),
            w.residual.at(0),
            norm.norm.at(0),
            (e, s.streams),
            c.epsilon,
            n,
        )?;
        // The low rows apart from the weights the streams take the block's
        // output by, so each is one run of rows a token.
        let low = rows(&m.down, 0..s.low);
        self.products(w.down.at(0), &low, w.normed.at(0), n)?;
        h.scale_silu(w.down.at(0), n * s.low, n * s.low, divisor)?;
        if m.down.rows > s.low {
            let inject = rows(&m.down, s.low..m.down.rows);
            self.products(w.inject.at(0), &inject, w.normed.at(0), n)?;
            h.scale_silu(w.inject.at(0), n * inject.rows, 0, divisor)?;
        }
        self.products(w.gate.at(0), &m.up, w.down.at(0), n)?;
        h.hc_mix(
            w.mixed.at(0),
            w.normed.at(0),
            w.gate.at(0),
            (e, s.streams),
            n,
        )
    }

    /// The block's output, `out`, added to each stream by its weight, for
    /// `n` tokens.
    fn combine(&self, n: usize) -> cuda::Result<()> {
        let c = &self.weights.config;
        let s = &self.weights.sizes;
        let w = &self.work;
        self.kernels.hybrid.hc_combine(
            w.residual.at(0),
            w.out.at(0),
            w.inject.at(0),
            (c.embedding, s.streams),
            n,
        )
    }

    /// The rotation at `position`: a cosine and sine a pair of the turned
    /// part of a head, as the CPU turns it.
    fn rotation(&self, position: usize) -> Vec<f32> {
        self.weights.rotary.table(position)
    }

    fn step(&mut self, token: u32, watch: &mut Stopwatch) -> cuda::Result<()> {
        let position = self.tokens.len();
        self.tokens.push(token);
        let c = &self.weights.config;
        let s = &self.weights.sizes;
        let e = c.embedding;
        // Every stream starts as the token's embedding.
        let embedding = &self.weights.embedding;
        let at = embedding.bytes.start + token as usize * self.row.len();
        self.file.read(at, &mut self.row)?;
        embedding
            .r#type
            .dequantize(&self.row, &mut self.embedded)
            .expect("the embedding's rows are whole blocks");
        for stream in 0..s.streams {
            self.work
                .residual
                .write_floats(4 * stream * e, &self.embedded)?;
        }
        self.work
            .rotation
            .write_floats(0, &self.rotation(position))?;
        watch.lap("embedding")?;
        for l in 0..self.weights.layers.len() {
            if l == self.weights.ple.layer {
                self.ple(self.tokens.len(), 0)?;
                watch.lap("n-gram embedding")?;
            }
            let layer = &self.weights.layers[l];
            let buffers = &self.layers[l];
            self.mix(&layer.attention, &buffers.attention, 1)?;
            watch.lap("hyper-connections")?;
            match (&layer.mixer, &buffers.mixer) {
                (Mixer::Linear(w), LayerGpu::Linear { .. }) => {
                    self.linear(w, l, 1)?;
                    watch.lap("Gated DeltaNet")?;
                }
                (Mixer::Full(w), LayerGpu::Full { .. }) => {
                    self.full(w, l, position)?;
                    watch.lap("attention")?;
                }
                _ => unreachable!("a layer's buffers are its mixer's"),
            }
            self.combine(1)?;
            self.mix(&layer.feed_forward, &buffers.feed_forward, 1)?;
            watch.lap("hyper-connections")?;
            self.ffn(&layer.ffn, &buffers.shared_router)?;
            watch.lap("experts")?;
            self.combine(1)?;
        }
        self.mix(&self.weights.head, &self.head, 1)?;
        let w = &self.work;
        self.product(w.logits.at(0), &self.weights.output, w.mixed.at(0))?;
        watch.lap("output")
    }

    /// A Gated DeltaNet layer on `mixed`, into `out`, for `n` tokens: each
    /// token's convolution and state step in order.
    fn linear(&self, lw: &Linear, l: usize, n: usize) -> cuda::Result<()> {
        let c = &self.weights.config;
        let s = &self.weights.sizes;
        let LayerGpu::Linear {
            conv,
            a,
            dt,
            norm,
            state,
            heads,
        } = &self.layers[l].mixer
        else {
            unreachable!("a linear layer's buffers are linear")
        };
        let (h, w) = (&self.kernels.hybrid, &self.work);
        let width = s.state;
        let qk = s.k_heads * width;
        let qkv = 2 * qk + s.v_heads * width;
        let inner = s.v_heads * width;
        // q, k and v; z apart; beta, then alpha.
        self.products(w.a.at(0), &rows(&lw.qkvz, 0..qkv), w.mixed.at(0), n)?;
        let z = rows(&lw.qkvz, qkv..lw.qkvz.rows);
        self.products(w.e.at(0), &z, w.mixed.at(0), n)?;
        self.products(w.b.at(0), &lw.beta_alpha, w.mixed.at(0), n)?;
        h.conv_silu(
            w.c.at(0),
            (state.at(0), w.a.at(0)),
            conv.at(0),
            (qkv, s.kernel),
            n,
        )?;
        h.l2_heads(w.c.at(0), (width, 2 * s.k_heads), c.epsilon, (n, qkv))?;
        h.delta_step(
            w.d.at(0),
            heads.at(0),
            (w.c.at(0), w.c.at(4 * qk), w.c.at(8 * qk)),
            (w.b.at(0), dt.at(0), a.at(0)),
            width,
            (s.k_heads, s.v_heads),
            1.0 / (width as f32).sqrt(),
            (n, qkv, lw.beta_alpha.rows),
        )?;
        // Each head normed, then gated by z.
        self.kernels.rms_norm_tokens(
            w.d.at(0),
            w.d.at(0),
            norm.at(0),
            width,
            c.epsilon,
            n * s.v_heads,
        )?;
        h.sigmoid_mul(w.d.at(0), w.e.at(0), n * inner)?;
        self.products(w.out.at(0), &lw.out, w.d.at(0), n)
    }

    /// A full-attention layer on `mixed` at `position`, into `out`: over
    /// the blocks the indexer picks, and the token's own unfinished one.
    fn full(&self, fw: &Full, l: usize, position: usize) -> cuda::Result<()> {
        let c = &self.weights.config;
        let s = &self.weights.sizes;
        let LayerGpu::Full {
            q_norm,
            k_norm,
            index_q_norm,
            index_k_norm,
            keys,
            values,
            raw,
            pooled,
        } = &self.layers[l].mixer
        else {
            unreachable!("a full layer's buffers are full")
        };
        let (k, h, w) = (&self.kernels, &self.kernels.hybrid, &self.work);
        let (head, heads, kv) = (c.head, c.heads, c.kv_heads * c.head);
        let iw = s.index_width;
        // a: each query head and its gate; b: queries; c: gates; d: key;
        // e: value; f: the indexer's queries; g: its raw key.
        self.product(w.a.at(0), &fw.q, w.mixed.at(0))?;
        self.product(w.d.at(0), &fw.k, w.mixed.at(0))?;
        self.product(w.e.at(0), &fw.v, w.mixed.at(0))?;
        self.product(w.f.at(0), &fw.index_q, w.mixed.at(0))?;
        self.product(w.g.at(0), &fw.index_k, w.mixed.at(0))?;
        h.split_halves((w.b.at(0), w.c.at(0)), w.a.at(0), head, heads * head)?;
        let at = 2 * position * kv;
        k.heads(
            (w.b.at(0), w.d.at(0), w.e.at(0)),
            (q_norm.at(0), k_norm.at(0)),
            (c.rotation, w.rotation.at(0)),
            (keys.at(at), values.at(at)),
            (head, heads, c.kv_heads),
            c.epsilon,
            s.rotated,
        )?;
        k.heads(
            (w.f.at(0), 0, 0),
            (index_q_norm.at(0), 0),
            (c.rotation, w.rotation.at(0)),
            (0, 0),
            (iw, s.index_heads, 0),
            c.epsilon,
            s.rotated,
        )?;
        h.copy(raw.at(4 * position * iw), w.g.at(0), iw)?;
        // A block whole at this token: its pooled key, the mean of its raw
        // keys, normed and turned to its first member's position.
        if (position + 1).is_multiple_of(s.block) {
            let b = position / s.block;
            let key = pooled.at(4 * b * iw);
            h.block_mean(key, raw.at(4 * b * s.block * iw), iw, s.block)?;
            w.block_rotation
                .write_floats(0, &self.rotation(b * s.block))?;
            k.heads(
                (key, 0, 0),
                (index_k_norm.at(0), 0),
                (c.rotation, w.block_rotation.at(0)),
                (0, 0),
                (iw, 1, 0),
                c.epsilon,
                s.rotated,
            )?;
        }
        // The whole blocks so far, and the indexer's pick of them.
        let whole = (position + 1) / s.block;
        let keep = (s.index_keep / s.block).min(whole);
        if keep < whole {
            h.block_scores(
                w.scores.at(0),
                w.f.at(0),
                pooled.at(0),
                iw,
                s.index_heads,
                whole,
                1.0 / (iw as f32).sqrt(),
            )?;
            h.top_blocks(w.keep.at(0), w.scores.at(0), whole, keep)?;
        } else if whole > 0 {
            h.fill(w.keep.at(0), 1.0, whole)?;
        }
        h.attention_kept(
            w.a.at(0),
            w.b.at(0),
            (keys.at(0), values.at(0), w.keep.at(0)),
            (position + 1, whole, s.block),
            (heads, head, kv, heads / c.kv_heads),
            w.kept.at(0),
        )?;
        h.sigmoid_mul(w.a.at(0), w.c.at(0), heads * head)?;
        self.product(w.out.at(0), &fw.o, w.a.at(0))
    }

    /// The mixture of experts on `mixed`, with the shared expert added by
    /// its gate, into `out`.
    fn ffn(&self, fw: &Ffn, shared_router: &Buffer) -> cuda::Result<()> {
        let c = &self.weights.config;
        let s = &self.weights.sizes;
        let ex = c.experts.expect("a hybrid has experts");
        let (k, h, w) = (&self.kernels, &self.kernels.hybrid, &self.work);
        let e = c.embedding;
        let q8 = (w.bytes8.at(0), w.scales8.at(0), w.sums8.at(0));
        self.product(w.scores.at(0), &fw.router, w.mixed.at(0))?;
        h.route_wide(
            (w.ids.at(0), w.weights.at(0)),
            w.scores.at(0),
            (ex.count, ex.used),
            ex.normalize,
            1,
        )?;
        h.fill(w.out.at(0), 0.0, e)?;
        let (g, u, d) = (&fw.gate[0], &fw.up[0], &fw.down[0]);
        let each = |m: &[Matrix]| self.file.at(m[0].bytes.start);
        let all_q8 =
            [g, u, d].iter().all(|m| m.r#type == Type::Q8_0) && g.bytes.len() == u.bytes.len();
        if all_q8 {
            k.quantize_q8(q8.0, q8.1, q8.2, w.mixed.at(0), g.columns)?;
            k.gate_up_q8_0_experts(
                w.a.at(0),
                (each(&fw.gate), each(&fw.up)),
                q8,
                (g.rows, g.columns),
                (w.ids.at(0), g.bytes.len()),
                ex.used,
            )?;
            k.quantize_q8(q8.0, q8.1, q8.2, w.a.at(0), ex.used * d.columns)?;
            k.mix_q8_0_experts(
                w.out.at(0),
                each(&fw.down),
                q8,
                (d.rows, d.columns),
                (w.ids.at(0), d.bytes.len()),
                (w.weights.at(0), ex.used),
            )?;
        } else {
            // Experts of other types, each its own products, read back
            // for their choice.
            let mut ids = vec![0u8; 4 * ex.used];
            w.ids.read(0, &mut ids)?;
            let mut weights = vec![0.0f32; ex.used];
            w.weights.read_floats(0, &mut weights)?;
            for (id, weight) in ids.chunks_exact(4).zip(weights) {
                let x = u32::from_le_bytes([id[0], id[1], id[2], id[3]]) as usize;
                self.product(w.a.at(0), &fw.gate[x], w.mixed.at(0))?;
                self.product(w.b.at(0), &fw.up[x], w.mixed.at(0))?;
                k.swiglu(w.a.at(0), w.b.at(0), fw.gate[x].rows)?;
                self.product(w.c.at(0), &fw.down[x], w.a.at(0))?;
                k.add_scaled(w.out.at(0), w.c.at(0), weight, e)?;
            }
        }
        // The shared expert, by its gate.
        self.product(w.a.at(0), &fw.shared_gate, w.mixed.at(0))?;
        self.product(w.b.at(0), &fw.shared_up, w.mixed.at(0))?;
        k.swiglu(w.a.at(0), w.b.at(0), s.shared)?;
        self.product(w.c.at(0), &fw.shared_down, w.a.at(0))?;
        k.multiply_f32(w.scalar.at(0), shared_router.at(0), w.mixed.at(0), 1, e, 1)?;
        h.add_gated(w.out.at(0), w.c.at(0), w.scalar.at(0), e, 1)
    }

    /// The n-gram embedding's layer, added to the streams of row `t`, for
    /// the token after the first `upto` tokens.
    fn ple(&self, upto: usize, t: usize) -> cuda::Result<()> {
        let c = &self.weights.config;
        let s = &self.weights.sizes;
        let p = &self.weights.ple;
        let (h, w) = (&self.kernels.hybrid, &self.work);
        let e = c.embedding;
        let hc = s.streams * e;
        let rows: Vec<u8> = p
            .rows(&self.tokens[..upto])
            .into_iter()
            .flat_map(|r| (r as u32).to_le_bytes())
            .collect();
        let count = rows.len() / 4;
        w.rows.write(0, &rows)?;
        // a: the rows; b: key; c: value; d: normed key; e: normed query;
        // f: gated; g: normalized.
        h.rows_q8_0(
            w.a.at(0),
            self.file.at(p.table.bytes.start),
            w.rows.at(0),
            p.width,
            count,
        )?;
        self.product(w.b.at(0), &p.key, w.a.at(0))?;
        self.product(w.c.at(0), &p.value, w.a.at(0))?;
        let (norm_key, norm_query, norm_conv) = &self.ple_norms;
        h.rms_norm_rows(
            w.d.at(0),
            w.b.at(0),
            norm_key.at(0),
            (e, s.streams),
            c.epsilon,
            1,
        )?;
        let residual = w.residual.at(4 * t * hc);
        h.rms_norm_rows(
            w.e.at(0),
            residual,
            norm_query.at(0),
            (e, s.streams),
            c.epsilon,
            1,
        )?;
        h.ngram_gate(w.f.at(0), (w.d.at(0), w.e.at(0), w.c.at(0)), e, s.streams)?;
        h.rms_norm_rows(
            w.g.at(0),
            w.f.at(0),
            norm_conv.at(0),
            (e, s.streams),
            c.epsilon,
            1,
        )?;
        h.ngram_conv(
            residual,
            w.f.at(0),
            (self.ple_history.at(0), w.g.at(0)),
            self.ple_conv.at(0),
            hc,
            p.kernel,
            p.ngram,
        )
    }

    /// `w x` into `out` for `n` inputs, `columns` floats apart at `x`,
    /// into rows `rows` floats apart, each as `product` multiplies one: the
    /// types with a batched kernel in one launch, the rest an input at a
    /// time.
    fn products(&self, out: u64, m: &Matrix, x: u64, n: usize) -> cuda::Result<()> {
        let k = &self.kernels;
        let w = self.file.at(m.bytes.start);
        let q8 = (
            self.work.bytes8.at(0),
            self.work.scales8.at(0),
            self.work.sums8.at(0),
        );
        match m.r#type {
            Type::Q8_0 => {
                k.quantize_q8(q8.0, q8.1, q8.2, x, n * m.columns)?;
                k.multiply_q8_0_q8(out, w, q8, m.rows, m.columns, n)
            }
            Type::F32 => k.multiply_f32(out, w, x, m.rows, m.columns, n),
            _ => {
                for t in 0..n {
                    self.product(
                        out + (4 * t * m.rows) as u64,
                        m,
                        x + (4 * t * m.columns) as u64,
                    )?;
                }
                Ok(())
            }
        }
    }

    /// Runs `tokens` after those so far, each layer for all of them
    /// together, as `step` runs them one at a time: the same kernels on the
    /// same values, the large products in one launch for the batch, and
    /// what carries from one token to the next in the tokens' order.
    fn batch(&mut self, tokens: &[u32], watch: &mut Stopwatch) -> cuda::Result<()> {
        let n = tokens.len();
        let start = self.tokens.len();
        self.tokens.extend_from_slice(tokens);
        let c = &self.weights.config;
        let s = &self.weights.sizes;
        let e = c.embedding;
        let hc = s.streams * e;
        // Every token's streams start as its embedding.
        let embedding = &self.weights.embedding;
        let mut streams = Vec::with_capacity(n * hc);
        for &token in tokens {
            let at = embedding.bytes.start + token as usize * self.row.len();
            self.file.read(at, &mut self.row)?;
            embedding
                .r#type
                .dequantize(&self.row, &mut self.embedded)
                .expect("the embedding's rows are whole blocks");
            for _ in 0..s.streams {
                streams.extend_from_slice(&self.embedded);
            }
        }
        self.work.residual.write_floats(0, &streams)?;
        let rotations: Vec<f32> = (start..start + n)
            .flat_map(|position| self.rotation(position))
            .collect();
        self.work.rotation.write_floats(0, &rotations)?;
        // Each block a token of the batch makes whole: its first member's
        // rotation, in order.
        let whole: Vec<usize> = (start..start + n)
            .filter(|p| (p + 1).is_multiple_of(s.block))
            .map(|p| p / s.block)
            .collect();
        if !whole.is_empty() {
            let rotations: Vec<f32> = whole
                .iter()
                .flat_map(|b| self.rotation(b * s.block))
                .collect();
            self.work.block_rotation.write_floats(0, &rotations)?;
        }
        watch.lap("embedding")?;
        for l in 0..self.weights.layers.len() {
            if l == self.weights.ple.layer {
                for t in 0..n {
                    self.ple(start + t + 1, t)?;
                }
                watch.lap("n-gram embedding")?;
            }
            let layer = &self.weights.layers[l];
            let buffers = &self.layers[l];
            self.mix(&layer.attention, &buffers.attention, n)?;
            watch.lap("hyper-connections")?;
            match &layer.mixer {
                Mixer::Linear(w) => {
                    self.linear(w, l, n)?;
                    watch.lap("Gated DeltaNet")?;
                }
                Mixer::Full(w) => {
                    self.batch_full(w, l, start, n)?;
                    watch.lap("attention")?;
                }
            }
            self.combine(n)?;
            self.mix(&layer.feed_forward, &buffers.feed_forward, n)?;
            watch.lap("hyper-connections")?;
            self.batch_ffn(&layer.ffn, &buffers.shared_router, n)?;
            watch.lap("experts")?;
            self.combine(n)?;
        }
        // The logits after the last token alone, from the first row.
        let w = &self.work;
        let last = 4 * (n - 1) * hc;
        self.kernels
            .hybrid
            .copy(w.residual.at(0), w.residual.at(last), hc)?;
        self.mix(&self.weights.head, &self.head, 1)?;
        self.product(w.logits.at(0), &self.weights.output, w.mixed.at(0))?;
        watch.lap("output")
    }

    /// `full` for a batch of `n` tokens from `start`: every token's keys
    /// kept first, then each token's attention over what came before it.
    fn batch_full(&self, fw: &Full, l: usize, start: usize, n: usize) -> cuda::Result<()> {
        let c = &self.weights.config;
        let s = &self.weights.sizes;
        let LayerGpu::Full {
            q_norm,
            k_norm,
            index_q_norm,
            index_k_norm,
            keys,
            values,
            raw,
            pooled,
        } = &self.layers[l].mixer
        else {
            unreachable!("a full layer's buffers are full")
        };
        let (k, h, w) = (&self.kernels, &self.kernels.hybrid, &self.work);
        let (head, heads, kv) = (c.head, c.heads, c.kv_heads * c.head);
        let (iw, query) = (s.index_width, heads * head);
        let iq = fw.index_q.rows;
        self.products(w.a.at(0), &fw.q, w.mixed.at(0), n)?;
        self.products(w.d.at(0), &fw.k, w.mixed.at(0), n)?;
        self.products(w.e.at(0), &fw.v, w.mixed.at(0), n)?;
        self.products(w.f.at(0), &fw.index_q, w.mixed.at(0), n)?;
        self.products(w.g.at(0), &fw.index_k, w.mixed.at(0), n)?;
        let mut made = 0;
        for t in 0..n {
            let position = start + t;
            let rotation = w.rotation.at(4 * t * s.rotated);
            let (b, cg) = (w.b.at(4 * t * query), w.c.at(4 * t * query));
            h.split_halves((b, cg), w.a.at(4 * t * fw.q.rows), head, query)?;
            let at = 2 * position * kv;
            k.heads(
                (b, w.d.at(4 * t * kv), w.e.at(4 * t * kv)),
                (q_norm.at(0), k_norm.at(0)),
                (c.rotation, rotation),
                (keys.at(at), values.at(at)),
                (head, heads, c.kv_heads),
                c.epsilon,
                s.rotated,
            )?;
            k.heads(
                (w.f.at(4 * t * iq), 0, 0),
                (index_q_norm.at(0), 0),
                (c.rotation, rotation),
                (0, 0),
                (iw, s.index_heads, 0),
                c.epsilon,
                s.rotated,
            )?;
            h.copy(raw.at(4 * position * iw), w.g.at(4 * t * iw), iw)?;
            if (position + 1).is_multiple_of(s.block) {
                let b = position / s.block;
                let key = pooled.at(4 * b * iw);
                h.block_mean(key, raw.at(4 * b * s.block * iw), iw, s.block)?;
                k.heads(
                    (key, 0, 0),
                    (index_k_norm.at(0), 0),
                    (c.rotation, w.block_rotation.at(4 * made * s.rotated)),
                    (0, 0),
                    (iw, 1, 0),
                    c.epsilon,
                    s.rotated,
                )?;
                made += 1;
            }
        }
        // Each query's attention into the rows the queries and gates held.
        for t in 0..n {
            let position = start + t;
            let whole = (position + 1) / s.block;
            let keep = (s.index_keep / s.block).min(whole);
            if keep < whole {
                h.block_scores(
                    w.scores.at(0),
                    w.f.at(4 * t * iq),
                    pooled.at(0),
                    iw,
                    s.index_heads,
                    whole,
                    1.0 / (iw as f32).sqrt(),
                )?;
                h.top_blocks(w.keep.at(0), w.scores.at(0), whole, keep)?;
            } else if whole > 0 {
                h.fill(w.keep.at(0), 1.0, whole)?;
            }
            h.attention_kept(
                w.a.at(4 * t * query),
                w.b.at(4 * t * query),
                (keys.at(0), values.at(0), w.keep.at(0)),
                (position + 1, whole, s.block),
                (heads, head, kv, heads / c.kv_heads),
                w.kept.at(0),
            )?;
        }
        h.sigmoid_mul(w.a.at(0), w.c.at(0), n * query)?;
        self.products(w.out.at(0), &fw.o, w.a.at(0), n)
    }

    /// `ffn` for a batch of `n` tokens: each token's experts chosen as one
    /// token's are, then every expert chosen at all run once for every
    /// token that chose it, and each token's outputs added by its weights
    /// in its experts' order.
    fn batch_ffn(&self, fw: &Ffn, shared_router: &Buffer, n: usize) -> cuda::Result<()> {
        let c = &self.weights.config;
        let s = &self.weights.sizes;
        let ex = c.experts.expect("a hybrid has experts");
        let (k, h, w) = (&self.kernels, &self.kernels.hybrid, &self.work);
        let e = c.embedding;
        self.products(w.scores.at(0), &fw.router, w.mixed.at(0), n)?;
        h.route_wide(
            (w.ids.at(0), w.weights.at(0)),
            w.scores.at(0),
            (ex.count, ex.used),
            ex.normalize,
            n,
        )?;
        let mut ids = vec![0u8; 4 * n * ex.used];
        w.ids.read(0, &mut ids)?;
        let mut chose: Vec<Vec<(u32, u32)>> = vec![Vec::new(); ex.count];
        for (slot, id) in ids.chunks_exact(4).enumerate() {
            let expert = u32::from_le_bytes([id[0], id[1], id[2], id[3]]) as usize;
            chose[expert].push(((slot / ex.used) as u32, slot as u32));
        }
        let words = |values: &mut dyn Iterator<Item = u32>| -> Vec<u8> {
            values.flat_map(|v| v.to_le_bytes()).collect()
        };
        w.rows_of
            .write(0, &words(&mut chose.iter().flatten().map(|(t, _)| *t)))?;
        w.slots_of.write(
            0,
            &words(&mut chose.iter().flatten().map(|(_, slot)| *slot)),
        )?;
        let mut at = 0;
        for (expert, tokens) in chose.iter().enumerate() {
            let count = tokens.len();
            if count == 0 {
                continue;
            }
            let (rows_at, slots_at) = (w.rows_of.at(4 * at), w.slots_of.at(4 * at));
            at += count;
            let (gate, up, down) = (&fw.gate[expert], &fw.up[expert], &fw.down[expert]);
            k.gather(w.grouped.at(0), w.mixed.at(0), rows_at, e, count)?;
            self.products(w.a.at(0), gate, w.grouped.at(0), count)?;
            self.products(w.b.at(0), up, w.grouped.at(0), count)?;
            k.swiglu(w.a.at(0), w.b.at(0), count * gate.rows)?;
            self.products(w.expert_out.at(0), down, w.a.at(0), count)?;
            k.scatter(w.slots.at(0), w.expert_out.at(0), slots_at, e, count)?;
        }
        h.fill(w.out.at(0), 0.0, n * e)?;
        k.mix(w.out.at(0), w.slots.at(0), w.weights.at(0), e, ex.used, n)?;
        // The shared expert, by its gate.
        self.products(w.a.at(0), &fw.shared_gate, w.mixed.at(0), n)?;
        self.products(w.b.at(0), &fw.shared_up, w.mixed.at(0), n)?;
        k.swiglu(w.a.at(0), w.b.at(0), n * s.shared)?;
        self.products(w.c.at(0), &fw.shared_down, w.a.at(0), n)?;
        k.multiply_f32(w.scalar.at(0), shared_router.at(0), w.mixed.at(0), 1, e, n)?;
        h.add_gated(w.out.at(0), w.c.at(0), w.scalar.at(0), e, n)
    }
}
