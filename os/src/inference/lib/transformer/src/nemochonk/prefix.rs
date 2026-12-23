// SPDX-License-Identifier: MPL-2.0

//! Only the inference service can elect a reusable opening across seats.
//! Rewinds use separate checkpoints owned by the current seat alone.
//! Each restoration requires every token of the saved prefix to match.

use super::{Backend, Layout, Model, Sequence, State};
use crate::{attention::History, context::Cache, recurrent::Memory, reuse, timing::Stages};

/// Never capture the seat's other checkpoints or its unused capacity.
pub(super) struct Checkpoint<B: Backend> {
    states: Vec<State<B>>,
    tokens: Vec<u32>,
    logits: Vec<f32>,
}

impl<B: Backend> Model<B> {
    /// Reclaim optional checkpoints before measuring room for new seats.
    pub fn release_rewinds(&mut self) {
        for seq in &mut self.sequences {
            seq.rewinds.clear();
        }
    }

    /// Record a completed, exact lead-in with space remaining for a turn.
    /// The caller supplies measured free memory after its safety reserve.
    /// Drop the previous entry before allocating a new one. Failing to
    /// cache is an ordinary miss and leaves the working sequence untouched.
    pub fn capture_prefix(&mut self, ids: &[u32], available: usize) -> bool {
        self.prefix = None;
        let seq = &self.sequences[self.current];
        if ids.is_empty() || ids.len() >= self.context || seq.tokens != ids {
            return false;
        }
        let reserved = self.bytes.checked_mul(self.sequences.len());
        self.prefix = seq.snapshot(&self.decoder.weights.layout, reserved, available);
        self.prefix.is_some()
    }

    /// Only a complete match can replace the selected seat. The mutable
    /// histories of other seats and the checkpoint remain independent.
    pub fn restore_prefix(&mut self, ids: &[u32]) -> bool {
        let Some(saved) = self.prefix.as_ref().filter(|saved| saved.tokens == ids) else {
            return false;
        };
        let seq = &mut self.sequences[self.current];
        seq.rewinds.clear();
        if !saved.restore(&mut seq.states) {
            // A partial device copy cannot acknowledge either history.
            self.reset();
            return false;
        }
        seq.tokens.clone_from(&saved.tokens);
        seq.logits.clone_from(&saved.logits);
        true
    }
}

impl<B: Backend> Checkpoint<B> {
    fn restore(&self, states: &mut [State<B>]) -> bool {
        if states.len() != self.states.len() {
            return false;
        }
        // Keep the capacity reserved for the rest of this conversation.
        for (to, from) in states.iter_mut().zip(&self.states) {
            let restored = match (&mut to.resident, &from.resident) {
                (Some(dst), Some(src)) => dst.restore(src).is_ok(),
                (None, None) => true,
                _ => false,
            };
            let updated = match (&mut to.recurrent, &from.recurrent) {
                (Some(dst), Some(src)) => dst.restore(src).is_ok(),
                (None, None) => true,
                _ => false,
            };
            if !restored || !updated {
                return false;
            }
            to.memory.clone_from(&from.memory);
            to.history.clone_from(&from.history);
            to.index.clone_from(&from.index);
            to.keys.clone_from(&from.keys);
            to.values.clone_from(&from.values);
        }
        true
    }
}

impl<B: Backend> Sequence<B> {
    /// Retire the abandoned branch. On a miss, including a partial
    /// restore, the caller resets every layer and starts again at zero.
    pub(super) fn rewind(&mut self, retained: usize, stages: &mut Stages) -> usize {
        let ids = &self.tokens[..retained];
        while let Some(saved) = self.rewinds.last() {
            let len = saved.tokens.len();
            if reuse::rewind(len, retained, ids.starts_with(&saved.tokens)) {
                stages.enter("checkpoint restore");
                if saved.restore(&mut self.states) {
                    return len;
                }
                self.rewinds.clear();
                stages.enter("checkpoint miss");
                break;
            }
            self.rewinds.pop();
        }
        0
    }

