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
    // Only rows previously disclosed verbatim without consulting any
    // target. Their already visible bytes serve as the comparison key.
    independent: BTreeMap<Key, Option<yaml::Value>>,
    masks: Option<Arc<super::Sensitive>>,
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
    #[cfg(test)]
    pub(super) fn independent(&self, key: &Key) -> bool {
        self.shown.independent.contains_key(key)
    }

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
        // The first projection of a body already tells us whether it
        // depends on other records. Invalidate that knowledge before
        // combining any two projections made with different masks.
        let masks = state.masks(self.configuration);
        if self
            .shown
            .masks
            .as_ref()
            .is_none_or(|old| !Arc::ptr_eq(old, &masks))
        {
            if self.shown.masks.as_ref() != Some(&masks) {
                self.shown.independent.clear();
            }
            self.shown.masks = Some(masks.clone());
        }
        (
            Reader {
                current: self.current(state),
                masks,
                state,
                claimed: None,
                node: &self.assignments,
                writers: &self.writers,
                configuration: self.configuration,
                grant: self.grant.as_ref(),
            },
            &mut self.shown,
        )
    }

    // Register under the mutation lock, but project references directly.
    // Hidden records never enter an intermediate raw snapshot.
    pub(crate) fn opening(
        &mut self,
        state: &mut State,
        collection: Option<&Collection>,
    ) -> Vec<Record> {
        let (reader, shown) = self.open(state);
        let rows = reader
            .state
            .records
            .values()
            .filter(|r| collection.is_none_or(|c| r.key.is_in(c)));
        shown.opening(&reader, rows)
    }

    pub(crate) fn project(&mut self, state: &mut State, event: &Event) -> Option<Event> {
        let (reader, shown) = self.open(state);
        match event {
            Event::Snapshot(records) => {
                Some(Event::Snapshot(shown.opening(&reader, records.iter())))
            }
            Event::Created(r) | Event::Updated(r) => shown.refresh(&reader, r),
            Event::Deleted(r) => {
                shown.independent.remove(&r.key);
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
            if let Some(event) = shown.refresh(&reader, row)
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
    fn opening<'a>(
        &mut self,
        reader: &Reader<'_>,
        rows: impl Iterator<Item = &'a Record>,
    ) -> Vec<Record> {
        self.independent.clear();
        let visible: Vec<_> = rows.filter_map(|row| self.project(reader, row)).collect();
        self.records = visible.iter().map(|r| (r.key.clone(), r.clone())).collect();
        visible
    }

    // A writer leaving can change any grant, mask or link. Always
    // recheck the grant and secrecy. Skip body projection only when
    // nothing it depended on has changed. Linked rows are reprojected
    // even when every target was visible on the last read.
    fn refresh(&mut self, reader: &Reader<'_>, row: &Record) -> Option<Event> {
        let collection = row.key.collection();
        if let Some(shape) = self.independent.get(&row.key)
            && self.records.get(&row.key) == Some(row)
            && reader.permits(&collection)
            && !reader.state.secrets.contains(&collection)
            && *shape == super::link_shape(reader.state, &collection)
        {
            return None;
        }
        let next = self.project(reader, row);
        self.change(&row.key, next)
    }

    // Keep only the link shape of an unchanged, fully disclosed row.
    // A writer's departure must not trigger a first scan of every body.
    fn project(&mut self, reader: &Reader<'_>, row: &Record) -> Option<Record> {
        let linked = std::cell::Cell::new(false);
        let next = reader.project(row, None, || linked.set(true));
        if !linked.get() && next.as_ref() == Some(row) {
            self.independent.insert(
                row.key.clone(),
                super::link_shape(reader.state, &row.key.collection()),
            );
        } else {
            self.independent.remove(&row.key);
        }
        next
    }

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
