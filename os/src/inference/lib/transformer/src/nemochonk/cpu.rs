// SPDX-License-Identifier: MPL-2.0

//! One decoder for streaming weights and resident device matrices. The
//! backend sees an exact byte range, including for a single chosen expert.

use std::{
    io::{self, Read, Seek, SeekFrom},
    sync::Arc,
};

#[path = "batch.rs"]
mod batch;
#[path = "prefix.rs"]
mod prefix;

use super::{Layout, squared_relu};
use crate::attention::{Batch, History, Rows};
use crate::recurrent::{Memory, Step};
use crate::timing::Stages;
use crate::{
    Matrix, Pool, add,
    ordered::{attention_softmax, exp_scalar, rms_norm, silu},
};

type Result<T> = io::Result<T>;

/// The streaming path uses ordinary Rust vectors. An accelerated backend
/// can retain attention history beside its weights, isolated per sequence.
pub trait Backend {
    type History: History;
    type Memory: Memory;

    fn memory(&self) -> Result<Option<Self::Memory>> {
        Ok(None)
    }

    fn update(&mut self, _memory: &mut Self::Memory, _step: Step<'_>) -> Result<Vec<f32>> {
        Err(io::Error::other("resident recurrence unavailable"))
    }

    /// Steps share one memory. An accelerator may submit them together,
    /// provided each query sees every preceding correction in order.
    fn update_batch(&mut self, memory: &mut Self::Memory, steps: &[Step<'_>]) -> Result<Rows> {
        steps
            .iter()
            .map(|&step| self.update(memory, step))
            .collect()
    }

    fn history(&self, _capacity: usize) -> Result<Option<Self::History>> {
        Ok(None)
    }

    fn attend(&mut self, _history: &mut Self::History, _batch: Batch<'_>) -> Result<Rows> {
        Err(io::Error::other("resident attention unavailable"))
    }

    fn dense(&mut self, up: &Matrix, down: &Matrix, inputs: &[Vec<f32>]) -> Result<Rows> {
        let mut hidden = self.products(up, inputs)?;
        if hidden.len() != inputs.len() || hidden.iter().any(|row| row.len() != up.rows) {
            return Err(io::Error::other("incomplete feed-forward projection"));
        }
        batch::activate(&mut hidden);
        self.products(down, &hidden)
    }

    /// Optional device operation for a dense branch plus an independent
    /// projection. None declines before submission. Errors after submission
    /// propagate to the caller, just as for the two separate products.
    fn dense_sum(
        &mut self,
        _up: &Matrix,
        _down: &Matrix,
        _inputs: &[Vec<f32>],
        _projection: &Matrix,
        _other: &[Vec<f32>],
    ) -> Result<Option<Rows>> {
        Ok(None)
    }

    fn read(&mut self, matrix: &Matrix) -> Result<Vec<u8>>;

    /// Only immutable coefficients use this path. A streaming reader
    /// releases its copy after use. Resident weights can share the values.
    fn coefficients(&mut self, matrix: &Matrix) -> Result<Arc<[f32]>> {
        let bytes = self.read(matrix)?;
        let mut out = vec![0.; matrix.columns * matrix.rows];
        matrix
            .r#type
            .dequantize(&bytes, &mut out)
            .map_err(io::Error::other)?;
        Ok(out.into())
    }

    fn product(&mut self, matrix: &Matrix, input: &[f32]) -> Result<Vec<f32>>;

    /// One matrix, one independent product per input row.
    fn products(&mut self, matrix: &Matrix, inputs: &[Vec<f32>]) -> Result<Vec<Vec<f32>>> {
        inputs.iter().map(|x| self.product(matrix, x)).collect()
    }

    /// The matrices share exactly these input rows. Return their results
    /// in matrix order. A backend can prepare the inputs once per encoding.
    fn projections<const N: usize>(
        &mut self,
        matrices: &[Matrix; N],
        inputs: &[Vec<f32>],
    ) -> Result<[Rows; N]>
    where
        Self: Sized,
    {
        let mut output = std::array::from_fn(|_| Vec::new());
        for (rows, matrix) in output.iter_mut().zip(matrices) {
            *rows = self.products(matrix, inputs)?;
        }
        Ok(output)
    }

    /// Run routed experts for the whole batch. Return one sum per token,
    /// with contributions accumulated in that token's original routing order.
    fn experts(
        &mut self,
        up: &Matrix,
        down: &Matrix,
        count: usize,
        inputs: &[Vec<f32>],
        choices: &[Vec<(usize, f32)>],
    ) -> Result<Vec<Vec<f32>>> {
        batch::experts(self, up, down, count, inputs, choices)
    }
}

pub struct Cpu<R> {
    file: R,
    origin: u64,
    length: usize,
    pool: Pool,
}

impl<R> Cpu<R> {
    pub fn new(file: R) -> Self {
        Self::with_threads(
            file,
            std::thread::available_parallelism().map_or(1, usize::from),
        )
    }

