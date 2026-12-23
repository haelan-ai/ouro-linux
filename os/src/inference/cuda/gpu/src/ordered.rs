// SPDX-License-Identifier: MPL-2.0

//! Format-based dispatch for decoders using the ordered CPU product.
//! All kernels use the same row-major scratch and write original slots.

use crate::model::{Kernels, ROWS};
use cuda::{Arg, Buffer, Context, Function};
use gguf::Type;
use std::{collections::BTreeMap, io};
use transformer::{Matrix, reuse, routing::WIDTHS};

// matmul_mxfp4_groups maps four warps to 32 rows in each block.
const _: () = assert!(ROWS == 128);

/// Only the device copy can have a different layout. Bind its directory
/// to the allocation so another file with the same offsets stays plain.
pub struct Weights {
    pub data: Buffer,
    tiles: BTreeMap<usize, Matrix>,
}

impl Weights {
    pub fn plain(data: Buffer) -> Self {
        Self {
            data,
            tiles: BTreeMap::new(),
        }
    }

    pub fn tile_count(&self, kind: Type) -> usize {
        self.tiles.values().filter(|m| m.r#type == kind).count()
    }

    /// Compare the actual device layout with an independent host packing
    /// of the fixtures. This includes untouched spans and the leading pad.
    pub fn check_layout(&self, original: &[u8]) -> io::Result<()> {
        let mut expected = original.to_vec();
        for m in self.tiles.values() {
            let size = if m.r#type == Type::Q8_0 { 34 } else { 17 };
            let stride = m.columns / 32 * size;
            let src = &original[m.bytes.clone()];
            let dst = &mut expected[m.bytes.clone()];
            for (stripe, out) in src
                .chunks_exact(8 * stride)
                .zip(dst.chunks_exact_mut(8 * stride))
            {
                for (row, weights) in stripe.chunks_exact(stride).enumerate() {
                    for (k, block) in weights.chunks_exact(size).enumerate() {
                        if m.r#type == Type::Q8_0 {
                            for (byte, &value) in block.iter().enumerate() {
                                let paired = if byte < 2 {
                                    byte
                                } else {
                                    2 + reuse::q8_payload(byte - 2)
                                };
                                out[k * 272 + reuse::q8_byte(row, paired)] = value;
                            }
                            continue;
                        }
                        let tile = k / 4 * 544;
                        out[tile + k % 4 * 8 + row] = block[0];
                        let base = tile + 32 + k % 4 * 128 + row * 16;
                        for i in 0..16 {
                            let byte = base + i / 4 * 4 + i % 4 / 2;
                            let shift = i % 2 * 4;
                            for half in 0..2 {
                                let code = (block[i + 1] >> (4 * half)) & 15;
                                let target = &mut out[byte + half * 2];
                                *target = (*target & !(15 << shift)) | (code << shift);
                            }
                        }
                    }
                }
            }
        }
        let mut actual = vec![0; expected.len()];
        self.data.read(0, &mut actual).map_err(io::Error::other)?;
        if actual != expected {
            return Err(io::Error::other("device weight layout differs from CPU"));
        }
        Ok(())
    }

    /// A scalar product may request a slice of an expert table. Never
    /// interpret such a slice (or a vector that overlaps it) as GGUF.
    pub fn tiled(&self, m: &Matrix) -> io::Result<bool> {
        let Some((_, t)) = self.tiles.range(..m.bytes.end).next_back() else {
            return Ok(false);
        };
        if m.bytes.start >= t.bytes.end {
            return Ok(false);
        }
        if t.bytes != m.bytes || t.rows != m.rows || t.columns != m.columns || t.r#type != m.r#type
        {
            return Err(io::Error::other("invalid view of tiled weights"));
        }
        Ok(true)
    }
}

#[derive(Clone, Copy)]
pub struct Routing {
    pub count: usize,
    pub per: usize,
    pub groups: [usize; 4],
}

pub struct Ordered {
    single: Function,
    tile: Function,
    pair: Function,
    pack: Function,
    packed: Function,
    pack_q8: Function,
    q8_rows: Function,
    q8_batch: Function,
}

pub struct Buffers<'a> {
    pub weights: &'a Weights,
    pub inputs: &'a Buffer,
    pub scales: &'a Buffer,
    pub outputs: &'a Buffer,
    /// First output element in the caller's checked f32 range.
    pub start: usize,
    pub routes: &'a Buffer,
}

impl Ordered {
    pub fn new(kernels: &Kernels) -> cuda::Result<Self> {
        Ok(Self {
            single: kernels.function("matmul_ordered")?,
            tile: kernels.function("matmul_q8_tile")?,
            pair: kernels.function("matmul_mxfp4_pair")?,
            pack: kernels.function("pack_mxfp4_rows")?,
            packed: kernels.function("matmul_mxfp4_groups")?,
            pack_q8: kernels.function("pack_q8_rows")?,
            q8_rows: kernels.function("matmul_q8_rows")?,
            q8_batch: kernels.function("matmul_q8_batch")?,
        })
    }

