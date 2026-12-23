// SPDX-License-Identifier: MPL-2.0

//! A model's sequences on its one copy of the weights: each a
//! conversation's own state, which the model's buffers hold for the one
//! it runs, the others parked until their turn. Going between them swaps
//! the buffers, which moves no bytes.

/// The sequences: the one in the model's buffers, and the rest's state.
pub struct Sequences<P> {
    active: usize,
    /// Each sequence's parked state; none for the active one.
    parked: Vec<Option<P>>,
}

impl<P> Default for Sequences<P> {
    fn default() -> Self {
        Sequences {
            active: 0,
            parked: vec![None],
        }
    }
}

impl<P> Sequences<P> {
    /// How many there are.
    pub fn count(&self) -> usize {
        self.parked.len()
    }

    /// Another sequence, parked as `state`.
    pub fn add(&mut self, state: P) {
        self.parked.push(Some(state));
    }

    /// Keeps the first `count` (at least one), the active one 0 first if
    /// it would go, `swap` as `select`'s; the rest's state goes.
    pub fn keep(&mut self, count: usize, swap: impl FnOnce(&mut P)) {
        let count = count.max(1);
        if self.active >= count {
            self.select(0, swap).expect("sequence 0 is kept");
        }
        self.parked.truncate(count);
    }

    /// Makes `sequence` the active one: `swap` trades the model's state for
    /// its parked state, which then holds the one that was active.
    pub fn select(&mut self, sequence: u32, swap: impl FnOnce(&mut P)) -> Result<(), String> {
        let sequence = sequence as usize;
        if sequence >= self.parked.len() {
            return Err(format!(
                "sequence {sequence} isn't one of the {} kept",
                self.parked.len()
            ));
        }
        if sequence == self.active {
            return Ok(());
        }
        let mut state = self.parked[sequence]
            .take()
            .expect("a sequence not active is parked");
        swap(&mut state);
        self.parked[self.active] = Some(state);
        self.active = sequence;
        Ok(())
    }
}

/// What the rest of the machine keeps of the GPU's memory: a sequence
/// more is added only while this much would stay free after it.
pub const ROOM: usize = 8 << 30;
