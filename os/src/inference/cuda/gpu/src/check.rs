// SPDX-License-Identifier: MPL-2.0

//! Checks the GPU's numbers against the CPU's: each kernel on made-up
//! inputs against the plain arithmetic it stands for, and a whole model's
//! logits, token after token, against the CPU transformer's. The helper
//! checks its kernels each time it starts, and serves only if they hold,
//! so a GPU that computes wrong numbers never answers; the plugin then
//! runs models on the CPU.

mod hybrid;

use cuda::{Buffer, Context};
use gguf::Type;
use transformer::{Transformer, argmax, nemochonk};

use crate::model::{Kernels, Model, Source, Stopwatch};

/// The worst difference a kernel may make, relative to the largest value
/// it gives: what summing in another order and the GPU's approximate
/// exponent and square root can account for.
const KERNEL: f32 = 1e-3;
/// The same for a whole model's logits, after every layer's rounding.
const LOGITS: f32 = 2e-2;

/// Made-up numbers, the same each time.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    /// A float in [-scale, scale).
    fn float(&mut self, scale: f32) -> f32 {
        ((self.next() >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0) * scale
    }

    fn floats(&mut self, n: usize, scale: f32) -> Vec<f32> {
        (0..n).map(|_| self.float(scale)).collect()
    }

    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }
}

/// How far `gpu` is from `cpu`: the largest difference over the largest
/// value. Never NaN: a value the GPU gives that isn't finite is infinitely
/// far.
fn error(gpu: &[f32], cpu: &[f32]) -> f32 {
    let largest = cpu.iter().fold(0f32, |m, v| m.max(v.abs())).max(1e-6);
    let worst = gpu.iter().zip(cpu).fold(0f32, |m, (g, c)| {
        if g.is_finite() {
            m.max((g - c).abs())
        } else {
            f32::INFINITY
        }
    });
    worst / largest
}

/// Buffers on the GPU, and reading them back.
struct Gpu<'a>(&'a Context);

impl Gpu<'_> {
    fn floats(&self, values: &[f32]) -> cuda::Result<Buffer> {
        let buffer = Buffer::new(self.0, 4 * values.len())?;
        buffer.write_floats(0, values)?;
        Ok(buffer)
    }

    fn read(&self, buffer: &Buffer, n: usize) -> cuda::Result<Vec<f32>> {
        let mut out = vec![0.0; n];
        buffer.read_floats(0, &mut out)?;
        Ok(out)
    }
}

/// heads, three query heads and two key and value heads of 128, against
/// the launches it stands for, bit for bit.
fn fused_heads(
    context: &Context,
    k: &Kernels,
    kind: transformer::Rotation,
    normed: bool,
    random: &mut Random,
) -> Result<String, String> {
    let gpu = Gpu(context);
    let (head, heads, kv_heads) = (128, 3, 2);
    let (q, kk, v) = (
        random.floats(heads * head, 2.0),
        random.floats(kv_heads * head, 2.0),
        random.floats(kv_heads * head, 2.0),
    );
    let (qn, kn) = (random.floats(head, 2.0), random.floats(head, 2.0));
    let table = random.floats(head, 1.0);
    let epsilon = 1e-6;
    let words = |buffer: &Buffer, n: usize| -> cuda::Result<Vec<u8>> {
        let mut bytes = vec![0; n];
        buffer.read(0, &mut bytes)?;
        Ok(bytes)
    };
    let run = |fused: bool| -> cuda::Result<(Vec<f32>, Vec<u8>, Vec<u8>)> {
        let (qb, kb, vb, qnb, knb, tb) = (
            gpu.floats(&q)?,
            gpu.floats(&kk)?,
            gpu.floats(&v)?,
            gpu.floats(&qn)?,
            gpu.floats(&kn)?,
            gpu.floats(&table)?,
        );
        let (keys, values) = (
            Buffer::new(context, 2 * kv_heads * head)?,
            Buffer::new(context, 2 * kv_heads * head)?,
        );
        if fused {
            let norms = if normed {
                (qnb.at(0), knb.at(0))
            } else {
                (0, 0)
            };
            k.heads(
                (qb.at(0), kb.at(0), vb.at(0)),
                norms,
                (kind, tb.at(0)),
                (keys.at(0), values.at(0)),
                (head, heads, kv_heads),
                epsilon,
                head,
            )?;
        } else {
            if normed {
                k.rms_norm_tokens(qb.at(0), qb.at(0), qnb.at(0), head, epsilon, heads)?;
                k.rms_norm_tokens(kb.at(0), kb.at(0), knb.at(0), head, epsilon, kv_heads)?;
            }
            let (qp, kp) = (heads * head / 2, kv_heads * head / 2);
            k.rope_tokens(kind, qb.at(0), tb.at(0), qp, head / 2, 1, 0, 0)?;
            k.rope_tokens(kind, kb.at(0), tb.at(0), kp, head / 2, 1, 0, 0)?;
            k.to_half(keys.at(0), kb.at(0), kv_heads * head)?;
            k.to_half(values.at(0), vb.at(0), kv_heads * head)?;
        }
        Ok((
            gpu.read(&qb, heads * head)?,
            words(&keys, 2 * kv_heads * head)?,
            words(&values, 2 * kv_heads * head)?,
        ))
    };
    let (apart, fused) = (|| Ok((run(false)?, run(true)?)))()
        .map_err(|err: cuda::Error| format!("heads: the GPU: {err}"))?;
    let bits = |v: &[f32]| v.iter().map(|f| f.to_bits()).collect::<Vec<u32>>();
    if bits(&apart.0) != bits(&fused.0) || apart.1 != fused.1 || apart.2 != fused.2 {
        return Err(format!(
            "heads ({kind:?}{}) gives other bits than the launches it stands for",
            if normed { ", normed" } else { "" }
        ));
    }
    Ok(format!(
        "heads ({kind:?}{}): the same bits as the launches it stands for",
        if normed { ", normed" } else { "" }
    ))
}

