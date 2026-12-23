// SPDX-License-Identifier: MPL-2.0

//! Prepare independent columns of a causal four-tap convolution. Scratch
//! can be shared by consecutive layers. Only history survives a checkpoint.

use std::io::{Error, Result};

#[derive(Default)]
pub(crate) struct Scratch {
    mixed: Vec<f32>,
    spare: Vec<f32>,
}

impl Scratch {
    /// The coefficient order is channel, then oldest to newest sample.
    /// Each projection contributes consecutive channels of the same token.
    pub(crate) fn convolve(
        &mut self,
        history: &mut Vec<Vec<f32>>,
        weights: &[f32],
        inputs: &[&[Vec<f32>]],
    ) -> Result<&mut [f32]> {
        let invalid = || Error::other("invalid convolution shape");
        let (kernel, rest) = weights.as_chunks::<4>();
        let width = kernel.len();
        let n = inputs.first().ok_or_else(invalid)?.len();
        if width == 0
            || n == 0
            || !rest.is_empty()
            || history.len() > 3
            || history.iter().any(|v| v.len() != width)
            || inputs.iter().any(|rows| rows.len() != n)
            || (0..n).any(|i| {
                inputs
                    .iter()
                    .try_fold(0usize, |sum, rows| sum.checked_add(rows[i].len()))
                    != Some(width)
            })
        {
            return Err(invalid());
        }
        let len = n.checked_mul(width).ok_or_else(invalid)?;
        self.mixed.clear();
        self.mixed.try_reserve_exact(len).map_err(Error::other)?;
        self.mixed.resize(len, 0.);
        for (i, row) in self.mixed.chunks_exact_mut(width).enumerate() {
            self.spare.clear();
            self.spare.try_reserve_exact(width).map_err(Error::other)?;
            for rows in inputs {
                self.spare.extend_from_slice(&rows[i]);
            }
            history.push(std::mem::take(&mut self.spare));
            // A missing input contributes no operation. Retain the initial
            // addition to +0 and the original multiply and add rounding.
            let skip = 4 - history.len();
            for (tap, previous) in history.iter().enumerate() {
                for ((out, w), &value) in row.iter_mut().zip(kernel).zip(previous) {
                    *out += w[skip + tap] * value;
                }
            }
            if history.len() == 4 {
                self.spare = history.remove(0);
            }
        }
        Ok(&mut self.mixed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fidelity_convolution_keeps_only_the_causal_history_across_batches() {
        let a: Vec<_> = (1..=67).map(|x| vec![x as f32]).collect();
        let b: Vec<_> = a.iter().map(|x| vec![-x[0], 1.]).collect();
        let kernel = [1., -2., 3., -4., -4., 3., -2., 1., 1., 1., 1., 1.];
        let run = |chunks: &[usize]| {
            let mut scratch = Scratch::default();
            let mut history = Vec::new();
            let mut result = Vec::new();
            let mut i = 0;
            for &n in chunks {
                let inputs = [&a[i..i + n], &b[i..i + n]];
                result.extend_from_slice(scratch.convolve(&mut history, &kernel, &inputs).unwrap());
                i += n;
            }
            assert_eq!(
                history,
                [
                    vec![65., -65., 1.],
                    vec![66., -66., 1.],
                    vec![67., -67., 1.]
                ]
            );
            let saved = history.clone();
            assert!(
                scratch
                    .convolve(&mut history, &kernel, &[&a, &b[..66]])
                    .is_err()
            );
            assert_eq!(history, saved);
            result
        };
        let single = run(&[1; 67]);
        assert_eq!(&single[..6], &[-4., -1., 1., -5., 0., 2.]);
        for lengths in [[1, 2, 64], [64, 1, 2], [7, 17, 43]] {
            assert!(
                run(&lengths)
                    .iter()
                    .zip(&single)
                    .all(|(a, b)| a.to_bits() == b.to_bits())
            );
        }
    }
}