    pub fn with_threads(file: R, threads: usize) -> Self {
        Self::extent(file, 0, usize::MAX, threads)
    }

    /// Matrix offsets are relative to the GGUF even on a shared partition.
    pub(crate) fn extent(file: R, origin: u64, length: usize, threads: usize) -> Self {
        Self {
            file,
            origin,
            length,
            pool: Pool::new(threads),
        }
    }
}

/// One independent sequence. Only full attention keeps a token history.
pub struct Decoder<R: Backend> {
    weights: Weights<R>,
    states: Vec<State<R>>,
    position: usize,
}

/// A sequence owns its tokens, recurrent state, attention history and last
/// logits. The decoder borrows that state only for the duration of a feed.
struct Sequence<B: Backend> {
    states: Vec<State<B>>,
    tokens: Vec<u32>,
    logits: Vec<f32>,
    rewinds: Vec<prefix::Checkpoint<B>>,
}

/// Conversations share one set of weights, even across prefix rewinds.
pub struct Model<B: Backend> {
    decoder: Decoder<B>,
    context: usize,
    sequences: Vec<Sequence<B>>,
    prefix: Option<prefix::Checkpoint<B>>,
    current: usize,
    bytes: usize,
}

impl<B: Backend> Model<B> {
    pub fn new(layout: Layout, backend: B, context: usize) -> Result<Self> {
        if context == 0 || context > layout.context {
            return Err(io::Error::other("invalid model context"));
        }
        let bytes = crate::context::Cache::nemochonk(&layout)
            .bytes(context)
            .ok_or_else(|| io::Error::other("sequence too large"))?;
        let mut model = Self {
            decoder: Decoder::new(layout, backend),
            context,
            current: 0,
            sequences: Vec::new(),
            prefix: None,
            bytes,
        };
        model.add()?;
        Ok(model)
    }

    pub fn add(&mut self) -> Result<()> {
        let c = &self.decoder.weights.layout;
        let mut seq = Sequence {
            states: Vec::new(),
            tokens: Vec::new(),
            logits: Vec::new(),
            rewinds: Vec::new(),
        };
        seq.tokens
            .try_reserve_exact(self.context)
            .map_err(io::Error::other)?;
        for layer in &c.blocks {
            let mut state = State::default();
            let reserve = |v: &mut Vec<f32>, width: usize| {
                let n = self
                    .context
                    .checked_mul(width)
                    .ok_or_else(|| io::Error::other("attention history too large"))?;
                v.try_reserve_exact(n).map_err(io::Error::other)
            };
            if layer.recurrent {
                state.recurrent = self.decoder.weights.backend.memory()?;
                if state.recurrent.is_none() {
                    state
                        .memory
                        .try_reserve_exact(c.inner * c.state)
                        .map_err(io::Error::other)?;
                }
            } else if let Some(history) = self.decoder.weights.backend.history(self.context)? {
                state.resident = Some(history);
            } else {
                reserve(&mut state.keys, c.head)?;
                reserve(&mut state.values, c.head)?;
                reserve(&mut state.index, c.index_width)?;
            }
            seq.states.push(state);
        }
        self.sequences.push(seq);
        Ok(())
    }

    pub fn sequences(&self) -> usize {
        self.sequences.len()
    }
    pub fn bytes_per_sequence(&self) -> usize {
        self.bytes
    }
    pub fn vocabulary(&self) -> usize {
        self.decoder.weights.layout.vocabulary
    }
    pub fn context(&self) -> usize {
        self.context
    }
    pub fn keep(&mut self, count: usize) {
        self.sequences.truncate(count.max(1));
        if self.current >= self.sequences.len() {
            self.current = 0;
        }
    }
    pub fn select(&mut self, seat: usize) -> Result<()> {
        if seat >= self.sequences.len() {
            return Err(io::Error::other("unknown model sequence"));
        }
        self.current = seat;
        Ok(())
    }
    pub fn last(&self) -> &[f32] {
        &self.sequences[self.current].logits
    }

    pub fn reset(&mut self) {
        let seq = &mut self.sequences[self.current];
        seq.rewinds.clear();
        seq.tokens.clear();
        seq.logits.clear();
        for state in &mut seq.states {
            state.clear();
        }
    }

