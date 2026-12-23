// SPDX-License-Identifier: MPL-2.0

//! A model on the GPU: its file in the GPU's memory as it is, the small
//! vectors beside it, keys and values for its context, and working space;
//! a token runs through it with our kernels, step for step as the CPU
//! transformer runs it.

use std::{
    collections::BTreeMap,
    fs::File,
    io::{BufReader, Read, Seek, SeekFrom},
    time::Duration,
};

use cuda::{Arg, Buffer, Context, Event, Function, Module};
use gguf::Type;
use transformer::{Matrix, Rotation, Weights};

/// Threads in a block for the kernels that take one element a thread.
pub const ELEMENTS: u32 = 256;
/// rms_norm's one block.
pub const NORM: u32 = 256;
/// A matrix product's block: four warps, a row each.
pub const ROWS: u32 = 128;
/// attention's block, a query head's: sixteen warps.
pub const HEAD: u32 = 512;
/// Q6_K's batched product's block: eight warps, a row each, sharing each
/// super-block's inputs, each warp filling one token's of them.
pub const BATCH_ROWS: u32 = 256;
/// Whether a prefill's Q4_K products take their inputs in the CPU's Q8
/// blocks (`matmul_q4_k_q8`) or as floats (`matmul_q4_k`).
const Q4_K_IN_Q8: bool = false;
/// The tokens a batched matrix product's warp takes.
pub const BATCH_TOKENS: u32 = 8;
/// The most tokens a prefill runs at once.
pub const BATCH: usize = 64;
/// A mixture's: its experts each run once a batch, for every token that
/// chose them, so the more tokens, the fewer times each expert's weights
/// are read (64 took six times as long on the Spark); a dense model's
/// weights are read once a batch either way, so it keeps the smaller
/// batch's memory.
pub const MIXTURE_BATCH: usize = 512;
/// The most positions attention's scores fit in shared memory: 48 KiB,
/// less the 8 KiB its warps' shares of the values take.
const POSITIONS: usize = 10 * 1024 - 32;
/// How much of a model file goes to the GPU at a time, so loading holds
/// no more than this of it in the CPU's memory.
const PIECE: usize = 64 << 20;

/// The kernels, from the module they're in.
pub struct Kernels {
    module: Module,
    pub add: Function,
    pub to_half: Function,
    pub swiglu: Function,
    pub rope: Function,
    pub rope_halves: Function,
    pub rms_norm: Function,
    pub q8_0: Function,
    pub q4_k: Function,
    pub q6_k: Function,
    pub q4_k_batch: Function,
    pub q6_k_batch: Function,
    pub quantize_q8: Function,
    pub q4_k_q8: Function,
    pub q8_0_q8: Function,
    pub add_scaled: Function,
    pub f32_batch: Function,
    pub gather: Function,
    pub scatter: Function,
    pub mix: Function,
    pub route: Function,
    pub q4_k_experts: Function,
    pub q6_k_experts: Function,
    pub q8_0_experts: Function,
    pub q8_0_q8_experts: Function,
    pub attention: Function,
    pub attention_batch: Function,
    pub attention_one: Function,
    pub q4_k_gate_up: Function,
    pub q6_k_gate_up: Function,
    pub q4_k_mix: Function,
    pub q6_k_mix: Function,
    pub q4_k_add: Function,
    pub heads: Function,
    pub q4_k_three: Function,
    pub q8_0_three: Function,
    pub q8_0_add: Function,
    pub q8_0_gate_up: Function,
    pub q8_0_mix: Function,
    /// The hybrid's (Qwen4's).
    pub hybrid: crate::launch::Hybrid,
}

impl Kernels {
    pub(crate) fn function(&self, name: &'static str) -> cuda::Result<Function> {
        self.module.function(name)
    }

    pub fn load(context: &Context, cubin: &[u8]) -> cuda::Result<Kernels> {
        let module = Module::load(context, cubin)?;
        Ok(Kernels {
            add: module.function("add")?,
            to_half: module.function("to_half")?,
            swiglu: module.function("swiglu")?,
            rope: module.function("rope")?,
            rope_halves: module.function("rope_halves")?,
            rms_norm: module.function("rms_norm")?,
            q8_0: module.function("matvec_q8_0")?,
            q4_k: module.function("matvec_q4_k")?,
            q6_k: module.function("matvec_q6_k")?,
            q4_k_batch: module.function("matmul_q4_k")?,
            q6_k_batch: module.function("matmul_q6_k")?,
            quantize_q8: module.function("quantize_q8")?,
            q4_k_q8: module.function("matmul_q4_k_q8")?,
            q8_0_q8: module.function("matmul_q8_0_q8")?,
            add_scaled: module.function("add_scaled")?,
            f32_batch: module.function("matmul_f32")?,
            gather: module.function("gather")?,
            scatter: module.function("scatter")?,
            mix: module.function("mix")?,
            route: module.function("route")?,
            q4_k_experts: module.function("matvec_q4_k_experts")?,
            q6_k_experts: module.function("matvec_q6_k_experts")?,
            q8_0_experts: module.function("matvec_q8_0_experts")?,
            q8_0_q8_experts: module.function("matmul_q8_0_q8_experts")?,
            attention: module.function("attention")?,
            attention_batch: module.function("attention_batch")?,
            attention_one: module.function("attention_one")?,
            q4_k_gate_up: module.function("matvec_q4_k_gate_up")?,
            q6_k_gate_up: module.function("matvec_q6_k_gate_up")?,
            q4_k_mix: module.function("matvec_q4_k_mix")?,
            q6_k_mix: module.function("matvec_q6_k_mix")?,
            q4_k_add: module.function("matvec_q4_k_add")?,
            heads: module.function("heads")?,
            q4_k_three: module.function("matvec_q4_k_three")?,
            q8_0_three: module.function("matmul_q8_0_q8_three")?,
            q8_0_add: module.function("matmul_q8_0_q8_add")?,
            q8_0_gate_up: module.function("matmul_q8_0_q8_gate_up")?,
            q8_0_mix: module.function("matmul_q8_0_q8_mix")?,
            hybrid: crate::launch::Hybrid::load(&module)?,
            module,
        })
    }

    /// x += y, `n` floats.
    pub fn add(&self, x: u64, y: u64, n: usize) -> cuda::Result<()> {
        elements(self.add, x, y, n)
    }

    /// x += scale y, `n` floats: the product, then the sum.
    pub fn add_scaled(&self, x: u64, y: u64, scale: f32, n: usize) -> cuda::Result<()> {
        cuda::launch(
            self.add_scaled,
            (n as u32).div_ceil(ELEMENTS),
            ELEMENTS,
            0,
            &[
                Arg::Pointer(x),
                Arg::Pointer(y),
                Arg::F32(scale),
                Arg::U32(n as u32),
            ],
        )
    }

    /// out's row j = x's row rows[j], `width` floats each, `count` rows;
    /// `rows` is `count` u32s on the GPU.
    pub fn gather(
        &self,
        out: u64,
        x: u64,
        rows: u64,
        width: usize,
        count: usize,
    ) -> cuda::Result<()> {
        self.rows(self.gather, out, x, rows, width, count)
    }

    /// out's row slots[j] = y's row j, `width` floats each, `count` rows.
    pub fn scatter(
        &self,
        out: u64,
        y: u64,
        slots: u64,
        width: usize,
        count: usize,
    ) -> cuda::Result<()> {
        self.rows(self.scatter, out, y, slots, width, count)
    }

    fn rows(
        &self,
        function: Function,
        out: u64,
        x: u64,
        indices: u64,
        width: usize,
        count: usize,
    ) -> cuda::Result<()> {
        cuda::launch_grid(
            function,
            ((width as u32).div_ceil(ELEMENTS), count as u32),
            ELEMENTS,
            0,
            &[
                Arg::Pointer(out),
                Arg::Pointer(x),
                Arg::Pointer(indices),
                Arg::U32(width as u32),
            ],
        )
    }

