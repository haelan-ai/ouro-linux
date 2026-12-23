// SPDX-License-Identifier: MPL-2.0

//! Matrix-vector products over weights as a GGUF file holds them, split
//! across a pool of threads that live as long as the model, so a product
//! costs a message to each, not a thread.
//!
//! For Q8_0 and MXFP4 weights, the input is quantized to 32 signed
//! bytes per scale. Each block takes one integer dot product and the
//! two scales. MXFP4's unpacked integers count half units.

use std::{
    ops::Range,
    sync::{Arc, mpsc},
    thread,
};

use gguf::Type;

pub(crate) mod lanes;

/// A matrix as its file holds it: `rows` rows of `columns` weights each,
/// stored in `type`, at `bytes` in the file.
#[derive(Clone, Debug)]
pub struct Matrix {
    pub r#type: Type,
    pub rows: usize,
    pub columns: usize,
    pub bytes: Range<usize>,
}

impl Matrix {
    pub fn row_bytes(&self) -> usize {
        self.bytes.len() / self.rows
    }
}

/// The vector a product multiplies by, in the form its matrix's type
/// wants.
enum Input {
    Floats(Vec<f32>),
    OrderedFloats(Vec<f32>),
    OrderedBlocks(Vec<f32>, Vec<i8>),
    /// Q8_0's blocks: a scale each, 32 bytes each, and the sum of each
    /// block's bytes, which Q4_K's minimums take.
    Blocks(Vec<f32>, Vec<i8>, Vec<i32>),
}

impl Input {
    fn new(r#type: Type, x: &[f32]) -> Input {
        if !matches!(r#type, Type::Q8_0 | Type::Q4_K | Type::Q6_K | Type::MXFP4) {
            return Input::Floats(x.to_vec());
        }
        let mut scales = Vec::with_capacity(x.len() / 32);
        let mut bytes = Vec::with_capacity(x.len());
        for block in x.chunks_exact(32) {
            let largest = block.iter().fold(0f32, |m, v| m.max(v.abs()));
            let scale = largest / 127.0;
            let inverse = if scale == 0.0 { 0.0 } else { 1.0 / scale };
            scales.push(scale);
            bytes.extend(block.iter().map(|v| (v * inverse).round() as i8));
        }
        let sums = bytes
            .chunks_exact(32)
            .map(|b| b.iter().map(|&x| i32::from(x)).sum())
            .collect();
        Input::Blocks(scales, bytes, sums)
    }
}

/// Q8_0 operands for the ARM64 reference. Use the unrounded scale for
/// encoding, then round the stored scale to binary16. Both CPU and GPU
/// use these exact bytes for the routed decoder.
pub fn q8_0(x: &[f32]) -> (Vec<f32>, Vec<i8>) {
    assert!(x.len().is_multiple_of(32));
    let mut scales = Vec::with_capacity(x.len() / 32);
    let mut bytes = Vec::with_capacity(x.len());
    for block in x.chunks_exact(32) {
        let largest = block.iter().fold(0f32, |m, v| m.max(v.abs()));
        let scale = largest / 127.0;
        let inverse = if scale == 0.0 { 0.0 } else { 1.0 / scale };
        scales.push(gguf::half(gguf::to_half(scale)));
        bytes.extend(block.iter().map(|v| (v * inverse).round_ties_even() as i8));
    }
    (scales, bytes)
}

/// One part of a product: these rows of this matrix, by these inputs.
struct Job {
    file: Arc<Vec<u8>>,
    matrix: Matrix,
    inputs: Arc<Vec<Input>>,
    rows: Range<usize>,
    part: usize,
}

/// Threads that each work out a part of a product.
pub struct Pool {
    workers: Vec<mpsc::Sender<Job>>,
    done: mpsc::Receiver<(usize, Vec<f32>)>,
}

/// Fewest multiply-adds worth splitting across threads.
const SPLIT: usize = 1 << 16;

