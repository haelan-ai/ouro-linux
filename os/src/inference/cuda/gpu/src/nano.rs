// SPDX-License-Identifier: MPL-2.0

//! The device retains the validated byte ranges. Eligible projections
//! and expert tables use tiles. The decoder chooses experts in score order. Group
//! their products by expert, then mix by the original rank on the device.
//! Each sequence owns independent attention history and recurrent memory.

use std::{collections::BTreeMap, io, sync::Arc};

use cuda::{Buffer, Context};
use gguf::Type;
use transformer::{
    Matrix, Pool,
    attention::Rows,
    nemochonk::{Backend, Layout, schedule::owner},
    q8_0, reuse, squared_relu,
};

use crate::activation::SmoothSquare;
use crate::model::{BATCH, Kernels, Source};
use crate::ordered::{Buffers, Ordered, Routing, Weights};

pub struct Device {
    attention: crate::attention::Attention,
    recurrence: crate::recurrent::Update,
    file: Weights,
    products: Products,
    // Norms, biases, convolution and residual coefficients are constant.
    // Only the embedding row changes from one token to the next.
    vectors: BTreeMap<(usize, usize), Arc<[f32]>>,
}

impl Device {
    pub fn load(
        context: &Context,
        kernels: Kernels,
        layout: &Layout,
        source: &mut Source,
        capacity: usize,
    ) -> Result<Self, String> {
        let (mut columns, mut rows) = (CHECK_COLUMNS, CHECK_PACKED_ROWS.max(CHECK_ROWS));
        for (name, m) in layout.matrices() {
            if !m.bytes.start.is_multiple_of(alignment(m.r#type))
                || m.rows > u32::MAX as usize
                || m.columns > u32::MAX as usize
                || m.r#type
                    .size(m.columns as u64)
                    .is_none_or(|n| n > u32::MAX as u64)
            {
                return Err(format!("the GPU cannot address {name}"));
            }
            columns = columns.max(m.columns);
            rows = rows.max(m.rows);
        }
        let routed = layout.blocks.iter().map(|b| b.routed).max().unwrap_or(0);
        let width = routed.max(layout.latent).max(CHECK_TILED);
        let jobs = layout.used.max(CHECK_USED) * BATCH;
        // CUDA grid.y names one row of inputs or one routed slot. The
        // existing ordered mix kernel indexes the slots in u32 elements.
        if jobs > u16::MAX as usize || jobs * width > u32::MAX as usize {
            return Err("the GPU cannot address the selected NemoChonk experts".into());
        }
        let shape = transformer::attention::Shape {
            heads: layout.heads,
            width: layout.head,
            index_heads: layout.index_heads,
            index_width: layout.index_width,
            top: layout.top,
        };
        crate::attention::check(context, &kernels)
            .map_err(|e| format!("checking attention: {e}"))?;
        let attention = crate::attention::Attention::new(context, &kernels, shape, capacity)
            .map_err(|e| format!("preparing indexed attention: {e}"))?;
        crate::recurrent::check(context, &kernels)
            .map_err(|e| format!("checking recurrent memory: {e}"))?;
        let recurrence = crate::recurrent::Update::new(
            context,
            &kernels,
            transformer::recurrent::Shape {
                heads: layout.groups,
                rows: layout.inner / layout.groups,
                width: layout.state,
                rank: 3,
            },
        )
        .map_err(|e| format!("preparing recurrent memory: {e}"))?;
        let products = Products::new(context, kernels, columns, rows, width, jobs)
            .map_err(|e| format!("preparing NemoChonk products: {e}"))?;
        products
            .check(context)
            .map_err(|e| format!("checking NemoChonk products: {e}"))?;
        println!(
            "gpu: NemoChonk F32, Q8_0 and MXFP4 batches and grouped experts match the CPU fixtures"
        );
        println!(
            "gpu: Q8 weight tiles, paired MXFP4 experts and shared inputs match the CPU fixtures"
        );
        println!("gpu: recurrent batches, reset and restore match the CPU fixture bit for bit");
        println!(
            "gpu: dense and indexed attention, long ties and restored history match the CPU fixtures"
        );
        println!("gpu: smooth square, Q8 codes and scales match the CPU fixtures");
        println!("gpu: grouped projection reads and resident branch sums match CPU bits");
        let data = source.upload(context)?;
        // Only the decoder knows which tensors must remain byte-addressable.
        let file = products
            .ordered
            .prepare(context, data, layout.experts, layout.products())
            .map_err(|e| format!("preparing matrix weights: {e}"))?;
        println!(
            "gpu: {} tiled expert tables, packed groups of 1, 2, 4 and 8 match CPU fixtures",
            file.tile_count(Type::MXFP4)
        );
        println!(
            "gpu: {} packed Q8 matrices, short and batched products match CPU fixtures",
            file.tile_count(Type::Q8_0)
        );
        Ok(Self {
            attention,
            recurrence,
            file,
            products,
            vectors: BTreeMap::new(),
        })
    }
}

impl Backend for Device {
    type History = crate::attention::Cache;
    type Memory = crate::recurrent::State;

    fn memory(&self) -> io::Result<Option<Self::Memory>> {
        self.recurrence.memory().map(Some)
    }

    fn update(
        &mut self,
        memory: &mut Self::Memory,
        step: transformer::recurrent::Step<'_>,
    ) -> io::Result<Vec<f32>> {
        self.recurrence.run(memory, step)
    }

    fn update_batch(
        &mut self,
        memory: &mut Self::Memory,
        steps: &[transformer::recurrent::Step<'_>],
    ) -> io::Result<Rows> {
        self.recurrence.run_batch(memory, steps)
    }

    fn history(&self, capacity: usize) -> io::Result<Option<Self::History>> {
        self.attention.history(capacity).map(Some)
    }

    fn attend(
        &mut self,
        cache: &mut Self::History,
        batch: transformer::attention::Batch<'_>,
    ) -> io::Result<Vec<Vec<f32>>> {
        self.attention.run(cache, batch)
    }

    fn read(&mut self, m: &Matrix) -> io::Result<Vec<u8>> {
        if m.bytes.is_empty() || m.bytes.end > self.file.data.len() || self.file.tiled(m)? {
            return Err(io::Error::other("invalid NemoChonk vector range"));
        }
        let mut bytes = vec![0; m.bytes.len()];
        self.file
            .data
            .read(m.bytes.start, &mut bytes)
            .map_err(io::Error::other)?;
        Ok(bytes)
    }

    fn coefficients(&mut self, m: &Matrix) -> io::Result<Arc<[f32]>> {
        // This cache belongs to one immutable allocation. Dynamic token
        // rows and projections never enter it. Validate even on a hit.
        if m.r#type != Type::F32
            || m.bytes.is_empty()
            || m.bytes.end > self.file.data.len()
            || m.columns.checked_mul(m.rows).and_then(|n| n.checked_mul(4)) != Some(m.bytes.len())
            || self.file.tiled(m)?
        {
            return Err(io::Error::other("invalid F32 coefficient range"));
        }
        let key = (m.bytes.start, m.bytes.end);
        if let Some(values) = self.vectors.get(&key) {
            return Ok(Arc::clone(values));
        }
        let mut values = vec![0.; m.bytes.len() / 4];
        self.file
            .data
            .read_floats(m.bytes.start, &mut values)
            .map_err(io::Error::other)?;
        let values: Arc<[f32]> = values.into();
        self.vectors.insert(key, Arc::clone(&values));
        Ok(values)
    }

    fn product(&mut self, m: &Matrix, x: &[f32]) -> io::Result<Vec<f32>> {
        self.products.run(&self.file, m, x)
    }

    fn products(&mut self, matrix: &Matrix, inputs: &[Vec<f32>]) -> io::Result<Vec<Vec<f32>>> {
        self.products.batch(&self.file, matrix, inputs)
    }

    fn projections<const N: usize>(
        &mut self,
        matrices: &[Matrix; N],
        inputs: &[Vec<f32>],
    ) -> io::Result<[Rows; N]> {
        self.products.group(&self.file, matrices, inputs)
    }

    fn dense(
        &mut self,
        up: &Matrix,
        down: &Matrix,
        inputs: &[Vec<f32>],
    ) -> io::Result<Vec<Vec<f32>>> {
        self.products.dense(&self.file, up, down, inputs)
    }

    fn dense_sum(
        &mut self,
        up: &Matrix,
        down: &Matrix,
        inputs: &[Vec<f32>],
        projection: &Matrix,
        other: &[Vec<f32>],
    ) -> io::Result<Option<Rows>> {
        self.products
            .dense_sum(&self.file, up, down, inputs, projection, other)
    }

    fn experts(
        &mut self,
        up: &Matrix,
        down: &Matrix,
        count: usize,
        inputs: &[Vec<f32>],
        choices: &[Vec<(usize, f32)>],
    ) -> io::Result<Vec<Vec<f32>>> {
        self.products
            .experts(&self.file, up, down, count, inputs, choices)
    }
}

/// Alignment of the loads in the product, independent of GGUF
/// padding. An expert can start at any byte within an MXFP4 tensor.
fn alignment(kind: Type) -> usize {
    match kind {
        Type::F32 => 4,
        Type::Q8_0 => 2,
        _ => 1,
    }
}

enum Input<'a> {
    Host(&'a [f32]),
    /// Within a projection group, x and scales still hold these values.
    Prepared(usize),
    /// Activate this many values from the preceding projection in out.
    SmoothSquare(usize),
}

/// The same scratch buffers serve every layer and every selected expert.
struct Products {
    // The module must outlive the function handle.
    kernels: Kernels,
    ordered: Ordered,
    activation: SmoothSquare,
    x: Buffer,
    out: Buffer,
    scales: Buffer,
    routes: Buffer,
    jobs: usize,
}

impl Products {
    fn new(
        context: &Context,
        kernels: Kernels,
        columns: usize,
        rows: usize,
        width: usize,
        jobs: usize,
    ) -> cuda::Result<Self> {
        let routed = width * jobs;
        let plain = columns * BATCH;
        Ok(Self {
            ordered: Ordered::new(&kernels)?,
            activation: SmoothSquare::new(context, &kernels, plain.max(routed))?,
            kernels,
            x: Buffer::new(context, (plain * 4).max(routed))?,
            out: Buffer::new(context, (rows * BATCH).max(routed) * 4)?,
            scales: Buffer::new(context, plain.max(routed) / 32 * 4)?,
            // Two u32s per sorted job, one weight per slot and a zero
            // initial value per output element for the ordered mix.
            routes: Buffer::new(context, (3 * jobs + width * BATCH) * 4)?,
            jobs,
        })
    }

    fn run(&self, file: &Weights, m: &Matrix, x: &[f32]) -> io::Result<Vec<f32>> {
        if x.len() != m.columns {
            return Err(io::Error::other("invalid NemoChonk input"));
        }
        self.project(file, m, Input::Host(x), 1, None)?;
        self.read(m.rows)
    }

    fn batch(&self, file: &Weights, m: &Matrix, inputs: &[Vec<f32>]) -> io::Result<Vec<Vec<f32>>> {
        let [out] = self.group(file, std::array::from_ref(m), inputs)?;
        Ok(out)
    }

    /// Pack one immutable set of rows. Q8_0 and MXFP4 both consume the
    /// same Q8 codes and scales. F32 consumes the original floats. Start
    /// fresh for each encoding, even when the caller reuses a host buffer.
    fn group<const N: usize>(
        &self,
        file: &Weights,
        matrices: &[Matrix; N],
        inputs: &[Vec<f32>],
    ) -> io::Result<[Rows; N]> {
        self.group_with_capacity(file, matrices, inputs, self.out.len() / 4)
    }

    /// Queue disjoint results on the same stream until the next matrix
    /// would exceed scratch. Reading a prefix leaves the encoded input
    /// intact, so even a split group uploads each encoding only once.
    fn group_with_capacity<const N: usize>(
        &self,
        file: &Weights,
        matrices: &[Matrix; N],
        inputs: &[Vec<f32>],
        capacity: usize,
    ) -> io::Result<[Rows; N]> {
        let mut output = std::array::from_fn(|_| Vec::new());
        let Some(first) = matrices.first() else {
            return Ok(output);
        };
        if matrices.iter().any(|m| m.columns != first.columns) {
            return Err(io::Error::other("incompatible projection widths"));
        }
        let x = flatten(inputs, first.columns)?;
        let capacity = capacity.min(self.out.len() / 4);
        let mut pending = [None; N];
        let mut used = 0;
        // Launch order groups the encodings. The destination slot always
        // follows the caller's matrix order, even for interleaved formats.
        let mut flush = |pending: &mut [Option<(usize, usize)>; N], used| -> io::Result<()> {
            let values = self.read(used)?;
            for (i, slot) in pending.iter_mut().enumerate() {
                if let Some((start, end)) = slot.take() {
                    output[i] = values[start..end]
                        .chunks_exact(matrices[i].rows)
                        .map(<[f32]>::to_vec)
                        .collect();
                }
            }
            Ok(())
        };
        for floats in [true, false] {
            let mut input = Input::Host(&x);
            for (i, m) in matrices.iter().enumerate() {
                if !reuse::same_input(floats, m.r#type == Type::F32, first.columns, m.columns) {
                    continue;
                }
                let end = match reuse::output_end(used, m.rows, inputs.len(), capacity) {
                    Some(end) => end,
                    None => {
                        let end = reuse::output_end(0, m.rows, inputs.len(), capacity)
                            .ok_or_else(|| io::Error::other("projection exceeds output scratch"))?;
                        flush(&mut pending, used)?;
                        used = 0;
                        end
                    }
                };
                self.project_at(file, m, input, inputs.len(), None, used)?;
                pending[i] = Some((used, end));
                used = end;
                input = Input::Prepared(x.len());
            }
        }
        flush(&mut pending, used)?;
        Ok(output)
    }

    fn dense(
        &self,
        file: &Weights,
        up: &Matrix,
        down: &Matrix,
        inputs: &[Vec<f32>],
    ) -> io::Result<Vec<Vec<f32>>> {
        self.dense_into(file, up, down, inputs)?;
        self.read_rows(down.rows, inputs.len())
    }

    fn dense_into(
        &self,
        file: &Weights,
        up: &Matrix,
        down: &Matrix,
        inputs: &[Vec<f32>],
    ) -> io::Result<()> {
        let x = flatten(inputs, up.columns)?;
        let n = inputs.len();
        self.project(file, up, Input::Host(&x), n, None)?;
        self.project(file, down, Input::SmoothSquare(n * up.rows), n, None)
    }

    /// Consume both outputs on the same stream. The second product may
    /// replace the encoded input but only writes past the first result.
    fn dense_sum(
        &self,
        file: &Weights,
        up: &Matrix,
        down: &Matrix,
        inputs: &[Vec<f32>],
        projection: &Matrix,
        other: &[Vec<f32>],
    ) -> io::Result<Option<Rows>> {
        let jobs = inputs.len();
        if jobs != other.len() || down.rows != projection.rows || up.rows != down.columns {
            return Err(io::Error::other("incompatible dense sum"));
        }
        let capacity = self.out.len() / 4;
        let Some(len) = reuse::output_end(0, down.rows, jobs, capacity) else {
            return Err(io::Error::other("invalid dense result extent"));
        };
        if len > u32::MAX as usize
            || reuse::output_end(len, projection.rows, jobs, capacity).is_none()
        {
            return Ok(None);
        }
        let y = flatten(other, projection.columns)?;
        self.dense_into(file, up, down, inputs)?;
        self.project_at(file, projection, Input::Host(&y), jobs, None, len)?;
        self.kernels
            .add(self.out.at(0), self.out.at(len * 4), len)
            .map_err(io::Error::other)?;
        self.read_rows(down.rows, jobs).map(Some)
    }

    fn read_rows(&self, rows: usize, jobs: usize) -> io::Result<Rows> {
        let result = self.read(rows * jobs)?;
        Ok(result.chunks_exact(rows).map(<[f32]>::to_vec).collect())
    }

    fn read(&self, len: usize) -> io::Result<Vec<f32>> {
        let mut result = vec![0.; len];
        self.out
            .read_floats(0, &mut result)
            .map_err(io::Error::other)?;
        Ok(result)
    }

    /// One matrix shared by the batch, or a table of matrices indexed
    /// by the selected experts. The input for each job is slot / per.
    fn project(
        &self,
        file: &Weights,
        m: &Matrix,
        input: Input<'_>,
        jobs: usize,
        routed: Option<Routing>,
    ) -> io::Result<()> {
        self.project_at(file, m, input, jobs, routed, 0)
    }

    fn project_at(
        &self,
        file: &Weights,
        m: &Matrix,
        input: Input<'_>,
        jobs: usize,
        routed: Option<Routing>,
        start: usize,
    ) -> io::Result<()> {
        let Routing { count, per, groups } = routed.unwrap_or(Routing {
            count: 1,
            per: 1,
            groups: [0, 0, 0, jobs],
        });
        let (rows, columns) = (m.rows, m.columns);
        let value_bytes = if m.r#type == Type::F32 { 4 } else { 1 };
        let len = match input {
            Input::Host(x) => x.len(),
            Input::Prepared(n) | Input::SmoothSquare(n) => n,
        };
        if rows == 0
            || rows > u32::MAX as usize
            || columns == 0
            || columns > u32::MAX as usize
            || !columns.is_multiple_of(32)
            || jobs == 0
            || jobs > self.jobs
            || groups.iter().any(|&n| n > jobs)
            || groups
                .into_iter()
                .zip(transformer::routing::WIDTHS)
                .map(|(n, width)| n * width)
                .sum::<usize>()
                != jobs
            || count == 0
            || per == 0
            || !jobs.is_multiple_of(per)
            || reuse::output_end(start, rows, jobs, self.out.len() / 4).is_none()
            || len > self.x.len() / value_bytes
            || len / 32 > self.scales.len() / 4
            || columns.checked_mul(jobs / per) != Some(len)
            || matches!(input, Input::SmoothSquare(_)) && m.r#type == Type::F32
            || !matches!(m.r#type, Type::F32 | Type::Q8_0 | Type::MXFP4)
            || !m.bytes.start.is_multiple_of(alignment(m.r#type))
            || m.bytes.end > file.data.len()
            || m.r#type
                .size(columns as u64)
                .filter(|&n| n <= u32::MAX as u64)
                .and_then(|n| n.checked_mul(rows as u64))
                .and_then(|n| n.checked_mul(count as u64))
                != Some(m.bytes.len() as u64)
        {
            return Err(io::Error::other("invalid NemoChonk matrix product"));
        }
        match input {
            Input::Prepared(_) => {}
            Input::Host(x) if m.r#type == Type::F32 => {
                self.x.write_floats(0, x).map_err(io::Error::other)?;
            }
            Input::Host(x) => {
                let (scales, bytes) = q8_0(x);
                let bytes: Vec<_> = bytes.into_iter().map(|b| b as u8).collect();
                self.x.write(0, &bytes).map_err(io::Error::other)?;
                self.scales
                    .write_floats(0, &scales)
                    .map_err(io::Error::other)?;
            }
            Input::SmoothSquare(_) => {
                // Consume the up projection before the down projection can
                // overwrite it, including any midpoint repairs.
                self.activation
                    .quantize(&self.out, len, &self.x, &self.scales)?;
            }
        }
        self.ordered.run(
            m,
            jobs,
            routed,
            Buffers {
                weights: file,
                inputs: &self.x,
                scales: &self.scales,
                outputs: &self.out,
                start,
                routes: &self.routes,
            },
        )
    }

    /// The same table drives both products, largest groups first.
    /// Jobs next to one another can reuse the same weights. Scatter into
    /// (token, rank) slots so their scheduling order never changes a sum.
    fn experts(
        &self,
        file: &Weights,
        up: &Matrix,
        down: &Matrix,
        count: usize,
        inputs: &[Vec<f32>],
        choices: &[Vec<(usize, f32)>],
    ) -> io::Result<Vec<Vec<f32>>> {
        let x = flatten(inputs, up.columns)?;
        let tokens = inputs.len();
        let used = choices.first().map_or(0, Vec::len);
        let width = down.rows;
        if choices.len() != tokens
            || used == 0
            || used > count
            || used > self.jobs / tokens
            || count > u32::MAX as usize
            || up.r#type != Type::MXFP4
            || down.r#type != Type::MXFP4
            || up.rows != down.columns
            || up.columns != width
            || !up.rows.is_multiple_of(32)
            || width > u32::MAX as usize / tokens / used
            || choices.iter().any(|row| {
                row.len() != used
                    || row
                        .iter()
                        .any(|&(id, weight)| id >= count || !weight.is_finite())
            })
        {
            return Err(io::Error::other("invalid NemoChonk expert selection"));
        }
        let slots = tokens * used;
        let mut order = Vec::with_capacity(slots);
        for slot in 0..slots {
            let (token, rank) = owner(slot, used);
            let (expert, _) = choices[token][rank];
            order.push((expert as u32, slot as u32));
        }
        let groups = transformer::routing::group_jobs(&mut order);
        let weights = slots * 8;
        let mixed = weights + slots * 4;
        let bytes = mixed + tokens * width * 4;
        if bytes > self.routes.len() {
            return Err(io::Error::other("NemoChonk routing exceeds scratch space"));
        }
        let mut route = Vec::with_capacity(bytes);
        for (expert, slot) in order {
            route.extend(expert.to_le_bytes());
            route.extend(slot.to_le_bytes());
        }
        for &(_, weight) in choices.iter().flatten() {
            route.extend(weight.to_le_bytes());
        }
        route.resize(bytes, 0);
        self.routes.write(0, &route).map_err(io::Error::other)?;
        let route = |per| Some(Routing { count, per, groups });
        self.project(file, up, Input::Host(&x), slots, route(used))?;
        let hidden = Input::SmoothSquare(slots * up.rows);
        self.project(file, down, hidden, slots, route(1))?;
        self.kernels
            .mix(
                self.routes.at(mixed),
                self.out.at(0),
                self.routes.at(weights),
                width,
                used,
                tokens,
            )
            .map_err(io::Error::other)?;
        let mut result = vec![0.; tokens * width];
        self.routes
            .read_floats(mixed, &mut result)
            .map_err(io::Error::other)?;
        Ok(result.chunks_exact(width).map(<[f32]>::to_vec).collect())
    }
}

fn flatten(inputs: &[Vec<f32>], columns: usize) -> io::Result<Vec<f32>> {
    if inputs.is_empty() || inputs.len() > BATCH || inputs.iter().any(|x| x.len() != columns) {
        return Err(io::Error::other("invalid NemoChonk batch"));
    }
    Ok(inputs.concat())
}

const CHECK_USED: usize = 3;
const CHECK_WIDTH: usize = 96;
const CHECK_TILED: usize = 256;

// Two pairs of blocks and an optional tail. Include an all-zero block.
// Five rows exercise both a full launch block and a single trailing warp.
const CHECK_COLUMNS: usize = 160;
const CHECK_ROWS: usize = 5;
const CHECK_PACKED_ROWS: usize = 24;

impl Products {
    /// Compare the actual launch path with the CPU before uploading a
    /// model. A reduction in a different order can change the next
    /// quantization or route a token through a different set of experts.
    fn check(&self, context: &Context) -> io::Result<()> {
        let cpu = Pool::new(1);
        for kind in [Type::F32, Type::Q8_0, Type::MXFP4] {
            self.check_shape::<128>(context, &cpu, kind)?;
            self.check_shape::<CHECK_COLUMNS>(context, &cpu, kind)?;
        }
        self.check_group(context, &cpu)?;
        self.check_tile(context)?;
        self.check_packed(context, &cpu)?;
        self.activation.check(context)?;
        self.check_dense(context)?;
        self.check_experts::<64, CHECK_WIDTH>(context, 1, 0)?;
        self.check_experts::<128, 128>(context, 1, 0)?;
        self.check_experts::<128, CHECK_WIDTH>(context, 32, 1)?;
        self.check_experts::<CHECK_WIDTH, 128>(context, 32, 1)?;
        self.check_experts::<128, CHECK_TILED>(context, 32, 2)
    }

    /// A fused multiply-add in the second even block changes two low
    /// bits. Exercise a row starting on a half-word, every tile boundary,
    /// and a tail whose clamped reads must not overwrite another output.
    fn check_tile(&self, context: &Context) -> io::Result<()> {
        let mut bytes = vec![0u8; 2 + 4 * 34];
        let row = &mut bytes[2..];
        row[..2].copy_from_slice(&0x3207u16.to_le_bytes());
        row[2] = (-39i8) as u8;
        row[68..70].copy_from_slice(&0x37b7u16.to_le_bytes());
        row[70] = (-115i8) as u8;
        let m = Matrix {
            r#type: Type::Q8_0,
            columns: 128,
            rows: 1,
            bytes: 2..bytes.len(),
        };
        let file = Weights::plain(Buffer::from_bytes(context, &bytes).map_err(io::Error::other)?);
        let mut inputs = vec![vec![0.; m.columns]; BATCH];
        for (i, x) in inputs.iter_mut().enumerate() {
            let sign = if i % 2 == 0 { 1. } else { -1. };
            x[0] = 81. * sign;
            x[64] = -75. * sign;
            x[1] = 127.;
            x[65] = 127.;
        }
        for n in [7, 8, 9, 15, 16, 17, BATCH - 1, BATCH] {
            let result = self.batch(&file, &m, &inputs[..n])?;
            for (i, row) in result.iter().enumerate() {
                let expected = if i % 2 == 0 { 0x455ebc58 } else { 0xc55ebc58 };
                if row[0].to_bits() != expected {
                    return Err(io::Error::other(format!(
                        "ordered Q8 tile differs at {i} of {n}"
                    )));
                }
            }
        }
        Ok(())
    }

    /// Three eight-row stripes exercise both parity banks, a partial
    /// short-path block and separate scale rounding.
    fn check_packed(&self, context: &Context, cpu: &Pool) -> io::Result<()> {
        const WIDTH: usize = 128;
        let mut bytes = vec![0xa5; 16];
        let start = bytes.len();
        for i in 0..CHECK_PACKED_ROWS * WIDTH / 32 {
            let scale = (1 + (i * 13) % 17) as f32 / 256.;
            bytes.extend(gguf::to_half(scale).to_le_bytes());
            bytes.extend((0..32).map(|j| (29 * i + 13 * j + i * j) as u8));
        }
        let m = Matrix {
            r#type: Type::Q8_0,
            columns: WIDTH,
            rows: CHECK_PACKED_ROWS,
            bytes: start..bytes.len(),
        };
        // Combining all eight terms before scaling loses one binary32 step.
        let first = &mut bytes[start..][..m.row_bytes()];
        first.fill(0);
        first[..2].copy_from_slice(&0x3c01u16.to_le_bytes());
        for i in [0, 1, 2, 3, 16, 4, 5, 6] {
            first[2 + i] = 127;
        }
        bytes.extend([0x5a; 32]);
        let bytes = Arc::new(bytes);
        let data = Buffer::from_bytes(context, &bytes).map_err(io::Error::other)?;
        let file = self.ordered.prepare(context, data, 1, [&m].into_iter())?;
        let mut slice = m.clone();
        slice.bytes.start += m.row_bytes();
        slice.rows -= 1;
        if !file.tiled(&m)? || file.tiled(&slice).is_ok() {
            return Err(io::Error::other("invalid Q8 tile ownership"));
        }
        file.check_layout(&bytes)?;
        let mut inputs = vec![vec![0.; WIDTH]; BATCH];
        inputs[0][..32].fill(127.);
        for (t, row) in inputs.iter_mut().enumerate().skip(2) {
            for (i, x) in row.iter_mut().enumerate() {
                *x = ((i * 7 + t * 11 + i * t) % 127) as f32 / 13. - 2.;
            }
        }
        let mut expected = vec![vec![0.; m.rows]; BATCH];
        for (x, row) in inputs.iter().zip(&mut expected) {
            cpu.multiply_ordered(row, &bytes, &m, x);
        }
        for n in [1, 2, 5, 7, 8, 9, 15, 16, 17, 31, 32, 33, BATCH - 1, BATCH] {
            let [result, second] = self.group(&file, &[m.clone(), m.clone()], &inputs[..n])?;
            let actual = result.iter().flatten().map(|x| x.to_bits());
            let repeated = second.iter().flatten().map(|x| x.to_bits());
            let want = expected[..n].iter().flatten().map(|x| x.to_bits());
            if !actual.eq(want.clone()) || !repeated.eq(want) {
                return Err(io::Error::other(format!(
                    "packed Q8 product differs at batch {n}"
                )));
            }
        }
        Ok(())
    }

    /// Interleave both input encodings and change the same rows in place
    /// between calls. Every result must match a fresh scalar projection.
    fn check_group(&self, context: &Context, cpu: &Pool) -> io::Result<()> {
        const WIDTH: usize = 128;
        let mut bytes = Vec::new();
        let kinds = [Type::Q8_0, Type::F32, Type::MXFP4, Type::F32, Type::Q8_0];
        let mut matrices = kinds.map(|kind| {
            let (file, mut m) = fixture(kind, WIDTH);
            bytes.resize(bytes.len().next_multiple_of(4), 0);
            let start = bytes.len();
            bytes.extend_from_slice(&file[m.bytes]);
            m.bytes = start..bytes.len();
            m
        });
        for m in &mut matrices[3..] {
            m.bytes.start += m.row_bytes();
            m.rows -= 1;
        }
        let bytes = Arc::new(bytes);
        let file = Weights::plain(Buffer::from_bytes(context, &bytes).map_err(io::Error::other)?);
        let mut inputs = vec![vec![0.; WIDTH]; 17];
        let single = CHECK_ROWS * inputs.len();
        let all = matrices.iter().map(|m| m.rows).sum::<usize>() * inputs.len();
        if self
            .group_with_capacity(&file, &matrices, &inputs, single - 1)
            .is_ok()
        {
            return Err(io::Error::other("accepted undersized output scratch"));
        }
        for (offset, capacity) in [(0, all), (9, single), (5, all - 1)] {
            for (t, row) in inputs.iter_mut().enumerate() {
                for (i, x) in row.iter_mut().enumerate() {
                    *x = ((i * 31 + t * 11 + offset) % 43) as f32 / 11. - 2.;
                }
            }
            let result = self.group_with_capacity(&file, &matrices, &inputs, capacity)?;
            for (m, rows) in matrices.iter().zip(result) {
                if rows.len() != inputs.len() {
                    return Err(io::Error::other("incomplete projection group"));
                }
                for (x, row) in inputs.iter().zip(rows) {
                    let mut expected = vec![0.; m.rows];
                    cpu.multiply_ordered(&mut expected, &bytes, m, x);
                    let bits = row.into_iter().map(f32::to_bits);
                    if !bits.eq(expected.into_iter().map(f32::to_bits)) {
                        return Err(io::Error::other("shared projection input differs"));
                    }
                }
            }
        }
        matrices[1].columns -= 32;
        if self.group(&file, &matrices, &inputs).is_ok() {
            return Err(io::Error::other("accepted incompatible projection widths"));
        }
        Ok(())
    }

    /// Exercise a change of row width across both Q8_0 projections.
    /// The CPU takes each row separately with no shared scratch space.
    fn check_dense(&self, context: &Context) -> io::Result<()> {
        const WIDTH: usize = 64;
        let mut bytes = Vec::new();
        let mut matrix = |columns: usize, rows: usize| {
            let start = bytes.len();
            for i in 0..rows * (columns / 32) {
                bytes.extend(gguf::to_half((1 + i % 5) as f32 / 128.).to_le_bytes());
                bytes.extend((0..32).map(|j| (i * 17 + j * 7) as u8));
            }
            Matrix {
                r#type: Type::Q8_0,
                rows,
                columns,
                bytes: start..bytes.len(),
            }
        };
        let up = matrix(WIDTH, CHECK_WIDTH);
        let down = matrix(CHECK_WIDTH, WIDTH);
        let projection = matrix(WIDTH, WIDTH);
        let data = Buffer::from_bytes(context, &bytes).map_err(io::Error::other)?;
        let gpu = self
            .ordered
            .prepare(context, data, 1, [&up, &down, &projection].into_iter())?;
        let mut cpu = transformer::nemochonk::Cpu::with_threads(io::Cursor::new(bytes), 1);
        let inputs: Vec<Vec<f32>> = [
            (0..WIDTH).map(|i| i as f32 / 23. - 1.).collect(),
            vec![0.; WIDTH],
            (0..WIDTH).map(|i| 1. - i as f32 / 23.).collect(),
        ]
        .into_iter()
        .cycle()
        .take(17)
        .collect();
        let other: Vec<_> = inputs.iter().rev().cloned().collect();
        let mut expected = Vec::new();
        let mut sum = Vec::new();
        for (x, y) in inputs.iter().zip(&other) {
            let mut hidden = cpu.product(&up, x)?;
            for a in &mut hidden {
                *a = squared_relu(*a);
            }
            let row = cpu.product(&down, &hidden)?;
            let extra = cpu.product(&projection, y)?;
            sum.extend(row.iter().zip(extra).map(|(&a, b)| (a + b).to_bits()));
            expected.push(row);
        }
        for n in [1, 3, inputs.len()] {
            if self.dense(&gpu, &up, &down, &inputs[..n])? != expected[..n] {
                return Err(io::Error::other(format!(
                    "dense feed-forward products differ at batch {n}"
                )));
            }
            let combined = self
                .dense_sum(&gpu, &up, &down, &inputs[..n], &projection, &other[..n])?
                .ok_or_else(|| io::Error::other("dense sum fixture did not fit"))?;
            if !combined
                .into_iter()
                .flatten()
                .map(f32::to_bits)
                .eq(sum[..n * WIDTH].iter().copied())
            {
                return Err(io::Error::other(format!(
                    "resident sum differs at batch {n}"
                )));
            }
        }
        Ok(())
    }

    fn check_shape<const COLUMNS: usize>(
        &self,
        context: &Context,
        cpu: &Pool,
        kind: Type,
    ) -> io::Result<()> {
        let (bytes, m) = fixture(kind, COLUMNS);
        let gpu = Weights::plain(Buffer::from_bytes(context, &bytes).map_err(io::Error::other)?);
        let compare = |x: &[f32]| -> io::Result<()> {
            let mut expected = [0.; CHECK_ROWS];
            cpu.multiply_ordered(&mut expected, &bytes, &m, x);
            let actual = self.run(&gpu, &m, x)?;
            if actual != expected {
                return Err(io::Error::other(format!(
                    "{kind} expected {expected:?}, got {actual:?}"
                )));
            }
            Ok(())
        };
        if kind == Type::MXFP4 && COLUMNS == CHECK_COLUMNS {
            // Isolate each nibble. A peak of 127 makes the Q8 scale
            // exactly one, even for the subnormal weight scales.
            for i in 0..32 {
                let mut x = [0.; COLUMNS];
                x[i] = 127.;
                compare(&x)?;
            }
        }
        let mut x = [0.; COLUMNS];
        for (i, v) in x[..32].iter_mut().enumerate() {
            *v = i as f32 - 15.5;
        }
        x[0] = 127.;
        for i in 0..32 {
            x[i + 64] = -0.25 * x[i];
        }
        compare(&x)?;
        for (i, v) in x.iter_mut().enumerate() {
            *v = ((i * 29 % 53) as f32 - 24.) / 13.;
        }
        compare(&x)?;
        let inputs = vec![
            x.to_vec(),
            vec![0.; COLUMNS],
            x.iter().rev().copied().collect(),
        ];
        let result = self.batch(&gpu, &m, &inputs)?;
        for (row, input) in result.iter().zip(inputs) {
            let mut expected = [0.; CHECK_ROWS];
            cpu.multiply_ordered(&mut expected, &bytes, &m, &input);
            if row.as_slice() != expected {
                return Err(io::Error::other(format!("{kind} batched products differ")));
            }
        }
        Ok(())
    }

    /// Compare the grouped launches with a scalar loop. Each token
    /// chooses a different subset and order, including repeated experts
    /// across tokens. The two projections have different row strides.
    fn check_experts<const WIDTH: usize, const HIDDEN: usize>(
        &self,
        context: &Context,
        padding: usize,
        tiles: usize,
    ) -> io::Result<()> {
        const COUNT: usize = 5;
        let mut bytes = vec![0xa5u8; padding];
        let mut matrix = |columns: usize, rows: usize| {
            let start = bytes.len();
            for i in 0..COUNT * rows * (columns / 32) {
                // Keep some entire rows at the two smallest exponents.
                // Their contributions can disappear in a weighted sum.
                bytes.push(if (i / (columns / 32)).is_multiple_of(31) {
                    (i % 2) as u8
                } else {
                    120 + (i % 5) as u8
                });
                for j in 0..16 {
                    bytes.push((29 * i + 13 * j + i * j) as u8);
                }
            }
            Matrix {
                r#type: Type::MXFP4,
                rows,
                columns,
                bytes: start..bytes.len(),
            }
        };
        let up = matrix(WIDTH, HIDDEN);
        let down = matrix(HIDDEN, WIDTH);
        let data = Buffer::from_bytes(context, &bytes).map_err(io::Error::other)?;
        let gpu = self
            .ordered
            .prepare(context, data, COUNT, [&up, &down].into_iter())?;
        if gpu.tile_count(Type::MXFP4) != tiles {
            return Err(io::Error::other("unexpected expert layout"));
        }
        gpu.check_layout(&bytes)?;
        let mut cpu = transformer::nemochonk::Cpu::with_threads(io::Cursor::new(bytes), 1);
        let expert = |m: &Matrix, id: usize| {
            let span = m.bytes.len() / COUNT;
            let offset = m.bytes.start + id * span;
            Matrix {
                bytes: offset..offset + span,
                ..m.clone()
            }
        };
        for m in [&up, &down] {
            if gpu.tiled(m)? && gpu.tiled(&expert(m, 1)).is_ok() {
                return Err(io::Error::other("accepted a partial tiled view"));
            }
        }
        let mut inputs = Vec::new();
        let mut choices = Vec::new();
        let mut expected = Vec::new();
        let mut projected = Vec::new();
        let mut activated = Vec::new();
        let mut reduced = Vec::new();
        for t in 0..BATCH {
            let input: Vec<_> = (0..WIDTH)
                .map(|i| {
                    if t == 1 {
                        0.
                    } else {
                        ((i * 7 + 3 * t) % 19) as f32 / 13. - 0.5
                    }
                })
                .collect();
            let mut choice = Vec::new();
            let mut sum = vec![0.; WIDTH];
            for (rank, weight) in [0.375, 0.175, 0.45].into_iter().enumerate() {
                let id = (t + COUNT - 1 - rank * 2) % COUNT;
                choice.push((id, weight));
                let mut hidden = cpu.product(&expert(&up, id), &input)?;
                projected.extend_from_slice(&hidden);
                for a in &mut hidden {
                    *a = squared_relu(*a);
                }
                activated.extend_from_slice(&hidden);
                let row = cpu.product(&expert(&down, id), &hidden)?;
                reduced.extend_from_slice(&row);
                for (o, value) in sum.iter_mut().zip(row) {
                    *o += weight * value;
                }
            }
            inputs.push(input);
            choices.push(choice);
            expected.push(sum);
        }
        let (scales, codes) = q8_0(&activated);
        let check = |buffer: &Buffer, want: &[f32], stage: &str| -> io::Result<()> {
            let mut got = vec![0.; want.len()];
            buffer.read_floats(0, &mut got).map_err(io::Error::other)?;
            if let Some(i) = got
                .iter()
                .zip(want)
                .position(|(a, b)| a.to_bits() != b.to_bits())
            {
                return Err(io::Error::other(format!("expert {stage} differs at {i}")));
            }
            Ok(())
        };
        // Single jobs, pairs, full groups and several widths together.
        for n in [1, 3, 2 * COUNT, 13, 25, BATCH] {
            let output = self.experts(&gpu, &up, &down, COUNT, &inputs[..n], &choices[..n])?;
            let bits = |x: &f32| x.to_bits();
            if !output
                .iter()
                .flatten()
                .map(bits)
                .eq(expected[..n].iter().flatten().map(bits))
            {
                return Err(io::Error::other(format!(
                    "grouped expert products differ at batch {n}"
                )));
            }
            // Mixing leaves both the activation and the down product
            // intact. Reuse the route table to check the up product too,
            // deriving the expected grid sizes from the histogram alone.
            let jobs = n * CHECK_USED;
            let len = jobs * HIDDEN;
            check(&self.out, &reduced[..jobs * WIDTH], "down projection")?;
            check(&self.scales, &scales[..len / 32], "scale")?;
            let mut got = vec![0; len];
            self.x.read(0, &mut got).map_err(io::Error::other)?;
            if !got
                .iter()
                .copied()
                .eq(codes[..len].iter().map(|&v| v as u8))
            {
                return Err(io::Error::other("expert activation codes differ"));
            }
            let mut counts = [0usize; COUNT];
            for &(id, _) in choices[..n].iter().flatten() {
                counts[id] += 1;
            }
            let groups = transformer::routing::WIDTHS.map(|width| {
                let total = counts.iter().map(|n| n / width).sum();
                counts.iter_mut().for_each(|n| *n %= width);
                total
            });
            self.project(
                &gpu,
                &up,
                Input::Host(&inputs[..n].concat()),
                jobs,
                Some(Routing {
                    count: COUNT,
                    per: CHECK_USED,
                    groups,
                }),
            )?;
            check(&self.out, &projected[..len], "up projection")?;
        }
        choices[0][0].0 = COUNT;
        if self
            .experts(&gpu, &up, &down, COUNT, &inputs, &choices)
            .is_ok()
        {
            return Err(io::Error::other("accepted an expert outside its matrix"));
        }
        Ok(())
    }
}

/// The second of two consecutive experts, which also checks an odd
/// start address for MXFP4. Every code occurs in both halves of a block.
fn fixture(kind: Type, columns: usize) -> (Arc<Vec<u8>>, Matrix) {
    let mut data = Vec::new();
    for row in 0..CHECK_ROWS {
        for block in 0..columns / 32 {
            match kind {
                Type::F32 => {
                    for i in 0..32 {
                        let weight = ((i + row + block) as f32 - 16.) / 8.;
                        data.extend(weight.to_le_bytes());
                    }
                }
                Type::Q8_0 => {
                    data.extend(gguf::to_half(0.5 * (row + block + 1) as f32).to_le_bytes());
                    data.extend((0..32).map(|i| (i * 9 + row + block) as u8));
                }
                Type::MXFP4 => {
                    data.push([0, 1, 2, 127, 128][row] + block as u8);
                    for i in 0..16u8 {
                        let code = (i + block as u8) & 15;
                        data.push(code | ((15 - code) << 4));
                    }
                }
                _ => unreachable!(),
            }
        }
    }
    let start = data.len();
    let mut file = vec![0; start];
    file.extend(data);
    let matrix = Matrix {
        r#type: kind,
        rows: CHECK_ROWS,
        columns,
        bytes: start..file.len(),
    };
    (Arc::new(file), matrix)
}