    /// A rewind must reconstruct the recurrent state as well as shorten
    /// the KV cache. Replaying a retained prefix never uses the old suffix.
    pub fn prefill(&mut self, tokens: &[u32], start: usize) -> Result<&[f32]> {
        self.prefill_timed(tokens, start, &mut Stages::default())
    }

    /// Measure the complete feed, including any replay needed for a rewind.
    pub fn prefill_timed(
        &mut self,
        tokens: &[u32],
        start: usize,
        stages: &mut Stages,
    ) -> Result<&[f32]> {
        self.prefill_checkpointed(tokens, start, stages, || 0)
    }

    /// The device can offer spare bytes after its safety margin. Measure
    /// only at checkpoint boundaries, never on every generated token.
    pub fn prefill_checkpointed(
        &mut self,
        tokens: &[u32],
        start: usize,
        stages: &mut Stages,
        available: impl FnOnce() -> usize,
    ) -> Result<&[f32]> {
        let vocabulary = self.vocabulary();
        let reserved = self.bytes.checked_mul(self.sequences.len());
        let seq = &mut self.sequences[self.current];
        if tokens.is_empty()
            || start > seq.tokens.len()
            || tokens.len() > self.context.saturating_sub(start)
            || tokens.iter().any(|&t| t as usize >= vocabulary)
        {
            return Err(io::Error::other("invalid token, prefix or context length"));
        }
        if start > 0 && start + tokens.len() == seq.tokens.len() && seq.tokens[start..] == *tokens {
            return Ok(&seq.logits);
        }
        let mut position = seq.tokens.len();
        if start < position {
            position = seq.rewind(start, stages);
        }
        let decoder = &mut self.decoder;
        std::mem::swap(&mut decoder.states, &mut seq.states);
        decoder.position = position;
        let result = (|| {
            if position == 0 {
                decoder.reset();
            }
            if position < start {
                decoder.feed(&seq.tokens[position..start], false, |_, _| {}, stages)?;
            }
            decoder.feed(tokens, true, |_, _| {}, stages)
        })();
        if result.is_err() {
            decoder.reset();
            seq.rewinds.clear();
            seq.tokens.clear();
            seq.logits.clear();
        }
        std::mem::swap(&mut decoder.states, &mut seq.states);
        seq.logits = result?;
        seq.tokens.truncate(start);
        seq.tokens.extend_from_slice(tokens);
        let end = seq.tokens.len();
        let batch = super::schedule::portion(self.context);
        if end < self.context && crate::context::checkpoint(start, end, batch) {
            stages.enter("checkpoint");
            if let Some(saved) = seq.snapshot(&decoder.weights.layout, reserved, available())
                && seq.rewinds.try_reserve_exact(1).is_ok()
            {
                seq.rewinds.push(saved);
            }
        }
        Ok(&seq.logits)
    }
}

struct Weights<R> {
    backend: R,
    layout: Layout,
    scratch: crate::recurrent::Scratch,
}

struct State<B: Backend> {
    resident: Option<B::History>,
    recurrent: Option<B::Memory>,
    history: Vec<Vec<f32>>,
    memory: Vec<f32>,
    keys: Vec<f32>,
    values: Vec<f32>,
    index: Vec<f32>,
}

impl<B: Backend> Default for State<B> {
    fn default() -> Self {
        Self {
            resident: None,
            recurrent: None,
            history: Vec::new(),
            memory: Vec::new(),
            keys: Vec::new(),
            values: Vec::new(),
            index: Vec::new(),
        }
    }
}

impl<B: Backend> State<B> {
    fn clear(&mut self) {
        if let Some(memory) = &mut self.recurrent {
            memory.reset();
        }
        self.history.clear();
        self.memory.clear();
        self.keys.clear();
        self.values.clear();
        self.index.clear();
    }
}

impl<R: Read + Seek> Decoder<Cpu<R>> {
    pub fn open(mut file: R) -> Result<Self> {
        let length = usize::try_from(file.seek(SeekFrom::End(0))?).map_err(io::Error::other)?;
        file.rewind()?;
        let header = gguf::read(io::BufReader::new(&mut file)).map_err(io::Error::other)?;
        let layout = Layout::read(&header, length).map_err(io::Error::other)?;
        Ok(Self::new(layout, Cpu::new(file)))
    }
}

impl<R: Backend> Decoder<R> {
    pub fn new(layout: Layout, backend: R) -> Self {
        let mut decoder = Self {
            weights: Weights {
                layout,
                backend,
                scratch: Default::default(),
            },
            states: Vec::new(),
            position: 0,
        };
        decoder.reset();
        decoder
    }

