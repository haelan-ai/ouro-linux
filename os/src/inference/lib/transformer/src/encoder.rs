// SPDX-License-Identifier: MPL-2.0

//! A BERT encoder reads a complete, unpadded sequence. Within each layer
//! every query sees all keys of its head, including later tokens. No
//! attention state or token positions survive the call.

mod bounds;
mod load;
#[cfg(test)]
mod tests;

use super::{Matrix, add, product::ordered_dot, softmax};
use std::{
    io::{Error, Result},
    sync::Arc,
};

/// Immutable file and checked views of its F32 tensors. Inputs include the
/// tokenizer's special tokens and use segment zero throughout.
pub struct Encoder {
    file: Arc<Vec<u8>>,
    words: Matrix,
    positions: Matrix,
    segments: Matrix,
    norm: Affine,
    layers: Vec<Layer>,
    head: usize,
    pooling: usize,
    epsilon: f32,
}

struct Layer {
    query: Affine,
    key: Affine,
    value: Affine,
    attention: Affine,
    attention_norm: Affine,
    intermediate: Affine,
    output: Affine,
    output_norm: Affine,
}

struct Affine {
    weight: Matrix,
    bias: Matrix,
}

fn floats(bytes: &[u8]) -> impl Iterator<Item = f32> + Clone {
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .copied()
        .map(f32::from_le_bytes)
}

fn row<'a>(file: &'a [u8], m: &Matrix, i: usize) -> impl Iterator<Item = f32> + Clone + 'a {
    let width = m.row_bytes();
    floats(&file[m.bytes.clone()][i * width..][..width])
}

fn finite(values: &[f32]) -> Result<()> {
    if values.iter().all(|x| x.is_finite()) {
        Ok(())
    } else {
        Err(Error::other("nonfinite encoder output"))
    }
}

impl Encoder {
    pub fn dimension(&self) -> usize {
        self.words.columns
    }

    pub fn vocabulary(&self) -> usize {
        self.words.rows
    }

    pub fn context(&self) -> usize {
        self.positions.rows
    }

    /// Conservative temporary bytes for one call. Allow eight hidden
    /// matrices, one expanded feed-forward matrix, one attention score row
    /// and the pooled vector. Callers retaining traces budget those separately.
    pub fn scratch_bytes(&self) -> usize {
        let hidden = self.dimension();
        let expanded = self.layers[0].intermediate.weight.rows;
        (self.context() * (8 * hidden + expanded + 1) + hidden) * size_of::<f32>()
    }

    /// Return a unit vector in this model's embedding space.
    pub fn embed(&self, ids: &[u32]) -> Result<Vec<f32>> {
        self.trace(ids, |_, _| {})
    }

    /// Report embedding output (zero), then each layer's output (one and
    /// up), in token-major order, before pooling. Uses the serving path.
    pub fn trace(&self, ids: &[u32], mut observe: impl FnMut(usize, &[f32])) -> Result<Vec<f32>> {
        if !bounds::admits(ids.len(), self.context()) {
            return Err(Error::other("empty or oversized encoder sequence"));
        }
        if ids
            .iter()
            .any(|&id| !bounds::accepts(id as usize, self.vocabulary()))
        {
            return Err(Error::other("token outside encoder vocabulary"));
        }
        let file = self.file.as_slice();
        let mut hidden = Vec::with_capacity(ids.len() * self.dimension());
        for (i, &id) in ids.iter().enumerate() {
            let word = row(file, &self.words, id as usize);
            let segment = row(file, &self.segments, 0);
            let position = row(file, &self.positions, i);
            hidden.extend(word.zip(segment).zip(position).map(|((w, s), p)| w + s + p));
        }
        self.norm.normalize(file, self.epsilon, &mut hidden)?;
        observe(0, &hidden);
        for (i, layer) in self.layers.iter().enumerate() {
            let attended = layer.attend(file, &hidden, self.head)?;
            add(&mut hidden, &layer.attention.project(file, &attended)?);
            layer
                .attention_norm
                .normalize(file, self.epsilon, &mut hidden)?;
            let mut expanded = layer.intermediate.project(file, &hidden)?;
            for x in &mut expanded {
                *x = gelu(*x);
            }
            add(&mut hidden, &layer.output.project(file, &expanded)?);
            layer
                .output_norm
                .normalize(file, self.epsilon, &mut hidden)?;
            observe(i + 1, &hidden);
        }
        pool(&hidden, self.dimension(), self.pooling)
    }
}

