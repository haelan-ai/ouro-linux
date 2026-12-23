// SPDX-License-Identifier: MPL-2.0

//! Exclusive wall time for synchronous inference stages. A stage includes
//! the host work and any waiting for the device to return its result. A
//! decoder that queues asynchronous work needs device events instead.

use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

/// One sampled call. The default takes no timestamps and allocates nothing.
#[derive(Default)]
pub struct Stages {
    current: Option<(&'static str, Instant)>,
    elapsed: BTreeMap<&'static str, Duration>,
}

impl Stages {
    pub fn start(first: &'static str) -> Self {
        Self {
            current: Some((first, Instant::now())),
            elapsed: BTreeMap::new(),
        }
    }

    /// Return the previous stage so a nested operation can resume it.
    /// A single boundary ends one interval and begins the next.
    pub fn enter(&mut self, next: &'static str) -> &'static str {
        if self.current.is_none() {
            return next;
        }
        self.change(Some(next), Instant::now()).unwrap_or(next)
    }

    fn change(&mut self, next: Option<&'static str>, now: Instant) -> Option<&'static str> {
        let (previous, since) = self.current?;
        *self.elapsed.entry(previous).or_default() += now.duration_since(since);
        self.current = next.map(|name| (name, now));
        Some(previous)
    }

    /// Stop before sampling or encoding a reply.
    pub fn stop(&mut self) {
        if self.current.is_some() {
            self.change(None, Instant::now());
        }
    }

    pub fn elapsed(&self) -> &BTreeMap<&'static str, Duration> {
        &self.elapsed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fidelity_stage_measurements_count_each_interval_once() {
        let mut stages = Stages::start("attention");
        let start = stages.current.unwrap().1;
        let at = |n| start + Duration::from_millis(n);
        let previous = stages.change(Some("projections"), at(3));
        stages.change(previous, at(8));
        stages.change(None, at(10));
        stages.stop();
        assert_eq!(stages.elapsed()["attention"], Duration::from_millis(5));
        assert_eq!(stages.elapsed()["projections"], Duration::from_millis(5));
        let mut idle = Stages::default();
        idle.enter("attention");
        idle.stop();
        assert!(idle.elapsed().is_empty());
    }
}
