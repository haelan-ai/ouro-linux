// SPDX-License-Identifier: MPL-2.0

//! Architecture checks shared by the reference exporter and the node.
//! No reference runtime or model fetching is linked into this library.

pub mod bundle;
mod parts;
pub mod suite;
pub mod verdict;
use crate::argmax;
pub use parts::Parts;
pub use verdict::Verdict;

pub type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

pub const REFERENCE: &str = "ghcr.io/ggml-org/llama.cpp@sha256:662364e4d019a5a4a45b919b870da79bd6fd46c25e417715f693a725bb9339a7";
pub const PROMPTS: [&str; 4] = [
    "The capital of France is",
    "Once upon a time",
    "def fibonacci(n):",
    "A router forwards a packet by",
];
pub const STEPS: usize = 32;
pub const CONTEXT: usize = 2048;

// Same normalization as the CPU/GPU logit check. Applying it to residuals
// too is deliberately conservative. A local discrepancy can cancel later.
pub const BOUND: f64 = 0.02;
pub const TIE: f64 = 0.5;

#[derive(Debug)]
struct Difference {
    index: usize,
    relative: f64,
}

fn difference(native: &[f32], reference: &[f32]) -> Result<Difference> {
    if reference.is_empty() || native.len() != reference.len() {
        return Err(format!("vector widths {} and {}", native.len(), reference.len()).into());
    }
    let (mut index, mut worst, mut scale) = (0, 0., 1e-6f64);
    for (i, (&n, &r)) in native.iter().zip(reference).enumerate() {
        if !n.is_finite() || !r.is_finite() {
            return Err(format!("nonfinite entry {i} ({n}, {r})").into());
        }
        scale = scale.max(f64::from(r).abs());
        let error = (f64::from(n) - f64::from(r)).abs();
        if error > worst {
            (index, worst) = (i, error);
        }
    }
    Ok(Difference {
        index,
        relative: worst / scale,
    })
}

struct Scores {
    verdict: Verdict,
    error: Difference,
    native: usize,
    reference: usize,
    native_gap: f64,
    reference_gap: f64,
}

fn scores(native: &[f32], reference: &[f32]) -> Result<Scores> {
    let error = difference(native, reference)?;
    let n = argmax(native) as usize;
    let r = argmax(reference) as usize;
    let native_gap = f64::from(native[n]) - f64::from(native[r]);
    let reference_gap = f64::from(reference[r]) - f64::from(reference[n]);
    Ok(Scores {
        verdict: verdict::assess(
            error.relative <= BOUND,
            n == r,
            native_gap < TIE,
            reference_gap < TIE,
        ),
        error,
        native: n,
        reference: r,
        native_gap,
        reference_gap,
    })
}

/// Descriptive metrics for a forced replay, without issuing a verdict.
/// A matching winner can still have an arbitrarily large logit error.
pub fn observe_logits(native: &[f32], reference: &[f32]) -> Result<(bool, f64)> {
    let s = scores(native, reference)?;
    Ok((s.native == s.reference, s.error.relative))
}

pub struct Prediction {
    pub layers: Vec<Vec<f32>>,
    pub logits: Vec<f32>,
    pub next: u32,
}

struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn word(&mut self) -> Result<u32> {
        let (bytes, rest) = self
            .0
            .split_first_chunk::<4>()
            .ok_or("truncated reference word")?;
        self.0 = rest;
        Ok(u32::from_le_bytes(*bytes))
    }

    fn expect(&mut self, expected: usize, label: &str) -> Result<()> {
        let found = self.word()? as usize;
        if found != expected {
            return Err(format!("reference {label} {found}, expected {expected}").into());
        }
        Ok(())
    }

    fn vector(&mut self, width: usize) -> Result<Vec<f32>> {
        let end = width.checked_mul(4).ok_or("oversize reference vector")?;
        let bytes = self
            .0
            .split_off(..end)
            .ok_or("truncated reference vector")?;
        let values: Vec<_> = bytes
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
            .collect();
        if values.is_empty() || values.iter().any(|x| !x.is_finite()) {
            return Err("empty or nonfinite reference vector".into());
        }
        Ok(values)
    }
}