/// The fused one-token Q8_0 kernels against the launches they stand for,
/// bit for bit: three matrices at once, a product with its sum, gate and up
/// experts with swiglu, and down experts with the mix. `both` is two
/// experts' Q8_0 matrices, `each` bytes apart, of `rows` by `columns`.
fn fused_q8_0(
    context: &Context,
    k: &Kernels,
    (rows, columns): (usize, usize),
    both: &[u8],
    each: usize,
    random: &mut Random,
) -> Result<Vec<String>, String> {
    let gpu = Gpu(context);
    let bits = |v: &[f32]| v.iter().map(|f| f.to_bits()).collect::<Vec<u32>>();
    let swapped = [&both[each..], &both[..each]].concat();
    let ids = [1u32, 0, 1].map(u32::to_le_bytes).concat();
    let x = random.floats(columns, 1.0);
    let y = random.floats(3 * columns, 1.0);
    let residual = random.floats(rows, 1.0);
    let weights = random.floats(3, 1.0);
    let pairs = (|| {
        let (gate, up, ids) = (
            Buffer::from_bytes(context, both)?,
            Buffer::from_bytes(context, &swapped)?,
            Buffer::from_bytes(context, &ids)?,
        );
        let quantized = |x: &[f32]| -> cuda::Result<(Buffer, Buffer, Buffer, Buffer)> {
            let input = gpu.floats(x)?;
            let (bytes, scales, sums) = (
                Buffer::new(context, x.len())?,
                Buffer::new(context, 4 * x.len() / 32)?,
                Buffer::new(context, 4 * x.len() / 32)?,
            );
            k.quantize_q8(bytes.at(0), scales.at(0), sums.at(0), input.at(0), x.len())?;
            Ok((input, bytes, scales, sums))
        };
        let (_input, xb, xs, xm) = quantized(&x)?;
        let q8x = (xb.at(0), xs.at(0), xm.at(0));
        let mut pairs = Vec::new();

        // Three matrices: these rows, the first 20, these rows again.
        let parts = [rows, 20, rows];
        let outs = [
            Buffer::new(context, 4 * rows)?,
            Buffer::new(context, 4 * rows)?,
            Buffer::new(context, 4 * rows)?,
        ];
        let mut apart = Vec::new();
        for (out, &n) in outs.iter().zip(&parts) {
            k.multiply_q8_0_q8(out.at(0), gate.at(each), q8x, n, columns, 1)?;
            apart.extend(gpu.read(out, n)?);
        }
        let three: Vec<(u64, u64, usize)> = outs
            .iter()
            .zip(&parts)
            .map(|(out, &n)| (out.at(0), gate.at(each), n))
            .collect();
        k.multiply_q8_0_three(&three, q8x, columns)?;
        let mut together = Vec::new();
        for (out, &n) in outs.iter().zip(&parts) {
            together.extend(gpu.read(out, n)?);
        }
        pairs.push(("matmul_q8_0_q8_three", apart, together));

        // A product, then its sum.
        let (product, summed, fused) = (
            Buffer::new(context, 4 * rows)?,
            gpu.floats(&residual)?,
            gpu.floats(&residual)?,
        );
        k.multiply_q8_0_q8(product.at(0), gate.at(each), q8x, rows, columns, 1)?;
        k.add(summed.at(0), product.at(0), rows)?;
        k.multiply_q8_0_add(fused.at(0), gate.at(each), q8x, rows, columns)?;
        pairs.push((
            "matmul_q8_0_q8_add",
            gpu.read(&summed, rows)?,
            gpu.read(&fused, rows)?,
        ));

        // Gate and up, then swiglu.
        let (g, u, out) = (
            Buffer::new(context, 4 * 3 * rows)?,
            Buffer::new(context, 4 * 3 * rows)?,
            Buffer::new(context, 4 * 3 * rows)?,
        );
        let shape = (rows, columns);
        k.multiply_q8_0_q8_experts(g.at(0), gate.at(0), q8x, shape, (ids.at(0), each, 3), 3)?;
        k.multiply_q8_0_q8_experts(u.at(0), up.at(0), q8x, shape, (ids.at(0), each, 3), 3)?;
        k.swiglu(g.at(0), u.at(0), 3 * rows)?;
        k.gate_up_q8_0_experts(
            out.at(0),
            (gate.at(0), up.at(0)),
            q8x,
            shape,
            (ids.at(0), each),
            3,
        )?;
        pairs.push((
            "matmul_q8_0_q8_gate_up",
            gpu.read(&g, 3 * rows)?,
            gpu.read(&out, 3 * rows)?,
        ));

        // Down, then the mix.
        let (_inputs, yb, ys, ym) = quantized(&y)?;
        let q8y = (yb.at(0), ys.at(0), ym.at(0));
        let (slots, mixed, fused, weights) = (
            Buffer::new(context, 4 * 3 * rows)?,
            gpu.floats(&residual)?,
            gpu.floats(&residual)?,
            gpu.floats(&weights)?,
        );
        k.multiply_q8_0_q8_experts(slots.at(0), gate.at(0), q8y, shape, (ids.at(0), each, 1), 3)?;
        k.mix(mixed.at(0), slots.at(0), weights.at(0), rows, 3, 1)?;
        k.mix_q8_0_experts(
            fused.at(0),
            gate.at(0),
            q8y,
            shape,
            (ids.at(0), each),
            (weights.at(0), 3),
        )?;
        pairs.push((
            "matmul_q8_0_q8_mix",
            gpu.read(&mixed, rows)?,
            gpu.read(&fused, rows)?,
        ));
        Ok(pairs)
    })()
    .map_err(|err: cuda::Error| format!("the fused Q8_0 kernels: the GPU: {err}"))?;
    let mut lines = Vec::new();
    for (kernel, apart, fused) in pairs {
        if bits(&apart) != bits(&fused) {
            return Err(format!(
                "{kernel} gives other bits than the launches it stands for"
            ));
        }
        lines.push(format!(
            "{kernel}: the same bits as the launches it stands for"
        ));
    }
    Ok(lines)
}

