// SPDX-License-Identifier: MPL-2.0

//! Ordered rank-one updates on a rectangular memory. Each layer and seat
//! owns its cells. A batch transfers its inputs and query results once.

use std::io::{Error, Result};

use cuda::{
    Arg::{Pointer, U32},
    Buffer, Context, Function, launch_grid,
};
use transformer::recurrent::{Memory, Shape, Step};

use crate::model::{BATCH, Kernels};

pub struct State {
    shape: Shape,
    cells: Buffer,
    live: bool,
}

impl Memory for State {
    fn reset(&mut self) {
        // On the next update every lane starts at zero and overwrites
        // every one of its cells before the state can become live again.
        self.live = false;
    }

    fn snapshot(&self) -> Result<Self> {
        if !self.live {
            return Err(Error::other("no recurrent memory to capture"));
        }
        let mut cells = self.cells.sibling(self.cells.len()).map_err(Error::other)?;
        cells
            .copy_prefix(&self.cells, self.cells.len())
            .map_err(Error::other)?;
        Ok(Self {
            shape: self.shape,
            cells,
            live: true,
        })
    }

    fn restore(&mut self, saved: &Self) -> Result<()> {
        self.live = false;
        if !saved.live || self.shape != saved.shape {
            return Err(Error::other("invalid recurrent checkpoint"));
        }
        self.cells
            .copy_prefix(&saved.cells, saved.cells.len())
            .map_err(Error::other)?;
        self.live = true;
        Ok(())
    }
}

/// The launch and transfer buffers are shared across layers. A row stays
/// in registers across successive decays, corrections and queries.
pub struct Update {
    shape: Shape,
    kernel: Function,
    packed: Vec<f32>,
    inputs: Buffer,
    outputs: Buffer,
}

impl Update {
    pub fn new(context: &Context, kernels: &Kernels, shape: Shape) -> Result<Self> {
        let Shape {
            heads,
            rows,
            width,
            rank,
        } = shape;
        let invalid = || Error::other("unsupported recurrent memory shape");
        if heads == 0
            || heads > u16::MAX as usize
            || rows == 0
            || !rows.is_multiple_of(8)
            || width != 128
            || rank == 0
        {
            return Err(invalid());
        }
        // Shape products used as element offsets in PTX fit in u32.
        // Byte addressing widens to u64 before multiplying by four.
        let limit = (u32::MAX as usize).min(usize::MAX / 4);
        let count = heads.checked_mul(rows).ok_or_else(invalid)?;
        if count.checked_mul(width).is_none_or(|n| n > limit) {
            return Err(invalid());
        }
        let words = shape
            .packed_words(BATCH)
            .filter(|&n| n <= limit)
            .ok_or_else(invalid)?;
        let results = count
            .checked_mul(BATCH)
            .filter(|&n| n <= limit)
            .ok_or_else(invalid)?;
        let mut packed = Vec::new();
        packed.try_reserve_exact(words).map_err(Error::other)?;
        Ok(Self {
            shape,
            kernel: kernels
                .function("recurrent_delta_128")
                .map_err(Error::other)?,
            packed,
            inputs: Buffer::new(context, words * 4).map_err(Error::other)?,
            outputs: Buffer::new(context, results * 4).map_err(Error::other)?,
        })
    }

    pub fn memory(&self) -> Result<State> {
        let Shape {
            heads, rows, width, ..
        } = self.shape;
        Ok(State {
            shape: self.shape,
            cells: self
                .inputs
                .sibling(heads * rows * width * 4)
                .map_err(Error::other)?,
            live: false,
        })
    }

    pub fn run(&mut self, state: &mut State, step: Step<'_>) -> Result<Vec<f32>> {
        Ok(self.apply(state, &[step])?.to_vec())
    }

