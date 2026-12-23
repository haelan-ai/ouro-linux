// SPDX-License-Identifier: MPL-2.0

//! Two reports arrive one at a time. If the first says the network is
//! available, we still need to hear whether the clock is synchronized.
//! Never publish a judgment from a prefix, even on a quiet machine.

use std::collections::BTreeMap;
use store::{Condition, Event};

#[derive(Default)]
pub(super) struct Reports {
    complete: bool,
    // Each source contributes its latest status and reason.
    reports: BTreeMap<String, (bool, String)>,
}

impl Reports {
    /// Tell the controller to run when its publishable answer can change.
    /// The last report can be our own summary. It completes the opening
    /// even though it can never be evidence for itself.
    pub(super) fn observe(&mut self, event: Event, complete: bool) -> bool {
        let changed = match event {
            Event::Snapshot(_) => {
                self.reports.clear();
                false
            }
            Event::Condition(c)
                if !(c.namespace == super::NAMESPACE && c.name == super::READY.name()) =>
            {
                let key = name(&c);
                let value = (c.status, c.reason);
                self.reports.insert(key, value.clone()) != Some(value)
            }
            Event::Cleared(c) => self.reports.remove(&name(&c)).is_some(),
            _ => false,
        };
        let boundary = self.complete != complete;
        self.complete = complete;
        boundary || (complete && changed)
    }

    /// A gap withdraws the evidence behind our previous judgment.
    pub(super) fn disconnect(&mut self) -> bool {
        let previously_complete = self.complete;
        *self = Self::default();
        previously_complete
    }

    /// Publish the decision together with the names of its sources.
    pub(super) fn summarize(&self) -> (bool, String, Vec<String>) {
        if !self.complete {
            return (
                false,
                "waiting for a complete set of conditions".into(),
                Vec::new(),
            );
        }
        if self.reports.is_empty() {
            return (
                false,
                "no plugin has set a condition yet".into(),
                Vec::new(),
            );
        }
        let unmet: Vec<String> = self
            .reports
            .iter()
            .filter(|(_, (status, _))| !status)
            .map(|(name, (_, reason))| match reason.as_str() {
                "" => name.clone(),
                reason => format!("{name}: {reason}"),
            })
            .collect();
        (
            unmet.is_empty(),
            unmet.join("; "),
            self.reports.keys().cloned().collect(),
        )
    }
}

fn name(condition: &Condition) -> String {
    format!("{}/{}", condition.namespace, condition.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(namespace: &str, name: &str, status: bool) -> Event {
        Event::Condition(Condition {
            namespace: namespace.into(),
            name: name.into(),
            status,
            reason: String::new(),
            since: String::new(),
            source: Vec::new(),
        })
    }

    #[test]
    fn a_partial_opening_never_establishes_readiness() {
        let network = report("network", "online", true);
        let clock = report("time", "synchronized", false);
        for (first, last) in [(network.clone(), clock.clone()), (clock, network)] {
            let mut reports = Reports::default();
            assert!(!reports.observe(Event::Snapshot(Vec::new()), false));
            assert!(!reports.observe(first, false));
            assert!(!reports.summarize().0);
            assert!(reports.summarize().2.is_empty());
            assert!(reports.observe(last, true));
            assert_eq!(
                reports.summarize(),
                (
                    false,
                    "time/synchronized".into(),
                    vec!["network/online".into(), "time/synchronized".into()]
                )
            );
            assert!(reports.observe(report("time", "synchronized", true), true));
            assert!(reports.summarize().0);
        }
    }

    #[test]
    fn the_summary_can_complete_the_opening_but_never_vouch_for_itself() {
        let mut reports = Reports::default();
        assert!(!reports.observe(report("node", "running", true), false));
        assert!(reports.observe(report("node", "ready", false), true));
        assert_eq!(
            reports.summarize(),
            (true, String::new(), vec!["node/running".into()])
        );
        assert!(!reports.observe(report("node", "ready", true), true));
        assert!(reports.disconnect());
        assert!(!reports.summarize().0);
        assert!(reports.observe(Event::Snapshot(Vec::new()), true));
        assert!(!reports.summarize().0);
        assert!(reports.summarize().2.is_empty());
    }
}
