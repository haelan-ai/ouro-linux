// SPDX-License-Identifier: MPL-2.0

//! Ordered multi-query attention. Only one batch of projected rows enters
//! the device. The index scores, selected positions and attention weights
//! are scratch. The three append-only histories belong to the sequence.

use crate::model::{BATCH, Kernels};
use cuda::{
    Arg::{F32, Pointer, U32},
    Buffer, Context, Function, launch, launch_grid,
};
use std::io::{Error, Result};
use transformer::attention::{self, Batch, History, Rows, Shape};

pub struct Cache {
    key: Buffer,
    value: Buffer,
    index: Buffer,
    capacity: usize,
}

impl Cache {
    fn allocate(owner: &Buffer, shape: Shape, capacity: usize) -> Result<Self> {
        let rows = |width: usize| {
            let n = checked(&[capacity, width])?;
            owner.sibling(n * 4).map_err(Error::other)
        };
        Ok(Self {
            key: rows(shape.width)?,
            value: rows(shape.width)?,
            index: rows(shape.index_width)?,
            capacity,
        })
    }
}

impl History for Cache {
    fn snapshot(&self, len: usize) -> Result<Self> {
        if len == 0 || len > self.capacity {
            return Err(Error::other("invalid attention snapshot"));
        }
        let copy = |from: &Buffer| -> Result<Buffer> {
            let bytes = from.len() / self.capacity * len;
            let mut snapshot = from.sibling(bytes).map_err(Error::other)?;
            snapshot.copy_prefix(from, bytes).map_err(Error::other)?;
            Ok(snapshot)
        };
        Ok(Self {
            key: copy(&self.key)?,
            value: copy(&self.value)?,
            index: copy(&self.index)?,
            capacity: len,
        })
    }

    fn restore(&mut self, src: &Self) -> Result<()> {
        if src.capacity > self.capacity {
            return Err(Error::other("attention prefix exceeds context"));
        }
        for (dst, from) in [
            (&mut self.key, &src.key),
            (&mut self.value, &src.value),
            (&mut self.index, &src.index),
        ] {
            if dst.len() / self.capacity != from.len() / src.capacity {
                return Err(Error::other("attention prefix shape changed"));
            }
            dst.copy_prefix(from, from.len()).map_err(Error::other)?;
        }
        Ok(())
    }
}

/// PTX multiplies element indices in u32, then scales to byte offsets in u64.
fn checked(factors: &[usize]) -> Result<usize> {
    factors
        .iter()
        .try_fold(1usize, |n, &k| n.checked_mul(k))
        .filter(|&n| n > 0 && n <= u32::MAX as usize && n <= usize::MAX / 4)
        .ok_or_else(|| Error::other("attention workspace exceeds the kernel address range"))
}

pub struct Attention {
    shape: Shape,
    capacity: usize,
    score: Function,
    select: Function,
    softmax: Function,
    reduce: Function,
    query: Buffer,
    weights: Buffer,
    rank: Buffer,
    ids: Buffer,
    logits: Buffer,
    probs: Buffer,
    flags: Buffer,
    output: Buffer,
}

impl Attention {
    pub fn new(
        context: &Context,
        kernels: &Kernels,
        shape: Shape,
        capacity: usize,
    ) -> Result<Self> {
        let Shape {
            heads,
            width,
            index_heads,
            index_width,
            top,
        } = shape;
        if checked(&[BATCH, heads])? > u16::MAX as usize
            || !width.is_multiple_of(16)
            || !index_width.is_multiple_of(16)
        {
            return Err(Error::other("unsupported ordered attention shape"));
        }
        checked(&[capacity, width])?;
        checked(&[capacity, index_width])?;
        let alloc = |n| Buffer::new(context, 4 * n).map_err(Error::other);
        let queries = checked(&[BATCH, heads, width])?;
        let scores = checked(&[BATCH, heads, top])?;
        let function = |name| kernels.function(name).map_err(Error::other);
        Ok(Self {
            shape,
            capacity,
            score: function("ordered_scores")?,
            select: function("ordered_positions")?,
            softmax: function("ordered_softmax")?,
            reduce: function("ordered_values")?,
            query: alloc(queries.max(checked(&[BATCH, index_heads, index_width])?))?,
            weights: alloc(checked(&[BATCH, index_heads])?)?,
            rank: alloc(checked(&[BATCH, capacity])?)?,
            ids: alloc(checked(&[BATCH, top])?)?,
            logits: alloc(scores)?,
            probs: alloc(scores)?,
            flags: Buffer::new(context, BATCH * heads).map_err(Error::other)?,
            output: alloc(queries)?,
        })
    }

    pub fn history(&self, capacity: usize) -> Result<Cache> {
        if capacity > self.capacity {
            return Err(Error::other("context exceeds attention workspace"));
        }
        Cache::allocate(&self.query, self.shape, capacity)
    }