#[derive(Clone, Copy)]
pub struct Shape {
    pub vocabulary: usize,
    pub layers: usize,
    pub width: usize,
    pub context: usize,
}

impl Shape {
    pub fn nano(layout: &crate::nemochonk::Layout, vocabulary: usize) -> Result<Self> {
        if layout.vocabulary != vocabulary {
            return Err("embedding and tokenizer vocabulary sizes differ".into());
        }
        Ok(Self {
            vocabulary,
            layers: layout.blocks.len(),
            width: layout
                .embedding
                .checked_mul(3)
                .ok_or("residual width overflow")?,
            context: layout.context,
        })
    }

    pub fn hybrid(weights: &crate::hybrid::Weights, vocabulary: usize) -> Result<Self> {
        if weights.config.vocabulary != vocabulary {
            return Err("embedding and tokenizer vocabulary sizes differ".into());
        }
        Ok(Self {
            vocabulary,
            layers: weights.config.layers,
            width: weights
                .config
                .embedding
                .checked_mul(weights.sizes.streams)
                .ok_or("residual width overflow")?,
            context: weights.config.context,
        })
    }
}

pub fn parse(bytes: &[u8], given: &[u32], shape: Shape, steps: usize) -> Result<Vec<Prediction>> {
    let mut reader = Reader(
        bytes
            .strip_prefix(b"OFR1")
            .ok_or("wrong reference format")?,
    );
    let mut input = *given.last().ok_or("empty prompt")?;
    if steps == 0
        || shape.layers == 0
        || given.len() > shape.context
        || steps - 1 > shape.context - given.len()
    {
        return Err("invalid comparison length or layer count".into());
    }
    reader.expect(shape.vocabulary, "vocabulary")?;
    reader.expect(given.len(), "prompt length")?;
    for &id in given {
        if id as usize >= shape.vocabulary {
            return Err("prompt token outside vocabulary".into());
        }
        reader.expect(id as usize, "prompt token")?;
    }
    reader.expect(steps, "step count")?;
    let mut trace = Vec::new();
    for position in 0..steps {
        reader.expect(input as usize, "input token")?;
        reader.expect(shape.layers, "layer count")?;
        let mut layers = Vec::new();
        for index in 0..shape.layers {
            reader.expect(index, "layer index")?;
            reader.expect(shape.width, "residual width")?;
            layers.push(reader.vector(shape.width)?);
        }
        let next = reader.word()?;
        let logits = reader.vector(shape.vocabulary)?;
        if next != argmax(&logits) {
            return Err(
                format!("reference choice at step {position} disagrees with its scores").into(),
            );
        }
        trace.push(Prediction {
            layers,
            logits,
            next,
        });
        input = next;
    }
    if !reader.0.is_empty() {
        return Err("trailing reference data".into());
    }
    Ok(trace)
}

pub fn sequential_prompt(
    model: &mut (impl Engine + ?Sized),
    tokens: &[u32],
    observe: &mut dyn FnMut(usize, &[f32]),
) -> Result<Vec<f32>> {
    let (&last, prefix) = tokens.split_last().ok_or("empty prompt")?;
    for (i, &id) in prefix.iter().enumerate() {
        model.step(id, i, &mut |_, _| {})?;
    }
    model.step(last, prefix.len(), observe)
}

pub trait Engine {
    /// Process the complete opening prompt and observe its final position.
    /// A batched engine can exercise its production prefill here.
    fn prompt(
        &mut self,
        tokens: &[u32],
        observe: &mut dyn FnMut(usize, &[f32]),
    ) -> Result<Vec<f32>> {
        sequential_prompt(self, tokens, observe)
    }

    fn step(
        &mut self,
        token: u32,
        position: usize,
        observe: &mut dyn FnMut(usize, &[f32]),
    ) -> Result<Vec<f32>>;
}

