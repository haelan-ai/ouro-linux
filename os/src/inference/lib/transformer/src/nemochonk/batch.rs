// SPDX-License-Identifier: MPL-2.0

//! Advance a prompt layer by layer. Projections share a matrix across
//! tokens. Recurrent updates and attention still see the causal prefix.

use super::{
    Backend, Decoder, Layer, Matrix, Result, State, accumulate, add, io, route, squared_relu,
};
use crate::nemochonk::schedule;
use crate::ordered::{rms_norm, silu_slice};
use crate::recurrent::Step;
use crate::timing::Stages;
use std::collections::BTreeMap;

type Rows = Vec<Vec<f32>>;

/// Group identical experts, run their rows together, then scatter to the
/// original slots. Group iteration order must never change rounding.
pub(super) fn experts<B: Backend + ?Sized>(
    backend: &mut B,
    up: &Matrix,
    down: &Matrix,
    count: usize,
    inputs: &[Vec<f32>],
    choices: &[Vec<(usize, f32)>],
) -> Result<Rows> {
    let width = choices.first().map_or(0, Vec::len);
    if width == 0
        || width > count
        || choices.len() != inputs.len()
        || choices.iter().any(|row| row.len() != width)
        || inputs.iter().any(|row| row.len() != up.columns)
        || up.rows != down.columns
        || down.rows != up.columns
        || !up.bytes.len().is_multiple_of(count)
        || !down.bytes.len().is_multiple_of(count)
    {
        return Err(io::Error::other("invalid expert batch"));
    }
    let mut groups = BTreeMap::<usize, Vec<usize>>::new();
    for (slot, &(id, _)) in choices.iter().flatten().enumerate() {
        if id >= count {
            return Err(io::Error::other("expert outside matrix"));
        }
        groups.entry(id).or_default().push(slot);
    }
    let mut results = vec![Vec::new(); inputs.len() * width];
    for (id, slots) in groups {
        let expert = |m: &Matrix| {
            let stride = m.bytes.len() / count;
            let start = m.bytes.start + id * stride;
            Matrix {
                bytes: start..start + stride,
                ..m.clone()
            }
        };
        let rows: Rows = slots
            .iter()
            .map(|&slot| inputs[schedule::owner(slot, width).0].clone())
            .collect();
        let mut hidden = backend.products(&expert(up), &rows)?;
        activate(&mut hidden);
        let outputs = backend.products(&expert(down), &hidden)?;
        if outputs.len() != slots.len() || outputs.iter().any(|r| r.len() != down.rows) {
            return Err(io::Error::other("incomplete expert result"));
        }
        for (slot, row) in slots.into_iter().zip(outputs) {
            results[slot] = row;
        }
    }
    let mut sums = vec![vec![0.; down.rows]; inputs.len()];
    for (slot, y) in results.iter().enumerate() {
        let (token, rank) = schedule::owner(slot, width);
        accumulate(&mut sums[token], choices[token][rank].1, y);
    }
    Ok(sums)
}

pub(super) fn activate(rows: &mut Rows) {
    for v in rows.iter_mut().flatten() {
        *v = squared_relu(*v);
    }
}

impl<R: Backend> Decoder<R> {
    /// Observe the final position of the prompt, as for a single step.
    /// The independent reference trace includes exactly this position.
    pub fn prompt_observed(
        &mut self,
        tokens: &[u32],
        observe: impl FnMut(usize, &[Vec<f32>]),
    ) -> Result<Vec<f32>> {
        let result = self.feed(tokens, true, observe, &mut Stages::default());
        if result.is_err() {
            self.reset();
        }
        result
    }