    pub fn reset(&mut self) {
        self.position = 0;
        self.states
            .resize_with(self.weights.layout.blocks.len(), State::default);
        for layer in &mut self.states {
            layer.clear();
        }
    }

    /// Return the next-token logits. On failure the caller must replay
    /// the prefix from the beginning.
    pub fn step(&mut self, token: u32) -> Result<Vec<f32>> {
        self.step_observed(token, |_, _| {})
    }

    /// Observe each block's three streams before the next block reads them.
    pub fn step_observed(
        &mut self,
        token: u32,
        observe: impl FnMut(usize, &[Vec<f32>]),
    ) -> Result<Vec<f32>> {
        let result = self.advance(token, true, observe);
        if result.is_err() {
            self.reset();
        }
        result
    }

    fn advance(
        &mut self,
        token: u32,
        predict: bool,
        mut observe: impl FnMut(usize, &[Vec<f32>]),
    ) -> Result<Vec<f32>> {
        let w = &mut self.weights;
        let c = &w.layout;
        if token as usize >= c.vocabulary || self.position >= c.context {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "outside vocabulary or context",
            ));
        }
        let mut row = w.layout.matrices["token_embd.weight"].clone();
        let stride = row.row_bytes();
        row.bytes.start += token as usize * stride;
        row.bytes.end = row.bytes.start + stride;
        row.rows = 1;
        let mut streams = vec![w.decode(&row)?; 3];
        let mut stages = Stages::default();
        for (i, state) in self.states.iter_mut().enumerate() {
            let block = w.layout.blocks[i];
            let mut layer = Layer {
                w,
                stages: &mut stages,
                prefix: format!("blk.{i}."),
            };
            let x = layer.read(&streams, "hc_attn_read.weight", "attn_norm.weight")?;
            // The routed shortcut reads the residual before attention,
            // while the shared expert reads it after attention.
            let routed = if block.routed != 0 {
                Some(layer.read(&streams, "hc_moe_read.weight", "ffn_pre_exp_norm.weight")?)
            } else {
                None
            };
            let out = if block.recurrent {
                layer.delta(&x, state)?
            } else {
                layer.attention(&x, state)?
            };
            layer.write(&mut streams, "attn", &out)?;
            if block.dense != 0 || block.routed != 0 {
                let x = layer.read(&streams, "hc_ffn_read.weight", "ffn_norm.weight")?;
                let out = match routed {
                    None => layer.ffn(&x, "ffn_up.weight", "ffn_down.weight", None)?,
                    Some(shortcut) => layer.mixture(&x, &shortcut)?,
                };
                layer.write(&mut streams, "ffn", &out)?;
            }
            observe(i, &streams);
        }
        self.position += 1;
        if !predict {
            return Ok(Vec::new());
        }
        w.predict(&streams)
    }
}

impl<R: Backend> Weights<R> {
    fn predict(&mut self, streams: &[Vec<f32>]) -> Result<Vec<f32>> {
        let mut head = Layer {
            w: self,
            stages: &mut Stages::default(),
            prefix: String::new(),
        };
        let x = head.read(streams, "hc_head_read.weight", "output_norm.weight")?;
        let logits = head.mul("output.weight", &x)?;
        if logits.iter().any(|x| !x.is_finite()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "non-finite decoder output",
            ));
        }
        Ok(logits)
    }
}

impl<R: Read + Seek> Backend for Cpu<R> {
    type History = ();
    type Memory = ();
    fn read(&mut self, m: &Matrix) -> Result<Vec<u8>> {
        if m.bytes.is_empty() || m.bytes.end > self.length {
            return Err(io::Error::other("matrix outside model extent"));
        }
        let start = self
            .origin
            .checked_add(m.bytes.start as u64)
            .ok_or_else(|| io::Error::other("matrix offset overflow"))?;
        self.file.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::new();
        bytes
            .try_reserve_exact(m.bytes.len())
            .map_err(io::Error::other)?;
        // Each prediction streams gigabytes. Fill the reserved memory
        // directly, limiting the read to this matrix (or routed expert).
        let n = self
            .file
            .by_ref()
            .take(m.bytes.len() as u64)
            .read_to_end(&mut bytes)?;
        if n != m.bytes.len() {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "short matrix"));
        }
        Ok(bytes)
    }

    fn product(&mut self, m: &Matrix, x: &[f32]) -> Result<Vec<f32>> {
        let bytes = self.read(m)?;
        Ok(multiply(&self.pool, m, x, bytes))
    }

    fn products(&mut self, m: &Matrix, inputs: &[Vec<f32>]) -> Result<Vec<Vec<f32>>> {
        let bytes = Arc::new(self.read(m)?);
        let local = Matrix {
            bytes: 0..bytes.len(),
            ..m.clone()
        };
        Ok(inputs
            .iter()
            .map(|x| {
                let mut y = vec![0.; m.rows];
                self.pool.multiply_ordered(&mut y, &bytes, &local, x);
                y
            })
            .collect())
    }
}