/// The fused one-token kernels of `r#type` against the launches they
/// stand for, bit for bit: gate and up experts with swiglu; down experts
/// with the mix; and, for Q4_K, a product with its sum. `both` is two
/// experts' matrices, `each` bytes apart, of `rows` by `columns`.
fn fused(
    context: &Context,
    k: &Kernels,
    r#type: Type,
    (rows, columns): (usize, usize),
    both: &[u8],
    each: usize,
    random: &mut Random,
) -> Result<Vec<String>, String> {
    let gpu = Gpu(context);
    let name = r#type.to_string().to_lowercase();
    let bits = |v: &[f32]| v.iter().map(|f| f.to_bits()).collect::<Vec<u32>>();
    // The up's experts, the same two in the other order.
    let swapped = [&both[each..], &both[..each]].concat();
    let ids = [1u32, 0, 1].map(u32::to_le_bytes).concat();
    let x = random.floats(columns, 1.0);
    let y = random.floats(3 * columns, 1.0);
    let residual = random.floats(rows, 1.0);
    let weights = random.floats(3, 1.0);
    let outcome = (|| {
        let (gate, up, input, ids) = (
            Buffer::from_bytes(context, both)?,
            Buffer::from_bytes(context, &swapped)?,
            gpu.floats(&x)?,
            Buffer::from_bytes(context, &ids)?,
        );
        // Gate and up, then swiglu; and the fused kernel.
        let (g, u, out) = (
            Buffer::new(context, 4 * 3 * rows)?,
            Buffer::new(context, 4 * 3 * rows)?,
            Buffer::new(context, 4 * 3 * rows)?,
        );
        let at = (ids.at(0), each, 3, 4 * columns);
        k.multiply_experts(
            g.at(0),
            r#type,
            gate.at(0),
            input.at(0),
            (rows, columns),
            at,
            3,
        )?;
        k.multiply_experts(
            u.at(0),
            r#type,
            up.at(0),
            input.at(0),
            (rows, columns),
            at,
            3,
        )?;
        k.swiglu(g.at(0), u.at(0), 3 * rows)?;
        k.gate_up_experts(
            out.at(0),
            r#type,
            (gate.at(0), up.at(0)),
            input.at(0),
            (rows, columns),
            (ids.at(0), each),
            3,
        )
        .expect("the k-quants have the kernel")?;
        let swiglu = (gpu.read(&g, 3 * rows)?, gpu.read(&out, 3 * rows)?);
        // Down, then the mix; and the fused kernel.
        let (inputs, slots, mixed, fused, weights) = (
            gpu.floats(&y)?,
            Buffer::new(context, 4 * 3 * rows)?,
            gpu.floats(&residual)?,
            gpu.floats(&residual)?,
            gpu.floats(&weights)?,
        );
        let at = (ids.at(0), each, 1, 4 * columns);
        k.multiply_experts(
            slots.at(0),
            r#type,
            gate.at(0),
            inputs.at(0),
            (rows, columns),
            at,
            3,
        )?;
        k.mix(mixed.at(0), slots.at(0), weights.at(0), rows, 3, 1)?;
        k.mix_experts(
            fused.at(0),
            r#type,
            gate.at(0),
            inputs.at(0),
            (rows, columns),
            (ids.at(0), each),
            (weights.at(0), 3),
        )
        .expect("the k-quants have the kernel")?;
        let mix = (gpu.read(&mixed, rows)?, gpu.read(&fused, rows)?);
        // A product, then its sum; and the fused kernel.
        let add = if r#type == Type::Q4_K {
            let (product, summed, fused) = (
                Buffer::new(context, 4 * rows)?,
                gpu.floats(&residual)?,
                gpu.floats(&residual)?,
            );
            k.multiply(
                product.at(0),
                r#type,
                gate.at(0),
                input.at(0),
                rows,
                columns,
            )?;
            k.add(summed.at(0), product.at(0), rows)?;
            k.multiply_add(fused.at(0), gate.at(0), input.at(0), rows, columns)?;
            Some((gpu.read(&summed, rows)?, gpu.read(&fused, rows)?))
        } else {
            None
        };
        Ok((swiglu, mix, add))
    })()
    .map_err(|err: cuda::Error| format!("the fused {name} kernels: the GPU: {err}"))?;
    let (swiglu, mix, add) = outcome;
    let mut lines = Vec::new();
    for (kernel, (apart, fused)) in [("gate_up", swiglu), ("mix", mix)]
        .into_iter()
        .chain(add.map(|pair| ("add", pair)))
    {
        if bits(&apart) != bits(&fused) {
            return Err(format!(
                "matvec_{name}_{kernel} gives other bits than the launches it stands for"
            ));
        }
        lines.push(format!(
            "matvec_{name}_{kernel}: the same bits as the launches it stands for"
        ));
    }
    Ok(lines)
}