    pub(super) fn feed(
        &mut self,
        mut tokens: &[u32],
        predict: bool,
        mut observe: impl FnMut(usize, &[Vec<f32>]),
        stages: &mut Stages,
    ) -> Result<Vec<f32>> {
        let c = &self.weights.layout;
        if (tokens.is_empty() && predict)
            || tokens.len() > c.context.saturating_sub(self.position)
            || tokens.iter().any(|&t| t as usize >= c.vocabulary)
        {
            return Err(io::Error::other("invalid Nano prompt"));
        }
        while !tokens.is_empty() {
            stages.enter("embedding");
            let (chunk, rest) = tokens.split_at(schedule::portion(tokens.len()));
            let last = rest.is_empty() && predict;
            let w = &mut self.weights;
            let mut batch = Vec::with_capacity(chunk.len());
            for &token in chunk {
                let mut row = w.layout.matrices["token_embd.weight"].clone();
                let stride = row.row_bytes();
                row.bytes.start += token as usize * stride;
                row.bytes.end = row.bytes.start + stride;
                row.rows = 1;
                batch.push(vec![w.decode(&row)?; 3]);
            }
            let end = chunk.len() - 1;
            for (i, state) in self.states.iter_mut().enumerate() {
                stages.enter("hyper-connections");
                let block = w.layout.blocks[i];
                let mut layer = Layer {
                    w,
                    stages,
                    prefix: format!("blk.{i}."),
                };
                let x = layer.read_rows(&batch, "hc_attn_read.weight", "attn_norm.weight")?;
                // The routed branch sees the residual from before attention.
                let routed = if block.routed != 0 {
                    Some(layer.read_rows(
                        &batch,
                        "hc_moe_read.weight",
                        "ffn_pre_exp_norm.weight",
                    )?)
                } else {
                    None
                };
                layer.stages.enter(if block.recurrent {
                    "recurrence"
                } else {
                    "attention"
                });
                let out = layer.mix(&x, state, block.recurrent, self.position)?;
                layer.stages.enter("hyper-connections");
                layer.write_rows(&mut batch, "attn", out)?;
                if block.dense != 0 || block.routed != 0 {
                    let x = layer.read_rows(&batch, "hc_ffn_read.weight", "ffn_norm.weight")?;
                    let y = match routed {
                        None => layer.dense_rows(&x, "ffn_up.weight", "ffn_down.weight")?,
                        Some(shortcut) => layer.routed_rows(&x, &shortcut)?,
                    };
                    layer.stages.enter("hyper-connections");
                    layer.write_rows(&mut batch, "ffn", y)?;
                }
                if last {
                    observe(i, &batch[end]);
                }
            }
            self.position += chunk.len();
            if last {
                stages.enter("output");
                return w.predict(&batch[end]);
            }
            tokens = rest;
        }
        Ok(Vec::new())
    }
}

