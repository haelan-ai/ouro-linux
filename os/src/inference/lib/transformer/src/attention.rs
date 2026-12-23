// SPDX-License-Identifier: MPL-2.0

//! Ordered multi-query attention. Keys, values and normalized index keys
//! belong to one layer of one sequence. Only the batch's suffix with more
//! than `top` visible positions has index queries and their head weights.

use std::io;

pub use crate::nemochonk::schedule::{attention as dense_rows, visible};

pub type Rows = Vec<Vec<f32>>;

pub struct Batch<'a> {
    pub start: usize,
    pub queries: &'a [Vec<f32>],
    pub keys: &'a [Vec<f32>],
    pub values: &'a [Vec<f32>],
    pub index: &'a [Vec<f32>],
    pub sparse: &'a [(Vec<f32>, Vec<f32>)],
}

/// A snapshot owns exactly the populated rows. The live buffer can be
/// reused after a reset, since visibility comes from the committed length.
pub trait History: Sized {
    fn snapshot(&self, len: usize) -> io::Result<Self>;
    fn restore(&mut self, saved: &Self) -> io::Result<()>;
}

// The scalar decoder already snapshots its ordinary vectors.
impl History for () {
    fn snapshot(&self, _: usize) -> io::Result<Self> {
        Ok(())
    }
    fn restore(&mut self, _: &Self) -> io::Result<()> {
        Ok(())
    }
}

/// Multi-query attention shares one key/value head across query heads.
/// The separate index selects positions after the dense window.
#[derive(Clone, Copy)]
pub struct Shape {
    pub heads: usize,
    pub width: usize,
    pub index_heads: usize,
    pub index_width: usize,
    pub top: usize,
}

impl Shape {
    /// The same shape contract protects both the ordinary and sparse grids.
    pub fn validate(&self, batch: &Batch<'_>, capacity: usize) -> io::Result<usize> {
        let invalid = || io::Error::other("invalid attention batch");
        let n = batch.queries.len();
        let dense = dense_rows(batch.start, n, capacity, self.top).ok_or_else(invalid)?;
        let regular = |rows: &[Vec<f32>], width: usize| {
            width > 0 && rows.len() == n && rows.iter().all(|r| r.len() == width)
        };
        let q = self.width.checked_mul(self.heads).ok_or_else(invalid)?;
        let index = self
            .index_width
            .checked_mul(self.index_heads)
            .ok_or_else(invalid)?;
        if !regular(batch.queries, q)
            || !regular(batch.keys, self.width)
            || !regular(batch.values, self.width)
            || !regular(batch.index, self.index_width)
            || index == 0
            || batch.sparse.len() != n - dense
            || batch
                .sparse
                .iter()
                .any(|(a, b)| a.len() != index || b.len() != self.index_heads)
        {
            return Err(invalid());
        }
        Ok(dense)
    }

    /// Small independent oracle for the device startup test. Always read
    /// the scalar prefix from the beginning, even for a chunked GPU feed.
    pub fn reference(&self, batch: &Batch<'_>) -> io::Result<Rows> {
        use crate::product::ordered_dot;
        let n = batch.queries.len();
        if batch.start != 0 {
            return Err(io::Error::other("reference needs a complete prefix"));
        }
        let dense = self.validate(batch, n)?;
        let mut out = Vec::new();
        for (row, queries) in batch.queries.iter().enumerate() {
            let mut ids = (0..visible(0, row)).collect::<Vec<_>>();
            if row >= dense {
                let (query, weights) = &batch.sparse[row - dense];
                let scores: Vec<f32> = batch.index[..ids.len()]
                    .iter()
                    .map(|key| {
                        query
                            .chunks_exact(self.index_width)
                            .zip(weights)
                            .map(|(q, w)| ordered_dot(q, key.iter().copied()).max(0.) * w)
                            .sum()
                    })
                    .collect();
                ids.sort_by(|&a, &b| scores[b].total_cmp(&scores[a]).then(a.cmp(&b)));
                ids.truncate(self.top);
                ids.sort_unstable();
            }
            let mut result = Vec::new();
            for query in queries.chunks_exact(self.width) {
                let mut scores = ids
                    .iter()
                    .map(|&i| {
                        ordered_dot(query, batch.keys[i].iter().copied())
                            / (self.width as f32).sqrt()
                    })
                    .collect();
                normalize(&mut scores);
                for j in 0..self.width {
                    result.push(ordered_dot(
                        &scores,
                        ids.iter().map(|&i| batch.values[i][j]),
                    ));
                }
            }
            out.push(result);
        }
        Ok(out)
    }
}

/// Exact scalar fallback when a softmax argument leaves the vector
/// exponential's domain. Preserve the reference's masked final group.
pub fn normalize(scores: &mut Vec<f32>) {
    crate::ordered::attention_softmax(scores);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fidelity_sparse_ties_keep_the_first_positions_and_mask_future_values() {
        let shape = Shape {
            heads: 1,
            width: 1,
            index_width: 1,
            index_heads: 1,
            top: 2,
        };
        let x = vec![vec![0.]; 3];
        let values = vec![vec![2.], vec![4.], vec![100.]];
        let mut batch = Batch {
            start: 0,
            queries: &x,
            keys: &x,
            values: &values,
            index: &x,
            sparse: &[(vec![0.], vec![1.])],
        };
        assert_eq!(
            shape.reference(&batch).unwrap(),
            [vec![2.], vec![3.], vec![3.]]
        );
        assert!(shape.validate(&batch, 2).is_err());
        batch.sparse = &[];
        assert!(shape.validate(&batch, 3).is_err());
        batch.start = usize::MAX;
        assert!(shape.validate(&batch, usize::MAX).is_err());
    }
}