/// Reference product over a single matrix read from a verified model.
pub fn multiply(pool: &Pool, m: &Matrix, x: &[f32], bytes: Vec<u8>) -> Vec<f32> {
    let local = Matrix {
        bytes: 0..bytes.len(),
        ..m.clone()
    };
    let mut result = vec![0.; m.rows];
    pool.multiply_ordered(&mut result, &Arc::new(bytes), &local, x);
    result
}

impl<R: Backend> Weights<R> {
    fn decode(&mut self, m: &Matrix) -> Result<Vec<f32>> {
        let bytes = self.backend.read(m)?;
        let mut out = vec![0.; m.columns * m.rows];
        m.r#type
            .dequantize(&bytes, &mut out)
            .map_err(io::Error::other)?;
        Ok(out)
    }
}

struct Layer<'a, R> {
    w: &'a mut Weights<R>,
    stages: &'a mut Stages,
    prefix: String,
}

impl<R: Backend> Layer<'_, R> {
    fn matrix(&self, name: &str) -> Matrix {
        self.w.layout.matrices[&format!("{}{name}", self.prefix)].clone()
    }

    fn vector(&mut self, name: &str) -> Result<Arc<[f32]>> {
        let m = self.matrix(name);
        let values = self.w.backend.coefficients(&m)?;
        if m.columns.checked_mul(m.rows) != Some(values.len()) {
            return Err(io::Error::other("incomplete coefficients"));
        }
        Ok(values)
    }

    fn product(&mut self, name: &str, x: &[f32], expert: Option<usize>) -> Result<Vec<f32>> {
        let mut m = self.matrix(name);
        if let Some(id) = expert {
            let count = self.w.layout.experts;
            let stride = m.bytes.len() / count;
            m.bytes.start += id * stride;
            m.bytes.end = m.bytes.start + stride;
        }
        self.w.backend.product(&m, x)
    }

    fn mul(&mut self, name: &str, x: &[f32]) -> Result<Vec<f32>> {
        self.product(name, x, None)
    }

    fn norm(&mut self, x: &[f32], name: &str) -> Result<Vec<f32>> {
        let mut out = vec![0.; x.len()];
        rms_norm(&mut out, x, &self.vector(name)?, self.w.layout.epsilon);
        Ok(out)
    }

    fn read(&mut self, streams: &[Vec<f32>], read: &str, norm: &str) -> Result<Vec<f32>> {
        let x = combine(streams, &self.vector(read)?);
        self.norm(&x, norm)
    }

    fn write(&mut self, streams: &mut Vec<Vec<f32>>, name: &str, y: &[f32]) -> Result<()> {
        let mix = self.vector(&format!("hc_{name}_mix.weight"))?;
        let write = self.vector(&format!("hc_{name}_write.weight"))?;
        let next = mix
            .chunks_exact(3)
            .zip(write.iter().copied())
            .map(|(row, weight)| {
                let mut x = combine(streams, row);
                accumulate(&mut x, weight, y);
                x
            })
            .collect();
        *streams = next;
        Ok(())
    }

    fn ffn(&mut self, x: &[f32], up: &str, down: &str, id: Option<usize>) -> Result<Vec<f32>> {
        let mut v = self.product(up, x, id)?;
        for a in &mut v {
            *a = squared_relu(*a);
        }
        self.product(down, &v, id)
    }

    fn mixture(&mut self, x: &[f32], shortcut: &[f32]) -> Result<Vec<f32>> {
        let logits = self.mul("ffn_gate_inp.weight", shortcut)?;
        let bias = self.vector("exp_probs_b.bias")?;
        let used = self.w.layout.used;
        let choice = route(&logits, &bias, used, self.w.layout.scale);
        let latent = self.mul("ffn_latent_down.weight", shortcut)?;
        let mut sum = vec![0.; latent.len()];
        for (id, weight) in choice {
            let y = self.ffn(
                &latent,
                "ffn_up_exps.weight",
                "ffn_down_exps.weight",
                Some(id),
            )?;
            accumulate(&mut sum, weight, &y);
        }
        let routed = self.norm(&sum, "ffn_routed_norm.weight")?;
        let mut shared = self.ffn(x, "ffn_up_shexp.weight", "ffn_down_shexp.weight", None)?;
        add(&mut shared, &self.mul("ffn_latent_up.weight", &routed)?);
        Ok(shared)
    }
}

