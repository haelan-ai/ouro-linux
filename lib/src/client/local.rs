// SPDX-License-Identifier: MPL-2.0

//! A view is the complete answer the Ring disclosed to one reader at
//! one instant. A tour can continue over those same pages while the
//! greenhouse changes. Start a new tour to ask for the current view.
use super::{Client, Collection, Invalid, Located, Page, ScopedAddress, Source, Summary};
use crate::{Reading, Ring, View};
use std::collections::BTreeMap;

impl Ring<'_> {
    /// Capture this participant's authorized snapshot. The client receives
    /// only the disclosed records. No credentials travel with the snapshot.
    pub fn client(&self) -> Client<View> {
        Client::new(self.view())
    }
}

impl Source for View {
    type Item = Reading;
    type Error = Invalid;

    fn lookup(&mut self, key: &ScopedAddress) -> Result<Option<Reading>, Invalid> {
        Ok(key
            .address()
            .and_then(|address| self.get(&address))
            .cloned())
    }

    fn scan(
        &mut self,
        collection: &Collection,
        after: Option<&str>,
        limit: u32,
    ) -> Result<Page<Reading>, Invalid> {
        // Restrict the iterator before cloning any fields. This view is
        // ordered by full type name and then by ID within that type.
        let readings = self
            .records()
            .filter(|r| r.address().type_name == collection.r#type);
        Ok(Page::select(
            readings.cloned(),
            collection,
            after,
            limit,
            None,
            |_| 0,
        ))
    }

    fn discover(&mut self, namespace: Option<&str>) -> Result<Vec<Summary>, Invalid> {
        let mut counts = BTreeMap::new();
        for reading in self.records() {
            let key = reading.location();
            if namespace.is_none_or(|ns| ns == key.namespace()) {
                *counts.entry(key.collection()).or_insert(0) += 1;
            }
        }
        Ok(counts
            .into_iter()
            .map(|(collection, records)| Summary {
                collection,
                records,
                bytes: None,
            })
            .collect())
    }
}