/// Runs each kernel on made-up inputs and compares it with the CPU, giving
/// a line for each, or which went wrong.
pub fn kernels(context: &Context, k: &Kernels) -> Result<Vec<String>, String> {
    let gpu = Gpu(context);
    let mut random = Random(0x5eed);
    let mut lines = Vec::new();
    let compare = |name: &str, got: cuda::Result<Vec<f32>>, want: Vec<f32>| {
        let got = got.map_err(|err| format!("{name}: the GPU: {err}"))?;
        let error = error(&got, &want);
        if error > KERNEL {
            return Err(format!(
                "{name} is wrong: off by {error:e} of its largest value"
            ));
        }
        Ok(format!("{name}: off by {error:e}"))
    };

    // add and swiglu, over more than one block of threads.
    let n = 1000;
    let (x, y) = (random.floats(n, 4.0), random.floats(n, 4.0));
    let want = x.iter().zip(&y).map(|(x, y)| x + y).collect();
    lines.push(compare(
        "add",
        (|| {
            let (a, b) = (gpu.floats(&x)?, gpu.floats(&y)?);
            k.add(a.at(0), b.at(0), n)?;
            gpu.read(&a, n)
        })(),
        want,
    )?);
    let want = x
        .iter()
        .zip(&y)
        .map(|(g, u)| g / (1.0 + (-g).exp()) * u)
        .collect();
    lines.push(compare(
        "swiglu",
        (|| {
            let (a, b) = (gpu.floats(&x)?, gpu.floats(&y)?);
            k.swiglu(a.at(0), b.at(0), n)?;
            gpu.read(&a, n)
        })(),
        want,
    )?);

    // add_scaled, a mixture's weighted add: the product, then the sum.
    let want = x.iter().zip(&y).map(|(x, y)| x + 0.375 * y).collect();
    lines.push(compare(
        "add_scaled",
        (|| {
            let (a, b) = (gpu.floats(&x)?, gpu.floats(&y)?);
            k.add_scaled(a.at(0), b.at(0), 0.375, n)?;
            gpu.read(&a, n)
        })(),
        want,
    )?);

    // gather, scatter and mix: a mixture's rows moved, then added per
    // token in rank order, as the CPU adds them. Five tokens of 96, two
    // experts each.
    let (width, tokens, used) = (96, 5, 2);
    let rows_in = random.floats(tokens * width, 1.0);
    let picked: [u32; 3] = [4, 0, 2];
    let want: Vec<f32> = picked
        .iter()
        .flat_map(|&r| rows_in[r as usize * width..][..width].to_vec())
        .collect();
    let words =
        |values: &[u32]| -> Vec<u8> { values.iter().flat_map(|v| v.to_le_bytes()).collect() };
    lines.push(compare(
        "gather",
        (|| {
            let (out, x, rows) = (
                Buffer::new(context, 4 * picked.len() * width)?,
                gpu.floats(&rows_in)?,
                Buffer::from_bytes(context, &words(&picked))?,
            );
            k.gather(out.at(0), x.at(0), rows.at(0), width, picked.len())?;
            gpu.read(&out, picked.len() * width)
        })(),
        want,
    )?);
    // Each token's two slots, filled by scatter from rows given in another
    // order, then mixed into x with their weights.
    let outputs = random.floats(tokens * used * width, 1.0);
    let order: Vec<u32> = (0..(tokens * used) as u32).rev().collect();
    let weights = random.floats(tokens * used, 1.0);
    let x0 = random.floats(tokens * width, 1.0);
    let want: Vec<f32> = (0..tokens)
        .flat_map(|t| {
            (0..width).map({
                let (outputs, weights, x0, order) = (&outputs, &weights, &x0, &order);
                move |i| {
                    let mut mixed = 0.0f32;
                    for r in 0..used {
                        let slot = t * used + r;
                        // The output scatter puts in this slot: the row j
                        // whose slot is this one.
                        let j = order.iter().position(|&s| s as usize == slot).unwrap();
                        mixed += weights[slot] * outputs[j * width + i];
                    }
                    x0[t * width + i] + mixed
                }
            })
        })
        .collect();
    lines.push(compare(
        "scatter and mix",
        (|| {
            let (slots, y, at, w, x) = (
                Buffer::new(context, 4 * tokens * used * width)?,
                gpu.floats(&outputs)?,
                Buffer::from_bytes(context, &words(&order))?,
                gpu.floats(&weights)?,
                gpu.floats(&x0)?,
            );
            k.scatter(slots.at(0), y.at(0), at.at(0), width, tokens * used)?;
            k.mix(x.at(0), slots.at(0), w.at(0), width, used, tokens)?;
            gpu.read(&x, tokens * width)
        })(),
        want,
    )?);

    // matmul_f32, a mixture's router: 37 rows of 96, three tokens.
    let (rows, columns, tokens) = (37, 96, 3);
    let (w, xs) = (
        random.floats(rows * columns, 1.0),
        random.floats(tokens * columns, 1.0),
    );
    let want = (0..tokens)
        .flat_map(|t| {
            let x = &xs[t * columns..][..columns];
            w.chunks_exact(columns)
                .map(|row| {
                    row.iter()
                        .zip(x)
                        .map(|(w, x)| (*w as f64) * (*x as f64))
                        .sum::<f64>() as f32
                })
                .collect::<Vec<f32>>()
        })
        .collect();
    lines.push(compare(
        "matmul_f32",
        (|| {
            let (out, weights, input) = (
                Buffer::new(context, 4 * tokens * rows)?,
                gpu.floats(&w)?,
                gpu.floats(&xs)?,
            );
            k.multiply_f32(out.at(0), weights.at(0), input.at(0), rows, columns, tokens)?;
            gpu.read(&out, tokens * rows)
        })(),
        want,
    )?);

    // to_half, which must round as the CPU's cache does.
    let mut halves = x.clone();
    halves.extend([
        65504.0,
        65520.0,
        1e-8,
        1.0 + 1.0 / 2048.0,
        1.0 + 3.0 / 2048.0,
        -0.0,
    ]);
    let want: Vec<u16> = halves.iter().map(|&v| gguf::to_half(v)).collect();
    let got = (|| {
        let (out, a) = (
            Buffer::new(context, 2 * halves.len())?,
            gpu.floats(&halves)?,
        );
        k.to_half(out.at(0), a.at(0), halves.len())?;
        let mut bytes = vec![0; 2 * halves.len()];
        out.read(0, &mut bytes)?;
        Ok(bytes)
    })()
    .map_err(|err: cuda::Error| format!("to_half: the GPU: {err}"))?;
    let got: Vec<u16> = got
        .chunks_exact(2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
        .collect();
    if got != want {
        return Err("to_half rounds otherwise than the CPU".to_owned());
    }
    lines.push("to_half: the same bits as the CPU's".to_owned());

    // rms_norm, more values than its block's threads.
    let weight = random.floats(n, 2.0);
    let epsilon = 1e-5;
    let scale = 1.0 / (x.iter().map(|v| v * v).sum::<f32>() / n as f32 + epsilon).sqrt();
    let want = x.iter().zip(&weight).map(|(x, w)| w * scale * x).collect();
    lines.push(compare(
        "rms_norm",
        (|| {
            let (out, a, w) = (
                Buffer::new(context, 4 * n)?,
                gpu.floats(&x)?,
                gpu.floats(&weight)?,
            );
            k.rms_norm(out.at(0), a.at(0), w.at(0), n, epsilon)?;
            gpu.read(&out, n)
        })(),
        want,
    )?);

    // The same over two tokens in one launch, the second's x reversed.
    let second: Vec<f32> = x.iter().rev().copied().collect();
    let scale2 = 1.0 / (second.iter().map(|v| v * v).sum::<f32>() / n as f32 + epsilon).sqrt();
    let want: Vec<f32> = x
        .iter()
        .zip(&weight)
        .map(|(x, w)| w * scale * x)
        .chain(second.iter().zip(&weight).map(|(x, w)| w * scale2 * x))
        .collect();
    let both: Vec<f32> = x.iter().chain(&second).copied().collect();
    lines.push(compare(
        "rms_norm over tokens",
        (|| {
            let (out, a, w) = (
                Buffer::new(context, 8 * n)?,
                gpu.floats(&both)?,
                gpu.floats(&weight)?,
            );
            k.rms_norm_tokens(out.at(0), a.at(0), w.at(0), n, epsilon, 2)?;
            gpu.read(&out, 2 * n)
        })(),
        want,
    )?);

    // rope: four heads of 64 at position 7.
    let (head, heads, position) = (64, 4, 7.0f32);
    let rotation: Vec<f32> = (0..head / 2)
        .flat_map(|i| {
            let frequency = 1.0 / 10000f32.powf((2 * i) as f32 / head as f32);
            let (sin, cos) = (position * frequency).sin_cos();
            [cos, sin]
        })
        .collect();
    let q = random.floats(heads * head, 1.0);
    let mut want = q.clone();
    for (i, pair) in want.chunks_exact_mut(2).enumerate() {
        let j = i % (head / 2);
        let (cos, sin, a, b) = (rotation[2 * j], rotation[2 * j + 1], pair[0], pair[1]);
        pair[0] = a * cos - b * sin;
        pair[1] = a * sin + b * cos;
    }
    lines.push(compare(
        "rope",
        (|| {
            let (a, table) = (gpu.floats(&q)?, gpu.floats(&rotation)?);
            k.rope(a.at(0), table.at(0), heads * head / 2, head / 2)?;
            gpu.read(&a, heads * head)
        })(),
        want.clone(),
    )?);
    // Two tokens in one launch: the first as above, the second unturned
    // (its table all cos 1, sin 0).
    let unturned: Vec<f32> = (0..head / 2).flat_map(|_| [1.0, 0.0]).collect();
    let q2 = random.floats(heads * head, 1.0);
    let want: Vec<f32> = want.iter().chain(&q2).copied().collect();
    lines.push(compare(
        "rope over tokens",
        (|| {
            let xs: Vec<f32> = q.iter().chain(&q2).copied().collect();
            let tables: Vec<f32> = rotation.iter().chain(&unturned).copied().collect();
            let (a, table) = (gpu.floats(&xs)?, gpu.floats(&tables)?);
            k.rope_tokens(
                transformer::Rotation::Adjacent,
                a.at(0),
                table.at(0),
                heads * head / 2,
                head / 2,
                2,
                heads * head,
                head,
            )?;
            gpu.read(&a, 2 * heads * head)
        })(),
        want,
    )?);

    // rope_halves: the same heads, Qwen's way: in each head, value j with
    // value j + 32.
    let mut want = q.clone();
    for one in want.chunks_exact_mut(head) {
        let (first, second) = one.split_at_mut(head / 2);
        for (j, (a, b)) in first.iter_mut().zip(second).enumerate() {
            let (cos, sin, x, y) = (rotation[2 * j], rotation[2 * j + 1], *a, *b);
            *a = x * cos - y * sin;
            *b = x * sin + y * cos;
        }
    }
    lines.push(compare(
        "rope_halves",
        (|| {
            let (a, table) = (gpu.floats(&q)?, gpu.floats(&rotation)?);
            k.rope_tokens(
                transformer::Rotation::Halves,
                a.at(0),
                table.at(0),
                heads * head / 2,
                head / 2,
                1,
                0,
                0,
            )?;
            gpu.read(&a, heads * head)
        })(),
        want,
    )?);

    // heads, against the launches it stands for, bit for bit: both turns,
    // with the heads' norms and without.
    for (kind, normed) in [
        (transformer::Rotation::Halves, true),
        (transformer::Rotation::Adjacent, false),
    ] {
        lines.push(fused_heads(context, k, kind, normed, &mut random)?);
    }

    // Each matrix type: 37 rows, so the last block of rows isn't full, of
    // 512 weights, two of the k-quants' super-blocks. The bytes are made
    // up, but for the scales, held to small sizes, as a model's are.
    let (rows, columns) = (37, 512);
    let x = random.floats(columns, 1.0);
    for (r#type, scales) in [
        // An f16 scale, 0.01 (0x211f), at the start of each block of 34.
        (Type::Q8_0, &[(34, 0, 0x211f)][..]),
        // d, 0.01, and dmin, 0.005 (0x1d1f), at the start of each of 144.
        (Type::Q4_K, &[(144, 0, 0x211f), (144, 2, 0x1d1f)][..]),
        // d, 0.01, at the end of each of 210.
        (Type::Q6_K, &[(210, 208, 0x211f)][..]),
    ] {
        let row = r#type
            .size(columns as u64)
            .expect("a whole number of blocks") as usize;
        let mut w = random.bytes(rows * row);
        for &(block, at, bits) in scales {
            for start in (0..w.len()).step_by(block) {
                w[start + at..start + at + 2].copy_from_slice(&u16::to_le_bytes(bits));
            }
        }
        let mut dequantized = vec![0.0; columns];
        let want = w
            .chunks_exact(row)
            .map(|bytes| {
                r#type
                    .dequantize(bytes, &mut dequantized)
                    .expect("whole blocks");
                dequantized
                    .iter()
                    .zip(&x)
                    .map(|(w, x)| (*w as f64) * (*x as f64))
                    .sum::<f64>() as f32
            })
            .collect();
        // Q8_0's product over the CPU's Q8 blocks, three inputs: what the
        // CPU transformer itself gives for the same inputs.
        if r#type == Type::Q8_0 {
            let n = 3;
            let xs = random.floats(n * columns, 1.0);
            let mut want = vec![0.0; n * rows];
            let matrix = transformer::Matrix {
                r#type,
                rows,
                columns,
                bytes: 0..w.len(),
            };
            transformer::Pool::new(1).multiply(
                &mut want,
                &std::sync::Arc::new(w.clone()),
                &matrix,
                &xs,
            );
            lines.push(compare(
                "matmul_q8_0_q8",
                (|| {
                    let (out, weights, input) = (
                        Buffer::new(context, 4 * n * rows)?,
                        Buffer::from_bytes(context, &w)?,
                        gpu.floats(&xs)?,
                    );
                    let (bytes, scales, sums) = (
                        Buffer::new(context, n * columns)?,
                        Buffer::new(context, 4 * n * columns / 32)?,
                        Buffer::new(context, 4 * n * columns / 32)?,
                    );
                    k.quantize_q8(
                        bytes.at(0),
                        scales.at(0),
                        sums.at(0),
                        input.at(0),
                        n * columns,
                    )?;
                    k.multiply_q8_0_q8(
                        out.at(0),
                        weights.at(0),
                        (bytes.at(0), scales.at(0), sums.at(0)),
                        rows,
                        columns,
                        n,
                    )?;
                    gpu.read(&out, n * rows)
                })(),
                want,
            )?);
        }
        // The batched product, for the k-quants: eleven inputs, so the last
        // chunk of eight isn't full, each as its own product would give.
        if matches!(r#type, Type::Q4_K | Type::Q6_K) {
            let n = 11;
            let xs = random.floats(n * columns, 1.0);
            let want = (0..n)
                .flat_map(|t| {
                    let x = &xs[t * columns..][..columns];
                    w.chunks_exact(row)
                        .map(|bytes| {
                            r#type
                                .dequantize(bytes, &mut dequantized)
                                .expect("whole blocks");
                            dequantized
                                .iter()
                                .zip(x)
                                .map(|(w, x)| (*w as f64) * (*x as f64))
                                .sum::<f64>() as f32
                        })
                        .collect::<Vec<f32>>()
                })
                .collect();
            lines.push(compare(
                &format!("matmul_{}", r#type.to_string().to_lowercase()),
                (|| {
                    let (out, weights, input) = (
                        Buffer::new(context, 4 * n * rows)?,
                        Buffer::from_bytes(context, &w)?,
                        gpu.floats(&xs)?,
                    );
                    k.multiply_batch(
                        out.at(0),
                        r#type,
                        weights.at(0),
                        input.at(0),
                        rows,
                        columns,
                        n,
                    )?;
                    gpu.read(&out, n * rows)
                })(),
                want,
            )?);
            // Q4_K's product over the CPU's Q8 blocks: what the CPU
            // transformer itself gives for the same inputs.
            if r#type == Type::Q4_K {
                let mut want = vec![0.0; n * rows];
                let matrix = transformer::Matrix {
                    r#type,
                    rows,
                    columns,
                    bytes: 0..w.len(),
                };
                transformer::Pool::new(1).multiply(
                    &mut want,
                    &std::sync::Arc::new(w.clone()),
                    &matrix,
                    &xs,
                );
                lines.push(compare(
                    "matmul_q4_k_q8",
                    (|| {
                        let (out, weights, input) = (
                            Buffer::new(context, 4 * n * rows)?,
                            Buffer::from_bytes(context, &w)?,
                            gpu.floats(&xs)?,
                        );
                        let (bytes, scales, sums) = (
                            Buffer::new(context, n * columns)?,
                            Buffer::new(context, 4 * n * columns / 32)?,
                            Buffer::new(context, 4 * n * columns / 32)?,
                        );
                        k.quantize_q8(
                            bytes.at(0),
                            scales.at(0),
                            sums.at(0),
                            input.at(0),
                            n * columns,
                        )?;
                        k.multiply_q4_k_q8(
                            out.at(0),
                            weights.at(0),
                            (bytes.at(0), scales.at(0), sums.at(0)),
                            rows,
                            columns,
                            n,
                        )?;
                        gpu.read(&out, n * rows)
                    })(),
                    want,
                )?);
            }
        }
        lines.push(compare(
            &format!("matvec_{}", r#type.to_string().to_lowercase()),
            (|| {
                let (out, weights, input) = (
                    Buffer::new(context, 4 * rows)?,
                    Buffer::from_bytes(context, &w)?,
                    gpu.floats(&x)?,
                );
                k.multiply(out.at(0), r#type, weights.at(0), input.at(0), rows, columns)?;
                gpu.read(&out, rows)
            })(),
            want,
        )?);
        // A token at a time, Q4_K's products take the one-token kernel in
        // place of the batched one, so they must agree bit for bit.
        if r#type == Type::Q4_K {
            let (one, batched) = (|| {
                let (out, weights, input) = (
                    Buffer::new(context, 4 * rows)?,
                    Buffer::from_bytes(context, &w)?,
                    gpu.floats(&x)?,
                );
                k.multiply(out.at(0), r#type, weights.at(0), input.at(0), rows, columns)?;
                let one = gpu.read(&out, rows)?;
                k.multiply_batch(
                    out.at(0),
                    r#type,
                    weights.at(0),
                    input.at(0),
                    rows,
                    columns,
                    1,
                )?;
                Ok((one, gpu.read(&out, rows)?))
            })()
            .map_err(|err: cuda::Error| {
                format!("matvec_q4_k against matmul_q4_k: the GPU: {err}")
            })?;
            if one
                .iter()
                .map(|v| v.to_bits())
                .ne(batched.iter().map(|v| v.to_bits()))
            {
                return Err(
                    "matvec_q4_k gives other bits than matmul_q4_k for one token".to_owned(),
                );
            }
            lines.push("matvec_q4_k: the same bits as matmul_q4_k for one token".to_owned());
            // Three matrices in one launch, as one at a time: these rows,
            // the first 20 of them, and these rows again.
            let parts = [rows, 20, rows];
            let (apart, together) = (|| {
                let (weights, input) = (Buffer::from_bytes(context, &w)?, gpu.floats(&x)?);
                let outs = [
                    Buffer::new(context, 4 * rows)?,
                    Buffer::new(context, 4 * rows)?,
                    Buffer::new(context, 4 * rows)?,
                ];
                let mut apart = Vec::new();
                for (out, &n) in outs.iter().zip(&parts) {
                    k.multiply(out.at(0), r#type, weights.at(0), input.at(0), n, columns)?;
                    apart.extend(gpu.read(out, n)?);
                }
                let three: Vec<(u64, u64, usize)> = outs
                    .iter()
                    .zip(&parts)
                    .map(|(out, &n)| (out.at(0), weights.at(0), n))
                    .collect();
                k.multiply_three(&three, input.at(0), columns)?;
                let mut together = Vec::new();
                for (out, &n) in outs.iter().zip(&parts) {
                    together.extend(gpu.read(out, n)?);
                }
                Ok((apart, together))
            })()
            .map_err(|err: cuda::Error| format!("matvec_q4_k_three: the GPU: {err}"))?;
            if apart
                .iter()
                .map(|v| v.to_bits())
                .ne(together.iter().map(|v| v.to_bits()))
            {
                return Err("matvec_q4_k_three gives other bits than matvec_q4_k".to_owned());
            }
            lines.push("matvec_q4_k_three: the same bits as matvec_q4_k".to_owned());
        }
        // Q6_K's, for the record: whether its two kernels agree bit for bit.
        if r#type == Type::Q6_K {
            let (one, batched) = (|| {
                let (out, weights, input) = (
                    Buffer::new(context, 4 * rows)?,
                    Buffer::from_bytes(context, &w)?,
                    gpu.floats(&x)?,
                );
                k.multiply(out.at(0), r#type, weights.at(0), input.at(0), rows, columns)?;
                let one = gpu.read(&out, rows)?;
                k.multiply_batch(
                    out.at(0),
                    r#type,
                    weights.at(0),
                    input.at(0),
                    rows,
                    columns,
                    1,
                )?;
                Ok((one, gpu.read(&out, rows)?))
            })()
            .map_err(|err: cuda::Error| {
                format!("matvec_q6_k against matmul_q6_k: the GPU: {err}")
            })?;
            let same = one
                .iter()
                .map(|v| v.to_bits())
                .eq(batched.iter().map(|v| v.to_bits()));
            lines.push(format!(
                "matvec_q6_k: {} bits as matmul_q6_k for one token",
                if same { "the same" } else { "other" }
            ));
        }
        // The same rows as a mixture's experts: expert 1 is these rows,
        // expert 0 others, and three slots, two inputs (two slots each of
        // the first), choosing 1, 0, 1. Each slot is its expert's product
        // with its input, as the CPU gives it.
        let mut other = random.bytes(rows * row);
        for &(block, at, bits) in scales {
            for start in (0..other.len()).step_by(block) {
                other[start + at..start + at + 2].copy_from_slice(&u16::to_le_bytes(bits));
            }
        }
        let mut both = other.clone();
        both.extend_from_slice(&w);
        let y = random.floats(columns, 1.0);
        let mut product = |weights: &[u8], x: &[f32]| -> Vec<f32> {
            weights
                .chunks_exact(row)
                .map(|bytes| {
                    r#type
                        .dequantize(bytes, &mut dequantized)
                        .expect("whole blocks");
                    dequantized
                        .iter()
                        .zip(x)
                        .map(|(w, x)| (*w as f64) * (*x as f64))
                        .sum::<f64>() as f32
                })
                .collect()
        };
        let mut want = product(&w, &x);
        want.extend(product(&other, &x));
        want.extend(product(&w, &y));
        let mut inputs = x.clone();
        inputs.extend_from_slice(&y);
        lines.push(compare(
            &format!("matvec_{}_experts", r#type.to_string().to_lowercase()),
            (|| {
                let (out, weights, input, ids) = (
                    Buffer::new(context, 4 * 3 * rows)?,
                    Buffer::from_bytes(context, &both)?,
                    gpu.floats(&inputs)?,
                    Buffer::from_bytes(context, &[1u32, 0, 1].map(u32::to_le_bytes).concat())?,
                );
                k.multiply_experts(
                    out.at(0),
                    r#type,
                    weights.at(0),
                    input.at(0),
                    (rows, columns),
                    (ids.at(0), w.len(), 2, 4 * columns),
                    3,
                )?;
                gpu.read(&out, 3 * rows)
            })(),
            want,
        )?);
        if r#type == Type::Q8_0 {
            lines.extend(fused_q8_0(
                context,
                k,
                (rows, columns),
                &both,
                w.len(),
                &mut random,
            )?);
        }
        if matches!(r#type, Type::Q4_K | Type::Q6_K) {
            lines.extend(fused(
                context,
                k,
                r#type,
                (rows, columns),
                &both,
                w.len(),
                &mut random,
            )?);
        }
    }

    // route, a mixture's router: three tokens of 128 scores, eight chosen
    // and renormalized, as `transformer::route` chooses them.
    let (count, used, tokens) = (128, 8, 3);
    let scores = random.floats(tokens * count, 4.0);
    let mut want = Vec::new();
    for t in 0..tokens {
        let mut these = scores[t * count..][..count].to_vec();
        for (expert, weight) in transformer::route(&mut these, used, true) {
            want.push(expert as f32);
            want.push(weight);
        }
    }
    lines.push(compare(
        "route",
        (|| {
            let (ids, weights, input) = (
                Buffer::new(context, 4 * tokens * used)?,
                Buffer::new(context, 4 * tokens * used)?,
                gpu.floats(&scores)?,
            );
            k.route(
                ids.at(0),
                weights.at(0),
                input.at(0),
                count,
                used,
                true,
                tokens,
            )?;
            let mut chosen = vec![0u8; 4 * tokens * used];
            ids.read(0, &mut chosen)?;
            let weights = gpu.read(&weights, tokens * used)?;
            Ok(chosen
                .chunks_exact(4)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32)
                .zip(weights)
                .flat_map(|(id, weight)| [id, weight])
                .collect())
        })(),
        want,
    )?);

    // attention: three tokens of four query heads of 64 sharing two key
    // and value heads, the first over 35 positions, the last over 37, keys
    // and values in f16, as the cache keeps them.
    let (heads, group, positions, tokens) = (4, 2, 37, 3);
    let kv = heads / group * head;
    let q = random.floats(tokens * heads * head, 1.0);
    let halves = |n: usize, random: &mut Random| -> (Vec<u8>, Vec<f32>) {
        let bits: Vec<u16> = random
            .floats(n, 1.0)
            .iter()
            .map(|&v| gguf::to_half(v))
            .collect();
        let bytes = bits.iter().flat_map(|b| b.to_le_bytes()).collect();
        (bytes, bits.into_iter().map(gguf::half).collect())
    };
    let (key_bytes, keys) = halves(positions * kv, &mut random);
    let (value_bytes, values) = halves(positions * kv, &mut random);
    let mut want = vec![0.0; tokens * heads * head];
    for (token, h) in (0..tokens).flat_map(|t| (0..heads).map(move |h| (t, h))) {
        let offset = (h / group) * head;
        let row = (token * heads + h) * head;
        let scores: Vec<f32> = (0..positions - tokens + 1 + token)
            .map(|t| {
                let key = &keys[t * kv + offset..][..head];
                q[row..][..head]
                    .iter()
                    .zip(key)
                    .map(|(a, b)| a * b)
                    .sum::<f32>()
                    / (head as f32).sqrt()
            })
            .collect();
        let largest = scores.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let exponents: Vec<f32> = scores.iter().map(|s| (s - largest).exp()).collect();
        let sum: f32 = exponents.iter().sum();
        for (t, e) in exponents.iter().enumerate() {
            for i in 0..head {
                want[row + i] += e / sum * values[t * kv + offset + i];
            }
        }
    }
    lines.push(compare(
        "attention",
        (|| {
            let out = Buffer::new(context, 4 * tokens * heads * head)?;
            let q = gpu.floats(&q)?;
            let keys = Buffer::from_bytes(context, &key_bytes)?;
            let values = Buffer::from_bytes(context, &value_bytes)?;
            k.attention(
                out.at(0),
                q.at(0),
                keys.at(0),
                values.at(0),
                heads,
                positions - tokens + 1,
                head,
                kv,
                group,
                tokens,
            )?;
            gpu.read(&out, tokens * heads * head)
        })(),
        want.clone(),
    )?);
    lines.push(compare(
        "attention_batch",
        (|| {
            let out = Buffer::new(context, 4 * tokens * heads * head)?;
            let q = gpu.floats(&q)?;
            let keys = Buffer::from_bytes(context, &key_bytes)?;
            let values = Buffer::from_bytes(context, &value_bytes)?;
            k.attention_batch(
                out.at(0),
                q.at(0),
                keys.at(0),
                values.at(0),
                heads,
                positions - tokens + 1,
                head,
                kv,
                group,
                tokens,
            )?;
            gpu.read(&out, tokens * heads * head)
        })(),
        want,
    )?);
    // attention_one, a token alone, against attention_batch for it, bit
    // for bit, over 300 positions: more than its warps take at a time.
    let positions = 300;
    let q = random.floats(heads * head, 1.0);
    let (key_bytes, _) = halves(positions * kv, &mut random);
    let (value_bytes, _) = halves(positions * kv, &mut random);
    let (batch, one) = (|| {
        let q = gpu.floats(&q)?;
        let keys = Buffer::from_bytes(context, &key_bytes)?;
        let values = Buffer::from_bytes(context, &value_bytes)?;
        let mut outs = Vec::new();
        for function in [k.attention_batch, k.attention_one] {
            let out = Buffer::new(context, 4 * heads * head)?;
            let shape = (heads, positions, head, kv, group, 1);
            k.attend(
                function,
                out.at(0),
                q.at(0),
                keys.at(0),
                values.at(0),
                shape,
            )?;
            outs.push(gpu.read(&out, heads * head)?);
        }
        Ok((outs.remove(0), outs.remove(0)))
    })()
    .map_err(|err: cuda::Error| format!("attention_one: the GPU: {err}"))?;
    let bits = |v: &[f32]| v.iter().map(|f| f.to_bits()).collect::<Vec<u32>>();
    if bits(&batch) != bits(&one) {
        return Err("attention_one gives other bits than attention_batch for a token".to_owned());
    }
    lines.push("attention_one: the same bits as attention_batch for a token".to_owned());

    Ok(lines)
}

/// Runs the model `length` bytes at `offset` in `device` on the GPU and on
/// the CPU, `tokens` tokens, each the CPU's likeliest after the last, and
/// compares their logits at each, giving a line for each.
pub fn model(
    context: &Context,
    cubin: &[u8],
    device: &str,
    offset: u64,
    length: u64,
    tokens: usize,
) -> Result<Vec<String>, String> {
    let (mut source, header) = Source::open(&[(device.to_owned(), offset, length)])?;
    if nemochonk::is(&header) {
        let layout = nemochonk::Layout::read(&header, source.length).map_err(|e| e.to_string())?;
        let tokens = tokens.min(layout.context);
        let kernels = Kernels::load(context, cubin).map_err(|e| e.to_string())?;
        let backend = crate::nano::Device::load(context, kernels, &layout, &mut source, tokens)?;
        let mut model =
            nemochonk::Model::new(layout, backend, tokens).map_err(|e| e.to_string())?;
        return check_nano(&mut model, &mut source, &header, tokens);
    }
    let file = source
        .read(0, source.length)
        .map_err(|err| format!("reading the model from {device}: {err}"))?;
    let first = header
        .get("tokenizer.ggml.bos_token_id")
        .and_then(|v| v.as_u64())
        .unwrap_or(1) as u32;
    let mut cpu = Transformer::new(&header, file, tokens).map_err(|err| err.to_string())?;
    let mut gpu = Model::load(context, cubin, device, &[(offset, length)], tokens as u32)?;
    let tokens = tokens.min(cpu.config.context);

    let mut lines = Vec::new();
    let mut token = first;
    let mut worst = 0f32;
    let (mut sequence, mut last) = (Vec::new(), Vec::new());
    for position in 0..tokens {
        sequence.push(token);
        let want = cpu.forward(token, position).to_vec();
        let got = gpu.forward(token, position as u32, &mut Stopwatch::default())?;
        let error = error(got, &want);
        worst = worst.max(error);
        let (likeliest, gpu_likeliest) = (argmax(&want), argmax(got));
        lines.push(format!(
            "position {position}, token {token}: off by {error:e}; likeliest next {likeliest}{}",
            if gpu_likeliest == likeliest {
                String::new()
            } else {
                format!(", the GPU's {gpu_likeliest}")
            }
        ));
        token = likeliest;
        last = want;
    }
    // The same tokens again as one prefill, on a fresh copy: its logits
    // must be the last token's above.
    if !sequence.is_empty() {
        let mut fresh = Model::load(context, cubin, device, &[(offset, length)], tokens as u32)?;
        let got = fresh.prefill(&sequence, 0, &mut Stopwatch::default())?;
        let error = error(got, &last);
        worst = worst.max(error);
        lines.push(format!(
            "a prefill of {} tokens: off by {error:e}",
            sequence.len()
        ));
    }
    if worst > LOGITS {
        return Err(format!(
            "{}\nthe GPU's logits are wrong: off by up to {worst:e} of the largest",
            lines.join("\n")
        ));
    }
    Ok(lines)
}

/// Read each selected expert from the original parts. A second full
/// copy of the file would compete with the GPU for the same memory.
struct Reference<'a> {
    source: &'a mut Source,
    pool: transformer::Pool,
}

impl nemochonk::Backend for Reference<'_> {
    type History = ();
    type Memory = ();
    fn read(&mut self, m: &transformer::Matrix) -> std::io::Result<Vec<u8>> {
        self.source.read(m.bytes.start as u64, m.bytes.len())
    }

    fn product(&mut self, m: &transformer::Matrix, x: &[f32]) -> std::io::Result<Vec<f32>> {
        let bytes = self.read(m)?;
        Ok(nemochonk::multiply(&self.pool, m, x, bytes))
    }
}