impl Pool {
    /// A pool for `threads` threads in all, this one counted.
    pub fn new(threads: usize) -> Pool {
        let (finished, done) = mpsc::channel();
        let workers = (1..threads.max(1))
            .map(|_| {
                let (send, jobs) = mpsc::channel::<Job>();
                let finished = finished.clone();
                thread::spawn(move || {
                    for job in jobs {
                        let mut out = vec![0.0; job.rows.len() * job.inputs.len()];
                        rows(
                            &mut out,
                            &job.file,
                            &job.matrix,
                            &job.inputs,
                            job.rows.clone(),
                        );
                        if finished.send((job.part, out)).is_err() {
                            return;
                        }
                    }
                });
                send
            })
            .collect();
        Pool { workers, done }
    }

    /// `out = m · x` for each vector of a batch: `x` holds the vectors
    /// one after another, `m.columns` each, and `out` takes their products
    /// the same way, `m.rows` each. Each row of `m`, in `file`, is read once
    /// for the whole batch.
    pub fn multiply(&self, out: &mut [f32], file: &Arc<Vec<u8>>, m: &Matrix, x: &[f32]) {
        let inputs: Vec<Input> = x
            .chunks_exact(m.columns)
            .map(|x| Input::new(m.r#type, x))
            .collect();
        self.products(out, file, m, inputs);
    }

    /// One prediction in the reduction order of the pinned ARM64 reference
    /// and the corresponding GPU kernel. Order affects expert selection.
    pub fn multiply_ordered(&self, out: &mut [f32], file: &Arc<Vec<u8>>, m: &Matrix, x: &[f32]) {
        assert_eq!(x.len(), m.columns);
        let input = match m.r#type {
            Type::Q8_0 | Type::MXFP4 => {
                let (scales, bytes) = q8_0(x);
                Input::OrderedBlocks(scales, bytes)
            }
            Type::F32 => Input::OrderedFloats(x.to_vec()),
            _ => Input::new(m.r#type, x),
        };
        self.products(out, file, m, vec![input]);
    }

    fn products(&self, out: &mut [f32], file: &Arc<Vec<u8>>, m: &Matrix, inputs: Vec<Input>) {
        let batch = inputs.len();
        assert_eq!(out.len(), batch * m.rows, "an output for each input");
        let inputs = Arc::new(inputs);
        let parts = if m.rows * m.columns * batch < SPLIT {
            1
        } else {
            self.workers.len() + 1
        };
        let per = m.rows.div_ceil(parts);
        let mut sent = 0;
        for (n, worker) in self.workers.iter().take(parts - 1).enumerate() {
            let start = (n + 1) * per;
            if start >= m.rows {
                break;
            }
            let job = Job {
                file: Arc::clone(file),
                matrix: m.clone(),
                inputs: Arc::clone(&inputs),
                rows: start..(start + per).min(m.rows),
                part: n + 1,
            };
            if worker.send(job).is_ok() {
                sent += 1;
            }
        }
        let mut mine = vec![0.0; per.min(m.rows) * batch];
        rows(&mut mine, file, m, &inputs, 0..per.min(m.rows));
        let mut place = |first: usize, values: &[f32]| {
            // A part's values go row by row, each row's inputs together.
            for (i, row) in values.chunks_exact(batch).enumerate() {
                for (b, &v) in row.iter().enumerate() {
                    out[b * m.rows + first + i] = v;
                }
            }
        };
        place(0, &mine);
        for _ in 0..sent {
            let (part, values) = self.done.recv().expect("a worker never gives up");
            place(part * per, &values);
        }
    }
}

/// Rows `rows` of `m` times each of `inputs`: `out` holds them row by row,
/// each row's products by the inputs together.
fn rows(out: &mut [f32], file: &[u8], m: &Matrix, inputs: &[Input], rows: Range<usize>) {
    let size = m.row_bytes();
    let bytes = &file[m.bytes.clone()];
    for (o, r) in out.chunks_exact_mut(inputs.len()).zip(rows) {
        let row = &bytes[r * size..][..size];
        match (inputs, o) {
            // A token at a time, as while generating: the fused products,
            // which unpack nothing first.
            ([input], [o]) => *o = row_dot(m.r#type, row, input),
            (inputs, o) => row_dots(m.r#type, row, inputs, o),
        }
    }
}

/// One row, stored in `type`, times the input.
fn row_dot(r#type: Type, row: &[u8], input: &Input) -> f32 {
    match (r#type, input) {
        (Type::F32, Input::OrderedFloats(x)) => ordered_dot(
            x,
            row.as_chunks::<4>()
                .0
                .iter()
                .map(|w| f32::from_le_bytes(*w)),
        ),
        (Type::Q8_0, Input::OrderedBlocks(scales, bytes)) => ordered_q8(row, scales, bytes),
        (Type::MXFP4, Input::OrderedBlocks(scales, bytes)) => {
            let mut terms = row
                .as_chunks::<17>()
                .0
                .iter()
                .zip(scales.iter().zip(bytes.as_chunks::<32>().0))
                .map(|(block, (scale, x))| {
                    let (weight, q) = gguf::mxfp4(block);
                    weight * scale * dot(&q, x) as f32
                });
            let mut total = 0.;
            while let Some(first) = terms.next() {
                total += first + terms.next().unwrap_or(0.);
            }
            total
        }
        (Type::Q8_0, Input::Blocks(scales, bytes, _)) => row
            .chunks_exact(34)
            .zip(scales.iter().zip(bytes.chunks_exact(32)))
            .map(|(block, (scale, x))| {
                let weight = gguf::half(u16::from_le_bytes([block[0], block[1]]));
                let sum: i32 = block[2..]
                    .iter()
                    .zip(x)
                    .map(|(&w, &x)| i32::from(w as i8) * i32::from(x))
                    .sum();
                weight * scale * sum as f32
            })
            .sum(),
        (Type::Q4_K, Input::Blocks(scales, bytes, sums)) => row
            .chunks_exact(144)
            .zip(scales.chunks_exact(8).zip(bytes.chunks_exact(256)))
            .zip(sums.chunks_exact(8))
            .map(|((block, (scales, x)), sums)| q4_k_dot(block, scales, x, sums))
            .sum(),
        (Type::Q6_K, Input::Blocks(scales, bytes, _)) => row
            .chunks_exact(210)
            .zip(scales.chunks_exact(8).zip(bytes.chunks_exact(256)))
            .map(|(block, (scales, x))| q6_k_dot(block, scales, x))
            .sum(),
        _ => {
            let mut out = [0.0];
            row_dots(r#type, row, std::slice::from_ref(input), &mut out);
            out[0]
        }
    }
}

/// Sixteen independent accumulators, folded to four before summing
/// adjacent pairs. Short inputs leave the unused lanes at zero.
pub(crate) fn ordered_dot(x: &[f32], weights: impl Iterator<Item = f32>) -> f32 {
    let mut sums = [0.; 16];
    for (i, (&v, w)) in x.iter().zip(weights).enumerate() {
        sums[i % 16] = w.mul_add(v, sums[i % 16]);
    }
    for width in [8, 4] {
        for i in 0..width {
            sums[i] += sums[i + width];
        }
    }
    (sums[0] + sums[1]) + (sums[2] + sums[3])
}

/// Keep even and odd blocks independent. Each lane collects four byte
/// products in each half of a block. A final unpaired block is scalar.
fn ordered_q8(row: &[u8], scales: &[f32], bytes: &[i8]) -> f32 {
    let mut sums = [[0.; 4]; 2];
    let mut tail = 0.;
    let blocks = row
        .as_chunks::<34>()
        .0
        .iter()
        .zip(scales.iter().zip(bytes.as_chunks::<32>().0));
    for (i, (block, (scale, x))) in blocks.enumerate() {
        let d = gguf::half(u16::from_le_bytes([block[0], block[1]])) * scale;
        let mut groups = [0i32; 4];
        for (j, (&w, &v)) in block[2..].iter().zip(x).enumerate() {
            groups[lanes::group(j)] += i32::from(w as i8) * i32::from(v);
        }
        if i % 2 == 0 && i + 1 == scales.len() {
            tail = d * groups.iter().sum::<i32>() as f32;
        } else {
            for (sum, group) in sums[lanes::bank(i)].iter_mut().zip(groups) {
                // The scaled integer is rounded before addition. A fused
                // multiply-add here changes the next layer's quantized input.
                *sum += d * group as f32;
            }
        }
    }
    let [even, odd] = sums.map(|[a, b, c, d]| (a + b) + (c + d));
    (even + odd) + tail
}

/// A Q4_K super-block times 256 inputs in eight Q8 blocks of 32.
fn q4_k_dot(block: &[u8], scales: &[f32], x: &[i8], sums: &[i32]) -> f32 {
    let d = gguf::half(u16::from_le_bytes([block[0], block[1]]));
    let dmin = gguf::half(u16::from_le_bytes([block[2], block[3]]));
    let packed = &block[4..16];
    let quants = &block[16..144];
    let mut total = 0.0;
    for j in 0..8 {
        let (scale, min) = if j < 4 {
            (packed[j] & 63, packed[j + 4] & 63)
        } else {
            (
                (packed[j + 4] & 0xf) | ((packed[j - 4] >> 6) << 4),
                (packed[j + 4] >> 4) | ((packed[j] >> 6) << 4),
            )
        };
        let q = &quants[32 * (j / 2)..][..32];
        let x = &x[32 * j..][..32];
        let shift = 4 * (j % 2);
        let products: i32 = q
            .iter()
            .zip(x)
            .map(|(&q, &x)| i32::from((q >> shift) & 0xf) * i32::from(x))
            .sum();
        total += scales[j]
            * (d * f32::from(scale) * products as f32 - dmin * f32::from(min) * sums[j] as f32);
    }
    total
}

/// A Q6_K super-block times 256 inputs in eight Q8 blocks of 32.
fn q6_k_dot(block: &[u8], scales: &[f32], x: &[i8]) -> f32 {
    let d = gguf::half(u16::from_le_bytes([block[208], block[209]]));
    let mut total = 0.0;
    for t in 0..8 {
        let (half, group) = (t / 4, t % 4);
        let low = &block[64 * half + 32 * (group % 2)..][..32];
        let high = &block[128 + 32 * half..][..32];
        let shift = if group < 2 { 0 } else { 4 };
        let x = &x[32 * t..][..32];
        let mut block_total = 0.0;
        for sixteen in 0..2 {
            let scale = block[192 + 8 * half + 2 * group + sixteen] as i8;
            let mut products = 0i32;
            for l in 16 * sixteen..16 * sixteen + 16 {
                let q = ((low[l] >> shift) & 0xf) | (((high[l] >> (2 * group)) & 3) << 4);
                products += (i32::from(q) - 32) * i32::from(x[l]);
            }
            block_total += f32::from(scale) * products as f32;
        }
        total += scales[t] * d * block_total;
    }
    total
}

/// One row, stored in `type`, times each input. A quantized row is
/// unpacked a block at a time, once for all the inputs, and each block of
/// 32 is a sum of byte products, scaled once (less the block's minimum
/// times the inputs' sum, for Q4_K), as llama.cpp multiplies them.
fn row_dots(r#type: Type, row: &[u8], inputs: &[Input], out: &mut [f32]) {
    out.fill(0.0);
    match r#type {
        Type::F32 | Type::F16 | Type::BF16 => {
            for (o, input) in out.iter_mut().zip(inputs) {
                let Input::Floats(x) = input else {
                    unreachable!("an input is made for its matrix's type")
                };
                *o = match r#type {
                    Type::F32 => row
                        .chunks_exact(4)
                        .zip(x)
                        .map(|(w, x)| f32::from_le_bytes([w[0], w[1], w[2], w[3]]) * x)
                        .sum(),
                    Type::BF16 => row
                        .chunks_exact(2)
                        .zip(x)
                        .map(|(w, x)| {
                            f32::from_bits(u32::from(u16::from_le_bytes([w[0], w[1]])) << 16) * x
                        })
                        .sum(),
                    _ => row
                        .chunks_exact(2)
                        .zip(x)
                        .map(|(w, x)| gguf::half(u16::from_le_bytes([w[0], w[1]])) * x)
                        .sum(),
                };
            }
        }
        Type::Q8_0 | Type::MXFP4 => {
            let size = r#type.size(32).expect("one block") as usize;
            for (n, block) in row.chunks_exact(size).enumerate() {
                let (weight, q) = if r#type == Type::MXFP4 {
                    gguf::mxfp4(block.try_into().expect("one MXFP4 block"))
                } else {
                    let scale = gguf::half(u16::from_le_bytes([block[0], block[1]]));
                    (scale, std::array::from_fn(|i| block[i + 2] as i8))
                };
                for (o, input) in out.iter_mut().zip(inputs) {
                    let (scales, bytes, _) = blocks(input);
                    let x = bytes[32 * n..][..32].try_into().expect("32");
                    *o += weight * scales[n] * dot(&q, x) as f32;
                }
            }
        }
        Type::Q4_K => {
            let mut q = [0i8; 256];
            for (n, block) in row.chunks_exact(144).enumerate() {
                let d = gguf::half(u16::from_le_bytes([block[0], block[1]]));
                let dmin = gguf::half(u16::from_le_bytes([block[2], block[3]]));
                let packed = &block[4..16];
                let quants = &block[16..144];
                let mut factors = [(0.0, 0.0); 8];
                for (j, factor) in factors.iter_mut().enumerate() {
                    let (scale, min) = if j < 4 {
                        (packed[j] & 63, packed[j + 4] & 63)
                    } else {
                        (
                            (packed[j + 4] & 0xf) | ((packed[j - 4] >> 6) << 4),
                            (packed[j + 4] >> 4) | ((packed[j] >> 6) << 4),
                        )
                    };
                    *factor = (d * f32::from(scale), dmin * f32::from(min));
                    let shift = 4 * (j % 2);
                    for (q, &b) in q[32 * j..][..32]
                        .iter_mut()
                        .zip(&quants[32 * (j / 2)..][..32])
                    {
                        *q = ((b >> shift) & 0xf) as i8;
                    }
                }
                for (o, input) in out.iter_mut().zip(inputs) {
                    let (scales, bytes, sums) = blocks(input);
                    let mut total = 0.0;
                    for (j, &(scale, min)) in factors.iter().enumerate() {
                        let b = 8 * n + j;
                        let x = bytes[32 * b..][..32].try_into().expect("32");
                        let w = q[32 * j..][..32].try_into().expect("32");
                        total += scales[b] * (scale * dot(w, x) as f32 - min * sums[b] as f32);
                    }
                    *o += total;
                }
            }
        }
        Type::Q6_K => {
            let mut q = [0i8; 256];
            for (n, block) in row.chunks_exact(210).enumerate() {
                let d = gguf::half(u16::from_le_bytes([block[208], block[209]]));
                // Block t of 32 is group t mod 4 of half t / 4, with a scale
                // for each 16; weights are offset by 32.
                for t in 0..8 {
                    let (half, group) = (t / 4, t % 4);
                    let low = &block[64 * half + 32 * (group % 2)..][..32];
                    let high = &block[128 + 32 * half..][..32];
                    let shift = if group < 2 { 0 } else { 4 };
                    for (l, q) in q[32 * t..][..32].iter_mut().enumerate() {
                        let v = ((low[l] >> shift) & 0xf) | (((high[l] >> (2 * group)) & 3) << 4);
                        *q = v as i8 - 32;
                    }
                }
                for (o, input) in out.iter_mut().zip(inputs) {
                    let (scales, bytes, _) = blocks(input);
                    // Summed in the order the fused product sums, so a
                    // batch gives exactly what a token at a time does.
                    let mut total = 0.0;
                    for t in 0..8 {
                        let (half, group) = (t / 4, t % 4);
                        let b = 8 * n + t;
                        let mut block_total = 0.0;
                        for sixteen in 0..2 {
                            let scale = block[192 + 8 * half + 2 * group + sixteen] as i8;
                            let at = 32 * t + 16 * sixteen;
                            let products: i32 = q[at..at + 16]
                                .iter()
                                .zip(&bytes[32 * b + 16 * sixteen..][..16])
                                .map(|(&w, &x)| i32::from(w) * i32::from(x))
                                .sum();
                            block_total += f32::from(scale) * products as f32;
                        }
                        total += scales[b] * d * block_total;
                    }
                    *o += total;
                }
            }
        }
        other => unreachable!("{other:?} isn't a matrix type we multiply"),
    }
}

/// A quantized input's parts.
fn blocks(input: &Input) -> (&[f32], &[i8], &[i32]) {
    match input {
        Input::Blocks(scales, bytes, sums) => (scales, bytes, sums),
        _ => unreachable!("an input is made for its matrix's type"),
    }
}

/// A block of 32 byte products, summed.
fn dot(w: &[i8; 32], x: &[i8; 32]) -> i32 {
    w.iter()
        .zip(x)
        .map(|(&w, &x)| i32::from(w) * i32::from(x))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiplies_by_rows_in_every_type() {
        let pool = Pool::new(4);
        let f32s: Vec<u8> = [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect();
        let m = Matrix {
            r#type: Type::F32,
            rows: 2,
            columns: 3,
            bytes: 0..f32s.len(),
        };
        let mut out = [0.0; 2];
        pool.multiply(&mut out, &Arc::new(f32s), &m, &[1.0, 0.0, -1.0]);
        assert_eq!(out, [-2.0, -2.0]);

        let f16 = Input::new(Type::F16, &[3.0, 1.0]);
        assert_eq!(row_dot(Type::F16, &[0x00, 0x3c, 0x00, 0xc0], &f16), 1.0);

        // Q8_0 rows of one block, scale 0.5 over 1..=32, against ones, over
        // enough rows to split, and an uneven count of them.
        let mut block = vec![0x00, 0x38];
        block.extend(1u8..=32);
        let x = [1.0; 32];
        for rows in [3, 1 << 13, (1 << 13) + 5] {
            let file: Vec<u8> = block.iter().copied().cycle().take(34 * rows).collect();
            let m = Matrix {
                r#type: Type::Q8_0,
                rows,
                columns: 32,
                bytes: 0..file.len(),
            };
            let mut out = vec![0.0; rows];
            pool.multiply(&mut out, &Arc::new(file), &m, &x);
            assert!(out.iter().all(|&v| v == 264.0), "{rows} rows");
        }
    }

    /// Bytes from a fixed sequence, for blocks with every bit pattern.
    fn noise(n: usize, mut seed: u32) -> Vec<u8> {
        (0..n)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (seed >> 24) as u8
            })
            .collect()
    }

    #[test]
    fn fidelity_ordered_q8_scales_each_group_before_the_fold() {
        let mut row = [0u8; 68];
        row[..2].copy_from_slice(&0x3c01u16.to_le_bytes());
        // Five terms for group zero, three for group one. A single
        // integer dot scaled afterwards would round one step lower.
        for i in [0, 1, 2, 3, 16, 4, 5, 6] {
            row[2 + i] = 127;
        }
        let ordered = ordered_q8(&row, &[1.; 2], &[127; 64]);
        let combined = (1. + 1. / 1024.) * (8 * 127 * 127) as f32;
        assert_eq!(ordered.to_bits(), combined.to_bits() + 1);
    }

    #[test]
    fn fidelity_ordered_q8_rounds_the_scaled_product_before_adding() {
        // Both contributions reach the first lane of the even bank.
        let mut row = [0u8; 4 * 34];
        row[..2].copy_from_slice(&0x3207u16.to_le_bytes());
        row[2] = (-39i8) as u8;
        row[68..70].copy_from_slice(&0x37b7u16.to_le_bytes());
        row[70] = (-115i8) as u8;
        let mut x = [0i8; 4 * 32];
        x[0] = 81;
        x[64] = -75;
        // Fusing the second product into the first sum gives 0x455ebc56.
        assert_eq!(ordered_q8(&row, &[1.; 4], &x).to_bits(), 0x455ebc58);
    }

    #[test]
    fn fidelity_ordered_products_keep_their_reduction_order_through_cancellation() {
        let pool = Pool::new(1);
        let product = |kind, row: Vec<u8>, x: &[f32]| {
            let mut out = [0.];
            let m = Matrix {
                r#type: kind,
                rows: 1,
                columns: x.len(),
                bytes: 0..row.len(),
            };
            pool.multiply_ordered(&mut out, &Arc::new(row), &m, x);
            out[0]
        };
        let mut w = [0f32; 32];
        w[0] = 1e8;
        w[1] = 1.;
        w[8] = -1e8;
        assert_eq!(
            product(
                Type::F32,
                w.into_iter().flat_map(f32::to_le_bytes).collect(),
                &[1.; 32]
            ),
            1.
        );

        // The large Q8 terms cancel in the even accumulator. MXFP4
        // folds each pair first, rounding both small terms away.
        let mut q8 = Vec::new();
        let mut mx = Vec::new();
        let mut x = [0.; 160];
        for (i, value) in [127., 1., -127., 2., 3.].into_iter().enumerate() {
            let large = i == 0 || i == 2;
            x[32 * i] = value;
            x[32 * i + 31] = 127.;
            q8.extend(gguf::to_half(if large { 32768. } else { 1. }).to_le_bytes());
            let mut block = [0u8; 32];
            block[0] = if large { 64 } else { 1 };
            q8.extend(block);
            mx.push(if large { 150 } else { 127 });
            mx.push(2);
            mx.extend([0u8; 15]);
        }
        for count in [4, 5] {
            let tail = if count == 5 { 3. } else { 0. };
            let x = &x[..count * 32];
            assert_eq!(product(Type::Q8_0, q8[..count * 34].to_vec(), x), 3. + tail);
            assert_eq!(product(Type::MXFP4, mx[..count * 17].to_vec(), x), tail);
        }
    }

    #[test]
    fn fidelity_stored_q8_0_scales_and_rounding_are_independent() {
        let mut input = [0.; 96];
        input[..5].copy_from_slice(&[127., 2.5, 3.5, -2.5, -3.5]);
        input[32] = 1.;
        input[33] = 0.5;
        let (scales, bytes) = q8_0(&input);
        assert_eq!(scales, [1., gguf::half(0x2008), 0.]);
        assert_eq!(&bytes[..5], &[127, 2, 4, -2, -4]);
        assert_eq!(&bytes[32..34], &[127, 64]);
        assert_eq!(&bytes[64..], &[0; 32]);
    }

    #[test]
    fn mxfp4_products_use_each_blocks_scale_and_both_halves() {
        let mut row = [0x92; 34];
        row[0] = 127;
        row[17] = 128;
        // Inputs are exactly representable with one Q8 scale per block.
        let mut x = [0.0; 64];
        x[3] = 127.0;
        x[19] = 2.0;
        x[35] = 254.0;
        x[51] = 4.0;
        let inputs = [
            Input::new(Type::MXFP4, &x),
            Input::new(Type::MXFP4, &[0.0; 64]),
        ];
        let mut batch = [0.0; 2];
        row_dots(Type::MXFP4, &row, &inputs, &mut batch);
        assert_eq!(batch, [126.0 + 504.0, 0.0]);
        assert_eq!(row_dot(Type::MXFP4, &row, &inputs[0]), batch[0]);
    }

    #[test]
    fn k_quant_products_match_their_weights() {
        let x: Vec<f32> = (0..256)
            .map(|i| ((i * 37 % 101) as f32 - 50.0) / 25.0)
            .collect();
        for (r#type, size) in [(Type::Q4_K, 144), (Type::Q6_K, 210)] {
            for seed in 1..20 {
                let mut block = noise(size, seed);
                // Sane f16 scales: 0.01 and 0.005 for Q4_K; 0.01 for Q6_K.
                let at = if r#type == Type::Q4_K { 0 } else { 208 };
                block[at..at + 2].copy_from_slice(&0x211fu16.to_le_bytes());
                if r#type == Type::Q4_K {
                    block[2..4].copy_from_slice(&0x1d1fu16.to_le_bytes());
                }
                let mut weights = vec![0.0; 256];
                r#type.dequantize(&block, &mut weights).unwrap();
                let exact: f32 = weights.iter().zip(&x).map(|(w, x)| w * x).sum();
                let got = row_dot(r#type, &block, &Input::new(r#type, &x));
                let scale: f32 = weights.iter().zip(&x).map(|(w, x)| (w * x).abs()).sum();
                assert!(
                    (got - exact).abs() <= 0.01 * scale + 1e-4,
                    "{type} seed {seed}: {got} against {exact}"
                );
            }
        }
    }

    #[test]
    fn a_batch_multiplies_exactly_as_one_at_a_time() {
        let pool = Pool::new(4);
        for (r#type, size) in [
            (Type::Q8_0, 34),
            (Type::MXFP4, 17),
            (Type::Q4_K, 144),
            (Type::Q6_K, 210),
        ] {
            let (rows, columns) = (300, 512);
            let blocks = columns / r#type.block_weights().unwrap();
            let mut file = noise(rows * blocks * size, 7);
            // Sane f16 scales, as in the k-quant test.
            for block in file.chunks_exact_mut(size) {
                if r#type == Type::MXFP4 {
                    block[0] = 125;
                    continue;
                }
                let at = if r#type == Type::Q6_K { 208 } else { 0 };
                block[at..at + 2].copy_from_slice(&0x211fu16.to_le_bytes());
                if r#type == Type::Q4_K {
                    block[2..4].copy_from_slice(&0x1d1fu16.to_le_bytes());
                }
            }
            let m = Matrix {
                r#type,
                rows,
                columns,
                bytes: 0..file.len(),
            };
            let file = Arc::new(file);
            let x: Vec<f32> = (0..3 * columns)
                .map(|i| ((i * 37 % 101) as f32 - 50.0) / 25.0)
                .collect();
            let mut batched = vec![0.0; 3 * rows];
            pool.multiply(&mut batched, &file, &m, &x);
            for b in 0..3 {
                let mut one = vec![0.0; rows];
                pool.multiply(&mut one, &file, &m, &x[b * columns..][..columns]);
                assert_eq!(one, batched[b * rows..][..rows], "{type}, input {b}");
            }
        }
    }

    #[test]
    fn quantizes_the_input_close() {
        let x: Vec<f32> = (0..64).map(|i| (i as f32 - 30.0) / 7.0).collect();
        let Input::Blocks(scales, bytes, _) = Input::new(Type::Q8_0, &x) else {
            panic!("Q8_0 takes blocks");
        };
        for (i, v) in x.iter().enumerate() {
            let back = scales[i / 32] * f32::from(bytes[i]);
            assert!((back - v).abs() <= scales[i / 32] / 2.0 + 1e-6);
        }
    }
}