impl Affine {
    /// Visit each output row once across the complete sequence. Keep the
    /// reduction order independent of the sequence length.
    fn project(&self, file: &[u8], input: &[f32]) -> Result<Vec<f32>> {
        let m = &self.weight;
        let mut output = vec![0.; (input.len() / m.columns) * m.rows];
        for (r, bias) in row(file, &self.bias, 0).enumerate() {
            let weights = row(file, m, r);
            for (x, y) in input
                .chunks_exact(m.columns)
                .zip(output.chunks_exact_mut(m.rows))
            {
                y[r] = ordered_dot(x, weights.clone()) + bias;
            }
        }
        finite(&output)?;
        Ok(output)
    }

    /// Post-residual LayerNorm with population variance over one token.
    fn normalize(&self, file: &[u8], epsilon: f32, values: &mut [f32]) -> Result<()> {
        let width = self.weight.columns;
        for x in values.chunks_exact_mut(width) {
            let mean = ordered_dot(x, std::iter::repeat(1.)) / width as f32;
            for v in x.iter_mut() {
                *v -= mean;
            }
            let variance = ordered_dot(x, x.iter().copied()) / width as f32;
            let scale = (variance + epsilon).sqrt().recip();
            if !variance.is_finite() || !scale.is_finite() || scale == 0. {
                return Err(Error::other("invalid encoder variance"));
            }
            let affine = row(file, &self.weight, 0).zip(row(file, &self.bias, 0));
            for (v, (weight, bias)) in x.iter_mut().zip(affine) {
                *v = (*v * scale).mul_add(weight, bias);
            }
        }
        finite(values)
    }
}

impl Layer {
    fn attend(&self, file: &[u8], hidden: &[f32], head: usize) -> Result<Vec<f32>> {
        let queries = self.query.project(file, hidden)?;
        let keys = self.key.project(file, hidden)?;
        let values = self.value.project(file, hidden)?;
        let width = self.query.weight.rows;
        let mut output = vec![0.; hidden.len()];
        let mut scores = vec![0.; hidden.len() / width];
        let scale = (head as f32).sqrt().recip();
        for (q, y) in queries
            .chunks_exact(width)
            .zip(output.chunks_exact_mut(width))
        {
            for start in (0..width).step_by(head) {
                let span = start..start + head;
                for (score, k) in scores.iter_mut().zip(keys.chunks_exact(width)) {
                    *score = ordered_dot(&q[span.clone()], k[span.clone()].iter().copied()) * scale;
                }
                finite(&scores)?;
                softmax(&mut scores);
                for (&probability, v) in scores.iter().zip(values.chunks_exact(width)) {
                    for (coordinate, &value) in y[span.clone()].iter_mut().zip(&v[span.clone()]) {
                        *coordinate = probability.mul_add(value, *coordinate);
                    }
                }
            }
        }
        finite(&output)?;
        Ok(output)
    }
}

/// GELU(x) = x Φ(x). For the normal density φ, the ratio
/// (Φ(x) - 1/2) / φ(x) has derivative 1 + x times the ratio. Its
/// odd-power series starts at x, each next term multiplying by x²/(2n+1).
/// All terms have the same sign. Accumulate to convergence in f64 before
/// rounding erf(x/√2) to f32. At |x| ≥ 6 it already rounds to ±1.
fn gelu(x: f32) -> f32 {
    let erf = if x.abs() >= 6. {
        x.signum()
    } else {
        let z = f64::from(x);
        let mut term = z;
        let mut sum = term;
        // At |z| < 6 the 96th term is bounded by 6 × 18^96 / 96!.
        for n in 1..=96 {
            term *= z * z / f64::from(2 * n + 1);
            let next = sum + term;
            if next == sum {
                break;
            }
            sum = next;
        }
        (2. * sum * (-0.5 * z * z).exp() / std::f64::consts::TAU.sqrt()) as f32
    };
    (0.5 * x) * (1. + erf)
}

fn pool(hidden: &[f32], width: usize, pooling: usize) -> Result<Vec<f32>> {
    let rows = bounds::pool_rows(pooling, hidden.len() / width);
    if rows == 0 {
        return Err(Error::other("no encoder rows to pool"));
    }
    let mut output = vec![0.; width];
    for x in hidden.chunks_exact(width).take(rows) {
        add(&mut output, x);
    }
    for x in &mut output {
        *x /= rows as f32;
    }
    let length = ordered_dot(&output, output.iter().copied()).sqrt();
    if !length.is_finite() || length == 0. {
        return Err(Error::other("invalid encoder embedding norm"));
    }
    for x in &mut output {
        *x /= length;
    }
    Ok(output)
}