    /// A mixture's router for `n` tokens, as `transformer::route`: each
    /// token's `count` scores (at most 128) to its `used` experts, at
    /// `ids` (u32) and their weights at `weights`, a row of `used` each.
    #[allow(clippy::too_many_arguments)]
    pub fn route(
        &self,
        ids: u64,
        weights: u64,
        scores: u64,
        count: usize,
        used: usize,
        normalize: bool,
        n: usize,
    ) -> cuda::Result<()> {
        assert!(count <= 128, "the GPU's router takes at most 128 experts");
        cuda::launch(
            self.route,
            n as u32,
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

    /// out's row s = expert ids[s]'s matrix (its weights `each` bytes on
    /// from `w`) times x's row s / `per` (`xstride` bytes apart), for
    /// `slots` slots: a mixture's chosen experts, a product each, at once.
    #[allow(clippy::too_many_arguments)]
    pub fn multiply_experts(
        &self,
        out: u64,
        r#type: Type,
        w: u64,
        x: u64,
        (rows, columns): (usize, usize),
        (ids, each, per, xstride): (u64, usize, usize, usize),
        slots: usize,
    ) -> cuda::Result<()> {
        let function = match r#type {
            Type::Q4_K => self.q4_k_experts,
            Type::Q6_K => self.q6_k_experts,
            Type::Q8_0 => self.q8_0_experts,
            other => panic!("the GPU's experts aren't {other:?}"),
        };
        cuda::launch_grid(
            function,
            ((rows as u32).div_ceil(ROWS / 32), slots as u32),
            ROWS,
            0,
            &[
                Arg::Pointer(out),
                Arg::Pointer(w),
                Arg::Pointer(x),
                Arg::U32(rows as u32),
                Arg::U32(columns as u32),
                Arg::Pointer(ids),
                Arg::U32(each as u32),
                Arg::U32(per as u32),
                Arg::U32(xstride as u32),
            ],
        )
    }

    /// silu(gate) up for one token's `slots` chosen experts, at once: out's
    /// row s = swiglu of expert ids[s]'s gate and up matrices (`each`
    /// bytes apart from `gate` and from `up`) times x, the same bits as
    /// `multiply_experts` for each then `swiglu`. None for a type without
    /// the kernel.
    #[allow(clippy::too_many_arguments)]
    pub fn gate_up_experts(
        &self,
        out: u64,
        r#type: Type,
        (gate, up): (u64, u64),
        x: u64,
        (rows, columns): (usize, usize),
        (ids, each): (u64, usize),
        slots: usize,
    ) -> Option<cuda::Result<()>> {
        let function = match r#type {
            Type::Q4_K => self.q4_k_gate_up,
            Type::Q6_K => self.q6_k_gate_up,
            _ => return None,
        };
        Some(cuda::launch_grid(
            function,
            ((rows as u32).div_ceil(ROWS / 32), slots as u32),
            ROWS,
            0,
            &[
                Arg::Pointer(out),
                Arg::Pointer(gate),
                Arg::Pointer(up),
                Arg::Pointer(x),
                Arg::U32(rows as u32),
                Arg::U32(columns as u32),
                Arg::Pointer(ids),
                Arg::U32(each as u32),
            ],
        ))
    }