    pub fn run_batch(&mut self, state: &mut State, steps: &[Step<'_>]) -> Result<Vec<Vec<f32>>> {
        let stride = self.shape.heads * self.shape.rows;
        Ok(self
            .apply(state, steps)?
            .chunks_exact(stride)
            .map(<[f32]>::to_vec)
            .collect())
    }

    fn apply(&mut self, state: &mut State, steps: &[Step<'_>]) -> Result<&[f32]> {
        if state.shape != self.shape {
            return Err(Error::other("recurrent memory shape changed"));
        }
        let Shape {
            heads, rows, rank, ..
        } = self.shape;
        let packed = &mut self.packed;
        let offsets = self.shape.pack(steps, BATCH, packed)?;
        self.inputs.write_floats(0, packed).map_err(Error::other)?;
        // From launch until the final read, a failure invalidates the whole
        // sequence. A partial update must never become a checkpoint.
        let live = std::mem::take(&mut state.live);
        launch_grid(
            self.kernel,
            ((rows / 8) as u32, heads as u32),
            128,
            0,
            &[
                Pointer(state.cells.at(0)),
                Pointer(self.inputs.at(0)),
                Pointer(self.inputs.at(offsets.values * 4)),
                Pointer(self.inputs.at(offsets.rates * 4)),
                Pointer(self.inputs.at(offsets.decay * 4)),
                Pointer(self.outputs.at(0)),
                U32(heads as u32),
                U32(rows as u32),
                U32(rank as u32),
                U32(u32::from(live)),
                U32(steps.len() as u32),
            ],
        )
        .map_err(Error::other)?;
        // All inputs are now on the device. The values alone occupy at
        // least one output per row and token, since rank is positive.
        let out = &mut packed[..steps.len() * heads * rows];
        self.outputs.read_floats(0, out).map_err(Error::other)?;
        state.live = true;
        Ok(out)
    }
}

/// Check every state cell as well as every query result. Equal logits
/// could hide a bad update until a much later token.
pub fn check(context: &Context, kernels: &Kernels) -> Result<()> {
    let exact = |a: &[f32], b: &[f32]| {
        a.iter()
            .map(|v| v.to_bits())
            .eq(b.iter().map(|v| v.to_bits()))
    };
    for (heads, rows, rank) in [(3, 64, 3), (1, 8, 1)] {
        let width = 128;
        let shape = Shape {
            heads,
            rows,
            width,
            rank,
        };
        let mut update = Update::new(context, kernels, shape)?;
        let mut state = update.memory()?;
        let mut expected = vec![0.; heads * rows * width];
        let mut actual = expected.clone();
        let samples = |n: usize, salt: usize, bias: f32| {
            (0..BATCH)
                .map(|token| {
                    (0..n)
                        .map(|i| {
                            let v = (i * 73 + token * 131 + salt) % 509;
                            (v as f32 - 254.) / 1013. + bias
                        })
                        .collect::<Vec<_>>()
                })
                .collect::<Vec<_>>()
        };
        let queries = samples(heads * width, 1, 0.);
        let keys = samples(rank * heads * width, 2, 0.);
        let values = samples(rank * heads * rows, 3, 0.);
        let rates = samples(rank * heads, 4, 0.5);
        let decay = samples(heads, 5, 0.75);
        let steps: Vec<_> = (0..BATCH)
            .map(|i| Step {
                queries: &queries[i],
                keys: &keys[i],
                values: &values[i],
                rates: &rates[i],
                decay: &decay[i],
            })
            .collect();
        let mut compare = |update: &mut Update,
                           state: &mut State,
                           memory: &mut [f32],
                           batch: &[Step<'_>]|
         -> Result<()> {
            let got = if let [step] = batch {
                vec![update.run(state, *step)?]
            } else {
                update.run_batch(state, batch)?
            };
            if got.len() != batch.len() {
                return Err(Error::other("incomplete recurrent output"));
            }
            for (i, (&step, row)) in batch.iter().zip(got).enumerate() {
                if !exact(&row, &shape.reference(memory, step)?) {
                    return Err(Error::other(format!(
                        "recurrent query differs from CPU at rank {rank}, batch position {i}"
                    )));
                }
            }
            state
                .cells
                .read_floats(0, &mut actual)
                .map_err(Error::other)?;
            if !state.live || !exact(&actual, memory) {
                return Err(Error::other(format!(
                    "recurrent state differs from CPU at rank {rank}"
                )));
            }
            Ok(())
        };

        // Feed the same sequence whole, then in uneven chunks after reset.
        compare(&mut update, &mut state, &mut expected, &steps)?;
        state.reset();
        expected.fill(0.);
        compare(&mut update, &mut state, &mut expected, &steps[..1])?;
        let checkpoint = state.snapshot()?;
        let original = expected.clone();
        let mut start = 1;
        for end in [8, 16, 31, 47, BATCH] {
            compare(&mut update, &mut state, &mut expected, &steps[start..end])?;
            start = end;
        }

        // A malformed suffix must leave even a valid prefix unapplied.
        state.restore(&checkpoint)?;
        let invalid = Step {
            keys: &[],
            ..steps[2]
        };
        if update.run_batch(&mut state, &[steps[1], invalid]).is_ok()
            || update.run_batch(&mut state, &[]).is_ok()
            || update.run_batch(&mut state, &[steps[0]; BATCH + 1]).is_ok()
            || !state.live
        {
            return Err(Error::other(
                "invalid recurrent batch was not rejected cleanly",
            ));
        }
        state
            .cells
            .read_floats(0, &mut expected)
            .map_err(Error::other)?;
        if !exact(&expected, &original) {
            return Err(Error::other(
                "invalid recurrent batch changed the checkpoint",
            ));
        }
        compare(&mut update, &mut state, &mut expected, &steps[1..])?;

        // Continue as a single decode, then replace that suffix with a
        // different token from the same checkpoint.
        compare(&mut update, &mut state, &mut expected, &steps[1..2])?;
        state.restore(&checkpoint)?;
        expected.clone_from(&original);
        compare(&mut update, &mut state, &mut expected, &steps[2..3])?;
    }
    Ok(())
}
