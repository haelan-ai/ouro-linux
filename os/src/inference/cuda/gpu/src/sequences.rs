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

/// The service requests one capacity for every conversation. Zero on
/// the wire means the helper should choose it after measuring the GPU.
#[derive(Clone, Copy)]
pub struct Window {
    pub tokens: Option<u32>,
    pub seats: usize,
}

impl Window {
    pub fn new(tokens: u32, sequences: u32) -> Self {
        Self {
            tokens: (tokens != 0).then_some(tokens),
            seats: sequences.max(1) as usize,
        }
    }

    /// Refuse an impossible request before uploading a large model.
    pub fn check(self, model: usize, kernel: usize) -> Result<(), String> {
        if let Some(tokens) = self.tokens
            && tokens as usize > model.min(kernel)
        {
            return Err(format!(
                "requested context of {tokens} tokens exceeds the available positions (model {model}, GPU attention {kernel})"
            ));
        }
        Ok(())
    }

    /// Account for the weights already on this device. Additional seats
    /// must leave ROOM free, just as when an existing model grows. A
    /// single seat can also run on devices smaller than that reserve.
    pub fn select(
        self,
        context: &cuda::Context,
        cache: transformer::context::Cache,
        kernel: usize,
    ) -> Result<usize, String> {
        let (free, _) = context
            .memory()
            .map_err(|err| format!("GPU memory: {err}"))?;
        let reserve = if self.seats > 1 {
            ROOM
        } else {
            ROOM.min(free / 2)
        };
        cache.select(
            self.tokens,
            kernel,
            free.saturating_sub(reserve),
            self.seats,
        )
    }
}