fn dot(x: &[f32], y: &[f32]) -> f32 {
    crate::product::ordered_dot(x, y.iter().copied())
}

fn normalize_direction(x: &mut [f32]) {
    crate::ordered::direction(x, 1e-6)
}

fn accumulate(out: &mut [f32], weight: f32, x: &[f32]) {
    for (o, v) in out.iter_mut().zip(x) {
        *o += weight * v;
    }
}

fn combine(streams: &[Vec<f32>], weights: &[f32]) -> Vec<f32> {
    let mut x = vec![0.; streams[0].len()];
    for (s, &w) in streams.iter().zip(weights) {
        // Round once per stream before quantizing the combined input.
        for (value, component) in x.iter_mut().zip(s) {
            *value = w.mul_add(*component, *value);
        }
    }
    x
}

fn sigmoid(x: f32) -> f32 {
    (1. + exp_scalar(-x)).recip()
}

/// Bias changes which experts are selected, never their contribution.
fn route(logits: &[f32], bias: &[f32], used: usize, scale: f32) -> Vec<(usize, f32)> {
    let scores: Vec<_> = logits.iter().copied().map(sigmoid).collect();
    let mut ids: Vec<_> = (0..scores.len()).collect();
    ids.sort_by(|&a, &b| {
        (scores[b] + bias[b])
            .total_cmp(&(scores[a] + bias[a]))
            .then(a.cmp(&b))
    });
    ids.truncate(used);
    let total = (ids.iter().map(|&i| f64::from(scores[i])).sum::<f64>() as f32).max(1e-6);
    ids.into_iter()
        .map(|i| (i, scores[i] / total * scale))
        .collect()
}

