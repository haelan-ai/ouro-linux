// SPDX-License-Identifier: MPL-2.0

//! Compute a whole-event rate only from comparable observations. The
//! caller supplies monotonic times and represents a missed sample by None.
use super::{Address, Key, counter};
use std::sync::Arc;
use std::time::Duration;

/// One disclosed observation of an admitted cumulative count. The caller
/// can keep this reading but cannot construct evidence from an arbitrary number.
#[derive(Clone)]
pub struct CounterSample {
    pub(crate) engine: Arc<()>,
    pub(crate) event: usize,
    pub(crate) previous: Option<usize>,
    pub(crate) source: Address,
    pub(crate) field: String,
    pub(crate) unit: Key,
    pub(crate) value: u64,
    pub(crate) time: Duration,
}

impl CounterSample {
    /// The observed cumulative value.
    pub fn value(&self) -> u64 {
        self.value
    }

    /// Exact edition of the unit attached to this field.
    pub fn unit(&self) -> &Key {
        &self.unit
    }

    /// Display the rate using the name of the admitted unit. Use
    /// [Self::unit] to distinguish editions with identical display text.
    pub fn rate_unit(&self) -> String {
        counter::rate_unit(&self.unit.name)
    }

    /// Whole events per second, rounded to nearest with ties up. An
    /// interval reaching the gap limit breaks continuity. Reports must
    /// be consecutive writes by the same credential chain. A repeated read,
    /// a skipped update or an observed reset invalidates the whole window.
    pub fn per_second(samples: &[Option<Self>], maximum_gap: Duration) -> Option<u64> {
        counter::window(samples.iter().map(Option::as_ref), maximum_gap)
    }
}

// The arithmetic is independent of where a count came from. The Engine
// knows which observations were adjacent in its own journal. Keep that
// evidence private and supply only the answers the calculation needs.
impl counter::Observation for &CounterSample {
    fn count(&self) -> u64 {
        self.value
    }

    fn elapsed_since(&self, earlier: &Self) -> Option<Duration> {
        self.time.checked_sub(earlier.time)
    }

    fn follows(&self, earlier: &Self) -> bool {
        Arc::ptr_eq(&self.engine, &earlier.engine)
            && self.source == earlier.source
            && self.field == earlier.field
            && self.unit == earlier.unit
            && self.previous == Some(earlier.event)
            && self.event > earlier.event
    }
}