    /// Only disjoint matrices consumed as whole products may be packed.
    /// Each CUDA block owns eight complete rows. Stay within ordinary
    /// shared memory and grid limits even for unusually wide matrices.
    pub fn prepare<'a>(
        &self,
        context: &Context,
        data: Buffer,
        count: usize,
        matrices: impl Iterator<Item = &'a Matrix>,
    ) -> io::Result<Weights> {
        let mut file = Weights::plain(data);
        for m in matrices {
            let (pack, copies, tile) = match m.r#type {
                Type::MXFP4 if reuse::tiled(m.rows, m.columns, m.bytes.start) => {
                    (self.pack, count, 136)
                }
                Type::Q8_0 if reuse::q8_tiled(m.rows, m.columns, m.bytes.start) => {
                    (self.pack_q8, 1, 272)
                }
                _ => continue,
            };
            let Some(stripe) = (m.columns / 32)
                .checked_mul(tile)
                .filter(|&n| n <= 48 * 1024)
            else {
                continue;
            };
            let Some(stripes) = (m.rows / 8)
                .checked_mul(copies)
                .filter(|&n| n <= i32::MAX as usize)
            else {
                continue;
            };
            if stripes == 0
                || m.bytes.end > file.data.len()
                || stripes.checked_mul(stripe) != Some(m.bytes.len())
                || file.tiled(m)?
            {
                return Err(io::Error::other("invalid matrix tile range"));
            }
            let address = file.data.at(m.bytes.start);
            if !address.is_multiple_of(16) {
                continue;
            }
            cuda::launch_grid(
                pack,
                (stripes as u32, 1),
                ROWS,
                stripe as u32,
                &[Arg::Pointer(address), Arg::U32(stripe as u32)],
            )
            .map_err(io::Error::other)?;
            file.tiles.insert(m.bytes.start, m.clone());
        }
        context.synchronize().map_err(io::Error::other)?;
        Ok(file)
    }

    /// The caller checks dimensions, table indices and buffer bounds.
    pub fn run(
        &self,
        m: &Matrix,
        jobs: usize,
        routed: Option<Routing>,
        buffers: Buffers<'_>,
    ) -> io::Result<()> {
        let rows = m.rows as u32;
        let columns = m.columns as u32;
        let out = Arg::Pointer(buffers.outputs.at(buffers.start * 4));
        let w = Arg::Pointer(buffers.weights.data.at(m.bytes.start));
        let x = Arg::Pointer(buffers.inputs.at(0));
        let s = Arg::Pointer(buffers.scales.at(0));
        let height = Arg::U32(rows);
        let width = Arg::U32(columns);
        let blocks = rows.div_ceil(ROWS / 32);

        if buffers.weights.tiled(m)? {
            if m.r#type == Type::Q8_0 {
                if routed.is_some() {
                    return Err(io::Error::other("routed product of a plain Q8 matrix"));
                }
                // The short path takes four rows per warp. A batch
                // shares its sixteen inputs across one eight-row stripe.
                let (kernel, stripes, batches) = if jobs < 8 {
                    (self.q8_rows, rows.div_ceil(ROWS / 8), jobs)
                } else {
                    (
                        self.q8_batch,
                        reuse::q8_stripes(m.rows) as u32,
                        reuse::tiles(jobs),
                    )
                };
                return cuda::launch_grid(
                    kernel,
                    (stripes, batches as u32),
                    ROWS,
                    0,
                    &[out, w, x, s, height, width, Arg::U32(jobs as u32)],
                )
                .map_err(io::Error::other);
            }
            let route =
                routed.ok_or_else(|| io::Error::other("tiled weights require a route table"))?;
            let mut start = 0;
            for (width, groups) in WIDTHS.into_iter().zip(route.groups) {
                if groups == 0 {
                    continue;
                }
                let table = Arg::Pointer(buffers.routes.at(start * 8));
                cuda::launch_grid(
                    self.packed,
                    (rows.div_ceil(ROWS / 4), groups as u32),
                    ROWS,
                    0,
                    &[
                        out,
                        w,
                        x,
                        s,
                        height,
                        Arg::U32(columns),
                        table,
                        Arg::U32(route.per as u32),
                        Arg::U32(width as u32),
                    ],
                )
                .map_err(io::Error::other)?;
                start += width * groups;
            }
            return Ok(());
        }

        if routed.is_none() && m.r#type == Type::Q8_0 && jobs >= 8 && columns.is_multiple_of(64) {
            return cuda::launch_grid(
                self.tile,
                (blocks, transformer::reuse::tiles(jobs) as u32),
                ROWS,
                0,
                &[out, w, x, s, height, width, Arg::U32(jobs as u32)],
            )
            .map_err(io::Error::other);
        }

        let mut remaining = jobs;
        let mut table = 0;
        let mut per = Arg::U32(1);
        if let Some(route) = routed {
            per = Arg::U32(route.per as u32);
            // Every wider group is also a sequence of valid pairs, even
            // when only one of the two matrices was eligible for tiling.
            let npairs = (jobs - route.groups[3]) / 2;
            if npairs != 0 && m.r#type == Type::MXFP4 && rows.is_multiple_of(2) {
                let pairs = Arg::Pointer(buffers.routes.at(0));
                cuda::launch_grid(
                    self.pair,
                    (rows.div_ceil(ROWS / 16), npairs as u32),
                    ROWS,
                    0,
                    &[out, w, x, s, height, width, pairs, per],
                )
                .map_err(io::Error::other)?;
                remaining -= 2 * npairs;
                if remaining == 0 {
                    return Ok(());
                }
            }
            table = buffers.routes.at((jobs - remaining) * 8);
        }
        let size = Arg::U32(m.r#type.size(32).expect("supported matrix type") as u32);
        cuda::launch_grid(
            self.single,
            (blocks, remaining as u32),
            ROWS,
            0,
            &[out, w, x, s, height, width, size, Arg::Pointer(table), per],
        )
        .map_err(io::Error::other)
    }
}
