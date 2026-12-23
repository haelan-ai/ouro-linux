// SPDX-License-Identifier: MPL-2.0

//! Decode one link snapshot and compare consecutive samples. The Linux
//! adapter supplies the bytes, the interrupt table and a monotonic clock.
//! The same code runs in the host tests without a network device.

use crate::observed::{COUNTERS, LINK_STATE, Source};
use config::{foundation::window_rate, schema::Name};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

/// The worker takes one snapshot per interval. A stalled worker must
/// establish a new baseline before reporting another rate.
pub const INTERVAL: Duration = Duration::from_secs(1);

type Values = [Option<u64>; COUNTERS.len()];

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Sample {
    counts: Values,
    rates: Values,
}

impl Sample {
    /// An absent statistic stays absent. Older kernels can provide a
    /// shorter struct and newer kernels can append fields.
    pub fn read(statistics: &[u8], interrupts: Option<u64>) -> Self {
        let counts = std::array::from_fn(|i| match COUNTERS[i].source {
            Source::Statistic(word) => {
                let start = word * 8;
                Some(u64::from_ne_bytes(
                    statistics.get(start..start + 8)?.try_into().ok()?,
                ))
            }
            Source::Interrupts => interrupts,
        });
        Self {
            counts,
            rates: [None; COUNTERS.len()],
        }
    }

    fn since(&mut self, before: &Self, start: Instant, end: Instant) {
        for (i, rate) in self.rates.iter_mut().enumerate() {
            // Keep a missing kernel field distinct from a fresh zero.
            *rate = window_rate(
                [
                    before.counts[i].map(|n| (start, n)),
                    self.counts[i].map(|n| (end, n)),
                ],
                INTERVAL * 2,
            );
        }
    }

    pub fn fields(&self) -> Vec<(Name, String)> {
        let mut fields = Vec::new();
        for (i, counter) in COUNTERS.iter().enumerate() {
            for (name, value) in [
                (counter.name, self.counts[i]),
                (counter.rate, self.rates[i]),
            ] {
                if let Some(value) = value {
                    fields.push((LINK_STATE.field(name), value.to_string()));
                }
            }
        }
        fields
    }
}

/// Each frame replaces the previous one. Removing an identity, losing
/// a snapshot or missing a field breaks that field's continuity.
pub struct Samples<K> {
    last: Option<Instant>,
    samples: BTreeMap<K, Sample>,
}

impl<K> Default for Samples<K> {
    fn default() -> Self {
        Self {
            last: None,
            samples: BTreeMap::new(),
        }
    }
}

impl<K: Ord> Samples<K> {
    /// Wake the writer on a new reading, including a rate settling to zero.
    pub fn replace(&mut self, now: Instant, mut samples: BTreeMap<K, Sample>) -> bool {
        // The map key identifies one interface across adjacent dumps.
        // The Foundation checks time, gaps, resets and representability.
        if let Some(start) = self.last {
            for (key, sample) in &mut samples {
                if let Some(previous) = self.samples.get(key) {
                    sample.since(previous, start, now);
                }
            }
        }
        let changed = samples != self.samples;
        self.samples = samples;
        self.last = Some(now);
        changed
    }