/// Feed both decoders the CPU's greedy prefix, then rewind and replay
/// it as a single prefill. The load check leaves no prompt in the seat.
pub fn check_nano(
    model: &mut nemochonk::Model<crate::nano::Device>,
    source: &mut Source,
    header: &gguf::Header,
    tokens: usize,
) -> Result<Vec<String>, String> {
    if tokens == 0 || tokens > model.context() {
        return Err("the Nano check needs a nonempty prefix within context".into());
    }
    let layout = nemochonk::Layout::read(header, source.length).map_err(|e| e.to_string())?;
    let mut token = header
        .get("tokenizer.ggml.bos_token_id")
        .and_then(gguf::Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&t| (t as usize) < layout.vocabulary)
        .ok_or("the Nano check needs a valid beginning-of-sequence token")?;
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let reference = Reference {
        source,
        pool: transformer::Pool::new(threads),
    };
    let mut cpu = nemochonk::Decoder::new(layout, reference);
    let mut lines = Vec::new();
    let mut prefix = Vec::new();
    let mut expected = Vec::new();
    let mut compare = |step: String, got: &[f32], want: &[f32]| -> Result<(), String> {
        if got.len() != want.len()
            || want.is_empty()
            || !want.iter().chain(got).all(|value| value.is_finite())
        {
            return Err(format!("{step}: incomplete or non-finite Nano logits"));
        }
        let difference = error(got, want);
        if got != want {
            return Err(format!(
                "{step}: Nano logits off by {difference:e} of the largest"
            ));
        }
        lines.push(format!(
            "{step}: off by {difference:e}, CPU winner {}, GPU winner {}",
            argmax(want),
            argmax(got)
        ));
        Ok(())
    };
    for position in 0..tokens {
        prefix.push(token);
        expected = cpu
            .step(token)
            .map_err(|e| format!("CPU position {position}: {e}"))?;
        let got = model
            .prefill(&[token], position)
            .map_err(|e| format!("GPU position {position}: {e}"))?;
        compare(
            format!("position {position}, token {token}"),
            got,
            &expected,
        )?;
        token = argmax(&expected);
    }
    let got = model
        .prefill(&prefix, 0)
        .map_err(|e| format!("GPU prefill: {e}"))?;
    compare(format!("prefill of {tokens} tokens"), got, &expected)?;
    model.reset();
    Ok(lines)
}

/// The hybrid's (Qwen4's) kernels against the CPU, apart from the rest:
/// if they don't hold, only hybrid models are refused.
pub fn hybrid_kernels(context: &Context, k: &Kernels) -> Result<Vec<String>, String> {
    hybrid::kernels(context, k, &mut Random(0x4859_4252_4944))
}
