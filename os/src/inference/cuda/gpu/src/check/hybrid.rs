// SPDX-License-Identifier: MPL-2.0

//! The hybrid's kernels (Qwen4's) against the CPU's arithmetic, on
//! made-up inputs, as `transformer::hybrid` computes each step.

use cuda::{Buffer, Context};
use gguf::Type;

use super::{Gpu, KERNEL, Random, error};
use crate::model::Kernels;

fn sigmoid(x: f32) -> f32 {
    1.0 / (1.0 + (-x).exp())
}

fn silu(x: f32) -> f32 {
    x * sigmoid(x)
}

fn softplus(x: f32) -> f32 {
    if x > 20.0 { x } else { x.exp().ln_1p() }
}

fn rms_norm(x: &[f32], w: &[f32], epsilon: f32) -> Vec<f32> {
    let scale = 1.0 / (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32 + epsilon).sqrt();
    x.iter().zip(w).map(|(x, w)| x * scale * w).collect()
}

/// Each kernel's line, or which went wrong.
pub fn kernels(context: &Context, k: &Kernels, random: &mut Random) -> Result<Vec<String>, String> {
    let gpu = Gpu(context);
    let h = &k.hybrid;
    let mut lines = Vec::new();
    let check = |name: &str, got: cuda::Result<Vec<f32>>, want: Vec<f32>| {
        let got = got.map_err(|err| format!("{name}: the GPU: {err}"))?;
        let error = error(&got, &want);
        if error > KERNEL {
            // Where it's furthest off, and what each side gave there.
            let (at, (g, c)) = got
                .iter()
                .zip(&want)
                .enumerate()
                .max_by(|(_, (a, b)), (_, (c, d))| (*a - *b).abs().total_cmp(&(*c - *d).abs()))
                .map(|(i, (g, c))| (i, (*g, *c)))
                .unwrap_or((0, (0.0, 0.0)));
            let first = |v: &[f32]| {
                v.iter()
                    .take(4)
                    .map(|f| format!("{f}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            };
            return Err(format!(
                "{name} is wrong: off by {error:e} of its largest value, most at {at} of {}: the GPU's {g}, the CPU's {c}; the first four the GPU's {}, the CPU's {}",
                want.len(),
                first(&got),
                first(&want)
            ));
        }
        Ok::<String, String>(format!("{name}: off by {error:e}"))
    };
    // Every check runs, and each that fails is said.
    let mut failed = Vec::new();
    let record = |lines: &mut Vec<String>,
                  failed: &mut Vec<String>,
                  line: Result<String, String>| {
        match line {
            Ok(line) => lines.push(line),
            Err(why) => failed.push(why),
        }
    };
    let (e, streams) = (96, 4);

    // scale_silu: 20 values, averaged over 4, silu on the first 16.
    let x = random.floats(20, 4.0);
    let want = x
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let v = v / 4.0;
            if i < 16 { silu(v) } else { v }
        })
        .collect();
    record(
        &mut lines,
        &mut failed,
        check(
            "scale_silu",
            (|| {
                let b = gpu.floats(&x)?;
                h.scale_silu(b.at(0), 20, 16, 4.0)?;
                gpu.read(&b, 20)
            })(),
            want,
        ),
    );

    // hc_mix and hc_combine, four streams of 96.
    let normed = random.floats(streams * e, 2.0);
    let gate = random.floats(streams * e, 3.0);
    let want = (0..e)
        .map(|i| {
            let mut m = 0.0;
            for s in 0..streams {
                let v = normed[s * e + i] * sigmoid(gate[s * e + i]);
                m = if s == 0 { v } else { m + v };
            }
            m / streams as f32
        })
        .collect();
    record(
        &mut lines,
        &mut failed,
        check(
            "hc_mix",
            (|| {
                let (out, n, g) = (
                    Buffer::new(context, 4 * e)?,
                    gpu.floats(&normed)?,
                    gpu.floats(&gate)?,
                );
                h.hc_mix(out.at(0), n.at(0), g.at(0), (e, streams), 1)?;
                gpu.read(&out, e)
            })(),
            want,
        ),
    );
    let out = random.floats(e, 2.0);
    let inject = random.floats(streams, 2.0);
    let want = (0..streams * e)
        .map(|i| normed[i] + out[i % e] * 2.0 * sigmoid(inject[i / e]))
        .collect();
    record(
        &mut lines,
        &mut failed,
        check(
            "hc_combine",
            (|| {
                let (r, o, j) = (
                    gpu.floats(&normed)?,
                    gpu.floats(&out)?,
                    gpu.floats(&inject)?,
                );
                h.hc_combine(r.at(0), o.at(0), j.at(0), (e, streams), 1)?;
                gpu.read(&r, streams * e)
            })(),
            want,
        ),
    );

    // sigmoid_mul and add_gated.
    let (a, b) = (random.floats(e, 2.0), random.floats(e, 3.0));
    record(
        &mut lines,
        &mut failed,
        check(
            "sigmoid_mul",
            (|| {
                let (x, g) = (gpu.floats(&a)?, gpu.floats(&b)?);
                h.sigmoid_mul(x.at(0), g.at(0), e)?;
                gpu.read(&x, e)
            })(),
            a.iter().zip(&b).map(|(x, g)| x * sigmoid(*g)).collect(),
        ),
    );
    let g = random.float(3.0);
    record(
        &mut lines,
        &mut failed,
        check(
            "add_gated",
            (|| {
                let (x, y, s) = (gpu.floats(&a)?, gpu.floats(&b)?, gpu.floats(&[g])?);
                h.add_gated(x.at(0), y.at(0), s.at(0), e, 1)?;
                gpu.read(&x, e)
            })(),
            a.iter().zip(&b).map(|(x, y)| x + y * sigmoid(g)).collect(),
        ),
    );

    // conv_silu: 70 channels, 4 taps; out, then the state it leaves.
    let (channels, kernel) = (70, 4);
    let state = random.floats((kernel - 1) * channels, 2.0);
    let input = random.floats(channels, 2.0);
    let taps = random.floats(kernel * channels, 1.0);
    let mut want: Vec<f32> = (0..channels)
        .map(|c| {
            let mut sum = 0.0;
            for k in 0..kernel {
                let column = if k < kernel - 1 {
                    state[k * channels + c]
                } else {
                    input[c]
                };
                sum += column * taps[k + kernel * c];
            }
            silu(sum)
        })
        .collect();
    want.extend(&state[channels..]);
    want.extend(&input);
    record(
        &mut lines,
        &mut failed,
        check(
            "conv_silu",
            (|| {
                let (out, st, i, t) = (
                    Buffer::new(context, 4 * channels)?,
                    gpu.floats(&state)?,
                    gpu.floats(&input)?,
                    gpu.floats(&taps)?,
                );
                h.conv_silu(
                    out.at(0),
                    (st.at(0), i.at(0)),
                    t.at(0),
                    (channels, kernel),
                    1,
                )?;
                let mut got = gpu.read(&out, channels)?;
                got.extend(gpu.read(&st, (kernel - 1) * channels)?);
                Ok(got)
            })(),
            want,
        ),
    );

    // l2_heads: three heads of 128.
    let (width, epsilon) = (128, 1e-6);
    let x = random.floats(3 * width, 2.0);
    let want = x
        .chunks(width)
        .flat_map(|head| {
            let scale = 1.0 / (head.iter().map(|v| v * v).sum::<f32>() + epsilon).sqrt();
            head.iter().map(move |v| v * scale).collect::<Vec<_>>()
        })
        .collect();
    record(
        &mut lines,
        &mut failed,
        check(
            "l2_heads",
            (|| {
                let b = gpu.floats(&x)?;
                h.l2_heads(b.at(0), (width, 3), epsilon, (1, 0))?;
                gpu.read(&b, 3 * width)
            })(),
            want,
        ),
    );

    // delta_step: 2 key heads, 4 value heads of 64, from a state.
    let (width, k_heads, v_heads) = (64, 2, 4);
    let q = random.floats(k_heads * width, 0.2);
    let kk = random.floats(k_heads * width, 0.2);
    let v = random.floats(v_heads * width, 1.0);
    let ba = random.floats(2 * v_heads, 2.0);
    let dt = random.floats(v_heads, 1.0);
    let a: Vec<f32> = (0..v_heads)
        .map(|_| -random.float(1.0).abs() - 0.1)
        .collect();
    let state = random.floats(v_heads * width * width, 1.0);
    let scale = 1.0 / (width as f32).sqrt();
    let mut m = state.clone();
    let mut want = vec![0.0; v_heads * width];
    for hd in 0..v_heads {
        let kh = hd % k_heads;
        let (qh, kh) = (&q[kh * width..][..width], &kk[kh * width..][..width]);
        let beta = sigmoid(ba[hd]);
        let decay = (softplus(ba[v_heads + hd] + dt[hd]) * a[hd]).exp();
        let head = &mut m[hd * width * width..][..width * width];
        for value in head.iter_mut() {
            *value *= decay;
        }
        for (j, row) in head.chunks_exact_mut(width).enumerate() {
            let sum: f32 = row.iter().zip(kh).map(|(m, k)| m * k).sum();
            let delta = (v[hd * width + j] - sum) * beta;
            for (m, k) in row.iter_mut().zip(kh) {
                *m += delta * k;
            }
            want[hd * width + j] = row.iter().zip(qh).map(|(m, q)| m * q).sum::<f32>() * scale;
        }
    }
    want.extend(&m);
    record(
        &mut lines,
        &mut failed,
        check(
            "delta_step",
            (|| {
                let (out, st) = (
                    Buffer::new(context, 4 * v_heads * width)?,
                    gpu.floats(&state)?,
                );
                let (qb, kb, vb) = (gpu.floats(&q)?, gpu.floats(&kk)?, gpu.floats(&v)?);
                let (bab, dtb, ab) = (gpu.floats(&ba)?, gpu.floats(&dt)?, gpu.floats(&a)?);
                h.delta_step(
                    out.at(0),
                    st.at(0),
                    (qb.at(0), kb.at(0), vb.at(0)),
                    (bab.at(0), dtb.at(0), ab.at(0)),
                    width,
                    (k_heads, v_heads),
                    scale,
                    (1, 0, 0),
                )?;
                let mut got = gpu.read(&out, v_heads * width)?;
                got.extend(gpu.read(&st, v_heads * width * width)?);
                Ok(got)
            })(),
            want,
        ),
    );

    // rows_q8_0: three rows of a table of 10 rows of 64.
    let width = 64;
    let row_bytes = width / 32 * 34;
    let mut table = random.bytes(10 * row_bytes);
    for block in table.chunks_exact_mut(34) {
        block[..2].copy_from_slice(&0x211fu16.to_le_bytes());
    }
    let ids = [7u32, 2, 7];
    let mut want = Vec::new();
    let mut row = vec![0.0; width];
    for &id in &ids {
        Type::Q8_0
            .dequantize(&table[id as usize * row_bytes..][..row_bytes], &mut row)
            .expect("whole blocks");
        want.extend(&row);
    }
    record(
        &mut lines,
        &mut failed,
        check(
            "rows_q8_0",
            (|| {
                let (out, t, i) = (
                    Buffer::new(context, 4 * 3 * width)?,
                    Buffer::from_bytes(context, &table)?,
                    Buffer::from_bytes(context, &ids.map(u32::to_le_bytes).concat())?,
                );
                h.rows_q8_0(out.at(0), t.at(0), i.at(0), width, 3)?;
                gpu.read(&out, 3 * width)
            })(),
            want,
        ),
    );

    // rms_norm_rows: four streams, each its own weights.
    let weights = random.floats(streams * e, 2.0);
    let want = normed
        .chunks(e)
        .zip(weights.chunks(e))
        .flat_map(|(x, w)| rms_norm(x, w, epsilon))
        .collect();
    record(
        &mut lines,
        &mut failed,
        check(
            "rms_norm_rows",
            (|| {
                let (out, x, w) = (
                    Buffer::new(context, 4 * streams * e)?,
                    gpu.floats(&normed)?,
                    gpu.floats(&weights)?,
                );
                h.rms_norm_rows(out.at(0), x.at(0), w.at(0), (e, streams), epsilon, 1)?;
                gpu.read(&out, streams * e)
            })(),
            want,
        ),
    );

    // split_halves: three heads of 32, each with its gate.
    let (head, heads) = (32, 3);
    let both = random.floats(2 * heads * head, 2.0);
    let mut want = Vec::new();
    for half in 0..2 {
        for hd in 0..heads {
            want.extend(&both[(2 * hd + half) * head..][..head]);
        }
    }
    record(
        &mut lines,
        &mut failed,
        check(
            "split_halves",
            (|| {
                let (qa, gb, x) = (
                    Buffer::new(context, 4 * heads * head)?,
                    Buffer::new(context, 4 * heads * head)?,
                    gpu.floats(&both)?,
                );
                h.split_halves((qa.at(0), gb.at(0)), x.at(0), head, heads * head)?;
                let mut got = gpu.read(&qa, heads * head)?;
                got.extend(gpu.read(&gb, heads * head)?);
                Ok(got)
            })(),
            want,
        ),
    );

    // block_mean, block_scores, top_blocks and attention_kept: 10 blocks
    // of 4 whole, and 2 positions past them; the indexer's 3 heads of 64.
    let (block, whole, iw, ih) = (4, 10, 64, 3);
    let raw = random.floats(block * iw, 2.0);
    let want = (0..iw)
        .map(|i| (0..block).map(|t| raw[t * iw + i]).sum::<f32>() / block as f32)
        .collect();
    record(
        &mut lines,
        &mut failed,
        check(
            "block_mean",
            (|| {
                let (out, r) = (Buffer::new(context, 4 * iw)?, gpu.floats(&raw)?);
                h.block_mean(out.at(0), r.at(0), iw, block)?;
                gpu.read(&out, iw)
            })(),
            want,
        ),
    );
    let iq = random.floats(ih * iw, 1.0);
    let pooled = random.floats(whole * iw, 1.0);
    let iscale = 1.0 / (iw as f32).sqrt();
    let scores: Vec<f32> = (0..whole)
        .map(|b| {
            iq.chunks(iw)
                .map(|q| {
                    q.iter()
                        .zip(&pooled[b * iw..][..iw])
                        .map(|(q, k)| q * k)
                        .sum::<f32>()
                        .max(0.0)
                        * iscale
                })
                .sum()
        })
        .collect();
    record(
        &mut lines,
        &mut failed,
        check(
            "block_scores",
            (|| {
                let (out, qb, pb) = (
                    Buffer::new(context, 4 * whole)?,
                    gpu.floats(&iq)?,
                    gpu.floats(&pooled)?,
                );
                h.block_scores(out.at(0), qb.at(0), pb.at(0), iw, ih, whole, iscale)?;
                gpu.read(&out, whole)
            })(),
            scores.clone(),
        ),
    );
    // Ties among the scores: equal ones pick the lower index.
    let mut tied = scores.clone();
    tied[6] = tied[2];
    let keep = 4;
    let mut picked: Vec<usize> = (0..whole).collect();
    picked.sort_by(|&a, &b| tied[b].total_cmp(&tied[a]).then(a.cmp(&b)));
    picked.truncate(keep);
    let mask: Vec<u32> = (0..whole).map(|b| u32::from(picked.contains(&b))).collect();
    let got = (|| {
        let (out, s) = (Buffer::new(context, 4 * whole)?, gpu.floats(&tied)?);
        h.top_blocks(out.at(0), s.at(0), whole, keep)?;
        let mut bytes = vec![0; 4 * whole];
        out.read(0, &mut bytes)?;
        Ok(bytes)
    })()
    .map_err(|err: cuda::Error| format!("top_blocks: the GPU: {err}"))?;
    let got: Vec<u32> = got
        .chunks_exact(4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        .collect();
    if got == mask {
        lines.push("top_blocks: the same blocks as the CPU".to_owned());
    } else {
        failed.push(format!(
            "top_blocks picks other blocks than the CPU: {got:?}, not {mask:?}"
        ));
    }

    // attention_kept: 4 query heads of 64 over 2 key heads, the kept
    // blocks and 2 positions past them.
    let (heads, head, kv_heads) = (4, 64, 2);
    let kv = kv_heads * head;
    let positions = whole * block + 2;
    let q = random.floats(heads * head, 1.0);
    let halves = |n: usize, random: &mut Random| -> (Vec<u8>, Vec<f32>) {
        let bits: Vec<u16> = random
            .floats(n, 1.0)
            .iter()
            .map(|&v| gguf::to_half(v))
            .collect();
        (
            bits.iter().flat_map(|b| b.to_le_bytes()).collect(),
            bits.into_iter().map(gguf::half).collect(),
        )
    };
    let (key_bytes, keys) = halves(positions * kv, random);
    let (value_bytes, values) = halves(positions * kv, random);
    let cells: Vec<usize> = (0..positions)
        .filter(|&p| p >= whole * block || mask[p / block] != 0)
        .collect();
    let mut want = vec![0.0; heads * head];
    let scale = 1.0 / (head as f32).sqrt();
    for hd in 0..heads {
        let offset = (hd / (heads / kv_heads)) * head;
        let qh = &q[hd * head..][..head];
        let mut s: Vec<f32> = cells
            .iter()
            .map(|&t| {
                qh.iter()
                    .zip(&keys[t * kv + offset..][..head])
                    .map(|(a, b)| a * b)
                    .sum::<f32>()
                    * scale
            })
            .collect();
        let largest = s.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let sum: f32 = s
            .iter_mut()
            .map(|v| {
                *v = (*v - largest).exp();
                *v
            })
            .sum();
        for (w, &t) in s.iter().zip(&cells) {
            for i in 0..head {
                want[hd * head + i] += w / sum * values[t * kv + offset + i];
            }
        }
    }
    let mask_bytes: Vec<u8> = mask.iter().flat_map(|m| m.to_le_bytes()).collect();
    record(
        &mut lines,
        &mut failed,
        check(
            "attention_kept",
            (|| {
                let (out, qb, kb, vb, mb) = (
                    Buffer::new(context, 4 * heads * head)?,
                    gpu.floats(&q)?,
                    Buffer::from_bytes(context, &key_bytes)?,
                    Buffer::from_bytes(context, &value_bytes)?,
                    Buffer::from_bytes(context, &mask_bytes)?,
                );
                let scores = Buffer::new(context, 4 * heads * positions)?;
                h.attention_kept(
                    out.at(0),
                    qb.at(0),
                    (kb.at(0), vb.at(0), mb.at(0)),
                    (positions, whole, block),
                    (heads, head, kv, heads / kv_heads),
                    scores.at(0),
                )?;
                gpu.read(&out, heads * head)
            })(),
            want,
        ),
    );

    // Exercise a long context on the actual device. A small attention
    // test can pass even when a later token would exhaust shared memory.
    // Exercise the last position the driver grants to this kernel, even
    // when the model chosen later only uses a fraction of that space.
    let positions = h
        .attention_capacity(context, usize::MAX)
        .map_err(|err| format!("attention_kept capacity: {err}"))?;
    if positions == 0 {
        return Err("attention_kept has no room for even one score".to_owned());
    }
    record(
        &mut lines,
        &mut failed,
        check(
            &format!("attention_kept over {positions} positions"),
            (|| {
                // One head, all scores equal. Only the very last value
                // is one, so every output dimension must equal 1 / N.
                let out = Buffer::new(context, 4 * 32)?;
                let query = gpu.floats(&[0.0; 32])?;
                let mut rows = vec![0; positions * 32 * 2];
                let keys = Buffer::from_bytes(context, &rows)?;
                for word in rows[(positions - 1) * 32 * 2..].chunks_exact_mut(2) {
                    word.copy_from_slice(&gguf::to_half(1.0).to_le_bytes());
                }
                let values = Buffer::from_bytes(context, &rows)?;
                let scores = Buffer::new(context, 4 * positions)?;
                // All positions lie in a single incomplete block.
                let keep = Buffer::from_bytes(context, &1u32.to_le_bytes())?;
                h.attention_kept(
                    out.at(0),
                    query.at(0),
                    (keys.at(0), values.at(0), keep.at(0)),
                    (positions, 0, positions + 1),
                    (1, 32, 32, 1),
                    scores.at(0),
                )?;
                gpu.read(&out, 32)
            })(),
            vec![1.0 / positions as f32; 32],
        ),
    );

    // ngram_gate and ngram_conv: four streams of 96; 4 taps, 3 apart.
    let key = random.floats(streams * e, 1.0);
    let query = random.floats(streams * e, 1.0);
    let value = random.floats(e, 2.0);
    let gated: Vec<f32> = (0..streams)
        .flat_map(|s| {
            let d = key[s * e..][..e]
                .iter()
                .zip(&query[s * e..][..e])
                .map(|(k, q)| k * q)
                .sum::<f32>()
                / (e as f32).sqrt();
            let sign = if d > 0.0 {
                1.0
            } else if d < 0.0 {
                -1.0
            } else {
                0.0
            };
            let gate = sigmoid(sign * d.abs().max(1e-6).sqrt());
            value.iter().map(move |v| v * gate).collect::<Vec<_>>()
        })
        .collect();
    record(
        &mut lines,
        &mut failed,
        check(
            "ngram_gate",
            (|| {
                let (out, kb, qb, vb) = (
                    Buffer::new(context, 4 * streams * e)?,
                    gpu.floats(&key)?,
                    gpu.floats(&query)?,
                    gpu.floats(&value)?,
                );
                h.ngram_gate(out.at(0), (kb.at(0), qb.at(0), vb.at(0)), e, streams)?;
                gpu.read(&out, streams * e)
            })(),
            gated.clone(),
        ),
    );
    let (n, kernel, dilation) = (streams * e, 4, 3);
    let span = (kernel - 1) * dilation;
    let history = random.floats(span * n, 1.0);
    let normalized = random.floats(n, 1.0);
    let taps = random.floats(kernel * n, 1.0);
    let residual = random.floats(n, 1.0);
    let mut want: Vec<f32> = (0..n)
        .map(|c| {
            let mut sum = 0.0;
            for k in 0..kernel {
                let back = (kernel - 1 - k) * dilation;
                let column = if back == 0 {
                    normalized[c]
                } else {
                    history[(span - back) * n + c]
                };
                sum += taps[k + kernel * c] * column;
            }
            residual[c] + (gated[c] + silu(sum))
        })
        .collect();
    want.extend(&history[n..]);
    want.extend(&normalized);
    record(
        &mut lines,
        &mut failed,
        check(
            "ngram_conv",
            (|| {
                let (r, g, hb, nb, t) = (
                    gpu.floats(&residual)?,
                    gpu.floats(&gated)?,
                    gpu.floats(&history)?,
                    gpu.floats(&normalized)?,
                    gpu.floats(&taps)?,
                );
                h.ngram_conv(
                    r.at(0),
                    g.at(0),
                    (hb.at(0), nb.at(0)),
                    t.at(0),
                    n,
                    kernel,
                    dilation,
                )?;
                let mut got = gpu.read(&r, n)?;
                got.extend(gpu.read(&hb, span * n)?);
                Ok(got)
            })(),
            want,
        ),
    );

    // matvec_bf16: 37 rows of 96, the CPU's sum in column order.
    let (rows, columns) = (37, 96);
    let weights: Vec<u16> = random
        .floats(rows * columns, 1.0)
        .iter()
        .map(|v| (v.to_bits() >> 16) as u16)
        .collect();
    let x = random.floats(columns, 1.0);
    let want = weights
        .chunks(columns)
        .map(|row| {
            row.iter()
                .zip(&x)
                .map(|(w, x)| f32::from_bits(u32::from(*w) << 16) * x)
                .sum::<f32>()
        })
        .collect();
    record(
        &mut lines,
        &mut failed,
        check(
            "matvec_bf16",
            (|| {
                let (out, w, xb) = (
                    Buffer::new(context, 4 * rows)?,
                    Buffer::from_bytes(
                        context,
                        &weights
                            .iter()
                            .flat_map(|w| w.to_le_bytes())
                            .collect::<Vec<u8>>(),
                    )?,
                    gpu.floats(&x)?,
                );
                h.multiply_bf16(out.at(0), w.at(0), xb.at(0), rows, columns)?;
                gpu.read(&out, rows)
            })(),
            want,
        ),
    );

    // route_wide: 256 scores, 8 chosen and renormalized.
    let (count, used) = (256, 8);
    let scores = random.floats(count, 4.0);
    let mut these = scores.clone();
    let want: Vec<f32> = transformer::route(&mut these, used, true)
        .into_iter()
        .flat_map(|(id, weight)| [id as f32, weight])
        .collect();
    record(
        &mut lines,
        &mut failed,
        check(
            "route_wide",
            (|| {
                let (ids, ws, s) = (
                    Buffer::new(context, 4 * used)?,
                    Buffer::new(context, 4 * used)?,
                    gpu.floats(&scores)?,
                );
                h.route_wide((ids.at(0), ws.at(0)), s.at(0), (count, used), true, 1)?;
                let mut bytes = vec![0; 4 * used];
                ids.read(0, &mut bytes)?;
                let weights = gpu.read(&ws, used)?;
                Ok(bytes
                    .chunks_exact(4)
                    .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32)
                    .zip(weights)
                    .flat_map(|(id, weight)| [id, weight])
                    .collect())
            })(),
            want,
        ),
    );

    // heads, turning a part: 2 heads of 64, the first 32 of each turned
    // by halves, normed first.
    let (head, heads, turned) = (64, 2, 32);
    let x = random.floats(heads * head, 2.0);
    let norm = random.floats(head, 2.0);
    let table: Vec<f32> = (0..turned / 2)
        .flat_map(|j| {
            let angle = 0.3 * (j + 1) as f32;
            [angle.cos(), angle.sin()]
        })
        .collect();
    let want = x
        .chunks(head)
        .flat_map(|one| {
            let mut one = rms_norm(one, &norm, epsilon);
            let half = turned / 2;
            for j in 0..half {
                let (cos, sin) = (table[2 * j], table[2 * j + 1]);
                let (a, b) = (one[j], one[j + half]);
                one[j] = a * cos - b * sin;
                one[j + half] = a * sin + b * cos;
            }
            one
        })
        .collect();
    record(
        &mut lines,
        &mut failed,
        check(
            "heads, turning a part",
            (|| {
                let (xb, nb, tb) = (gpu.floats(&x)?, gpu.floats(&norm)?, gpu.floats(&table)?);
                k.heads(
                    (xb.at(0), 0, 0),
                    (nb.at(0), 0),
                    (transformer::Rotation::Halves, tb.at(0)),
                    (0, 0),
                    (head, heads, 0),
                    epsilon,
                    turned,
                )?;
                gpu.read(&xb, heads * head)
            })(),
            want,
        ),
    );

    // Each kernel a prompt's tokens take together: a batch of three gives
    // the same bits as the three a token at a time, state carried in order.
    let same = |name: &str, run: &dyn Fn(bool) -> cuda::Result<Vec<f32>>| {
        let (batched, single) = (run(true), run(false));
        match (batched, single) {
            (Ok(b), Ok(s))
                if b.len() == s.len()
                    && b.iter().zip(&s).all(|(x, y)| x.to_bits() == y.to_bits()) =>
            {
                Ok(format!("{name}, three tokens at once: the same bits"))
            }
            (Ok(_), Ok(_)) => Err(format!(
                "{name}, three tokens at once, isn't three one at a time"
            )),
            (Err(err), _) | (_, Err(err)) => {
                Err(format!("{name}, three tokens at once: the GPU: {err}"))
            }
        }
    };
    let tokens = 3;
    let at = |t: usize, n: usize| 4 * t * n;
    {
        let x = random.floats(tokens * streams * e, 2.0);
        let weights = random.floats(streams * e, 2.0);
        let run = |together: bool| -> cuda::Result<Vec<f32>> {
            let (out, xb, wb) = (
                Buffer::new(context, 4 * x.len())?,
                gpu.floats(&x)?,
                gpu.floats(&weights)?,
            );
            if together {
                h.rms_norm_rows(out.at(0), xb.at(0), wb.at(0), (e, streams), 1e-6, tokens)?;
            } else {
                for t in 0..tokens {
                    let o = at(t, streams * e);
                    h.rms_norm_rows(out.at(o), xb.at(o), wb.at(0), (e, streams), 1e-6, 1)?;
                }
            }
            gpu.read(&out, x.len())
        };
        record(&mut lines, &mut failed, same("rms_norm_rows", &run));
    }
    {
        let normed = random.floats(tokens * streams * e, 2.0);
        let gate = random.floats(tokens * streams * e, 3.0);
        let run = |together: bool| -> cuda::Result<Vec<f32>> {
            let (out, nb, gb) = (
                Buffer::new(context, 4 * tokens * e)?,
                gpu.floats(&normed)?,
                gpu.floats(&gate)?,
            );
            if together {
                h.hc_mix(out.at(0), nb.at(0), gb.at(0), (e, streams), tokens)?;
            } else {
                for t in 0..tokens {
                    let o = at(t, streams * e);
                    h.hc_mix(out.at(at(t, e)), nb.at(o), gb.at(o), (e, streams), 1)?;
                }
            }
            gpu.read(&out, tokens * e)
        };
        record(&mut lines, &mut failed, same("hc_mix", &run));
    }
    {
        let residual = random.floats(tokens * streams * e, 2.0);
        let out = random.floats(tokens * e, 2.0);
        let inject = random.floats(tokens * streams, 2.0);
        let run = |together: bool| -> cuda::Result<Vec<f32>> {
            let (rb, ob, jb) = (
                gpu.floats(&residual)?,
                gpu.floats(&out)?,
                gpu.floats(&inject)?,
            );
            if together {
                h.hc_combine(rb.at(0), ob.at(0), jb.at(0), (e, streams), tokens)?;
            } else {
                for t in 0..tokens {
                    let (r, o, j) = (at(t, streams * e), at(t, e), at(t, streams));
                    h.hc_combine(rb.at(r), ob.at(o), jb.at(j), (e, streams), 1)?;
                }
            }
            gpu.read(&rb, residual.len())
        };
        record(&mut lines, &mut failed, same("hc_combine", &run));
    }
    {
        let (x, y, g) = (
            random.floats(tokens * e, 2.0),
            random.floats(tokens * e, 2.0),
            random.floats(tokens, 3.0),
        );
        let run = |together: bool| -> cuda::Result<Vec<f32>> {
            let (xb, yb, gb) = (gpu.floats(&x)?, gpu.floats(&y)?, gpu.floats(&g)?);
            if together {
                h.add_gated(xb.at(0), yb.at(0), gb.at(0), e, tokens)?;
            } else {
                for t in 0..tokens {
                    h.add_gated(xb.at(at(t, e)), yb.at(at(t, e)), gb.at(at(t, 1)), e, 1)?;
                }
            }
            gpu.read(&xb, x.len())
        };
        record(&mut lines, &mut failed, same("add_gated", &run));
    }
    {
        let (channels, kernel) = (70, 4);
        let state = random.floats((kernel - 1) * channels, 2.0);
        let input = random.floats(tokens * channels, 2.0);
        let taps = random.floats(kernel * channels, 1.0);
        let run = |together: bool| -> cuda::Result<Vec<f32>> {
            let (out, st, ib, tb) = (
                Buffer::new(context, 4 * tokens * channels)?,
                gpu.floats(&state)?,
                gpu.floats(&input)?,
                gpu.floats(&taps)?,
            );
            if together {
                h.conv_silu(
                    out.at(0),
                    (st.at(0), ib.at(0)),
                    tb.at(0),
                    (channels, kernel),
                    tokens,
                )?;
            } else {
                for t in 0..tokens {
                    let o = at(t, channels);
                    h.conv_silu(
                        out.at(o),
                        (st.at(0), ib.at(o)),
                        tb.at(0),
                        (channels, kernel),
                        1,
                    )?;
                }
            }
            let mut got = gpu.read(&out, tokens * channels)?;
            got.extend(gpu.read(&st, state.len())?);
            Ok(got)
        };
        record(&mut lines, &mut failed, same("conv_silu", &run));
    }
    {
        let (width, heads) = (128, 3);
        let stride = heads * width + 64;
        let x = random.floats(tokens * stride, 2.0);
        let run = |together: bool| -> cuda::Result<Vec<f32>> {
            let xb = gpu.floats(&x)?;
            if together {
                h.l2_heads(xb.at(0), (width, heads), 1e-6, (tokens, stride))?;
            } else {
                for t in 0..tokens {
                    h.l2_heads(xb.at(at(t, stride)), (width, heads), 1e-6, (1, 0))?;
                }
            }
            gpu.read(&xb, x.len())
        };
        record(&mut lines, &mut failed, same("l2_heads", &run));
    }
    {
        let (width, k_heads, v_heads) = (64, 2, 4);
        let qk = k_heads * width;
        let stride = 2 * qk + v_heads * width;
        let ba_stride = 2 * v_heads + 3;
        let rows = random.floats(tokens * stride, 0.2);
        let ba = random.floats(tokens * ba_stride, 2.0);
        let dt = random.floats(v_heads, 1.0);
        let a: Vec<f32> = (0..v_heads)
            .map(|_| -random.float(1.0).abs() - 0.1)
            .collect();
        let state = random.floats(v_heads * width * width, 1.0);
        let scale = 1.0 / (width as f32).sqrt();
        let run = |together: bool| -> cuda::Result<Vec<f32>> {
            let inner = v_heads * width;
            let (out, st, rb) = (
                Buffer::new(context, 4 * tokens * inner)?,
                gpu.floats(&state)?,
                gpu.floats(&rows)?,
            );
            let (bab, dtb, ab) = (gpu.floats(&ba)?, gpu.floats(&dt)?, gpu.floats(&a)?);
            let step = |t: usize, n: usize| {
                let r = at(t, stride);
                h.delta_step(
                    out.at(at(t, inner)),
                    st.at(0),
                    (rb.at(r), rb.at(r + 4 * qk), rb.at(r + 8 * qk)),
                    (bab.at(at(t, ba_stride)), dtb.at(0), ab.at(0)),
                    width,
                    (k_heads, v_heads),
                    scale,
                    (n, stride, ba_stride),
                )
            };
            if together {
                step(0, tokens)?;
            } else {
                for t in 0..tokens {
                    step(t, 1)?;
                }
            }
            let mut got = gpu.read(&out, tokens * inner)?;
            got.extend(gpu.read(&st, state.len())?);
            Ok(got)
        };
        record(&mut lines, &mut failed, same("delta_step", &run));
    }
    {
        let (count, used) = (40, 8);
        let scores = random.floats(tokens * count, 3.0);
        let run = |together: bool| -> cuda::Result<Vec<f32>> {
            let (ids, ws, sb) = (
                Buffer::new(context, 4 * tokens * used)?,
                Buffer::new(context, 4 * tokens * used)?,
                gpu.floats(&scores)?,
            );
            if together {
                h.route_wide((ids.at(0), ws.at(0)), sb.at(0), (count, used), true, tokens)?;
            } else {
                for t in 0..tokens {
                    let o = at(t, used);
                    h.route_wide(
                        (ids.at(o), ws.at(o)),
                        sb.at(at(t, count)),
                        (count, used),
                        true,
                        1,
                    )?;
                }
            }
            // The ids' bits as floats', beside the weights.
            let mut got = gpu.read(&ids, tokens * used)?;
            got.extend(gpu.read(&ws, tokens * used)?);
            Ok(got)
        };
        record(&mut lines, &mut failed, same("route_wide", &run));
    }

    if failed.is_empty() {
        Ok(lines)
    } else {
        Err(failed.join("; "))
    }
}