    pub fn get(&self, key: &K) -> Option<&Sample> {
        self.samples.get(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(n: u64) -> Sample {
        Sample::read(&n.to_ne_bytes(), None)
    }

    // Exercise the production decoder and the published field names. A
    // synthetic, one-word kernel snapshot contains only the receive count.
    // An empty snapshot means that this interface omitted the statistic.
    #[test]
    fn received_packets_match_the_model() {
        use std::fmt::Write;

        let start = Instant::now();
        let frame = |value: Option<u64>| {
            let bytes = value.map(u64::to_ne_bytes);
            let snapshot = Sample::read(bytes.as_slice().as_flattened(), None);
            BTreeMap::from([(1, snapshot)])
        };
        let values = [None, Some(0), Some(1), Some(3), Some(30), Some(u64::MAX)];
        let show = |n: Option<u64>| n.map_or_else(|| "-".to_owned(), |v| v.to_string());
        let mut rows = String::from("before\tafter\tnanos\tperSecond\n");
        for before in values {
            for after in values {
                for nanos in [
                    0,
                    1,
                    500_000_000,
                    1_000_000_000,
                    1_500_000_000,
                    1_999_999_999,
                    2_000_000_000,
                    3_000_000_000,
                ] {
                    let mut samples = Samples::default();
                    samples.replace(start, frame(before));
                    samples.replace(start + Duration::from_nanos(nanos), frame(after));
                    let fields = samples.get(&1).unwrap().fields();
                    let read = |field: &str| {
                        fields
                            .iter()
                            .find(|(name, _)| LINK_STATE.name(*name) == field)
                            .map(|(_, text)| text.parse::<u64>().unwrap())
                    };
                    assert_eq!(read("rx_packets"), after);
                    let rate = read("rx_packets_per_second");
                    writeln!(
                        rows,
                        "{}\t{}\t{nanos}\t{}",
                        show(before),
                        show(after),
                        show(rate)
                    )
                    .unwrap();
                }
            }
        }
        assert_eq!(rows.lines().count(), 289);
        if let Some(path) = std::env::var_os("LINK_RATES_OUT") {
            std::fs::write(path, rows).unwrap();
        }
    }

    #[test]
    fn native_words_are_read_by_their_kernel_offsets_without_alignment_or_padding() {
        let mut bytes = vec![0x12];
        for n in 0..26u64 {
            bytes.extend_from_slice(&(n + (1 << 32)).to_ne_bytes());
        }
        let read = Sample::read(&bytes[1..], Some(99))
            .fields()
            .into_iter()
            .map(|(name, n)| (LINK_STATE.name(name), n.parse::<u64>().unwrap()))
            .collect::<BTreeMap<_, _>>();
        for (name, word) in [
            ("rx_packets", 0),
            ("tx_packets", 1),
            ("rx_dropped", 6),
            ("rx_over_errors", 11),
            ("rx_fifo_errors", 14),
            ("rx_missed_errors", 15),
        ] {
            assert_eq!(read[name], (1u64 << 32) + word);
        }
        assert_eq!(read["interrupts"], 99);
        assert!(Sample::read(&bytes[..7], None).fields().is_empty());
        assert_eq!(Sample::read(&bytes[..15], None).fields().len(), 1);
    }

    #[test]
    fn silence_is_measured_and_a_gap_is_unknown() {
        let start = Instant::now();
        let mut samples = Samples::default();
        let mut step = |ms, key, value: Option<u64>| {
            let changed = samples.replace(
                start + Duration::from_millis(ms),
                BTreeMap::from([(key, value.map(sample).unwrap_or_default())]),
            );
            let fields = samples.get(&key).unwrap().fields();
            let rate = fields
                .iter()
                .find(|(name, _)| LINK_STATE.name(*name) == "rx_packets_per_second")
                .map(|(_, value)| value.parse::<u64>().unwrap());
            (changed, rate)
        };
        assert_eq!(step(0, 1, Some(5)), (true, None));
        assert_eq!(step(1500, 1, Some(35)), (true, Some(20)));
        assert_eq!(step(2500, 1, Some(35)), (true, Some(0)));
        assert_eq!(step(3500, 1, Some(35)), (false, Some(0)));
        assert_eq!(step(4500, 1, Some(2)), (true, None));
        assert_eq!(step(5500, 1, Some(3)), (true, Some(1)));
        assert_eq!(step(6500, 1, None), (true, None));
        assert_eq!(step(7500, 1, Some(13)), (true, None));
        assert_eq!(step(8500, 2, Some(15)), (true, None));
        assert_eq!(step(10500, 2, Some(20)), (true, None));
        assert_eq!(step(10500, 2, Some(25)), (true, None));
        assert_eq!(step(11500, 2, Some(27)), (true, Some(2)));
    }

    #[test]
    fn a_failed_collection_or_removed_interface_breaks_the_interval() {
        let start = Instant::now();
        let mut samples = Samples::default();
        let one = |n| BTreeMap::from([(1, sample(n))]);
        samples.replace(start, one(5));
        assert!(samples.replace(start + INTERVAL, BTreeMap::new()));
        samples.replace(start + INTERVAL * 2, one(8));
        assert_eq!(samples.get(&1), Some(&sample(8)));
    }
}
