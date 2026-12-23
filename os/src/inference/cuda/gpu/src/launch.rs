// SPDX-License-Identifier: MPL-2.0

//! The hybrid's kernels (Qwen4's), as launches: what `hybrid` runs a token
//! through. Each takes device addresses and sizes, as the kernels do.

use cuda::{Arg, Context, Function, Module};

use crate::model::ELEMENTS;

// The PTX kernel keeps one f32 score for every position in a query
// head. Even discarded blocks occupy space in that array.
const SCORE_BYTES: usize = size_of::<f32>();

/// The hybrid's kernels, from the module they're in.
pub struct Hybrid {
    pub scale_silu: Function,
    pub hc_mix: Function,
    pub hc_combine: Function,
    pub sigmoid_mul: Function,
    pub fill: Function,
    pub copy: Function,
    pub add_gated: Function,
    pub conv_silu: Function,
    pub l2_heads: Function,
    pub delta_step: Function,
    pub rows_q8_0: Function,
    pub rms_norm_rows: Function,
    pub split_halves: Function,
    pub block_mean: Function,
    pub block_scores: Function,
    pub top_blocks: Function,
    attention_kept: Function,
    pub kept_scores: Function,
    pub ngram_gate: Function,
    pub ngram_conv: Function,
    pub bf16: Function,
    pub route_wide: Function,
}

/// Blocks of `ELEMENTS` for `n` elements.
fn over(n: usize) -> u32 {
    (n as u32).div_ceil(ELEMENTS)
}

impl Hybrid {
    pub fn load(module: &Module) -> cuda::Result<Hybrid> {
        Ok(Hybrid {
            scale_silu: module.function("scale_silu")?,
            hc_mix: module.function("hc_mix")?,
            hc_combine: module.function("hc_combine")?,
            sigmoid_mul: module.function("sigmoid_mul")?,
            fill: module.function("fill")?,
            copy: module.function("copy")?,
            add_gated: module.function("add_gated")?,
            conv_silu: module.function("conv_silu")?,
            l2_heads: module.function("l2_heads")?,
            delta_step: module.function("delta_step")?,
            rows_q8_0: module.function("rows_q8_0")?,
            rms_norm_rows: module.function("rms_norm_rows")?,
            split_halves: module.function("split_halves")?,
            block_mean: module.function("block_mean")?,
            block_scores: module.function("block_scores")?,
            top_blocks: module.function("top_blocks")?,
            attention_kept: module.function("attention_kept")?,
            kept_scores: module.function("kept_scores")?,
            ngram_gate: module.function("ngram_gate")?,
            ngram_conv: module.function("ngram_conv")?,
            bf16: module.function("matvec_bf16")?,
            route_wide: module.function("route_wide")?,
        })
    }

    /// x /= divisor, `n` floats, then silu on the first `low`.
    pub fn scale_silu(&self, x: u64, n: usize, low: usize, divisor: f32) -> cuda::Result<()> {
        cuda::launch(
            self.scale_silu,
            over(n),
            ELEMENTS,
            0,
            &[
                Arg::Pointer(x),
                Arg::U32(n as u32),
                Arg::U32(low as u32),
                Arg::F32(divisor),
            ],
        )
    }

    /// out = the streams of `normed`, each gated by sigmoid of `gate`'s,
    /// summed in order and averaged: `e` floats, for each of `tokens`
    /// tokens one after another.
    pub fn hc_mix(
        &self,
        out: u64,
        normed: u64,
        gate: u64,
        (e, streams): (usize, usize),
        tokens: usize,
    ) -> cuda::Result<()> {
        cuda::launch_grid(
            self.hc_mix,
            (over(e), tokens as u32),
            ELEMENTS,
            0,
            &[
                Arg::Pointer(out),
                Arg::Pointer(normed),
                Arg::Pointer(gate),
                Arg::U32(e as u32),
                Arg::U32(streams as u32),
            ],
        )
    }

    /// Each stream s of `residual` += out times 2 sigmoid(inject[s]), for
    /// each of `tokens` tokens one after another.
    pub fn hc_combine(
        &self,
        residual: u64,
        out: u64,
        inject: u64,
        (e, streams): (usize, usize),
        tokens: usize,
    ) -> cuda::Result<()> {
        cuda::launch_grid(
            self.hc_combine,
            (over(e * streams), tokens as u32),
            ELEMENTS,
            0,
            &[
                Arg::Pointer(residual),
                Arg::Pointer(out),
                Arg::Pointer(inject),
                Arg::U32(e as u32),
                Arg::U32((e * streams) as u32),
            ],
        )
    }