impl<R: Backend> Layer<'_, R> {
    fn read_rows(&mut self, batch: &[Rows], read: &str, norm: &str) -> Result<Rows> {
        batch.iter().map(|s| self.read(s, read, norm)).collect()
    }

    fn write_rows(&mut self, batch: &mut [Rows], name: &str, rows: Rows) -> Result<()> {
        if batch.len() != rows.len() {
            return Err(io::Error::other("incomplete residual batch"));
        }
        for (streams, y) in batch.iter_mut().zip(rows) {
            self.write(streams, name, &y)?;
        }
        Ok(())
    }

    fn project<const N: usize>(
        &mut self,
        names: [&str; N],
        inputs: &[Vec<f32>],
    ) -> Result<[Rows; N]> {
        let resume = self.stages.enter("projections");
        let matrices = names.map(|name| self.matrix(name));
        let result = self.w.backend.projections(&matrices, inputs);
        self.stages.enter(resume);
        let out = result?;
        for (rows, m) in out.iter().zip(matrices) {
            if rows.len() != inputs.len() || rows.iter().any(|row| row.len() != m.rows) {
                return Err(io::Error::other("incomplete Nano projection"));
            }
        }
        Ok(out)
    }

    fn mix(
        &mut self,
        x: &[Vec<f32>],
        state: &mut State<R>,
        recurrent: bool,
        start: usize,
    ) -> Result<Rows> {
        let mut rows = Vec::with_capacity(x.len());
        if recurrent {
            let projected = self.project(
                [
                    "attn_q.weight",
                    "attn_k.weight",
                    "attn_v.weight",
                    "ssm_alpha.weight",
                    "ssm_beta.weight",
                    "attn_gate.weight",
                ],
                x,
            )?;
            if let Some(memory) = &mut state.recurrent {
                rows = self.update_rows(memory, &mut state.history, projected)?;
            } else {
                let [q, k, v, alpha, beta, gate] = projected;
                for (i, mut qkv) in q.into_iter().enumerate() {
                    qkv.extend_from_slice(&k[i]);
                    qkv.extend_from_slice(&v[i]);
                    rows.push(self.update(state, qkv, &alpha[i], &beta[i], &gate[i])?);
                }
            }
        } else {
            let [q, k, v, keys] = self.project(
                [
                    "attn_q.weight",
                    "attn_k.weight",
                    "attn_v.weight",
                    "indexer.attn_k.weight",
                ],
                x,
            )?;
            // Only the suffix beyond the dense window needs index queries.
            let dense =
                schedule::attention(start, x.len(), self.w.layout.context, self.w.layout.top)
                    .ok_or_else(|| io::Error::other("invalid attention window"))?;
            let mut sparse = if dense < x.len() {
                let suffix = &x[dense..];
                let queries: Rows = suffix
                    .iter()
                    .map(|row| self.normalize_index(row.clone(), "q"))
                    .collect::<Result<_>>()?;
                let [projected] = self.project(["indexer.attn_q_b.weight"], &queries)?;
                let [weights] = self.project(["indexer.proj.weight"], suffix)?;
                projected.into_iter().zip(weights)
            } else {
                Vec::new().into_iter().zip(Vec::new())
            };
            if let Some(cache) = &mut state.resident {
                let index: Rows = keys
                    .into_iter()
                    .map(|key| self.normalize_index(key, "k"))
                    .collect::<Result<_>>()?;
                let suffix: Vec<_> = sparse.collect();
                self.stages.enter("indexed attention");
                rows = self.w.backend.attend(
                    cache,
                    crate::attention::Batch {
                        start,
                        queries: &q,
                        keys: &k,
                        values: &v,
                        index: &index,
                        sparse: &suffix,
                    },
                )?;
                if rows.len() != x.len() || rows.iter().zip(&q).any(|(a, b)| a.len() != b.len()) {
                    return Err(io::Error::other("incomplete attention batch"));
                }
            } else {
                for (i, key) in keys.into_iter().enumerate() {
                    // Append only the key and value visible to this query.
                    state.keys.extend_from_slice(&k[i]);
                    state.values.extend_from_slice(&v[i]);
                    let index = if i < dense { None } else { sparse.next() };
                    rows.push(self.attend(state, &q[i], key, index, true)?);
                }
            }
        }
        let [out] = self.project(["attn_output.weight"], &rows)?;
        Ok(out)
    }

    /// All six projections depend on this layer's input. Only the
    /// rectangular memory depends on the previous token's corrections.
    /// Reuse the alpha, beta and gate buffers as decay, rates and output.
    fn update_rows(
        &mut self,
        memory: &mut R::Memory,
        history: &mut Rows,
        [q, k, v, mut alpha, mut beta, mut gate]: [Rows; 6],
    ) -> Result<Rows> {
        let kernel = self.vector("ssm_conv1d.weight")?;
        let a = self.vector("ssm_a.weight")?;
        let dt = self.vector("ssm_dt.bias")?;
        let norm = self.vector("ssm_norm.weight")?;
        let l = &self.w.layout;
        let query = l.groups * l.state;
        let width = 4 * query + 3 * l.inner;
        let mixed = self.w.scratch.convolve(history, &kernel, &[&q, &k, &v])?;
        silu_slice(mixed);
        let mut steps = Vec::with_capacity(q.len());
        for ((row, decay), rates) in mixed.chunks_exact_mut(width).zip(&mut alpha).zip(&mut beta) {
            let (qk, values) = row.split_at_mut(4 * query);
            for direction in qk.chunks_exact_mut(l.state) {
                super::normalize_direction(direction);
            }
            let (queries, keys) = qk.split_at(query);
            for (h, d) in decay.iter_mut().enumerate() {
                *d = super::memory_decay(dt[h] + *d, a[h]);
            }
            for r in &mut *rates {
                *r = super::sigmoid(*r);
            }
            steps.push(Step {
                queries,
                keys,
                values,
                rates,
                decay,
            });
        }
        let resume = self.stages.enter("memory update");
        let result = self.w.backend.update_batch(memory, &steps);
        self.stages.enter(resume);
        let mut raw = result?;
        if raw.len() != q.len() || raw.iter().any(|row| row.len() != l.inner) {
            return Err(io::Error::other("incomplete recurrent batch"));
        }
        let scale = (l.state as f32).sqrt().recip();
        let head = l.inner / l.groups;
        for (row, out) in raw.iter_mut().zip(&mut gate) {
            silu_slice(out);
            for (y, &g) in row.iter_mut().zip(out.iter()) {
                *y = *y * scale * g;
            }
            for ((dst, src), weights) in out
                .chunks_exact_mut(head)
                .zip(row.chunks_exact(head))
                .zip(norm.chunks_exact(head))
            {
                rms_norm(dst, src, weights, l.epsilon);
            }
        }
        Ok(gate)
    }

    fn dense_rows(&mut self, x: &[Vec<f32>], up: &str, down: &str) -> Result<Rows> {
        self.stages.enter("dense");
        let (up, down) = (self.matrix(up), self.matrix(down));
        let result = self.w.backend.dense(&up, &down, x)?;
        if result.len() != x.len() || result.iter().any(|v| v.len() != down.rows) {
            return Err(io::Error::other("incomplete dense projection"));
        }
        Ok(result)
    }

    fn routed_rows(&mut self, x: &[Vec<f32>], shortcut: &[Vec<f32>]) -> Result<Rows> {
        self.stages.enter("routing");
        let [logits, latent] =
            self.project(["ffn_gate_inp.weight", "ffn_latent_down.weight"], shortcut)?;
        let bias = self.vector("exp_probs_b.bias")?;
        let c = &self.w.layout;
        let choices: Vec<_> = logits
            .iter()
            .map(|row| route(row, &bias, c.used, c.scale))
            .collect();
        self.stages.enter("experts");
        let up = self.matrix("ffn_up_exps.weight");
        let down = self.matrix("ffn_down_exps.weight");
        let mut sums =
            self.w
                .backend
                .experts(&up, &down, self.w.layout.experts, &latent, &choices)?;
        if sums.len() != x.len() || sums.iter().any(|row| row.len() != down.rows) {
            return Err(io::Error::other("incomplete grouped experts"));
        }
        for row in &mut sums {
            *row = self.norm(row, "ffn_routed_norm.weight")?;
        }
        let up = self.matrix("ffn_up_shexp.weight");
        let down = self.matrix("ffn_down_shexp.weight");
        let projection = self.matrix("ffn_latent_up.weight");
        if down.rows != projection.rows {
            return Err(io::Error::other("incompatible branch widths"));
        }
        // A single read can complete both branches. Keep this interval
        // separate so a deferred wait is never attributed to one product.
        self.stages.enter("dense sum");
        if let Some(combined) = self
            .w
            .backend
            .dense_sum(&up, &down, x, &projection, &sums)?
        {
            if combined.len() != x.len() || combined.iter().any(|row| row.len() != down.rows) {
                return Err(io::Error::other("incomplete dense sum"));
            }
            return Ok(combined);
        }
        let mut shared = self.dense_rows(x, "ffn_up_shexp.weight", "ffn_down_shexp.weight")?;
        self.stages.enter("experts");
        let [projected] = self.project(["ffn_latent_up.weight"], &sums)?;
        for (y, z) in shared.iter_mut().zip(projected) {
            add(y, &z);
        }
        Ok(shared)
    }
}

