// SPDX-License-Identifier: MPL-2.0

//! Matrix-vector products over weights as a GGUF file holds them, split
//! across a pool of threads that live as long as the model, so a product
//! costs a message to each, not a thread.
//!
//! For Q8_0 weights, the vector is quantized the same way first, 32
//! values to a block with one scale, so each block's product is a sum of
//! byte products, which the CPU does many at a time, scaled once: as
//! llama.cpp multiplies Q8_0.

use std::{
    ops::Range,
    sync::{Arc, mpsc},
    thread,
};

use gguf::Type;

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
    /// Q8_0's blocks: a scale each, 32 bytes each, and the sum of each
    /// block's bytes, which Q4_K's minimums take.
    Blocks(Vec<f32>, Vec<i8>, Vec<i32>),
}

impl Input {
    fn new(r#type: Type, x: &[f32]) -> Input {
        if !matches!(r#type, Type::Q8_0 | Type::Q4_K | Type::Q6_K) {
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
        Type::Q8_0 => {
            for (n, block) in row.chunks_exact(34).enumerate() {
                let weight = gguf::half(u16::from_le_bytes([block[0], block[1]]));
                let mut q = [0i8; 32];
                for (q, &b) in q.iter_mut().zip(&block[2..]) {
                    *q = b as i8;
                }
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
        Input::Floats(_) => unreachable!("an input is made for its matrix's type"),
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
        for (r#type, size) in [(Type::Q8_0, 34), (Type::Q4_K, 144), (Type::Q6_K, 210)] {
            let (rows, columns) = (300, 512);
            let blocks = columns / if r#type == Type::Q8_0 { 32 } else { 256 };
            let mut file = noise(rows * blocks * size, 7);
            // Sane f16 scales, as in the k-quant test.
            for block in file.chunks_exact_mut(size) {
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