    /// x *= sigmoid(g), `n` floats.
    pub fn sigmoid_mul(&self, x: u64, g: u64, n: usize) -> cuda::Result<()> {
        cuda::launch(
            self.sigmoid_mul,
            over(n),
            ELEMENTS,
            0,
            &[Arg::Pointer(x), Arg::Pointer(g), Arg::U32(n as u32)],
        )
    }

    /// x = value, `n` floats.
    pub fn fill(&self, x: u64, value: f32, n: usize) -> cuda::Result<()> {
        cuda::launch(
            self.fill,
            over(n),
            ELEMENTS,
            0,
            &[Arg::Pointer(x), Arg::F32(value), Arg::U32(n as u32)],
        )
    }

    /// out = x, `n` floats.
    pub fn copy(&self, out: u64, x: u64, n: usize) -> cuda::Result<()> {
        cuda::launch(
            self.copy,
            over(n),
            ELEMENTS,
            0,
            &[Arg::Pointer(out), Arg::Pointer(x), Arg::U32(n as u32)],
        )
    }

    /// x += y sigmoid(*g), `n` floats, for each of `tokens` tokens one
    /// after another, a g each.
    pub fn add_gated(&self, x: u64, y: u64, g: u64, n: usize, tokens: usize) -> cuda::Result<()> {
        cuda::launch_grid(
            self.add_gated,
            (over(n), tokens as u32),
            ELEMENTS,
            0,
            &[
                Arg::Pointer(x),
                Arg::Pointer(y),
                Arg::Pointer(g),
                Arg::U32(n as u32),
            ],
        )
    }

    /// A causal convolution's step over `channels`: out = silu of the
    /// taps over `state`'s kernel - 1 columns then input; state moves on;
    /// for each of `tokens` tokens in order, `channels` apart.
    pub fn conv_silu(
        &self,
        out: u64,
        (state, input): (u64, u64),
        taps: u64,
        (channels, kernel): (usize, usize),
        tokens: usize,
    ) -> cuda::Result<()> {
        cuda::launch(
            self.conv_silu,
            over(channels),
            ELEMENTS,
            0,
            &[
                Arg::Pointer(out),
                Arg::Pointer(state),
                Arg::Pointer(input),
                Arg::Pointer(taps),
                Arg::U32(channels as u32),
                Arg::U32(kernel as u32),
                Arg::U32(tokens as u32),
            ],
        )
    }

    /// Each of `heads` heads of `width` at x divided by its length, for
    /// each of `tokens` tokens `stride` floats apart.
    pub fn l2_heads(
        &self,
        x: u64,
        (width, heads): (usize, usize),
        epsilon: f32,
        (tokens, stride): (usize, usize),
    ) -> cuda::Result<()> {
        cuda::launch_grid(
            self.l2_heads,
            (heads as u32, tokens as u32),
            128,
            0,
            &[
                Arg::Pointer(x),
                Arg::U32(width as u32),
                Arg::F32(epsilon),
                Arg::U32(stride as u32),
            ],
        )
    }

    /// Gated DeltaNet's step: each value head's state decayed and
    /// updated by its key and value, out its read by its query; for each of
    /// `tokens` tokens in order, q, k and v `stride` floats apart, ba
    /// `ba_stride`, and out v_heads width.
    #[allow(clippy::too_many_arguments)]
    pub fn delta_step(
        &self,
        out: u64,
        state: u64,
        (q, k, v): (u64, u64, u64),
        (ba, dt, a): (u64, u64, u64),
        width: usize,
        (k_heads, v_heads): (usize, usize),
        scale: f32,
        (tokens, stride, ba_stride): (usize, usize, usize),
    ) -> cuda::Result<()> {
        assert!(
            width <= 128 && width.is_multiple_of(32),
            "the GPU's DeltaNet takes heads of up to 128, a multiple of 32"
        );
        cuda::launch(
            self.delta_step,
            v_heads as u32,
            512,
            0,
            &[
                Arg::Pointer(out),
                Arg::Pointer(state),
                Arg::Pointer(q),
                Arg::Pointer(k),
                Arg::Pointer(v),
                Arg::Pointer(ba),
                Arg::Pointer(dt),
                Arg::Pointer(a),
                Arg::U32(width as u32),
                Arg::U32(k_heads as u32),
                Arg::U32(v_heads as u32),
                Arg::F32(scale),
                Arg::U32(tokens as u32),
                Arg::U32(stride as u32),
                Arg::U32(ba_stride as u32),
            ],
        )
    }