    /// Allocate only the populated rows. A checkpoint must not reserve
    /// the unused part of the context or make inference depend on it.
    pub(super) fn snapshot(
        &self,
        layout: &Layout,
        reserved: Option<usize>,
        available: usize,
    ) -> Option<Checkpoint<B>> {
        fn copy<T: Copy>(src: &[T]) -> Option<Vec<T>> {
            let mut dst = Vec::new();
            dst.try_reserve_exact(src.len()).ok()?;
            dst.extend_from_slice(src);
            Some(dst)
        }
        // Available is measured with all existing checkpoints live.
        // Seat reservations can have uncommitted pages. Count them in
        // full even if this counts some resident rows twice.
        let overhead = self
            .states
            .len()
            .checked_mul(size_of::<State<B>>() + 3 * size_of::<Vec<f32>>())?;
        let bytes = Cache::nemochonk(layout)
            .bytes(self.tokens.len())?
            .checked_add(overhead)?
            .checked_add(size_of::<Checkpoint<B>>())?;
        if self.logits.len() != layout.vocabulary || !reuse::fits(bytes, reserved?, available) {
            return None;
        }
        let mut states = Vec::new();
        states.try_reserve_exact(self.states.len()).ok()?;
        for state in &self.states {
            let mut history = Vec::new();
            history.try_reserve_exact(state.history.len()).ok()?;
            for input in &state.history {
                history.push(copy(input)?);
            }
            states.push(State {
                resident: state
                    .resident
                    .as_ref()
                    .map(|h| h.snapshot(self.tokens.len()))
                    .transpose()
                    .ok()?,
                recurrent: state
                    .recurrent
                    .as_ref()
                    .map(Memory::snapshot)
                    .transpose()
                    .ok()?,
                history,
                memory: copy(&state.memory)?,
                keys: copy(&state.keys)?,
                values: copy(&state.values)?,
                index: copy(&state.index)?,
            });
        }
        Some(Checkpoint {
            states,
            tokens: copy(&self.tokens)?,
            logits: copy(&self.logits)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Cpu, Layout, Model};
    use crate::{nemochonk::tests::example, timing::Stages};
    use std::io::Cursor;

    #[test]
    fn fidelity_nano_resident_memory_matches_each_scalar_cell_across_rewinds() {
        use crate::{
            Matrix,
            nemochonk::Backend,
            recurrent::{Memory, Shape, Step},
        };
        use std::io;

        struct Cells {
            values: Vec<f32>,
            fail: bool,
        }
        impl Memory for Cells {
            fn reset(&mut self) {
                self.values.fill(0.);
            }
            fn snapshot(&self) -> io::Result<Self> {
                Ok(Self {
                    values: self.values.clone(),
                    fail: false,
                })
            }
            fn restore(&mut self, saved: &Self) -> io::Result<()> {
                self.values.clone_from(&saved.values);
                if std::mem::take(&mut self.fail) {
                    return Err(io::Error::other("copy failed"));
                }
                Ok(())
            }
        }
        struct Recurrent<'a>(Cpu<Cursor<&'a [u8]>>, Shape);
        impl Backend for Recurrent<'_> {
            type History = ();
            type Memory = Cells;
            fn read(&mut self, matrix: &Matrix) -> io::Result<Vec<u8>> {
                self.0.read(matrix)
            }
            fn product(&mut self, m: &Matrix, x: &[f32]) -> io::Result<Vec<f32>> {
                self.0.product(m, x)
            }
            fn memory(&self) -> io::Result<Option<Cells>> {
                Ok(Some(Cells {
                    values: vec![0.; self.1.heads * self.1.width * self.1.rows],
                    fail: false,
                }))
            }
            fn update(&mut self, cells: &mut Cells, step: Step<'_>) -> io::Result<Vec<f32>> {
                self.1.reference(&mut cells.values, step)
            }
        }
        let file = example();
        let layout = Layout::read(&gguf::read(&file[..]).unwrap(), file.len()).unwrap();
        let cpu = || Cpu::with_threads(Cursor::new(&file[..]), 1);
        let shape = Shape {
            heads: layout.groups,
            rows: layout.inner / layout.groups,
            width: layout.state,
            rank: 3,
        };
        let mut model = Model::new(layout.clone(), Recurrent(cpu(), shape), 4).unwrap();
        let check = |model: &Model<Recurrent<'_>>, ids: &[u32]| {
            let bits = |xs: &[f32]| xs.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
            let mut scalar = Model::new(layout.clone(), cpu(), 4).unwrap();
            let expected = scalar.prefill(ids, 0).unwrap();
            assert_eq!(bits(model.last()), bits(expected));
            let state = &model.sequences[model.current].states[0];
            let reference = &scalar.sequences[0].states[0];
            assert_eq!(state.history.len(), reference.history.len());
            for (row, want) in state.history.iter().zip(&reference.history) {
                assert_eq!(bits(row), bits(want));
            }
            assert!(state.memory.is_empty());
            let got = &state.recurrent.as_ref().unwrap().values;
            assert_eq!(bits(got), bits(&reference.memory));
        };
        model.prefill(&[1, 2], 0).unwrap();
        check(&model, &[1, 2]);
        assert!(model.capture_prefix(&[1, 2], usize::MAX));
        let saved = model.sequences[0]
            .snapshot(&layout, Some(0), usize::MAX)
            .unwrap();
        model.sequences[0].rewinds.push(saved);
        model.prefill(&[0, 3], 2).unwrap();
        check(&model, &[1, 2, 0, 3]);
        // A failed device copy can modify cells before returning an
        // error. The entire retained prefix must then replay from zero.
        model.sequences[0].states[0]
            .recurrent
            .as_mut()
            .unwrap()
            .fail = true;
        let mut stages = Stages::start("input");
        model.prefill_timed(&[3], 2, &mut stages).unwrap();
        stages.stop();
        assert!(stages.elapsed().contains_key("checkpoint miss"));
        assert!(model.sequences[0].rewinds.is_empty());
        check(&model, &[1, 2, 3]);
        model.prefill(&[3], 1).unwrap();
        check(&model, &[1, 3]);
        model.add().unwrap();
        model.select(1).unwrap();
        assert!(model.restore_prefix(&[1, 2]));
        model.prefill(&[3], 2).unwrap();
        check(&model, &[1, 2, 3]);
        model.sequences[1].states[0]
            .recurrent
            .as_mut()
            .unwrap()
            .fail = true;
        assert!(!model.restore_prefix(&[1, 2]));
        assert!(model.last().is_empty());
        model.prefill(&[3], 0).unwrap();
        check(&model, &[3]);
        model.select(0).unwrap();
        check(&model, &[1, 3]);
    }

    #[test]
    fn fidelity_rewind_keeps_only_the_current_branch_of_one_seat() {
        let file = example();
        let mut layout = Layout::read(&gguf::read(&file[..]).unwrap(), file.len()).unwrap();
        layout.context = 545;
        let fresh = || {
            Model::new(
                layout.clone(),
                Cpu::with_threads(Cursor::new(&file), 1),
                layout.context,
            )
            .unwrap()
        };
        let ids: Vec<u32> = (0..544).map(|i| (i + i / 13) % 4).collect();
        let mut warm = fresh();
        let mut reads = 0;
        let mut feed = |start: usize, end: usize| {
            warm.prefill_checkpointed(&ids[start..end], start, &mut Stages::default(), || {
                reads += 1;
                usize::MAX
            })
            .unwrap();
        };
        for start in (0..512).step_by(64) {
            feed(start, start + 64);
        }
        for start in 512..544 {
            feed(start, start + 1);
        }
        assert_eq!(reads, 4);
        let lengths = |seq: &super::Sequence<_>| {
            seq.rewinds
                .iter()
                .map(|s| s.tokens.len())
                .collect::<Vec<_>>()
        };
        assert_eq!(lengths(&warm.sequences[0]), [64, 128, 256, 512]);
        warm.add().unwrap();
        warm.select(1).unwrap();
        assert!(warm.sequences[1].rewinds.is_empty());
        let reserved = 2 * warm.bytes_per_sequence();
        warm.prefill_checkpointed(&ids[..64], 0, &mut Stages::default(), || reserved)
            .unwrap();
        assert!(warm.sequences[1].rewinds.is_empty());
        warm.select(0).unwrap();
        for keep in [128, 97, 64] {
            let mut stages = Stages::start("input");
            let replacement = [2, 1, 3];
            let got = warm.prefill_timed(&replacement, keep, &mut stages).unwrap();
            stages.stop();
            assert!(stages.elapsed().contains_key("checkpoint restore"));
            let mut cold = fresh();
            let mut expected = ids[..keep].to_vec();
            expected.extend(replacement);
            let want = cold.prefill(&expected, 0).unwrap();
            assert!(
                got.iter()
                    .map(|x| x.to_bits())
                    .eq(want.iter().map(|x| x.to_bits()))
            );
            assert!(
                warm.sequences[0]
                    .rewinds
                    .iter()
                    .all(|s| s.tokens.len() <= keep)
            );
        }
        assert_eq!(lengths(&warm.sequences[0]), [64]);
        // An equal length on a different branch cannot authorize a copy.
        warm.sequences[0].rewinds[0].tokens[17] ^= 1;
        let mut stages = Stages::start("input");
        warm.prefill_timed(&[0], 64, &mut stages).unwrap();
        stages.stop();
        assert!(!stages.elapsed().contains_key("checkpoint restore"));
        assert!(warm.sequences[0].rewinds.is_empty());
        assert_eq!(warm.sequences[1].tokens, ids[..64]);
        let mut cold = fresh();
        cold.prefill(&ids[..64], 0).unwrap();
        assert_eq!(warm.last(), cold.prefill(&[0], 64).unwrap());
    }

    #[test]
    fn checkpoint_between_batches_replays_only_the_new_turn() {
        let file = example();
        let mut layout = Layout::read(&gguf::read(&file[..]).unwrap(), file.len()).unwrap();
        layout.context = 132;
        let fresh = || {
            Model::new(
                layout.clone(),
                Cpu::with_threads(Cursor::new(&file), 1),
                layout.context,
            )
            .unwrap()
        };
        let ids = (0..132).map(|i| (i + i / 13) % 4).collect::<Vec<_>>();
        let (opening, turn) = ids.split_at(65);
        let mut warm = fresh();
        // An unaligned feed crosses the first checkpoint boundary.
        warm.prefill(&opening[..1], 0).unwrap();
        warm.prefill_checkpointed(&opening[1..], 1, &mut Stages::default(), || usize::MAX)
            .unwrap();
        assert_eq!(warm.sequences[0].rewinds[0].tokens, opening);
        assert!(warm.capture_prefix(opening, usize::MAX));
        warm.prefill(&[3, 2, 1], opening.len()).unwrap();
        warm.reset();
        assert!(warm.sequences[0].rewinds.is_empty());
        warm.prefill_checkpointed(&ids[..64], 0, &mut Stages::default(), || usize::MAX)
            .unwrap();
        assert_eq!(warm.sequences[0].rewinds.len(), 1);
        assert!(warm.restore_prefix(opening));
        assert!(warm.sequences[0].rewinds.is_empty());
        let actual = warm.prefill(turn, opening.len()).unwrap();
        assert_eq!(actual, fresh().prefill(&ids, 0).unwrap());
    }

    #[test]
    fn a_restored_lead_in_and_fresh_suffix_match_a_cold_replay() {
        let file = example();
        let layout = Layout::read(&gguf::read(&file[..]).unwrap(), file.len()).unwrap();
        let fresh =
            || Model::new(layout.clone(), Cpu::with_threads(Cursor::new(&file), 1), 4).unwrap();
        let mut model = fresh();
        assert!(!model.capture_prefix(&[], usize::MAX));
        model.prefill(&[1], 0).unwrap();
        assert!(!model.capture_prefix(&[1, 2], usize::MAX));
        let first = model.prefill(&[2], 1).unwrap().to_vec();
        assert!(!model.capture_prefix(&[1, 2], 0));
        assert!(!model.capture_prefix(&[1, 2], model.bytes_per_sequence()));
        assert!(!model.restore_prefix(&[1, 2]));
        assert!(model.capture_prefix(&[1, 2], usize::MAX));
        let previous = model.prefill(&[3, 0], 2).unwrap().to_vec();
        for miss in [&[1][..], &[1, 3], &[1, 2, 3], &[]] {
            assert!(!model.restore_prefix(miss));
            assert_eq!(model.last(), previous);
        }
        model.add().unwrap();
        model.select(1).unwrap();
        for suffix in [[0, 3], [2, 1], [3, 0]] {
            assert!(model.restore_prefix(&[1, 2]));
            assert_eq!(model.last(), first);
            assert_eq!(
                model.prefill(&suffix, 2).unwrap(),
                fresh().prefill(&[1, 2, suffix[0], suffix[1]], 0).unwrap()
            );
        }
        model.prefill(&[1, 2], 0).unwrap();
        assert!(!model.capture_prefix(&[1, 2], 2 * model.bytes_per_sequence()));
        model.select(0).unwrap();
        assert_eq!(model.last(), previous);
        assert!(!model.capture_prefix(&[1, 2], usize::MAX));
        assert!(!model.restore_prefix(&[1, 2]));
        assert!(!fresh().restore_prefix(&[1, 2]));
    }
}