    pub fn run(&self, cache: &mut Cache, b: Batch<'_>) -> Result<Rows> {
        let Shape {
            heads,
            width,
            index_heads,
            index_width,
            top,
        } = self.shape;
        let dense = self.shape.validate(&b, cache.capacity)?;
        let n = b.queries.len();
        let end = attention::visible(b.start, n - 1);
        let jobs = n * heads;
        let put = |buffer: &Buffer, offset, rows: &[Vec<f32>]| {
            buffer
                .write_floats(offset, &rows.concat())
                .map_err(Error::other)
        };
        put(&cache.key, b.start * width * 4, b.keys)?;
        put(&cache.value, b.start * width * 4, b.values)?;
        put(&cache.index, b.start * index_width * 4, b.index)?;

        // All rows may be in memory already. Each job computes an exclusive
        // causal bound from its own row before consulting that memory.
        if !b.sparse.is_empty() {
            let sparse = b.sparse.len();
            let queries: Vec<_> = b
                .sparse
                .iter()
                .flat_map(|(q, _)| q.iter().copied())
                .collect();
            let weights: Vec<_> = b
                .sparse
                .iter()
                .flat_map(|(_, w)| w.iter().copied())
                .collect();
            self.query.write_floats(0, &queries).map_err(Error::other)?;
            self.weights
                .write_floats(0, &weights)
                .map_err(Error::other)?;
            launch_grid(
                self.score,
                ((end as u32).div_ceil(8), sparse as u32),
                128,
                0,
                &[
                    Pointer(self.rank.at(0)),
                    Pointer(self.query.at(0)),
                    Pointer(cache.index.at(0)),
                    Pointer(self.weights.at(0)),
                    Pointer(0),
                    U32((b.start + dense) as u32),
                    U32(index_heads as u32),
                    U32(index_width as u32),
                    U32(end as u32),
                    F32(1.),
                ],
            )
            .map_err(Error::other)?;
            launch(
                self.select,
                sparse as u32,
                256,
                0,
                &[
                    Pointer(self.ids.at(0)),
                    Pointer(self.rank.at(0)),
                    U32((b.start + dense) as u32),
                    U32(end as u32),
                    U32(top as u32),
                ],
            )
            .map_err(Error::other)?;
        }
        put(&self.query, 0, b.queries)?;
        launch_grid(
            self.score,
            ((top.min(end) as u32).div_ceil(8), jobs as u32),
            128,
            0,
            &[
                Pointer(self.logits.at(0)),
                Pointer(self.query.at(0)),
                Pointer(cache.key.at(0)),
                Pointer(0),
                Pointer(self.ids.at(0)),
                U32(b.start as u32),
                U32(heads as u32),
                U32(width as u32),
                U32(top as u32),
                F32((width as f32).sqrt()),
            ],
        )
        .map_err(Error::other)?;
        launch(
            self.softmax,
            jobs as u32,
            256,
            0,
            &[
                Pointer(self.probs.at(0)),
                Pointer(self.logits.at(0)),
                Pointer(self.flags.at(0)),
                U32(b.start as u32),
                U32(heads as u32),
                U32(top as u32),
            ],
        )
        .map_err(Error::other)?;
        // The reference uses the platform exponential outside [-87, 87].
        // Only exceptional rows leave the device. No approximate exponent.
        let mut flags = vec![0u8; jobs];
        self.flags.read(0, &mut flags).map_err(Error::other)?;
        for (job, flag) in flags.into_iter().enumerate() {
            if flag == 0 {
                continue;
            }
            let mut row = vec![0.; attention::visible(b.start, job / heads).min(top)];
            let offset = job * top * 4;
            self.logits
                .read_floats(offset, &mut row)
                .map_err(Error::other)?;
            attention::normalize(&mut row);
            self.probs
                .write_floats(offset, &row)
                .map_err(Error::other)?;
        }
        launch_grid(
            self.reduce,
            ((width / 16) as u32, jobs as u32),
            256,
            0,
            &[
                Pointer(self.output.at(0)),
                Pointer(self.probs.at(0)),
                Pointer(cache.value.at(0)),
                Pointer(self.ids.at(0)),
                U32(b.start as u32),
                U32(heads as u32),
                U32(width as u32),
                U32(top as u32),
            ],
        )
        .map_err(Error::other)?;
        let mut out = vec![0.; jobs * width];
        self.output.read_floats(0, &mut out).map_err(Error::other)?;
        Ok(out
            .chunks_exact(heads * width)
            .map(<[f32]>::to_vec)
            .collect())
    }
}