    /// out's row t = row ids[t] of a Q8_0 table of `width`, dequantized,
    /// `count` rows.
    pub fn rows_q8_0(
        &self,
        out: u64,
        table: u64,
        ids: u64,
        width: usize,
        count: usize,
    ) -> cuda::Result<()> {
        cuda::launch(
            self.rows_q8_0,
            count as u32,
            width as u32,
            0,
            &[
                Arg::Pointer(out),
                Arg::Pointer(table),
                Arg::Pointer(ids),
                Arg::U32(width as u32),
            ],
        )
    }

    /// RMSNorm of `rows` rows of `n`, each with its own `n` weights, for
    /// each of `tokens` tokens one after another.
    pub fn rms_norm_rows(
        &self,
        out: u64,
        x: u64,
        weight: u64,
        (n, rows): (usize, usize),
        epsilon: f32,
        tokens: usize,
    ) -> cuda::Result<()> {
        cuda::launch_grid(
            self.rms_norm_rows,
            (rows as u32, tokens as u32),
            crate::model::NORM,
            0,
            &[
                Arg::Pointer(out),
                Arg::Pointer(x),
                Arg::Pointer(weight),
                Arg::U32(n as u32),
                Arg::F32(epsilon),
            ],
        )
    }

    /// Each head's two halves of x (2 head each) to a and b, `n` = heads
    /// head floats each.
    pub fn split_halves(
        &self,
        (a, b): (u64, u64),
        x: u64,
        head: usize,
        n: usize,
    ) -> cuda::Result<()> {
        cuda::launch(
            self.split_halves,
            over(n),
            ELEMENTS,
            0,
            &[
                Arg::Pointer(a),
                Arg::Pointer(b),
                Arg::Pointer(x),
                Arg::U32(head as u32),
                Arg::U32(n as u32),
            ],
        )
    }

    /// out = the mean of a block's `block` raw keys of `width` at raw.
    pub fn block_mean(&self, out: u64, raw: u64, width: usize, block: usize) -> cuda::Result<()> {
        cuda::launch(
            self.block_mean,
            1,
            width as u32,
            0,
            &[
                Arg::Pointer(out),
                Arg::Pointer(raw),
                Arg::U32(width as u32),
                Arg::U32(block as u32),
            ],
        )
    }

    /// The indexer's score of each of `blocks` whole blocks.
    #[allow(clippy::too_many_arguments)]
    pub fn block_scores(
        &self,
        scores: u64,
        q: u64,
        pooled: u64,
        width: usize,
        heads: usize,
        blocks: usize,
        scale: f32,
    ) -> cuda::Result<()> {
        cuda::launch(
            self.block_scores,
            (blocks as u32).div_ceil(4),
            128,
            0,
            &[
                Arg::Pointer(scores),
                Arg::Pointer(q),
                Arg::Pointer(pooled),
                Arg::U32(width as u32),
                Arg::U32(heads as u32),
                Arg::U32(blocks as u32),
                Arg::F32(scale),
            ],
        )
    }

    /// keep[b] = 1 for the `count` best-scored of `blocks`, else 0.
    pub fn top_blocks(
        &self,
        keep: u64,
        scores: u64,
        blocks: usize,
        count: usize,
    ) -> cuda::Result<()> {
        cuda::launch(
            self.top_blocks,
            1,
            1024,
            0,
            &[
                Arg::Pointer(keep),
                Arg::Pointer(scores),
                Arg::U32(blocks as u32),
                Arg::U32(count as u32),
            ],
        )
    }

    /// Request enough shared memory for the last token of the context.
    /// This belongs to the loaded kernel, so every model needs its own
    /// request, even after the startup check has run on the same device.
    pub fn attention_capacity(&self, context: &Context, positions: usize) -> cuda::Result<usize> {
        let bytes = positions.saturating_mul(SCORE_BYTES);
        Ok(self.attention_kept.allow_shared(context, bytes)? / SCORE_BYTES)
    }