impl<R: Backend> Layer<'_, R> {
    /// Three rank-one updates per head. The query reads the resulting
    /// rectangular state once, after all three updates.
    fn delta(&mut self, x: &[f32], state: &mut State<R>) -> Result<Vec<f32>> {
        let mut qkv = self.mul("attn_q.weight", x)?;
        qkv.extend(self.mul("attn_k.weight", x)?);
        qkv.extend(self.mul("attn_v.weight", x)?);
        let alpha = self.mul("ssm_alpha.weight", x)?;
        let beta = self.mul("ssm_beta.weight", x)?;
        let gate = self.mul("attn_gate.weight", x)?;
        let output = self.update(state, qkv, &alpha, &beta, &gate)?;
        self.mul("attn_output.weight", &output)
    }

    fn update(
        &mut self,
        state: &mut State<R>,
        qkv: Vec<f32>,
        alpha: &[f32],
        beta: &[f32],
        gate: &[f32],
    ) -> Result<Vec<f32>> {
        // This is also the independent oracle for the batched backend.
        if state.recurrent.is_some() {
            return Err(io::Error::other("expected streaming recurrent state"));
        }
        let kernel = self.vector("ssm_conv1d.weight")?;
        let mut mixed = vec![0.; qkv.len()];
        state.history.push(qkv);
        let skip = 4 - state.history.len();
        for (t, old) in state.history.iter().enumerate() {
            for (i, v) in old.iter().enumerate() {
                mixed[i] += kernel[i * 4 + t + skip] * v;
            }
        }
        if state.history.len() == 4 {
            state.history.remove(0);
        }
        for a in &mut mixed {
            *a = silu(*a);
        }
        let a = self.vector("ssm_a.weight")?;
        let dt = self.vector("ssm_dt.bias")?;
        let norm = self.vector("ssm_norm.weight")?;
        let l = &self.w.layout;
        let (groups, d, v) = (l.groups, l.state, l.inner / l.groups);
        let (qk, values) = mixed.split_at_mut(4 * d * groups);
        for row in qk.chunks_exact_mut(d) {
            normalize_direction(row);
        }
        let (queries, keys) = qk.split_at(d * groups);
        state.memory.resize(l.inner * d, 0.);
        let mut output = vec![0.; l.inner];
        for h in 0..groups {
            let dt = dt[h] + alpha[h];
            let decay = memory_decay(dt, a[h]);
            let memory = &mut state.memory[h * v * d..][..v * d];
            for cell in memory.iter_mut() {
                *cell *= decay;
            }
            for j in 0..3 {
                let index = j * groups + h;
                delta_update(
                    memory,
                    &keys[index * d..][..d],
                    &values[index * v..][..v],
                    sigmoid(beta[index]),
                );
            }
            let query = &queries[h * d..][..d];
            let mut raw = Vec::with_capacity(v);
            for (row, &g) in memory.chunks_exact(d).zip(&gate[h * v..]) {
                raw.push(dot(row, query) * (d as f32).sqrt().recip() * silu(g));
            }
            rms_norm(
                &mut output[h * v..][..v],
                &raw,
                &norm[h * v..][..v],
                l.epsilon,
            );
        }
        Ok(output)
    }

    fn attention(&mut self, x: &[f32], state: &mut State<R>) -> Result<Vec<f32>> {
        let q = self.mul("attn_q.weight", x)?;
        state.keys.extend(self.mul("attn_k.weight", x)?);
        state.values.extend(self.mul("attn_v.weight", x)?);
        let key = self.mul("indexer.attn_k.weight", x)?;
        let sparse = if state.keys.len() / self.w.layout.head > self.w.layout.top {
            let query = self.normalize_index(x.to_vec(), "q")?;
            Some((
                self.mul("indexer.attn_q_b.weight", &query)?,
                self.mul("indexer.proj.weight", x)?,
            ))
        } else {
            None
        };
        let out = self.attend(state, &q, key, sparse, false)?;
        self.mul("attn_output.weight", &out)
    }

    fn attend(
        &mut self,
        state: &mut State<R>,
        q: &[f32],
        key: Vec<f32>,
        sparse: Option<(Vec<f32>, Vec<f32>)>,
        contiguous: bool,
    ) -> Result<Vec<f32>> {
        let width = self.w.layout.head;
        let count = state.keys.len() / width;
        state.index.extend(self.normalize_index(key, "k")?);
        let top = self.w.layout.top;
        let mut ids: Vec<usize> = (0..count).collect();
        if count > top {
            let (index_q, weights) =
                sparse.ok_or_else(|| io::Error::other("missing sparse attention query"))?;
            let w = self.w.layout.index_width;
            let scores: Vec<_> = state
                .index
                .chunks_exact(w)
                .map(|k| {
                    index_q
                        .chunks_exact(w)
                        .zip(&weights)
                        .map(|(query, weight)| dot(query, k).max(0.) * weight)
                        .sum::<f32>()
                })
                .collect();
            // The positive scale shared by every score leaves the order unchanged.
            ids.select_nth_unstable_by(top, |&a, &b| {
                scores[b].total_cmp(&scores[a]).then(a.cmp(&b))
            });
            ids.truncate(top);
            ids.sort_unstable();
        }
        let mut out = vec![0.; q.len()];
        let mut scores = vec![0.; ids.len()];
        let mut lanes = if contiguous {
            vec![0.; width * 16]
        } else {
            Vec::new()
        };
        for (query, o) in q.chunks_exact(width).zip(out.chunks_exact_mut(width)) {
            for (&i, score) in ids.iter().zip(&mut scores) {
                *score = dot(query, &state.keys[i * width..][..width]) / (width as f32).sqrt();
            }
            attention_softmax(&mut scores);
            if contiguous {
                batch::weighted_rows(&state.values, &ids, &scores, o, &mut lanes);
                continue;
            }
            for (col, value) in o.iter_mut().enumerate() {
                *value = crate::product::ordered_dot(
                    &scores,
                    ids.iter().map(|&i| state.values[i * width + col]),
                );
            }
        }
        Ok(out)
    }

    fn normalize_index(&mut self, mut x: Vec<f32>, kind: &str) -> Result<Vec<f32>> {
        let w = self.vector(&format!("indexer.{kind}_norm.weight"))?;
        let b = self.vector(&format!("indexer.{kind}_norm.bias"))?;
        let mean = x.iter().sum::<f32>() / x.len() as f32;
        let variance = x.iter().map(|a| (a - mean).powi(2)).sum::<f32>() / x.len() as f32;
        let denom = (variance + self.w.layout.norm_epsilon).sqrt();
        for ((a, &w), &b) in x.iter_mut().zip(w.iter()).zip(b.iter()) {
            *a = (*a - mean) / denom * w + b;
        }
        Ok(x)
    }
}

// Round the exponential before log1p. The equivalent positive-input
// rewrite dt + log1p(exp(-dt)) rounds twice and changes later tokens.
// Above 20 the reference uses the linear branch, avoiding overflow.
fn memory_decay(dt: f32, rate: f32) -> f32 {
    let step = if dt > 20. { dt } else { exp_scalar(dt).ln_1p() };
    exp_scalar(rate * step)
}