/// The same sixteen lanes and final fold as ordered_dot, traversing a
/// contiguous value row once instead of gathering one column at a time.
pub(super) fn weighted_rows(
    values: &[f32],
    ids: &[usize],
    scores: &[f32],
    output: &mut [f32],
    lanes: &mut [f32],
) {
    let width = output.len();
    lanes.fill(0.);
    for (i, (&id, &score)) in ids.iter().zip(scores).enumerate() {
        let lane = (i % 16) * width;
        let row = &values[id * width..][..width];
        for (acc, v) in lanes[lane..][..width].iter_mut().zip(row) {
            *acc = v.mul_add(score, *acc);
        }
    }
    for offset in [8, 4] {
        let (left, right) = lanes.split_at_mut(offset * width);
        for (a, b) in left.iter_mut().zip(right.iter()) {
            *a += *b;
        }
    }
    for (i, o) in output.iter_mut().enumerate() {
        *o = (lanes[i] + lanes[width + i]) + (lanes[2 * width + i] + lanes[3 * width + i]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fidelity_grouped_projections_match_single_steps_and_reject_a_short_result() {
        use crate::nemochonk::{Cpu, Layout, tests::example};
        use std::io::Cursor;

        struct Recording<'a> {
            cpu: Cpu<Cursor<&'a [u8]>>,
            groups: Vec<(usize, usize)>,
            truncate: bool,
        }

        impl Backend for Recording<'_> {
            type History = ();
            type Memory = ();

            fn read(&mut self, matrix: &Matrix) -> Result<Vec<u8>> {
                self.cpu.read(matrix)
            }

            fn product(&mut self, matrix: &Matrix, input: &[f32]) -> Result<Vec<f32>> {
                self.cpu.product(matrix, input)
            }

            fn projections<const N: usize>(
                &mut self,
                matrices: &[Matrix; N],
                inputs: &[Vec<f32>],
            ) -> Result<[Rows; N]> {
                assert!(matrices.iter().all(|m| m.columns == inputs[0].len()));
                if N > 1 {
                    self.groups.push((N, inputs.len()));
                }
                let mut result = self.cpu.projections(matrices, inputs)?;
                if self.truncate && N > 1 {
                    result[N - 1][0].pop();
                }
                Ok(result)
            }
        }

        let file = example();
        let layout = Layout::read(&gguf::read(&file[..]).unwrap(), file.len()).unwrap();
        let cpu = || Cpu::with_threads(Cursor::new(&file[..]), 1);
        let mut scalar = Decoder::new(layout.clone(), cpu());
        let mut grouped = Decoder::new(
            layout,
            Recording {
                cpu: cpu(),
                groups: Vec::new(),
                truncate: false,
            },
        );
        let ids = [1, 2, 3];
        let actual = grouped.prompt_observed(&ids, |_, _| {}).unwrap();
        assert_eq!(grouped.weights.backend.groups, [(6, 3), (4, 3), (2, 3)]);
        let expected = ids.map(|id| scalar.step(id).unwrap());
        let bits = actual.into_iter().map(f32::to_bits);
        assert!(bits.eq(expected[2].iter().map(|v| v.to_bits())));
        grouped.reset();
        grouped.weights.backend.truncate = true;
        assert!(grouped.prompt_observed(&ids, |_, _| {}).is_err());
        assert_eq!(grouped.position, 0);
    }

    #[test]
    fn fidelity_nano_stage_timing_preserves_prompt_token_and_replay() {
        use crate::nemochonk::{Cpu, Layout, Model, tests::example};
        use std::io::Cursor;

        let file = example();
        let layout = Layout::read(&gguf::read(&file[..]).unwrap(), file.len()).unwrap();
        let fresh = || {
            let cpu = Cpu::with_threads(Cursor::new(&file), 1);
            Model::new(layout.clone(), cpu, 4).unwrap()
        };
        let (mut sampled, mut baseline) = (fresh(), fresh());
        for (ids, start) in [(&[1, 2][..], 0), (&[3][..], 2), (&[0][..], 1)] {
            let mut stages = Stages::start("input");
            let got = sampled.prefill_timed(ids, start, &mut stages).unwrap();
            stages.stop();
            let expected = baseline.prefill(ids, start).unwrap();
            assert!(
                got.iter()
                    .map(|v| v.to_bits())
                    .eq(expected.iter().map(|v| v.to_bits()))
            );
            for stage in [
                "input",
                "embedding",
                "hyper-connections",
                "attention",
                "recurrence",
                "projections",
                "routing",
                "experts",
                "dense",
                "output",
            ] {
                assert!(stages.elapsed().contains_key(stage), "{stage}");
            }
        }
    }

    #[test]
    fn fidelity_nano_sparse_rows_preserve_the_scalar_fold() {
        let width = 32;
        let values: Vec<f32> = (0..width * 137)
            .map(|x| ((x * 11 % 39) as f32 - 19.) / 31.)
            .collect();
        for count in [1, 3, 15, 16, 17, 64, 68] {
            let ids: Vec<_> = (0..count).map(|i| i * 2).collect();
            let scores: Vec<_> = (0..count).map(|i| (i as f32 - 12.25) / 7.).collect();
            let mut y = vec![0.; width];
            weighted_rows(&values, &ids, &scores, &mut y, &mut vec![0.; width * 16]);
            for (col, &v) in y.iter().enumerate() {
                let scalar = crate::product::ordered_dot(
                    &scores,
                    ids.iter().map(|&i| values[i * width + col]),
                );
                assert_eq!(v.to_bits(), scalar.to_bits());
            }
        }
    }
}
