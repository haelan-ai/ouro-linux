// SPDX-License-Identifier: MPL-2.0

//! A rectangular recurrent memory per head. A token decays each row once,
//! applies rank-one corrections in order and reads the corrected row.
//! The caller owns the convolution, gates and normalization.

use std::io::{Error, Result};

mod prepare;
pub(crate) use prepare::Scratch;

/// A reset makes all previous values invisible, even if a device keeps its
/// allocation. A saved state has no mutable storage in common with a seat.
pub trait Memory: Sized {
    fn reset(&mut self);
    fn snapshot(&self) -> Result<Self>;
    fn restore(&mut self, saved: &Self) -> Result<()>;
}

impl Memory for () {
    fn reset(&mut self) {}
    fn snapshot(&self) -> Result<Self> {
        Ok(())
    }
    fn restore(&mut self, _: &Self) -> Result<()> {
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Shape {
    pub heads: usize,
    pub rows: usize,
    pub width: usize,
    pub rank: usize,
}

/// One token across all heads. Keys, values and rates are correction-major,
/// then head-major. Each head has one query and one decay factor.
#[derive(Clone, Copy)]
pub struct Step<'a> {
    pub queries: &'a [f32],
    pub keys: &'a [f32],
    pub values: &'a [f32],
    pub rates: &'a [f32],
    pub decay: &'a [f32],
}

/// Offsets in floats from the start of a packed batch. Keys and queries
/// start at zero. Each field keeps token order independently.
pub struct Offsets {
    pub values: usize,
    pub rates: usize,
    pub decay: usize,
}

impl Shape {
    /// One key, value vector and rate per correction, then one query and
    /// decay per head. Size scratch before admitting the sequence.
    pub fn packed_words(&self, tokens: usize) -> Option<usize> {
        self.width
            .checked_add(self.rows)?
            .checked_add(1)?
            .checked_mul(self.rank)?
            .checked_add(self.width)?
            .checked_add(1)?
            .checked_mul(self.heads)?
            .checked_mul(tokens)
    }

    /// Validate the entire batch before changing scratch. Each token's
    /// final vector is its query, so the next vector starts the next token.
    /// The caller's limit also covers device buffers whose allocations can
    /// be smaller than the vector's actual capacity.
    pub fn pack(
        &self,
        steps: &[Step<'_>],
        capacity: usize,
        packed: &mut Vec<f32>,
    ) -> Result<Offsets> {
        if !crate::reuse::causal_batch(steps.len(), capacity)
            || self
                .packed_words(steps.len())
                .is_none_or(|n| n > packed.capacity())
        {
            return Err(Error::other("recurrent batch exceeds scratch space"));
        }
        for step in steps {
            self.validate(step)?;
        }
        packed.clear();
        for step in steps {
            packed.extend_from_slice(step.keys);
            packed.extend_from_slice(step.queries);
        }
        let values = packed.len();
        for step in steps {
            packed.extend_from_slice(step.values);
        }
        let rates = packed.len();
        for step in steps {
            packed.extend_from_slice(step.rates);
        }
        let decay = packed.len();
        for step in steps {
            packed.extend_from_slice(step.decay);
        }
        Ok(Offsets {
            values,
            rates,
            decay,
        })
    }

    pub fn validate(&self, step: &Step<'_>) -> Result<()> {
        let invalid = || Error::other("invalid recurrent update");
        let Shape {
            heads,
            rows,
            width,
            rank,
        } = *self;
        let writes = heads.checked_mul(rank).ok_or_else(invalid)?;
        if writes == 0
            || width == 0
            || rows == 0
            || heads.checked_mul(width) != Some(step.queries.len())
            || writes.checked_mul(width) != Some(step.keys.len())
            || writes.checked_mul(rows) != Some(step.values.len())
            || step.rates.len() != writes
            || step.decay.len() != heads
            || heads
                .checked_mul(rows)
                .and_then(|n| n.checked_mul(width))
                .is_none()
        {
            return Err(invalid());
        }
        Ok(())
    }

    /// Independent row-by-row oracle for backend checks. The production
    /// scalar decoder iterates through corrections before rows instead.
    pub fn reference(&self, memory: &mut [f32], step: Step<'_>) -> Result<Vec<f32>> {
        use crate::product::ordered_dot;
        self.validate(&step)?;
        let Shape {
            heads,
            rows,
            width,
            rank,
        } = *self;
        if memory.len() != heads * rows * width {
            return Err(Error::other("invalid recurrent memory size"));
        }
        let mut result = Vec::with_capacity(heads * rows);
        for (i, row) in memory.chunks_exact_mut(width).enumerate() {
            let head = i / rows;
            for cell in row.iter_mut() {
                *cell *= step.decay[head];
            }
            for correction in 0..rank {
                let index = correction * heads + head;
                let key = &step.keys[index * width..][..width];
                let value = step.values[index * rows + i % rows];
                let delta = step.rates[index] * (value - ordered_dot(row, key.iter().copied()));
                for (cell, k) in row.iter_mut().zip(key) {
                    *cell = k.mul_add(delta, *cell);
                }
            }
            let query = &step.queries[head * width..][..width];
            result.push(ordered_dot(row, query.iter().copied()));
        }
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fidelity_recurrence_packs_each_field_in_token_order() {
        let shape = Shape {
            heads: 1,
            rows: 1,
            width: 2,
            rank: 2,
        };
        let first = Step {
            keys: &[1., 2., 3., 4.],
            queries: &[5., 6.],
            values: &[13., 14.],
            rates: &[17., 18.],
            decay: &[21.],
        };
        let last = Step {
            keys: &[7., 8., 9., 10.],
            queries: &[11., 12.],
            values: &[15., 16.],
            rates: &[19., 20.],
            decay: &[22.],
        };
        let mut packed = Vec::with_capacity(shape.packed_words(2).unwrap());
        let offsets = shape.pack(&[first, last], 2, &mut packed).unwrap();
        assert_eq!((offsets.values, offsets.rates, offsets.decay), (12, 16, 20));
        let expected: Vec<_> = (1..=22).map(|v| v as f32).collect();
        assert_eq!(packed, expected);
        let invalid = Step { keys: &[], ..last };
        assert!(shape.pack(&[first, invalid], 2, &mut packed).is_err());
        assert!(shape.pack(&[first, last], 1, &mut packed).is_err());
        assert!(shape.pack(&[], 2, &mut packed).is_err());
        assert!(shape.pack(&[first], 1, &mut Vec::new()).is_err());
        assert!(shape.packed_words(usize::MAX).is_none());
        assert_eq!(packed, expected);
    }

    #[test]
    fn fidelity_recurrence_reads_after_the_last_correction() {
        let mut shape = Shape {
            heads: 2,
            rows: 1,
            width: 1,
            rank: 3,
        };
        let mut step = Step {
            queries: &[2., -1.],
            keys: &[1.; 6],
            values: &[3., 2., 7., 8., 5., 6.],
            rates: &[0.5; 6],
            decay: &[0.5, 0.25],
        };
        let mut memory = [2., 8.];
        assert_eq!(shape.reference(&mut memory, step).unwrap(), [9.5, -5.5]);
        assert_eq!(memory, [4.75, 5.5]);
        step.values = &[1.; 5];
        assert!(shape.reference(&mut memory, step).is_err());
        assert_eq!(memory, [4.75, 5.5]);
        shape.rank = usize::MAX;
        assert!(shape.validate(&step).is_err());
    }
}