    /// x += the sum over r < `used` of weights[r] times expert ids[r]'s
    /// matrix (`each` bytes apart from `w`) times y's row r, in rank order:
    /// one token's down experts, mixed, the same bits as `multiply_experts`
    /// then `mix`. None for a type without the kernel.
    #[allow(clippy::too_many_arguments)]
    pub fn mix_experts(
        &self,
        x: u64,
        r#type: Type,
        w: u64,
        y: u64,
        (rows, columns): (usize, usize),
        (ids, each): (u64, usize),
        (weights, used): (u64, usize),
    ) -> Option<cuda::Result<()>> {
        let function = match r#type {
            Type::Q4_K => self.q4_k_mix,
            Type::Q6_K => self.q6_k_mix,
            _ => return None,
        };
        assert!(used <= 32, "a block holds at most 32 slots' warps");
        Some(cuda::launch(
            function,
            rows as u32,
            32 * used as u32,
            0,
            &[
                Arg::Pointer(x),
                Arg::Pointer(w),
                Arg::Pointer(y),
                Arg::U32(rows as u32),
                Arg::U32(columns as u32),
                Arg::Pointer(ids),
                Arg::U32(each as u32),
                Arg::Pointer(weights),
                Arg::U32(used as u32),
            ],
        ))
    }

    /// One token's heads made ready for attention, in one launch: each
    /// of the `heads` query heads at `q` and `kv_heads` key heads at `k`
    /// takes its norm (where `norms` isn't 0, as `rms_norm_tokens`), then
    /// its turn by `rotation` (as `rope_tokens`); the keys and the values
    /// at `v` then go to the cache as half floats (as `to_half`), at
    /// `cache`: the same bits as those launches. Only each head's first
    /// `rotated` values turn (all, `head`, but in a model that turns part).
    #[allow(clippy::too_many_arguments)]
    pub fn heads(
        &self,
        (q, k, v): (u64, u64, u64),
        (qnorm, knorm): (u64, u64),
        (kind, rotation): (Rotation, u64),
        (keys, values): (u64, u64),
        (head, heads, kv_heads): (usize, usize, usize),
        epsilon: f32,
        rotated: usize,
    ) -> cuda::Result<()> {
        cuda::launch(
            self.heads,
            (heads + 2 * kv_heads) as u32,
            NORM,
            0,
            &[
                Arg::Pointer(q),
                Arg::Pointer(k),
                Arg::Pointer(v),
                Arg::Pointer(qnorm),
                Arg::Pointer(knorm),
                Arg::Pointer(rotation),
                Arg::Pointer(keys),
                Arg::Pointer(values),
                Arg::U32(head as u32),
                Arg::U32(heads as u32),
                Arg::U32(kv_heads as u32),
                Arg::F32(epsilon),
                Arg::U32(u32::from(kind == Rotation::Halves)),
                Arg::U32(rotated as u32),
            ],
        )
    }

    /// Each `(out, w, rows)` = w x for Q4_K rows of `columns`, in one
    /// launch, each as `multiply` gives it: up to three matrices over the
    /// same x.
    pub fn multiply_three(
        &self,
        matrices: &[(u64, u64, usize)],
        x: u64,
        columns: usize,
    ) -> cuda::Result<()> {
        assert!(matrices.len() <= 3, "at most three matrices a launch");
        let at = |i: usize| matrices.get(i).copied().unwrap_or((0, 0, 0));
        let rows: usize = matrices.iter().map(|m| m.2).sum();
        let mut args = Vec::new();
        for i in 0..3 {
            let (out, w, rows) = at(i);
            args.extend([Arg::Pointer(out), Arg::Pointer(w), Arg::U32(rows as u32)]);
        }
        args.extend([Arg::Pointer(x), Arg::U32(columns as u32)]);
        cuda::launch(
            self.q4_k_three,
            (rows as u32).div_ceil(ROWS / 32),
            ROWS,
            0,
            &args,
        )
    }

    /// As `multiply_three` for Q8_0 rows over x in the CPU's Q8 blocks
    /// (`quantize_q8` of it), each as `multiply_q8_0_q8` gives it.
    pub fn multiply_q8_0_three(
        &self,
        matrices: &[(u64, u64, usize)],
        (bytes, scales, _): (u64, u64, u64),
        columns: usize,
    ) -> cuda::Result<()> {
        assert!(matrices.len() <= 3, "at most three matrices a launch");
        let at = |i: usize| matrices.get(i).copied().unwrap_or((0, 0, 0));
        let rows: usize = matrices.iter().map(|m| m.2).sum();
        let mut args = Vec::new();
        for i in 0..3 {
            let (out, w, rows) = at(i);
            args.extend([Arg::Pointer(out), Arg::Pointer(w), Arg::U32(rows as u32)]);
        }
        args.extend([
            Arg::Pointer(bytes),
            Arg::Pointer(scales),
            Arg::U32(columns as u32),
        ]);
        cuda::launch(
            self.q8_0_three,
            (rows as u32).div_ceil(ROWS / 32),
            ROWS,
            0,
            &args,
        )
    }

    /// out += w x for Q8_0 rows over x in Q8 blocks: `multiply_q8_0_q8`
    /// then `add`, in one launch, with the same bits.
    pub fn multiply_q8_0_add(
        &self,
        out: u64,
        w: u64,
        (bytes, scales, _): (u64, u64, u64),
        rows: usize,
        columns: usize,
    ) -> cuda::Result<()> {
        cuda::launch(
            self.q8_0_add,
            (rows as u32).div_ceil(ROWS / 32),
            ROWS,
            0,
            &[
                Arg::Pointer(out),
                Arg::Pointer(w),
                Arg::Pointer(bytes),
                Arg::Pointer(scales),
                Arg::U32(rows as u32),
                Arg::U32(columns as u32),
            ],
        )
    }

    /// As `gate_up_experts` for Q8_0 experts over one token's x in Q8
    /// blocks: the same bits as `multiply_q8_0_q8_experts` for each, then
    /// `swiglu`.
    pub fn gate_up_q8_0_experts(
        &self,
        out: u64,
        (gate, up): (u64, u64),
        (bytes, scales, _): (u64, u64, u64),
        (rows, columns): (usize, usize),
        (ids, each): (u64, usize),
        slots: usize,
    ) -> cuda::Result<()> {
        cuda::launch_grid(
            self.q8_0_gate_up,
            ((rows as u32).div_ceil(ROWS / 32), slots as u32),
            ROWS,
            0,
            &[
                Arg::Pointer(out),
                Arg::Pointer(gate),
                Arg::Pointer(up),
                Arg::Pointer(bytes),
                Arg::Pointer(scales),
                Arg::U32(rows as u32),
                Arg::U32(columns as u32),
                Arg::Pointer(ids),
                Arg::U32(each as u32),
                Arg::U32(slots as u32),
            ],
        )
    }

    /// As `mix_experts` for Q8_0 experts over the slots' inputs in Q8
    /// blocks, a row each: the same bits as `multiply_q8_0_q8_experts`
    /// then `mix`.
    pub fn mix_q8_0_experts(
        &self,
        x: u64,
        w: u64,
        (bytes, scales, _): (u64, u64, u64),
        (rows, columns): (usize, usize),
        (ids, each): (u64, usize),
        (weights, used): (u64, usize),
    ) -> cuda::Result<()> {
        assert!(used <= 32, "a block holds at most 32 slots' warps");
        cuda::launch(
            self.q8_0_mix,
            rows as u32,
            32 * used as u32,
            0,
            &[
                Arg::Pointer(x),
                Arg::Pointer(w),
                Arg::Pointer(bytes),
                Arg::Pointer(scales),
                Arg::U32(rows as u32),
                Arg::U32(columns as u32),
                Arg::Pointer(ids),
                Arg::U32(each as u32),
                Arg::U32(1),
                Arg::Pointer(weights),
                Arg::U32(used as u32),
            ],
        )
    }

    /// out += w x for Q4_K rows: `multiply` then `add`, in one launch, with
    /// the same bits.
    pub fn multiply_add(
        &self,
        out: u64,
        w: u64,
        x: u64,
        rows: usize,
        columns: usize,
    ) -> cuda::Result<()> {
        cuda::launch(
            self.q4_k_add,
            (rows as u32).div_ceil(ROWS / 32),
            ROWS,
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

    /// As `multiply_experts` for Q8_0 rows over inputs in Q8 blocks
    /// (`quantize_q8` of them, a row each).
    #[allow(clippy::too_many_arguments)]
    pub fn multiply_q8_0_q8_experts(
        &self,
        out: u64,
        w: u64,
        (bytes, scales, _): (u64, u64, u64),
        (rows, columns): (usize, usize),
        (ids, each, per): (u64, usize, usize),
        slots: usize,
    ) -> cuda::Result<()> {
        cuda::launch_grid(
            self.q8_0_q8_experts,
            ((rows as u32).div_ceil(ROWS / 32), slots as u32),
            ROWS,
            0,
            &[
                Arg::Pointer(out),
                Arg::Pointer(w),
                Arg::Pointer(bytes),
                Arg::Pointer(scales),
                Arg::U32(rows as u32),
                Arg::U32(columns as u32),
                Arg::Pointer(ids),
                Arg::U32(each as u32),
                Arg::U32(per as u32),
            ],
        )
    }

    /// x's row t += the sum over r < `used` of weights[t used + r] times
    /// slots' row t used + r, in r's order from zero: `n` tokens of
    /// `width`, as the CPU adds a mixture's experts.
    pub fn mix(
        &self,
        x: u64,
        slots: u64,
        weights: u64,
        width: usize,
        used: usize,
        n: usize,
    ) -> cuda::Result<()> {
        cuda::launch_grid(
            self.mix,
            ((width as u32).div_ceil(ELEMENTS), n as u32),
            ELEMENTS,
            0,
            &[
                Arg::Pointer(x),
                Arg::Pointer(slots),
                Arg::Pointer(weights),
                Arg::U32(width as u32),
                Arg::U32(used as u32),
            ],
        )
    }

    /// out = w x for f32 rows and `n` inputs, `columns` each.
    pub fn multiply_f32(
        &self,
        out: u64,
        w: u64,
        x: u64,
        rows: usize,
        columns: usize,
        n: usize,
    ) -> cuda::Result<()> {
        cuda::launch_grid(
            self.f32_batch,
            ((rows as u32).div_ceil(ROWS / 32), n as u32),
            ROWS,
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

    /// out = x as half-precision floats, `n` of them.
    pub fn to_half(&self, out: u64, x: u64, n: usize) -> cuda::Result<()> {
        elements(self.to_half, out, x, n)
    }

    /// gate = silu(gate) * up, `n` floats.
    pub fn swiglu(&self, gate: u64, up: u64, n: usize) -> cuda::Result<()> {
        elements(self.swiglu, gate, up, n)
    }

    /// Turns `pairs` pairs of `x` by `rotation`'s cosines and sines, a
    /// head of `half` pairs at a time.
    pub fn rope(&self, x: u64, rotation: u64, pairs: usize, half: usize) -> cuda::Result<()> {
        self.rope_tokens(Rotation::Adjacent, x, rotation, pairs, half, 1, 0, 0)
    }

    /// As `rope` for `tokens` tokens in one launch, each one's x `xstride`
    /// floats after the last's and its rotation `tstride` floats after.
    #[allow(clippy::too_many_arguments)]
    pub fn rope_tokens(
        &self,
        kind: Rotation,
        x: u64,
        rotation: u64,
        pairs: usize,
        half: usize,
        tokens: usize,
        xstride: usize,
        tstride: usize,
    ) -> cuda::Result<()> {
        let function = match kind {
            Rotation::Adjacent => self.rope,
            Rotation::Halves => self.rope_halves,
        };
        cuda::launch_grid(
            function,
            ((pairs as u32).div_ceil(ELEMENTS), tokens as u32),
            ELEMENTS,
            0,
            &[
                Arg::Pointer(x),
                Arg::Pointer(rotation),
                Arg::U32(pairs as u32),
                Arg::U32(half as u32),
                Arg::U32(xstride as u32),
                Arg::U32(tstride as u32),
            ],
        )
    }

    /// out = RMSNorm(x) * weight, `n` floats.
    pub fn rms_norm(
        &self,
        out: u64,
        x: u64,
        weight: u64,
        n: usize,
        epsilon: f32,
    ) -> cuda::Result<()> {
        self.rms_norm_tokens(out, x, weight, n, epsilon, 1)
    }

    /// As `rms_norm` for `tokens` tokens, `n` floats apart, in one launch.
    pub fn rms_norm_tokens(
        &self,
        out: u64,
        x: u64,
        weight: u64,
        n: usize,
        epsilon: f32,
        tokens: usize,
    ) -> cuda::Result<()> {
        cuda::launch(
            self.rms_norm,
            tokens as u32,
            NORM,
            0,
            &[
                Arg::Pointer(out),
                Arg::Pointer(x),
                Arg::Pointer(weight),
                Arg::U32(n as u32),
                Arg::F32(epsilon),
                Arg::U32(n as u32),
            ],
        )
    }

    /// out = w x, for `rows` rows of `columns` weights of `r#type` at `w`.
    pub fn multiply(
        &self,
        out: u64,
        r#type: Type,
        w: u64,
        x: u64,
        rows: usize,
        columns: usize,
    ) -> cuda::Result<()> {
        let function = match r#type {
            Type::Q8_0 => self.q8_0,
            Type::Q4_K => self.q4_k,
            Type::Q6_K => self.q6_k,
            other => panic!("the GPU doesn't multiply {other:?}"),
        };
        cuda::launch(
            function,
            (rows as u32).div_ceil(ROWS / 32),
            ROWS,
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

    /// out = w x for each of `n` inputs, `columns` floats apart at `x`,
    /// into `rows` floats apart at `out`: the k-quants' batched kernels
    /// read each row's weights once for eight inputs; Q8_0, an input at a
    /// time.
    #[allow(clippy::too_many_arguments)]
    pub fn multiply_batch(
        &self,
        out: u64,
        r#type: Type,
        w: u64,
        x: u64,
        rows: usize,
        columns: usize,
        n: usize,
    ) -> cuda::Result<()> {
        let function = match r#type {
            Type::Q4_K => self.q4_k_batch,
            Type::Q6_K => self.q6_k_batch,
            _ => {
                for t in 0..n {
                    let (o, i) = ((t * rows * 4) as u64, (t * columns * 4) as u64);
                    self.multiply(out + o, r#type, w, x + i, rows, columns)?;
                }
                return Ok(());
            }
        };
        // Q6_K's blocks share their inputs in shared memory, eight rows a
        // block; Q4_K's read them straight, four, which measured faster.
        // Q4_K's warps take sixteen tokens each, so its unpacking of each
        // super-block is spread over more of them; Q6_K's, eight.
        let (block, tokens) = if r#type == Type::Q6_K {
            (BATCH_ROWS, BATCH_TOKENS)
        } else {
            (ROWS, 2 * BATCH_TOKENS)
        };
        cuda::launch_grid(
            function,
            (
                (rows as u32).div_ceil(block / 32),
                (n as u32).div_ceil(tokens),
            ),
            block,
            0,
            &[
                Arg::Pointer(out),
                Arg::Pointer(w),
                Arg::Pointer(x),
                Arg::U32(rows as u32),
                Arg::U32(columns as u32),
                Arg::U32(n as u32),
            ],
        )
    }

    /// For each of `tokens` tokens, `heads * head` floats apart in `q` and
    /// `out`, the first over `positions` positions and each after over one
    /// more: each query head of `q` over its positions of keys and
    /// values, `kv` floats a position, a key and value head shared by each
    /// `group` query heads: out = softmax(q k / sqrt(head)) v.
    #[allow(clippy::too_many_arguments)]
    pub fn attention(
        &self,
        out: u64,
        q: u64,
        keys: u64,
        values: u64,
        heads: usize,
        positions: usize,
        head: usize,
        kv: usize,
        group: usize,
        tokens: usize,
    ) -> cuda::Result<()> {
        // The last token's positions, the most scores a block keeps.
        let most = positions + tokens - 1;
        cuda::launch_grid(
            self.attention,
            (heads as u32, tokens as u32),
            HEAD,
            4 * most as u32,
            &[
                Arg::Pointer(out),
                Arg::Pointer(q),
                Arg::Pointer(keys),
                Arg::Pointer(values),
                Arg::U32(positions as u32),
                Arg::U32(head as u32),
                Arg::U32(kv as u32),
                Arg::U32(group as u32),
                Arg::F32(1.0 / (head as f32).sqrt()),
                Arg::U32((heads * head) as u32),
            ],
        )
    }
}

impl Kernels {
    /// The CPU transformer's Q8 blocks of `floats` floats at `x`: a byte
    /// each at `bytes`, and a scale and a sum (i32) each 32 at `scales`
    /// and `sums`.
    pub fn quantize_q8(
        &self,
        bytes: u64,
        scales: u64,
        sums: u64,
        x: u64,
        floats: usize,
    ) -> cuda::Result<()> {
        let blocks = (floats / 32) as u32;
        cuda::launch(
            self.quantize_q8,
            blocks.div_ceil(ROWS / 32),
            ROWS,
            0,
            &[
                Arg::Pointer(bytes),
                Arg::Pointer(scales),
                Arg::Pointer(sums),
                Arg::Pointer(x),
                Arg::U32(blocks),
            ],
        )
    }

    /// out = w x for Q4_K rows and `n` inputs in Q8 blocks (`quantize_q8`
    /// of them, `columns` each), as the CPU transformer multiplies them.
    #[allow(clippy::too_many_arguments)]
    pub fn multiply_q4_k_q8(
        &self,
        out: u64,
        w: u64,
        (bytes, scales, sums): (u64, u64, u64),
        rows: usize,
        columns: usize,
        n: usize,
    ) -> cuda::Result<()> {
        cuda::launch_grid(
            self.q4_k_q8,
            (
                (rows as u32).div_ceil(ROWS / 32),
                (n as u32).div_ceil(BATCH_TOKENS),
            ),
            ROWS,
            0,
            &[
                Arg::Pointer(out),
                Arg::Pointer(w),
                Arg::Pointer(bytes),
                Arg::Pointer(scales),
                Arg::Pointer(sums),
                Arg::U32(rows as u32),
                Arg::U32(columns as u32),
                Arg::U32(n as u32),
            ],
        )
    }

    /// out = w x for Q8_0 rows and `n` inputs in Q8 blocks (`quantize_q8`
    /// of them, `columns` each), as the CPU transformer, and llama.cpp,
    /// multiply them: each block's byte products summed, scaled once.
    pub fn multiply_q8_0_q8(
        &self,
        out: u64,
        w: u64,
        (bytes, scales, _): (u64, u64, u64),
        rows: usize,
        columns: usize,
        n: usize,
    ) -> cuda::Result<()> {
        cuda::launch_grid(
            self.q8_0_q8,
            ((rows as u32).div_ceil(ROWS / 32), n as u32),
            ROWS,
            0,
            &[
                Arg::Pointer(out),
                Arg::Pointer(w),
                Arg::Pointer(bytes),
                Arg::Pointer(scales),
                Arg::U32(rows as u32),
                Arg::U32(columns as u32),
            ],
        )
    }

    /// As `attention` for `tokens` tokens of a prompt, eight at a time,
    /// each key and value read once for the eight; one token alone takes
    /// attention_one, the same arithmetic without the other seven's.
    #[allow(clippy::too_many_arguments)]
    pub fn attention_batch(
        &self,
        out: u64,
        q: u64,
        keys: u64,
        values: u64,
        heads: usize,
        positions: usize,
        head: usize,
        kv: usize,
        group: usize,
        tokens: usize,
    ) -> cuda::Result<()> {
        let function = if tokens == 1 {
            self.attention_one
        } else {
            self.attention_batch
        };
        let shape = (heads, positions, head, kv, group, tokens);
        self.attend(function, out, q, keys, values, shape)
    }

    /// attention_batch, or attention_one, `function`, on `tokens` tokens:
    /// (heads, positions, head, kv, group, tokens).
    pub fn attend(
        &self,
        function: Function,
        out: u64,
        q: u64,
        keys: u64,
        values: u64,
        (heads, positions, head, kv, group, tokens): (usize, usize, usize, usize, usize, usize),
    ) -> cuda::Result<()> {
        cuda::launch_grid(
            function,
            (heads as u32, (tokens as u32).div_ceil(8)),
            HEAD,
            0,
            &[
                Arg::Pointer(out),
                Arg::Pointer(q),
                Arg::Pointer(keys),
                Arg::Pointer(values),
                Arg::U32(positions as u32),
                Arg::U32(head as u32),
                Arg::U32(kv as u32),
                Arg::U32(group as u32),
                Arg::F32(1.0 / (head as f32).sqrt()),
                Arg::U32((heads * head) as u32),
                Arg::U32(tokens as u32),
            ],
        )
    }
}

/// One of the kernels that take an element a thread.
fn elements(function: Function, a: u64, b: u64, n: usize) -> cuda::Result<()> {
    cuda::launch(
        function,
        (n as u32).div_ceil(ELEMENTS),
        ELEMENTS,
        0,
        &[Arg::Pointer(a), Arg::Pointer(b), Arg::U32(n as u32)],
    )
}

/// One layer's norms, on the GPU.
struct Norms {
    attention: Buffer,
    ffn: Buffer,
    /// Each head's own norm of the queries and keys, where the model has
    /// them (Qwen3).
    q: Option<Buffer>,
    k: Option<Buffer>,
}

pub struct Model {
    /// The most tokens a prefill runs at once: `BATCH`, or a mixture's
    /// `MIXTURE_BATCH`.
    batch: usize,
    weights: Weights,
    kernels: Kernels,
    /// The model's whole file, which the matrices are in.
    file: Buffer,
    norms: Vec<Norms>,
    /// The routers' scores of a batch's tokens, where the model is a
    /// mixture of experts.
    scores: Buffer,
    /// A batch's tokens for one expert, gathered; its outputs for them;
    /// each output in its token's slot, by its rank; and the rows, slots
    /// and weights (u32, u32, f32).
    grouped: Buffer,
    expert_out: Buffer,
    slots: Buffer,
    rows_of: Buffer,
    slots_of: Buffer,
    weights_of: Buffer,
    /// A batch's chosen experts, a u32 a slot.
    chosen: Buffer,
    output_norm: Buffer,
    /// Keys and values, by layer, then position, as f16.
    keys: Buffer,
    values: Buffer,
    /// The rotation at the token's position: a cosine and sine a pair.
    rotation: Buffer,
    // Working space.
    x: Buffer,
    normed: Buffer,
    q: Buffer,
    k: Buffer,
    v: Buffer,
    attended: Buffer,
    gate: Buffer,
    up: Buffer,
    /// A prefill's inputs in the CPU's Q8 blocks, for Q4_K's products:
    /// a byte each, and a scale and a sum each 32.
    bytes8: Buffer,
    scales8: Buffer,
    sums8: Buffer,
    logits: Buffer,
    // The CPU's side.
    row: Vec<u8>,
    embedded: Vec<f32>,
    out: Vec<f32>,
    /// Each sequence's keys, values and last logits, the active one's in
    /// `keys`, `values` and `out`.
    sequences: crate::sequences::Sequences<Parked>,
}

/// A sequence's own state, while another's is in the model's buffers.
pub struct Parked {
    keys: Buffer,
    values: Buffer,
    out: Vec<f32>,
}

/// A model's file on the partition: its parts, in their order (one,
/// unless it's split), read as one flat file, its parts back to back.
pub struct Source {
    /// Each part's file, opened, and its offset and length in it.
    parts: Vec<(File, u64, u64)>,
    /// Where it's read from, for what's said.
    device: String,
    pub length: usize,
}

impl Source {
    /// The model whose files are `parts`, each `(device, offset,
    /// length)`, in any order, and its header, read across them, so its
    /// tensors are where they sit in the flat file. Its files are on the
    /// models partition, or each its own device, read through dm-verity.
    pub fn open(parts: &[(String, u64, u64)]) -> Result<(Source, gguf::Header), String> {
        let length: u64 = parts.iter().map(|&(_, _, length)| length).sum();
        let length = usize::try_from(length).map_err(|_| "the model is too large".to_owned())?;
        let open =
            |device: &str| File::open(device).map_err(|err| format!("opening {device}: {err}"));
        // A part from its start, `length` bytes.
        let part = |device: &str, offset: u64, length: u64| -> Result<_, String> {
            let mut file = open(device)?;
            file.seek(SeekFrom::Start(offset))
                .map_err(|err| format!("reading the model from {device}: {err}"))?;
            Ok(BufReader::new(file.take(length)))
        };
        // A split model's parts in their order, `split.no`, as gguf lays
        // them back to back.
        let mut ordered = Vec::new();
        for (device, offset, length) in parts {
            let no = match parts.len() {
                1 => 0,
                _ => gguf::read(part(device, *offset, *length)?)
                    .map_err(|err| format!("a part's header: {err}"))?
                    .get("split.no")
                    .and_then(gguf::Value::as_u64)
                    .unwrap_or(0),
            };
            ordered.push((no, device.clone(), *offset, *length));
        }
        ordered.sort_by_key(|(no, ..)| *no);
        let readers = ordered
            .iter()
            .map(|(_, device, offset, length)| Ok((part(device, *offset, *length)?, *length)))
            .collect::<Result<Vec<_>, String>>()?;
        let header =
            gguf::read_parts(readers).map_err(|err| format!("the model's header: {err}"))?;
        // Only the NemoChonk decoder checks and dispatches MXFP4 experts.
        if !transformer::nemochonk::is(&header)
            && let Some(t) = header.tensors.iter().find(|t| t.r#type == Type::MXFP4)
        {
            return Err(format!("the GPU cannot multiply MXFP4 tensor {}", t.name));
        }
        let mut devices: Vec<&str> = ordered
            .iter()
            .map(|(_, device, ..)| device.as_str())
            .collect();
        devices.dedup();
        let source = Source {
            parts: ordered
                .iter()
                .map(|(_, device, offset, length)| Ok((open(device)?, *offset, *length)))
                .collect::<Result<_, String>>()?,
            device: devices.join(", "),
            length,
        };
        Ok((source, header))
    }

    /// `n` bytes from `at` in the flat file.
    pub fn read(&mut self, at: u64, n: usize) -> std::io::Result<Vec<u8>> {
        let mut bytes = vec![0; n];
        read_flat(&mut self.parts, at, &mut bytes)?;
        Ok(bytes)
    }

    /// The whole flat file on the GPU, a piece at a time, so loading holds
    /// no more than a piece of it in the CPU's memory.
    pub fn upload(&mut self, context: &Context) -> Result<Buffer, String> {
        let started = std::time::Instant::now();
        let on_gpu = Buffer::new(context, self.length).map_err(|err| format!("the GPU: {err}"))?;
        // A piece is read while the one before is copied, so the two take
        // as long as the slower.
        let (length, device) = (self.length, self.device.clone());
        let parts = &mut self.parts;
        let (pieces, read) = std::sync::mpsc::sync_channel::<(usize, Vec<u8>)>(1);
        let (back, spare) = std::sync::mpsc::channel::<Vec<u8>>();
        let mut copying = Duration::ZERO;
        let reading = std::thread::scope(|scope| -> Result<Duration, String> {
            let reader = scope.spawn(move || -> Result<Duration, String> {
                let mut spent = Duration::ZERO;
                let mut at = 0;
                while at < length {
                    let mut piece = spare
                        .try_recv()
                        .unwrap_or_else(|_| vec![0; PIECE.min(length)]);
                    piece.resize(PIECE.min(length - at), 0);
                    let started = std::time::Instant::now();
                    read_flat(parts, at as u64, &mut piece)
                        .map_err(|err| format!("reading the model from {device}: {err}"))?;
                    spent += started.elapsed();
                    let n = piece.len();
                    if pieces.send((at, piece)).is_err() {
                        break;
                    }
                    at += n;
                }
                Ok(spent)
            });
            for (at, piece) in read {
                let started = std::time::Instant::now();
                let written = on_gpu.write(at, &piece);
                copying += started.elapsed();
                if let Err(err) = written {
                    // The reader stops at its next piece, its channel gone.
                    return Err(format!("the GPU: {err}"));
                }
                let _ = back.send(piece);
            }
            reader
                .join()
                .map_err(|_| "the model's reader failed".to_owned())?
        })?;
        let gib = self.length as f64 / f64::from(1 << 30);
        println!(
            "gpu: {gib:.1} GiB to the GPU in {:.1} s: reading {:.1} s, copying {:.1} s, side by side",
            started.elapsed().as_secs_f64(),
            reading.as_secs_f64(),
            copying.as_secs_f64()
        );
        Ok(on_gpu)
    }
}

/// Reads `out.len()` bytes from `at` in the model's flat file: its `parts`,
/// each `(file, offset, length)`, back to back.
fn read_flat(
    parts: &mut [(File, u64, u64)],
    mut at: u64,
    mut out: &mut [u8],
) -> std::io::Result<()> {
    for (models, offset, length) in parts.iter_mut() {
        let (offset, length) = (*offset, *length);
        if out.is_empty() {
            break;
        }
        if at >= length {
            at -= length;
            continue;
        }
        let n = out.len().min((length - at) as usize);
        models.seek(SeekFrom::Start(offset + at))?;
        models.read_exact(&mut out[..n])?;
        out = &mut out[n..];
        at = 0;
    }
    if out.is_empty() {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "past the model's end",
        ))
    }
}

/// The matrices' types the GPU runs.
fn runs(r#type: Type) -> bool {
    matches!(r#type, Type::Q8_0 | Type::Q4_K | Type::Q6_K)
}

impl Model {
    /// Reads the model whose files are `parts`, each `(offset, length)`
    /// in `device`, in order, and puts them on the GPU back to back, one
    /// flat file whose tensors are where the model's header says, keeping
    /// keys and values for `context` tokens.
    pub fn load(
        context: &Context,
        cubin: &[u8],
        device: &str,
        parts: &[(u64, u64)],
        tokens: u32,
    ) -> Result<Model, String> {
        let parts: Vec<(String, u64, u64)> = parts
            .iter()
            .map(|&(offset, length)| (device.to_owned(), offset, length))
            .collect();
        let (source, header) = Source::open(&parts)?;
        Model::load_from(
            context,
            cubin,
            (source, &header),
            crate::sequences::Window::new(tokens, 1),
        )
    }

    /// As `load`, from a model's `source`, its header read.
    pub fn load_from(
        context: &Context,
        cubin: &[u8],
        (mut source, header): (Source, &gguf::Header),
        window: crate::sequences::Window,
    ) -> Result<Model, String> {
        let gpu = |err: cuda::Error| format!("the GPU: {err}");
        let length = source.length;
        let mut weights = Weights::read(header, length, usize::MAX, &mut |range| {
            Ok(source.read(range.start as u64, range.len())?)
        })
        .map_err(|err| err.to_string())?;
        window.check(weights.config.context, POSITIONS)?;
        let output = weights.output.as_ref().unwrap_or(&weights.embedding);
        let mut matrices = vec![("output", output)];
        for layer in &weights.layers {
            matrices.extend([
                ("attn_q", &layer.q),
                ("attn_k", &layer.k),
                ("attn_v", &layer.v),
                ("attn_output", &layer.o),
                ("ffn_gate", &layer.gate),
                ("ffn_up", &layer.up),
                ("ffn_down", &layer.down),
            ]);
        }
        if let Some((name, m)) = matrices.iter().find(|(_, m)| !runs(m.r#type)) {
            return Err(format!(
                "the GPU runs Q8_0, Q4_K and Q6_K matrices, and {name} is {:?}",
                m.r#type
            ));
        }

        // A mixture's routers are multiplied here as f32, as models keep them.
        if let Some(router) = weights
            .layers
            .iter()
            .filter_map(|layer| layer.experts.as_ref())
            .map(|experts| &experts.router)
            .find(|router| router.r#type != Type::F32)
        {
            return Err(format!(
                "the GPU takes a mixture's router as F32, and this one is {:?}",
                router.r#type
            ));
        }

        let kernels = Kernels::load(context, cubin).map_err(gpu)?;
        let on_gpu = source.upload(context)?;
        weights.config.context = window.select(
            context,
            transformer::context::Cache::dense(&weights.config),
            POSITIONS,
        )?;
        let c = &weights.config;
        let floats = |values: &[f32]| -> Result<Buffer, String> {
            let buffer = Buffer::new(context, 4 * values.len()).map_err(gpu)?;
            buffer.write_floats(0, values).map_err(gpu)?;
            Ok(buffer)
        };
        let space = |floats: usize| Buffer::new(context, 4 * floats).map_err(gpu);
        // The widest input a prefill's Q4_K products take in Q8 blocks.
        let widest = c.embedding.max(c.hidden).max(c.query());
        let norms = weights
            .layers
            .iter()
            .map(|layer| {
                Ok(Norms {
                    attention: floats(&layer.attention_norm)?,
                    ffn: floats(&layer.ffn_norm)?,
                    q: layer.q_norm.as_deref().map(floats).transpose()?,
                    k: layer.k_norm.as_deref().map(floats).transpose()?,
                })
            })
            .collect::<Result<_, String>>()?;
        let cache = c.layers * c.context * c.kv();
        let batch = if c.experts.is_some() {
            MIXTURE_BATCH
        } else {
            BATCH
        };
        Ok(Model {
            batch,
            output_norm: floats(&weights.output_norm)?,
            keys: Buffer::new(context, 2 * cache).map_err(gpu)?,
            values: Buffer::new(context, 2 * cache).map_err(gpu)?,
            // Room for a prefill's batch; a token at a time uses the first.
            k: space(batch * c.kv())?,
            v: space(batch * c.kv())?,
            rotation: space(batch * c.head())?,
            x: space(batch * c.embedding)?,
            normed: space(batch * c.embedding)?,
            // Queries are heads × head wide, which a model may set apart
            // from the embedding (Qwen3's 4B: 32 × 128 over 2,560).
            q: space(batch * c.query())?,
            attended: space(batch * c.query())?,
            gate: space(batch * c.hidden)?,
            up: space(batch * c.hidden)?,
            bytes8: Buffer::new(context, batch * widest).map_err(gpu)?,
            scales8: space(batch * widest / 32)?,
            sums8: space(batch * widest / 32)?,
            logits: space(c.vocabulary)?,
            row: vec![0; weights.embedding.row_bytes()],
            embedded: vec![0.0; c.embedding],
            out: vec![0.0; c.vocabulary],
            sequences: Default::default(),
            norms,
            scores: space(batch * c.experts.map_or(1, |ex| ex.count))?,
            grouped: space(batch * c.embedding)?,
            expert_out: space(batch * c.embedding)?,
            slots: space(batch * c.experts.map_or(1, |ex| ex.used) * c.embedding)?,
            rows_of: space(batch * c.experts.map_or(1, |ex| ex.used))?,
            slots_of: space(batch * c.experts.map_or(1, |ex| ex.used))?,
            weights_of: space(batch * c.experts.map_or(1, |ex| ex.used))?,
            chosen: space(batch * c.experts.map_or(1, |ex| ex.used))?,
            file: on_gpu,
            kernels,
            weights,
        })
    }

    /// The most tokens a prefill runs at once.
    pub fn batch_size(&self) -> usize {
        self.batch
    }

    /// The GPU's bytes each sequence takes: its keys and values.
    pub fn bytes_per_sequence(&self) -> u64 {
        (self.keys.len() + self.values.len()) as u64
    }

    /// Adds sequences up to `wanted`, while the GPU keeps `ROOM` free after
    /// each, and says how many it keeps.
    pub fn grow(&mut self, context: &Context, wanted: usize) -> usize {
        let bytes = self.bytes_per_sequence() as usize;
        while self.sequences.count() < wanted {
            let fits = context
                .memory()
                .is_ok_and(|(free, _)| free >= bytes + crate::sequences::ROOM);
            let made = fits
                .then(|| {
                    Some(Parked {
                        keys: Buffer::new(context, self.keys.len()).ok()?,
                        values: Buffer::new(context, self.values.len()).ok()?,
                        out: vec![0.0; self.out.len()],
                    })
                })
                .flatten();
            match made {
                Some(parked) => self.sequences.add(parked),
                None => break,
            }
        }
        self.sequences.count()
    }

    /// Keeps `count` sequences, as many as fit when more (see `grow`), the
    /// highest-numbered going when fewer; says how many it keeps.
    pub fn keep_sequences(&mut self, context: &Context, count: usize) -> usize {
        let (keys, values, out) = (&mut self.keys, &mut self.values, &mut self.out);
        self.sequences.keep(count, |parked| {
            std::mem::swap(keys, &mut parked.keys);
            std::mem::swap(values, &mut parked.values);
            std::mem::swap(out, &mut parked.out);
        });
        self.grow(context, count)
    }

    /// Makes `sequence` the one the next calls run in.
    pub fn select(&mut self, sequence: u32) -> Result<(), String> {
        let (keys, values, out) = (&mut self.keys, &mut self.values, &mut self.out);
        self.sequences.select(sequence, |parked| {
            std::mem::swap(keys, &mut parked.keys);
            std::mem::swap(values, &mut parked.values);
            std::mem::swap(out, &mut parked.out);
        })
    }

    pub fn vocabulary(&self) -> usize {
        self.weights.config.vocabulary
    }

    pub fn context(&self) -> usize {
        self.weights.config.context
    }

    /// The last token's logits, as `forward` gave them.
    pub fn last(&self) -> &[f32] {
        &self.out
    }

    /// Runs `token` at `position`, as `Transformer::forward` does, and
    /// gives the next token's logits.
    pub fn forward(
        &mut self,
        token: u32,
        position: u32,
        watch: &mut Stopwatch,
    ) -> Result<&[f32], String> {
        let c = &self.weights.config;
        let (token, position) = (token as usize, position as usize);
        if token >= c.vocabulary {
            return Err(format!("token {token} is past the vocabulary"));
        }
        if position >= c.context {
            return Err(format!("position {position} is past the context"));
        }
        // A mixture of experts goes the batch's way, one token long.
        if c.experts.is_some() {
            self.batch(&[token as u32], position, watch)
        } else {
            self.run(token, position, watch)
        }
        .map_err(|err| format!("the GPU: {err}"))?;
        Ok(&self.out)
    }

    /// Runs `tokens` at positions from `start`, as `forward` would each in
    /// turn, `batch` at a time: every one's keys and values to the cache,
    /// and gives the last one's logits.
    pub fn prefill(
        &mut self,
        tokens: &[u32],
        start: u32,
        watch: &mut Stopwatch,
    ) -> Result<&[f32], String> {
        let c = &self.weights.config;
        if tokens.is_empty() {
            return Err("nothing to run".to_owned());
        }
        if let Some(&token) = tokens.iter().find(|&&t| t as usize >= c.vocabulary) {
            return Err(format!("token {token} is past the vocabulary"));
        }
        let start = start as usize;
        if start + tokens.len() > c.context {
            return Err(format!(
                "position {} is past the context",
                start + tokens.len() - 1
            ));
        }
        // One token goes the way a token at a time does: the batched
        // kernels work a chunk of tokens whatever its size.
        if let [token] = tokens {
            return self.forward(*token, start as u32, watch);
        }
        let size = self.batch;
        for (n, batch) in tokens.chunks(size).enumerate() {
            // The first batch is timed step by step, when the watch times.
            let mut unwatched = Stopwatch::default();
            let watch = if n == 0 { &mut *watch } else { &mut unwatched };
            self.batch(batch, start + n * size, watch)
                .map_err(|err| format!("the GPU: {err}"))?;
        }
        Ok(&self.out)
    }

    fn batch(&mut self, tokens: &[u32], start: usize, watch: &mut Stopwatch) -> cuda::Result<()> {
        let c = &self.weights.config;
        let k = &self.kernels;
        let (e, kv, head, hidden) = (c.embedding, c.kv(), c.head(), c.hidden);
        let query = c.query();
        let n = tokens.len();
        let f = |floats: usize| (4 * floats) as u64;

        // Each token's embedding, and its position's rotation.
        let embedding = &self.weights.embedding;
        for (t, &token) in tokens.iter().enumerate() {
            let at = embedding.bytes.start + token as usize * self.row.len();
            self.file.read(at, &mut self.row)?;
            embedding
                .r#type
                .dequantize(&self.row, &mut self.embedded)
                .expect("the embedding's rows are whole blocks");
            self.x.write_floats(t * e * 4, &self.embedded)?;
            self.rotation
                .write_floats(t * head * 4, &self.weights.rotation(start + t))?;
        }
        watch.lap("embedding")?;

        let file = &self.file;
        let q8 = (self.bytes8.at(0), self.scales8.at(0), self.sums8.at(0));
        // Q4_K's products take their inputs in the CPU's Q8 blocks, as the
        // CPU transformer multiplies (decided by the designer, 2026-12-14);
        // the others, as floats.
        let multiply = |out: u64, m: &Matrix, x: u64| {
            let w = file.at(m.bytes.start);
            if m.r#type == Type::Q8_0 {
                // Q8_0's inputs in the CPU's Q8 blocks, as it and llama.cpp
                // multiply them (decided by the designer, 2026-12-14).
                k.quantize_q8(q8.0, q8.1, q8.2, x, n * m.columns)?;
                k.multiply_q8_0_q8(out, w, q8, m.rows, m.columns, n)
            } else if m.r#type == Type::Q4_K && Q4_K_IN_Q8 {
                k.quantize_q8(q8.0, q8.1, q8.2, x, n * m.columns)?;
                k.multiply_q4_k_q8(out, w, q8, m.rows, m.columns, n)
            } else if n == 1 && m.r#type == Type::Q4_K {
                // One token, as when writing: the one-token kernel, the
                // batched one's arithmetic for a token (the same bits,
                // checked at start) without its sixteen tokens' work.
                k.multiply(out, m.r#type, w, x, m.rows, m.columns)
            } else {
                k.multiply_batch(out, m.r#type, w, x, m.rows, m.columns, n)
            }
        };
        let norm = |out: u64, x: u64, weight: &Buffer| {
            k.rms_norm_tokens(out, x, weight.at(0), e, c.epsilon, n)
        };
        let (x, normed, q) = (self.x.at(0), self.normed.at(0), self.q.at(0));
        let (kb, vb, attended) = (self.k.at(0), self.v.at(0), self.attended.at(0));
        let (gate, up, rotation) = (self.gate.at(0), self.up.at(0), self.rotation.at(0));

        for (l, layer) in self.weights.layers.iter().enumerate() {
            let norms = &self.norms[l];
            norm(normed, x, &norms.attention)?;
            watch.lap("rms_norm")?;
            // One token: its query, key and value products, those of
            // Q4_K, or of Q8_0 (over the input quantized once), in one
            // launch, as the one-token kernels give each.
            let products = [(q, &layer.q), (kb, &layer.k), (vb, &layer.v)];
            let fusable = |t: Type| matches!(t, Type::Q4_K | Type::Q8_0);
            if n == 1 && products.iter().any(|(_, m)| fusable(m.r#type)) {
                let (mut q4_k, mut q8_0) = (Vec::new(), Vec::new());
                for (out, m) in products {
                    let three = (out, file.at(m.bytes.start), m.rows);
                    match m.r#type {
                        _ if m.columns != layer.q.columns => multiply(out, m, normed)?,
                        Type::Q4_K => q4_k.push(three),
                        Type::Q8_0 => q8_0.push(three),
                        _ => multiply(out, m, normed)?,
                    }
                }
                if !q4_k.is_empty() {
                    k.multiply_three(&q4_k, normed, layer.q.columns)?;
                }
                if !q8_0.is_empty() {
                    k.quantize_q8(q8.0, q8.1, q8.2, normed, layer.q.columns)?;
                    k.multiply_q8_0_three(&q8_0, q8, layer.q.columns)?;
                }
                watch.lap("query, key and value")?;
            } else {
                multiply(q, &layer.q, normed)?;
                watch.lap(batch_name(layer.q.r#type, n))?;
                multiply(kb, &layer.k, normed)?;
                watch.lap(batch_name(layer.k.r#type, n))?;
                multiply(vb, &layer.v, normed)?;
                watch.lap(batch_name(layer.v.r#type, n))?;
            }
            let cache = 2 * l * c.context * kv;
            let at = cache + 2 * start * kv;
            if n == 1 {
                // One token: every head's norm, turn and copy to the cache
                // in one launch.
                let norm = |b: &Option<Buffer>| b.as_ref().map_or(0, |b| b.at(0));
                k.heads(
                    (q, kb, vb),
                    (norm(&norms.q), norm(&norms.k)),
                    (c.rotation, rotation),
                    (self.keys.at(at), self.values.at(at)),
                    (head, c.heads, c.kv_heads),
                    c.epsilon,
                    head,
                )?;
                watch.lap("heads")?;
            } else {
                // Each head's own norm, where the model has one, then the
                // turn; then the batch's keys and values, at their
                // positions in a row.
                if let Some(qn) = &norms.q {
                    k.rms_norm_tokens(q, q, qn.at(0), head, c.epsilon, n * c.heads)?;
                }
                if let Some(kn) = &norms.k {
                    k.rms_norm_tokens(kb, kb, kn.at(0), head, c.epsilon, n * c.kv_heads)?;
                }
                k.rope_tokens(c.rotation, q, rotation, query / 2, head / 2, n, query, head)?;
                k.rope_tokens(c.rotation, kb, rotation, kv / 2, head / 2, n, kv, head)?;
                k.to_half(self.keys.at(at), kb, n * kv)?;
                k.to_half(self.values.at(at), vb, n * kv)?;
                watch.lap("rope and to_half")?;
            }
            // Each token over the positions up to its own.
            k.attention_batch(
                attended,
                q,
                self.keys.at(cache),
                self.values.at(cache),
                c.heads,
                start + 1,
                head,
                kv,
                c.heads / c.kv_heads,
                n,
            )?;
            watch.lap("attention")?;
            // One token's Q4_K or Q8_0 product and its sum in one launch.
            let o = &layer.o;
            if n == 1 && o.r#type == Type::Q4_K {
                k.multiply_add(x, file.at(o.bytes.start), attended, o.rows, o.columns)?;
                watch.lap("output projection and add")?;
            } else if n == 1 && o.r#type == Type::Q8_0 {
                k.quantize_q8(q8.0, q8.1, q8.2, attended, o.columns)?;
                k.multiply_q8_0_add(x, file.at(o.bytes.start), q8, o.rows, o.columns)?;
                watch.lap("output projection and add")?;
            } else {
                multiply(normed, &layer.o, attended)?;
                watch.lap(batch_name(layer.o.r#type, n))?;
                k.add(x, normed, n * e)?;
                watch.lap("add and swiglu")?;
            }

            norm(normed, x, &norms.ffn)?;
            watch.lap("rms_norm")?;
            // A mixture of experts: the routers' scores here, each token's
            // experts chosen from them on the host as the CPU chooses them
            // (`transformer::route`); then each expert chosen at all runs
            // once, for every token that chose it, gathered together; its
            // outputs go to each token's slot for it, by rank, and each
            // token's are added in rank order, as the CPU adds them.
            if let (Some(experts), Some(ex)) = (&layer.experts, c.experts) {
                let many = |out: u64, m: &Matrix, x: u64, count: usize| {
                    let w = file.at(m.bytes.start);
                    if m.r#type == Type::Q8_0 {
                        k.quantize_q8(q8.0, q8.1, q8.2, x, count * m.columns)?;
                        k.multiply_q8_0_q8(out, w, q8, m.rows, m.columns, count)
                    } else if m.r#type == Type::Q4_K && Q4_K_IN_Q8 {
                        k.quantize_q8(q8.0, q8.1, q8.2, x, count * m.columns)?;
                        k.multiply_q4_k_q8(out, w, q8, m.rows, m.columns, count)
                    } else {
                        k.multiply_batch(out, m.r#type, w, x, m.rows, m.columns, count)
                    }
                };
                let router = &experts.router;
                k.multiply_f32(
                    self.scores.at(0),
                    file.at(router.bytes.start),
                    normed,
                    ex.count,
                    e,
                    n,
                )?;
                // A token at a time, as when writing: the experts chosen
                // here, and each matrix's chosen experts run in one job,
                // each reading its own weights where they sit; nothing
                // waits for the host.
                if n == 1 && ex.count <= 128 {
                    let (ids, weights) = (self.rows_of.at(0), self.weights_of.at(0));
                    k.route(
                        ids,
                        weights,
                        self.scores.at(0),
                        ex.count,
                        ex.used,
                        ex.normalize,
                        1,
                    )?;
                    let slots = ex.used;
                    let each = |m: &[Matrix]| (m[0].bytes.len(), file.at(m[0].bytes.start));
                    let run = |out: u64, m: &[Matrix], x: u64, per: usize, xstride: usize| {
                        let (bytes, w) = each(m);
                        let (rows, columns) = (m[0].rows, m[0].columns);
                        if m[0].r#type == Type::Q8_0 {
                            let inputs = slots / per;
                            k.quantize_q8(q8.0, q8.1, q8.2, x, inputs * columns)?;
                            k.multiply_q8_0_q8_experts(
                                out,
                                w,
                                q8,
                                (rows, columns),
                                (ids, bytes, per),
                                slots,
                            )
                        } else {
                            k.multiply_experts(
                                out,
                                m[0].r#type,
                                w,
                                x,
                                (rows, columns),
                                (ids, bytes, per, xstride),
                                slots,
                            )
                        }
                    };
                    watch.lap("experts: router and route")?;
                    // Gate and up with swiglu in one launch, where the
                    // two are alike and a kernel takes their type.
                    let (g, u) = (&experts.gate[0], &experts.up[0]);
                    let fused = (g.r#type == u.r#type && g.bytes.len() == u.bytes.len())
                        .then(|| {
                            k.gate_up_experts(
                                gate,
                                g.r#type,
                                (each(&experts.gate).1, each(&experts.up).1),
                                normed,
                                (g.rows, g.columns),
                                (ids, g.bytes.len()),
                                slots,
                            )
                        })
                        .flatten();
                    if let Some(launched) = fused {
                        launched?;
                    } else if g.r#type == Type::Q8_0
                        && u.r#type == Type::Q8_0
                        && g.bytes.len() == u.bytes.len()
                    {
                        // Q8_0's over the input quantized once.
                        k.quantize_q8(q8.0, q8.1, q8.2, normed, g.columns)?;
                        k.gate_up_q8_0_experts(
                            gate,
                            (each(&experts.gate).1, each(&experts.up).1),
                            q8,
                            (g.rows, g.columns),
                            (ids, g.bytes.len()),
                            slots,
                        )?;
                    } else {
                        run(gate, &experts.gate, normed, slots, 4 * e)?;
                        run(up, &experts.up, normed, slots, 4 * e)?;
                        k.swiglu(gate, up, slots * ex.hidden)?;
                    }
                    watch.lap("experts: gate, up and swiglu")?;
                    // Down and the mix in one launch, where a kernel takes
                    // its type.
                    let d = &experts.down[0];
                    let (bytes, w) = each(&experts.down);
                    match k.mix_experts(
                        x,
                        d.r#type,
                        w,
                        gate,
                        (d.rows, d.columns),
                        (ids, bytes),
                        (weights, ex.used),
                    ) {
                        Some(launched) => launched?,
                        None if d.r#type == Type::Q8_0 => {
                            k.quantize_q8(q8.0, q8.1, q8.2, gate, slots * d.columns)?;
                            k.mix_q8_0_experts(
                                x,
                                w,
                                q8,
                                (d.rows, d.columns),
                                (ids, bytes),
                                (weights, ex.used),
                            )?;
                        }
                        None => {
                            run(self.slots.at(0), &experts.down, gate, 1, 4 * ex.hidden)?;
                            k.mix(x, self.slots.at(0), weights, e, ex.used, 1)?;
                        }
                    }
                    watch.lap("experts: down and mix")?;
                    continue;
                }
                // Each expert's tokens, with each one's slot (token, rank);
                // and each slot's weight: chosen on the GPU, as a token at a
                // time chooses them, so a prompt's tokens and the words
                // written after it take the same arithmetic, where the
                // GPU's router takes the experts' count; else here, as
                // `transformer::route` chooses them.
                let mut chose: Vec<Vec<(u32, u32)>> = vec![Vec::new(); ex.count];
                if ex.count <= 128 {
                    k.route(
                        self.chosen.at(0),
                        self.weights_of.at(0),
                        self.scores.at(0),
                        ex.count,
                        ex.used,
                        ex.normalize,
                        n,
                    )?;
                    let mut ids = vec![0; 4 * n * ex.used];
                    self.chosen.read(0, &mut ids)?;
                    for (slot, id) in ids.chunks_exact(4).enumerate() {
                        let expert = u32::from_le_bytes([id[0], id[1], id[2], id[3]]);
                        let t = slot / ex.used;
                        chose[expert as usize].push((t as u32, slot as u32));
                    }
                } else {
                    let mut scores = vec![0.0; n * ex.count];
                    self.scores.read_floats(0, &mut scores)?;
                    let mut weights = vec![0.0f32; n * ex.used];
                    for (t, scores) in scores.chunks_exact_mut(ex.count).enumerate() {
                        let route = transformer::route(scores, ex.used, ex.normalize);
                        for (rank, (expert, weight)) in route.into_iter().enumerate() {
                            let slot = t * ex.used + rank;
                            chose[expert].push((t as u32, slot as u32));
                            weights[slot] = weight;
                        }
                    }
                    self.weights_of.write_floats(0, &weights)?;
                }
                let words = |values: &[u32]| -> Vec<u8> {
                    values.iter().flat_map(|v| v.to_le_bytes()).collect()
                };
                // Every expert's rows and slots, one after another, sent
                // in one copy each: each copy waits for the GPU.
                let (mut rows, mut slots) = (Vec::new(), Vec::new());
                for tokens in &chose {
                    rows.extend(tokens.iter().map(|(t, _)| *t));
                    slots.extend(tokens.iter().map(|(_, s)| *s));
                }
                self.rows_of.write(0, &words(&rows))?;
                self.slots_of.write(0, &words(&slots))?;
                let mut at = 0;
                for (expert, tokens) in chose.iter().enumerate() {
                    let count = tokens.len();
                    if count == 0 {
                        continue;
                    }
                    let (rows_at, slots_at) = (self.rows_of.at(4 * at), self.slots_of.at(4 * at));
                    at += count;
                    k.gather(self.grouped.at(0), normed, rows_at, e, count)?;
                    many(gate, &experts.gate[expert], self.grouped.at(0), count)?;
                    many(up, &experts.up[expert], self.grouped.at(0), count)?;
                    k.swiglu(gate, up, count * ex.hidden)?;
                    many(self.expert_out.at(0), &experts.down[expert], gate, count)?;
                    k.scatter(self.slots.at(0), self.expert_out.at(0), slots_at, e, count)?;
                }
                k.mix(x, self.slots.at(0), self.weights_of.at(0), e, ex.used, n)?;
                watch.lap("experts")?;
                continue;
            }
            multiply(gate, &layer.gate, normed)?;
            watch.lap(batch_name(layer.gate.r#type, n))?;
            multiply(up, &layer.up, normed)?;
            watch.lap(batch_name(layer.up.r#type, n))?;
            k.swiglu(gate, up, n * hidden)?;
            watch.lap("add and swiglu")?;
            multiply(normed, &layer.down, gate)?;
            watch.lap(batch_name(layer.down.r#type, n))?;
            k.add(x, normed, n * e)?;
            watch.lap("add and swiglu")?;
        }

        // The last token's logits.
        let last = f((n - 1) * e);
        k.rms_norm(
            normed + last,
            x + last,
            self.output_norm.at(0),
            e,
            c.epsilon,
        )?;
        let output = self
            .weights
            .output
            .as_ref()
            .unwrap_or(&self.weights.embedding);
        if output.r#type == Type::Q8_0 {
            k.quantize_q8(q8.0, q8.1, q8.2, normed + last, output.columns)?;
            k.multiply_q8_0_q8(
                self.logits.at(0),
                file.at(output.bytes.start),
                q8,
                output.rows,
                output.columns,
                1,
            )?;
        } else {
            k.multiply(
                self.logits.at(0),
                output.r#type,
                file.at(output.bytes.start),
                normed + last,
                output.rows,
                output.columns,
            )?;
        }
        watch.lap("output")?;
        self.logits.read_floats(0, &mut self.out)?;
        watch.lap("logits back")
    }

    fn run(&mut self, token: usize, position: usize, watch: &mut Stopwatch) -> cuda::Result<()> {
        let c = &self.weights.config;
        let k = &self.kernels;
        let (e, kv, head, hidden) = (c.embedding, c.kv(), c.head(), c.hidden);

        // The token's embedding, from its row of the file.
        let embedding = &self.weights.embedding;
        let start = embedding.bytes.start + token * self.row.len();
        self.file.read(start, &mut self.row)?;
        embedding
            .r#type
            .dequantize(&self.row, &mut self.embedded)
            .expect("the embedding's rows are whole blocks");
        self.x.write_floats(0, &self.embedded)?;
        self.rotation
            .write_floats(0, &self.weights.rotation(position))?;
        watch.lap("embedding")?;

        let file = &self.file;
        let norm = |out: &Buffer, x: &Buffer, weight: &Buffer| {
            k.rms_norm(out.at(0), x.at(0), weight.at(0), e, c.epsilon)
        };
        let q8 = (self.bytes8.at(0), self.scales8.at(0), self.sums8.at(0));
        // Q8_0's inputs in the CPU's Q8 blocks, as in a batch.
        let multiply = |out: u64, m: &Matrix, x: &Buffer| {
            if m.r#type == Type::Q8_0 {
                k.quantize_q8(q8.0, q8.1, q8.2, x.at(0), m.columns)?;
                return k.multiply_q8_0_q8(out, file.at(m.bytes.start), q8, m.rows, m.columns, 1);
            }
            k.multiply(
                out,
                m.r#type,
                file.at(m.bytes.start),
                x.at(0),
                m.rows,
                m.columns,
            )
        };
        let rotation = self.rotation.at(0);

        for (l, layer) in self.weights.layers.iter().enumerate() {
            let norms = &self.norms[l];
            norm(&self.normed, &self.x, &norms.attention)?;
            watch.lap("rms_norm")?;

            // The token's key and value, then into the cache as f16.
            let cache = 2 * l * c.context * kv;
            let at = cache + 2 * position * kv;
            multiply(self.q.at(0), &layer.q, &self.normed)?;
            watch.lap(name(layer.q.r#type))?;
            multiply(self.k.at(0), &layer.k, &self.normed)?;
            watch.lap(name(layer.k.r#type))?;
            multiply(self.v.at(0), &layer.v, &self.normed)?;
            watch.lap(name(layer.v.r#type))?;
            if let Some(qn) = &norms.q {
                let q = self.q.at(0);
                k.rms_norm_tokens(q, q, qn.at(0), head, c.epsilon, c.heads)?;
            }
            if let Some(kn) = &norms.k {
                let kb = self.k.at(0);
                k.rms_norm_tokens(kb, kb, kn.at(0), head, c.epsilon, c.kv_heads)?;
            }
            k.rope_tokens(
                c.rotation,
                self.q.at(0),
                rotation,
                c.query() / 2,
                head / 2,
                1,
                0,
                0,
            )?;
            k.rope_tokens(
                c.rotation,
                self.k.at(0),
                rotation,
                kv / 2,
                head / 2,
                1,
                0,
                0,
            )?;
            k.to_half(self.keys.at(at), self.k.at(0), kv)?;
            k.to_half(self.values.at(at), self.v.at(0), kv)?;
            watch.lap("rope and to_half")?;
            k.attention(
                self.attended.at(0),
                self.q.at(0),
                self.keys.at(cache),
                self.values.at(cache),
                c.heads,
                position + 1,
                head,
                kv,
                c.heads / c.kv_heads,
                1,
            )?;
            watch.lap("attention")?;
            multiply(self.normed.at(0), &layer.o, &self.attended)?;
            watch.lap(name(layer.o.r#type))?;
            k.add(self.x.at(0), self.normed.at(0), e)?;
            watch.lap("add and swiglu")?;

            norm(&self.normed, &self.x, &norms.ffn)?;
            watch.lap("rms_norm")?;
            multiply(self.gate.at(0), &layer.gate, &self.normed)?;
            watch.lap(name(layer.gate.r#type))?;
            multiply(self.up.at(0), &layer.up, &self.normed)?;
            watch.lap(name(layer.up.r#type))?;
            k.swiglu(self.gate.at(0), self.up.at(0), hidden)?;
            watch.lap("add and swiglu")?;
            multiply(self.normed.at(0), &layer.down, &self.gate)?;
            watch.lap(name(layer.down.r#type))?;
            k.add(self.x.at(0), self.normed.at(0), e)?;
            watch.lap("add and swiglu")?;
        }

        norm(&self.normed, &self.x, &self.output_norm)?;
        let output = self
            .weights
            .output
            .as_ref()
            .unwrap_or(&self.weights.embedding);
        multiply(self.logits.at(0), output, &self.normed)?;
        watch.lap("output")?;
        // The copy waits for every launch before it.
        self.logits.read_floats(0, &mut self.out)?;
        watch.lap("logits back")
    }
}

/// A matrix product's step name, by its weights' type.
/// A batched product's step, for the timing.
fn batch_name(r#type: Type, n: usize) -> &'static str {
    match r#type {
        Type::Q4_K if n == 1 => "matvec_q4_k",
        Type::Q4_K => "matmul_q4_k",
        Type::Q6_K => "matmul_q6_k",
        _ => "matvec_q8_0, a token at a time",
    }
}

fn name(r#type: Type) -> &'static str {
    match r#type {
        Type::Q8_0 => "matvec_q8_0",
        Type::Q4_K => "matvec_q4_k",
        Type::Q6_K => "matvec_q6_k",
        _ => "matvec",
    }
}

/// Device events time asynchronous launches without waiting at each lap.
/// A synchronous decoder uses a wall clock instead, including host work.
#[derive(Default)]
pub struct Stopwatch<'a> {
    context: Option<&'a Context>,
    marks: Vec<(&'static str, Event)>,
    pub wall: transformer::timing::Stages,
}

impl<'a> Stopwatch<'a> {
    /// Times every lap.
    pub fn timing(context: &'a Context) -> cuda::Result<Stopwatch<'a>> {
        Ok(Stopwatch {
            context: Some(context),
            marks: vec![("", Event::record(context)?)],
            ..Self::default()
        })
    }

    pub fn synchronous() -> Self {
        Self {
            wall: transformer::timing::Stages::start("input"),
            ..Self::default()
        }
    }

    pub fn lap(&mut self, step: &'static str) -> cuda::Result<()> {
        if let Some(context) = self.context {
            self.marks.push((step, Event::record(context)?));
        }
        Ok(())
    }

    /// Each step's time in all, once the GPU has run every lap's work.
    pub fn spent(&self) -> cuda::Result<BTreeMap<&'static str, Duration>> {
        let mut spent = BTreeMap::new();
        for pair in self.marks.windows(2) {
            let ms = pair[0].1.until(&pair[1].1)?;
            *spent.entry(pair[1].0).or_default() += Duration::from_secs_f32(ms / 1e3);
        }
        Ok(spent)
    }
}