/// Qualify both grids against the scalar order before serving. Crossing
/// the sparse boundary mid-batch and starting beyond it exercise different
/// offsets into the compact position table.
pub fn check(context: &Context, kernels: &Kernels) -> Result<()> {
    let shape = Shape {
        heads: 3,
        width: 256,
        index_heads: 4,
        index_width: 128,
        top: 19,
    };
    let op = Attention::new(context, kernels, shape, BATCH)?;
    let mut cache = op.history(BATCH)?;
    let rows = |width, seed| -> Rows {
        (0..BATCH)
            .map(|row| {
                (0..width)
                    .map(|i| {
                        let v = ((row + seed) * (i + 13) + 17 * i) % 101;
                        (v as f32 - 50.) / 37.
                    })
                    .collect()
            })
            .collect()
    };
    let mut queries = rows(shape.heads * shape.width, 4);
    let mut keys = rows(shape.width, 13);
    let values = rows(shape.width, 9);
    let index = rows(shape.index_width, 7);
    // Force one row through scalar softmax for an out-of-domain argument.
    queries[1][0] = 512.;
    keys[0][0] = -8.;
    let sparse = rows(shape.index_heads * shape.index_width, 3)
        .into_iter()
        .skip(shape.top)
        .enumerate()
        .map(|(i, q)| {
            (
                q,
                if i % 3 == 0 {
                    vec![0.; 4]
                } else {
                    vec![0.25, -0.125, 0.5, -1.]
                },
            )
        })
        .collect::<Vec<_>>();
    let batch = |start: usize, end: usize| Batch {
        start,
        queries: &queries[start..end],
        keys: &keys[start..end],
        values: &values[start..end],
        index: &index[start..end],
        sparse: &sparse[start.saturating_sub(shape.top)..end.saturating_sub(shape.top)],
    };
    let reference = shape.reference(&batch(0, BATCH))?;
    let compare = |cache: &mut Cache, start, end| -> Result<()> {
        let got = op.run(cache, batch(start, end))?;
        for (i, (x, y)) in got
            .iter()
            .flatten()
            .zip(reference[start..end].iter().flatten())
            .enumerate()
        {
            if x.to_bits() != y.to_bits() {
                return Err(Error::other(format!(
                    "ordered attention {start}..{end} output {i}: {x} differs from {y}"
                )));
            }
        }
        Ok(())
    };
    compare(&mut cache, 0, BATCH)?;
    let saved = cache.snapshot(BATCH - 4)?;
    compare(&mut cache, 0, shape.top - 1)?;
    compare(&mut cache, shape.top - 1, shape.top + 2)?;
    let mut restored = op.history(BATCH)?;
    restored.restore(&saved)?;
    compare(&mut restored, BATCH - 4, BATCH - 3)?;
    compare(&mut restored, BATCH - 3, BATCH)?;
    check_long(context, kernels)
}

/// A tie across several histogram tiles must retain the earliest keys.
/// Compare a nonuniform value reduction over two softmax tiles as well.
fn check_long(context: &Context, kernels: &Kernels) -> Result<()> {
    const TOP: usize = 1031;
    const START: usize = 1098;
    const WIDTH: usize = 32;
    let shape = Shape {
        heads: 1,
        width: WIDTH,
        index_heads: 1,
        index_width: WIDTH,
        top: TOP,
    };
    let op = Attention::new(context, kernels, shape, START + 1)?;
    let mut cache = op.history(START + 1)?;
    let zero = vec![0.; START * WIDTH];
    cache.key.write_floats(0, &zero).map_err(Error::other)?;
    cache.index.write_floats(0, &zero).map_err(Error::other)?;
    let filled = (0..START)
        .flat_map(|i| [if i < TOP { 1. } else { 32. }; WIDTH])
        .collect::<Vec<_>>();
    cache.value.write_floats(0, &filled).map_err(Error::other)?;
    let one = [vec![0.; WIDTH]];
    let got = op.run(
        &mut cache,
        Batch {
            start: START,
            queries: &one,
            keys: &one,
            values: &one,
            index: &one,
            sparse: &[(vec![0.; WIDTH], vec![1.])],
        },
    )?;
    let mut ids = vec![0; TOP * 4];
    op.ids.read(0, &mut ids).map_err(Error::other)?;
    if ids
        .chunks_exact(4)
        .enumerate()
        .any(|(i, id)| id != (i as u32).to_le_bytes())
    {
        return Err(Error::other("ordered attention lost chronological ties"));
    }
    let mut lanes = [0f32; 16];
    for i in 0..TOP {
        lanes[i % 16] += 1. / TOP as f32;
    }
    for offset in [8, 4] {
        for i in 0..offset {
            lanes[i] += lanes[i + offset];
        }
    }
    let expected = (lanes[0] + lanes[1]) + (lanes[2] + lanes[3]);
    if got[0] != [expected; WIDTH] {
        return Err(Error::other("long ordered attention reduction differs"));
    }
    Ok(())
}