// The reference stores the stream index fastest. A malformed shape must
// fail the width check even if its flattened element count happens to fit.
pub fn nano_residual(streams: &[Vec<f32>]) -> Vec<f32> {
    let [first, second, third] = streams else {
        return Vec::new();
    };
    if first.len() != second.len() || first.len() != third.len() {
        return Vec::new();
    }
    first
        .iter()
        .zip(second)
        .zip(third)
        .flat_map(|((&x, &y), &z)| [x, y, z])
        .collect()
}

impl<B: crate::nemochonk::Backend> Engine for crate::nemochonk::Decoder<B> {
    fn prompt(
        &mut self,
        tokens: &[u32],
        observe: &mut dyn FnMut(usize, &[f32]),
    ) -> Result<Vec<f32>> {
        Ok(self.prompt_observed(tokens, |i, streams| observe(i, &nano_residual(streams)))?)
    }

    fn step(
        &mut self,
        token: u32,
        _: usize,
        observe: &mut dyn FnMut(usize, &[f32]),
    ) -> Result<Vec<f32>> {
        self.prompt(&[token], observe)
    }
}

impl<S: crate::hybrid::Storage> Engine for crate::hybrid::Hybrid<S> {
    fn step(
        &mut self,
        token: u32,
        _: usize,
        observe: &mut dyn FnMut(usize, &[f32]),
    ) -> Result<Vec<f32>> {
        Ok(self.step(token, observe)?.to_vec())
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Coverage {
    LayersAndLogits,
    Logits,
}

#[derive(Debug)]
pub struct Report {
    pub verdict: Verdict,
    pub predictions: usize,
    pub ties: usize,
    pub max_layer: f64,
    pub max_score: f64,
}

pub fn compare(
    model: &mut impl Engine,
    coverage: Coverage,
    prompt: &[u32],
    trace: &[Prediction],
    required: usize,
) -> Result<Report> {
    let (&first, prefix) = prompt.split_last().ok_or("empty prompt")?;
    let mut token = first;
    let mut result = Verdict::Agree;
    let (mut ties, mut max_layer, mut max_score) = (0, 0f64, 0f64);
    // An earlier in-bound residual can influence later tokens through
    // the cache. Keep its location without saving any activation values.
    let mut first_residual = None;
    for (step, expected) in trace.iter().enumerate() {
        let mut seen = 0;
        let mut failure = None;
        let mut observe = |layer: usize, state: &[f32]| {
            if failure.is_some() {
                return;
            }
            if layer != seen || layer >= expected.layers.len() {
                failure = Some(format!("unexpected layer {layer}, expected {seen}"));
                return;
            }
            seen += 1;
            match difference(state, &expected.layers[layer]) {
                Ok(d) if d.relative <= BOUND => {
                    if d.relative > 0. {
                        first_residual.get_or_insert((step, layer, d.index));
                    }
                    max_layer = max_layer.max(d.relative);
                }
                Ok(d) => {
                    failure = Some(format!(
                        "layer {layer} residual index {} relative error {:.6}",
                        d.index, d.relative
                    ))
                }
                Err(e) => failure = Some(format!("layer {layer}: {e}")),
            }
        };
        let logits = if step == 0 {
            model.prompt(prompt, &mut observe)?
        } else {
            model.step(token, prefix.len() + step, &mut observe)?
        };
        let diagnostic = |message: String| -> Box<dyn std::error::Error> {
            match first_residual {
                Some((at, layer, index)) => format!(
                    "{message}. First differing residual at step {at}, layer {layer}, peak index {index} (within bound)"
                )
                .into(),
                None => message.into(),
            }
        };
        if let Some(message) = failure {
            return Err(diagnostic(format!("step {step}, input {token}: {message}")));
        }
        if matches!(coverage, Coverage::LayersAndLogits)
            && (seen != expected.layers.len() || seen == 0)
        {
            return Err(format!("step {step}: incomplete layer coverage").into());
        }
        let s = scores(&logits, &expected.logits)
            .map_err(|e| format!("step {step}, input {token}: {e}"))?;
        max_score = max_score.max(s.error.relative);
        if s.verdict != Verdict::Agree {
            let report = format!(
                "step {step}, input {token}: native {} (+{:.5}), reference {} (+{:.5}), max logit error {:.6} at index {}",
                s.native,
                s.native_gap,
                s.reference,
                s.reference_gap,
                s.error.relative,
                s.error.index
            );
            if s.verdict == Verdict::Reject {
                return Err(diagnostic(report));
            }
            eprintln!("near tie: {report}");
            ties += 1;
        }
        result = verdict::combine(result, s.verdict);
        token = expected.next;
    }
    Ok(Report {
        verdict: verdict::finish(required, trace.len(), result),
        predictions: trace.len(),
        ties,
        max_layer,
        max_score,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn winner_alone_does_not_establish_agreement() {
        assert_eq!(observe_logits(&[2., 0.], &[1., 0.]).unwrap(), (true, 1.));
        assert_eq!(observe_logits(&[0., 1.], &[1., 0.]).unwrap(), (false, 1.));
        assert!(observe_logits(&[f32::NAN], &[1.]).is_err());
        assert_eq!(
            scores(&[10., 2.], &[10., 1.]).unwrap().verdict,
            Verdict::Reject
        );
        assert_eq!(
            scores(&[10., 1.], &[10., 1.]).unwrap().verdict,
            Verdict::Agree
        );
        assert!(scores(&[], &[]).is_err());
        assert!(scores(&[1., 2.], &[1.]).is_err());
        for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert!(scores(&[0., invalid], &[1., 2.]).is_err());
            assert!(scores(&[1., 2.], &[0., invalid]).is_err());
        }
    }

    #[test]
    fn ties_are_strict_and_symmetric() {
        let close = [100., 99.875];
        let reversed = [99.875, 100.];
        let boundary = [100., 99.5];
        assert_eq!(scores(&close, &reversed).unwrap().verdict, Verdict::NearTie);
        assert_eq!(
            scores(&boundary, &reversed).unwrap().verdict,
            Verdict::Reject
        );
        assert_eq!(
            scores(&reversed, &boundary).unwrap().verdict,
            Verdict::Reject
        );
        assert_eq!(
            scores(&[0., 0.1], &[0.1, 0.]).unwrap().verdict,
            Verdict::Reject
        );
    }

    #[test]
    fn trace_requires_exact_prompt_chain_layers_and_scores() {
        let shape = Shape {
            vocabulary: 3,
            layers: 1,
            width: 2,
            context: 4,
        };
        let mut data = b"OFR1".to_vec();
        // Two steps. The first reference winner is the second input.
        for word in [
            3u32,
            2,
            1,
            2,
            2,
            2,
            1,
            0,
            2,
            0,
            0,
            1,
            0,
            1f32.to_bits(),
            0,
            1,
            1,
            0,
            2,
            0,
            0,
            0,
            2f32.to_bits(),
            0,
            0,
        ] {
            data.extend(word.to_le_bytes());
        }
        let check = |bytes: &[u8]| parse(bytes, &[1, 2], shape, 2);
        assert_eq!(check(&data).unwrap().len(), 2);
        for n in 0..data.len() {
            assert!(check(&data[..n]).is_err());
        }
        for word in [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 12, 16, 17, 18, 19, 22] {
            let mut bad = data.clone();
            bad[word * 4] ^= 1;
            assert!(check(&bad).is_err(), "word {word}");
        }
        for word in [10, 14, 20, 23] {
            let mut bad = data.clone();
            bad[word * 4..word * 4 + 4].copy_from_slice(&f32::NAN.to_le_bytes());
            assert!(check(&bad).is_err());
        }
        data.push(0);
        assert!(check(&data).is_err());
    }
}
