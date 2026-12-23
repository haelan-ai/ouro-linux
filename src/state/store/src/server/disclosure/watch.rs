// SPDX-License-Identifier: MPL-2.0

//! A subscription remembers only material already disclosed. Project each
//! change before it crosses the queue. A later schema cannot reinterpret a
//! queued body. When authority changes, compare the two filtered views.
#[cfg(test)]
mod comparison;

use super::{
    Bindings, Collection, Condition, Endpoint, Grant, Key, Node, Reader, Record, Service, State,
};
use crate::{Event, Phase};
use protocol::disclosure::Difference;
use std::{
    collections::BTreeMap,
    sync::{Arc, mpsc::SyncSender},
};

#[derive(Default)]
struct Snapshot {
    records: BTreeMap<Key, Record>,
    conditions: BTreeMap<(String, String), Condition>,
}

// Avoid retaining a service or a store through its own subscription.
// Only the assignment tables, listener identity and original grants persist.
pub(crate) struct Subscription {
    assignments: Node,
    writers: Arc<Endpoint>,
    configuration: Bindings,
    grant: Option<Grant>,
    shown: Snapshot,
}

impl Service {
    pub(in crate::server) fn subscription(&self, grant: Option<Grant>) -> Box<Subscription> {
        Box::new(Subscription {
            assignments: Node {
                writers: self.node.writers.clone(),
                owners: self.node.owners.clone(),
                judges: self.node.judges.clone(),
                ..Node::default()
            },
            writers: self.writers.clone(),
            configuration: self.store.configuration(),
            grant,
            shown: Snapshot::default(),
        })
    }
}

impl Subscription {
    fn current(&self, state: &State) -> bool {
        self.grant
            .as_ref()
            .is_none_or(|held| held.evidence.current(state))
    }

    // A voucher may be in a different collection than the one being
    // watched. Forget the whole view before filtering by collection.
    // An old request cannot acquire a replacement voucher.
    pub(crate) fn expired(&mut self, state: &State, events: &SyncSender<Event>) -> bool {
        if self.current(state) {
            return false;
        }
        for key in self.shown.records.keys() {
            if events.try_send(Event::Deleted(forgotten(key))).is_err() {
                return true;
            }
        }
        for report in self.shown.conditions.values() {
            if events.try_send(Event::Cleared(report.clone())).is_err() {
                return true;
            }
        }
        true
    }

    fn open<'a>(&'a mut self, state: &'a mut State) -> (Reader<'a>, &'a mut Snapshot) {
        (
            Reader {
                current: self.current(state),
                masks: state.masks(self.configuration),
                state,
                node: &self.assignments,
                writers: &self.writers,
                configuration: self.configuration,
                grant: self.grant.as_ref(),
            },
            &mut self.shown,
        )
    }

    pub(crate) fn project(&mut self, state: &mut State, event: &Event) -> Option<Event> {
        let (reader, shown) = self.open(state);
        match event {
            Event::Snapshot(records) => {
                let initial: Vec<_> = records
                    .iter()
                    .filter_map(|r| reader.record(r, None))
                    .collect();
                shown.records = initial.iter().map(|r| (r.key.clone(), r.clone())).collect();
                Some(Event::Snapshot(initial))
            }
            Event::Created(r) | Event::Updated(r) => shown.change(&r.key, reader.record(r, None)),
            Event::Deleted(r) => {
                // No secret body ever enters a snapshot. Its holder can
                // still observe the empty receipt on the exact type.
                if reader.state.secrets.contains(&r.key.collection()) {
                    if !reader.permits(&r.key.collection()) {
                        return None;
                    }
                    let mut receipt = r.clone();
                    receipt.spec = Vec::new();
                    return Some(Event::Deleted(receipt));
                }
                let lost = shown.change(&r.key, None)?;
                reader.record(r, None).map(Event::Deleted).or(Some(lost))
            }
            Event::Condition(c) => shown.judgment(c, reader.condition(c)),
            Event::Cleared(c) => {
                let lost = shown.judgment(c, None)?;
                reader.condition(c).map(Event::Cleared).or(Some(lost))
            }
        }
    }

    // The store calls this after a claim or release, including when the
    // value survived its writer. A grant can change the visible sources
    // of another record without changing that record's revision.
    pub(crate) fn refresh(
        &mut self,
        state: &mut State,
        collection: Option<&Collection>,
        events: &SyncSender<Event>,
    ) -> bool {
        let (reader, shown) = self.open(state);
        for row in reader
            .state
            .records
            .values()
            .filter(|r| collection.is_none_or(|c| r.key.is_in(c)))
        {
            if let Some(event) = shown.change(&row.key, reader.record(row, None))
                && events.try_send(event).is_err()
            {
                return false;
            }
        }
        if collection.is_none() {
            for c in reader.state.records.judgments() {
                if let Some(event) = shown.judgment(c, reader.condition(c))
                    && events.try_send(event).is_err()
                {
                    return false;
                }
            }
        }
        true
    }
}

impl Snapshot {
    fn change(&mut self, key: &Key, next: Option<Record>) -> Option<Event> {
        let change = Difference::between(self.records.get(key), next)?;
        Some(Event::from_difference(change, |current| {
            if let Some(row) = current {
                self.records.insert(key.clone(), row.clone());
                row
            } else {
                self.records.remove(key);
                forgotten(key)
            }
        }))
    }

    fn judgment(&mut self, c: &Condition, next: Option<Condition>) -> Option<Event> {
        let key = (c.namespace.clone(), c.name.clone());
        match Difference::between(self.conditions.get(&key), next)? {
            Difference::Appeared(report) | Difference::Changed(report) => {
                self.conditions.insert(key, report.clone());
                Some(Event::Condition(report))
            }
            Difference::Lost => {
                // No new status, source or explanation crosses this boundary.
                self.conditions.remove(&key).map(Event::Cleared)
            }
        }
    }
}

// A loss of visibility says only which address to forget.
fn forgotten(key: &Key) -> Record {
    Record {
        key: key.clone(),
        version: 0,
        spec: Vec::new(),
        phase: Phase::Active,
        finalizers: Vec::new(),
    }
}