fn delta_update(memory: &mut [f32], key: &[f32], value: &[f32], beta: f32) {
    for (row, &v) in memory.chunks_exact_mut(key.len()).zip(value) {
        let delta = beta * (v - dot(row, key));
        for (cell, component) in row.iter_mut().zip(key) {
            *cell = component.mul_add(delta, *cell);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fidelity_nano_memory_decay_keeps_the_reference_rounding() {
        // Layer 4, head 8, second input of the routing prompt.
        let rate = f32::from_bits(0xbe62b50b);
        let dt = f32::from_bits(0x3fb869f8);
        assert_eq!(memory_decay(dt, rate).to_bits(), 0x3f3188ca);
        assert_eq!(memory_decay(100., -0.01), exp_scalar(-1.));
        assert_eq!(memory_decay(-100., rate), 1.);
    }

    #[test]
    fn fidelity_nano_activation_and_stream_rounding() {
        // An expert input and its squared activation from the independent trace.
        assert_eq!(
            squared_relu(f32::from_bits(0x3fce3190)).to_bits(),
            0x4024f623
        );
        // (1 + 2⁻²³)(1 - 2⁻²³) rounds to 1 before a separate addition.
        let e = f32::EPSILON;
        let x = combine(&[vec![-1.], vec![1. + e], vec![0.]], &[1., 1. - e, 1.]);
        assert_eq!(x, [-e * e]);
    }

    #[test]
    fn feed_forward_saturates_gradually_on_both_sides_of_the_limit() {
        for (x, expected) in [
            (-8., 0.),
            (0., 0.),
            (8., 54.66938),
            (16., 148.48657),
            (32., 237.91339),
        ] {
            assert!((squared_relu(x) - expected).abs() < 0.0001);
        }
    }

    #[test]
    fn recurrent_directions_retain_the_size_of_weak_signals() {
        let mut zero = [0.; 4];
        normalize_direction(&mut zero);
        assert_eq!(zero, [0.; 4]);
        for n in [4, 64, 128] {
            let mut row = vec![0.; n];
            row[0] = 0.001;
            normalize_direction(&mut row);
            assert!((row[0] - std::f32::consts::FRAC_1_SQRT_2).abs() < 1e-6);
            assert!(row[1..].iter().all(|&x| x == 0.));
        }
    }

    #[test]
    fn smaller_terms_survive_a_large_first_component_in_the_norm() {
        assert_eq!(crate::ordered::squares(&[4096., 1., 1., 1.]), 16_777_219.);
    }

    #[test]
    fn the_cpu_reads_just_the_requested_range_and_refuses_a_short_matrix() {
        let mut source = Cpu::new(io::Cursor::new([0u8, 1, 2, 3, 4, 5]));
        let mut matrix = Matrix {
            r#type: gguf::Type::F32,
            rows: 1,
            columns: 1,
            bytes: 1..5,
        };
        assert_eq!(source.read(&matrix).unwrap(), [1, 2, 3, 4]);
        assert_eq!(source.file.position(), 5);
        let mut partition = Cpu::extent(io::Cursor::new([9u8, 8, 0, 1, 2, 3, 4, 7, 6]), 2, 5, 1);
        assert_eq!(partition.read(&matrix).unwrap(), [1, 2, 3, 4]);
        matrix.bytes = 2..6;
        assert!(partition.read(&matrix).is_err());
        matrix.bytes = 3..7;
        assert_eq!(
            source.read(&matrix).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    #[test]
    fn the_router_bias_selects_but_does_not_weight() {
        let choices = route(&[0., 0., 2.], &[1., 1., 0.], 2, 3.);
        assert_eq!(choices, [(0, 1.5), (1, 1.5)]);
        let choices = route(&[0., 3f32.ln()], &[0., 1.], 2, 2.5);
        assert_eq!(choices, [(1, 1.5), (0, 1.)]);
    }

    #[test]
    fn a_delta_update_corrects_the_residual_of_each_value() {
        let mut memory = [2., 0., 1., 3., 1., 2.];
        delta_update(&mut memory, &[1., 0., 0.], &[4., -1.], 0.5);
        assert_eq!(memory, [3., 0., 1., 1., 1., 2.]);
        delta_update(&mut memory, &[0., 1., 0.], &[8., 9.], 1.);
        assert_eq!(memory, [3., 8., 1., 1., 9., 2.]);
    }
}