    /// Each of `heads` query heads over `positions` positions, the whole
    /// blocks `keep` leaves out left out: every position's score at once,
    /// into `scores` (`heads` positions floats), then each head's softmax
    /// and values.
    #[allow(clippy::too_many_arguments)]
    pub fn attention_kept(
        &self,
        out: u64,
        q: u64,
        (keys, values, keep): (u64, u64, u64),
        (positions, whole, block): (usize, usize, usize),
        (heads, head, kv, group): (usize, usize, usize, usize),
        scores: u64,
    ) -> cuda::Result<()> {
        assert!(
            head.is_multiple_of(32) && head <= 1024,
            "the GPU's attention takes heads of a multiple of 32, at most 1024"
        );
        let scale = 1.0 / (head as f32).sqrt();
        cuda::launch_grid(
            self.kept_scores,
            ((positions as u32).div_ceil(8), heads as u32),
            256,
            0,
            &[
                Arg::Pointer(scores),
                Arg::Pointer(q),
                Arg::Pointer(keys),
                Arg::Pointer(keep),
                Arg::U32(positions as u32),
                Arg::U32(whole as u32),
                Arg::U32(block as u32),
                Arg::U32(head as u32),
                Arg::U32(kv as u32),
                Arg::U32(group as u32),
                Arg::F32(scale),
            ],
        )?;
        cuda::launch(
            self.attention_kept,
            heads as u32,
            head as u32,
            (positions * SCORE_BYTES) as u32,
            &[
                Arg::Pointer(out),
                Arg::Pointer(scores),
                Arg::Pointer(keys),
                Arg::Pointer(values),
                Arg::Pointer(keep),
                Arg::U32(positions as u32),
                Arg::U32(whole as u32),
                Arg::U32(block as u32),
                Arg::U32(head as u32),
                Arg::U32(kv as u32),
                Arg::U32(group as u32),
                Arg::F32(scale),
            ],
        )
    }

    /// The n-gram embedding's gate, each of `streams` streams of `e`.
    pub fn ngram_gate(
        &self,
        gated: u64,
        (key, query, value): (u64, u64, u64),
        e: usize,
        streams: usize,
    ) -> cuda::Result<()> {
        cuda::launch(
            self.ngram_gate,
            streams as u32,
            256,
            0,
            &[
                Arg::Pointer(gated),
                Arg::Pointer(key),
                Arg::Pointer(query),
                Arg::Pointer(value),
                Arg::U32(e as u32),
            ],
        )
    }

    /// The n-gram embedding's convolution, added to `residual` with gated.
    #[allow(clippy::too_many_arguments)]
    pub fn ngram_conv(
        &self,
        residual: u64,
        gated: u64,
        (history, normalized): (u64, u64),
        taps: u64,
        n: usize,
        kernel: usize,
        dilation: usize,
    ) -> cuda::Result<()> {
        cuda::launch(
            self.ngram_conv,
            over(n),
            ELEMENTS,
            0,
            &[
                Arg::Pointer(residual),
                Arg::Pointer(gated),
                Arg::Pointer(history),
                Arg::Pointer(normalized),
                Arg::Pointer(taps),
                Arg::U32(n as u32),
                Arg::U32(kernel as u32),
                Arg::U32(dilation as u32),
            ],
        )
    }

    /// out = w x for BF16 rows.
    pub fn multiply_bf16(
        &self,
        out: u64,
        w: u64,
        x: u64,
        rows: usize,
        columns: usize,
    ) -> cuda::Result<()> {
        cuda::launch(
            self.bf16,
            (rows as u32).div_ceil(4),
            128,
            0,
            &[
                Arg::Pointer(out),
                Arg::Pointer(w),
                Arg::Pointer(x),
                Arg::U32(rows as u32),
                Arg::U32(columns as u32),
            ],
        )
    }

    /// A mixture's router for `tokens` tokens over up to 256 experts, as
    /// `Kernels::route`.
    pub fn route_wide(
        &self,
        (ids, weights): (u64, u64),
        scores: u64,
        (count, used): (usize, usize),
        normalize: bool,
        tokens: usize,
    ) -> cuda::Result<()> {
        assert!(count <= 256, "the GPU's router takes at most 256 experts");
        cuda::launch(
            self.route_wide,
            tokens as u32,
            32,
            0,
            &[
                Arg::Pointer(ids),
                Arg::Pointer(weights),
                Arg::Pointer(scores),
                Arg::U32(count as u32),
                Arg::U32(used as u32),
                Arg::U32(u32::from(normalize)),
            ],
        )
    }
}
