// SPDX-License-Identifier: MPL-2.0

//! A catalog counts exactly the bytes this reader could list. Capture
//! records and disclosure inputs together, then release the mutation lock
//! before parsing, masking or following a single reference.
use super::{Collection, Grant, Reader, Record, Sensitive, Service, State};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

pub(in crate::server) struct Catalog<'a> {
    service: &'a Service,
    grant: Option<&'a Grant>,
    current: bool,
    masks: Arc<Sensitive>,
    claimed: BTreeSet<Collection>,
    // Only the metadata used by read_class, shape and ownership. No live
    // sessions, claims, store inventory, watches or explicit writer reveals.
    metadata: State,
    counts: BTreeMap<Collection, (u64, u64)>,
    rows: Vec<Record>,
}

impl Service {
    pub(in crate::server) fn catalog<'a>(
        &'a self,
        grant: Option<&'a Grant>,
        namespace: Option<&str>,
    ) -> Catalog<'a> {
        self.capture_catalog(grant, namespace, |_| true)
    }

    // Historical reads need today's policy but no copies of live payloads.
    pub(super) fn capture_catalog<'a>(
        &'a self,
        grant: Option<&'a Grant>,
        namespace: Option<&str>,
        include: impl Fn(&crate::Key) -> bool,
    ) -> Catalog<'a> {
        let mut state = self.store.state();
        let reader = self.reader(&mut state, grant);
        let state = reader.state;
        let wanted =
            |c: &Collection| !c.r#type.is_empty() && namespace.is_none_or(|n| c.namespace() == n);
        let mut counts = BTreeMap::<Collection, (u64, u64)>::new();
        let mut claimed = BTreeSet::new();
        // Link targets can lie outside the namespace requested.
        for c in state.claims.keys() {
            if grant
                .and_then(|g| g.who)
                .is_some_and(|who| state.claimed_by(&self.writers, who, c))
            {
                claimed.insert(c.clone());
            }
            if wanted(c) && reader.access(c.namespace(), &c.r#type).visible() {
                counts.entry(c.clone()).or_default();
            }
        }
        let mut rows = Vec::new();
        for record in state.records.values() {
            let c = record.key.collection();
            if !wanted(&c) {
                continue;
            }
            let access = reader.access(c.namespace(), &c.r#type);
            if !access.visible() {
                continue;
            }
            let count = counts.entry(c.clone()).or_default();
            if access.tracks() {
                count.0 += 1;
                if access.inspects() && !state.secrets.contains(&c) && include(&record.key) {
                    rows.push(record.clone());
                }
            }
        }
        Catalog {
            service: self,
            grant,
            current: reader.current,
            masks: reader.masks,
            claimed,
            metadata: State {
                published: state.published.clone(),
                intents: state.intents.clone(),
                secrets: state.secrets.clone(),
                ..State::default()
            },
            counts,
            rows,
        }
    }
}

impl Catalog<'_> {
    pub(super) fn projected<T>(
        &self,
        visit: impl FnOnce(&Reader<'_>, &[Record], &BTreeMap<Collection, (u64, u64)>) -> T,
    ) -> T {
        let reader = Reader {
            state: &self.metadata,
            node: &self.service.node,
            writers: &self.service.writers,
            configuration: self.service.store.configuration(),
            current: self.current,
            masks: self.masks.clone(),
            grant: self.grant,
            claimed: Some(&self.claimed),
        };
        visit(&reader, &self.rows, &self.counts)
    }

    pub(in crate::server) fn counts(mut self) -> Vec<(Collection, u64, u64)> {
        let mut counts = std::mem::take(&mut self.counts);
        self.projected(|reader, rows, _| {
            for record in rows {
                if let Some(shown) = reader.record(record, None) {
                    counts
                        .get_mut(&shown.key.collection())
                        .expect("counted at capture")
                        .1 += shown.spec.len() as u64;
                }
            }
        });
        counts
            .into_iter()
            .map(|(c, (n, bytes))| (c, n, bytes))
            .collect()
    }
}
