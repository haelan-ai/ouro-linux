// SPDX-License-Identifier: MPL-2.0

//! The system has already decided what this reader may see. This
//! adapter carries the same credentials and restrictions on every call.
//! Decoding the answer never requires another connection or a writer.
use super::{Client, Collection, Error, Key, Record, Result, store_api};
use protocol::client::{Invalid, Page, Source, Summary};
use std::io;

/// The held borrow prevents a caller from switching the identity of a
/// connection underneath a listing.
pub(super) struct Connection<'a>(pub(super) &'a mut Client);

impl From<Invalid> for Error {
    fn from(reason: Invalid) -> Self {
        Self::Io(io::Error::new(io::ErrorKind::InvalidData, reason))
    }
}

impl Source for Connection<'_> {
    type Item = Record;
    type Error = Error;

    fn lookup(&mut self, key: &Key) -> Result<Option<Record>> {
        let mut store = self.0.store.clone();
        let request = store_api::Key::from(key.clone());
        let found = self.0.call(async move { store.get(request).await })?;
        Ok(found.record.map(Into::into))
    }

    fn scan(
        &mut self,
        collection: &Collection,
        after: Option<&str>,
        limit: u32,
    ) -> Result<Page<Record>> {
        let mut store = self.0.store.clone();
        let request = store_api::ListRequest {
            namespace: collection.namespace.clone(),
            r#type: collection.r#type.clone(),
            after: after.map(str::to_owned),
            limit,
        };
        let listed = self.0.call(async move { store.list(request).await })?;
        Ok(Page {
            rows: listed.records.into_iter().map(Into::into).collect(),
            next: listed.next,
        })
    }

    fn discover(&mut self, namespace: Option<&str>) -> Result<Vec<Summary>> {
        let mut store = self.0.store.clone();
        let request = store_api::TypesRequest {
            namespace: namespace.map(str::to_owned),
        };
        let counts = self.0.call(async move { store.types(request).await })?;
        Ok(counts
            .types
            .into_iter()
            .map(|count| Summary {
                collection: Collection::new(&count.namespace, &count.r#type),
                records: count.records,
                bytes: Some(count.bytes),
            })
            .collect())
    }
}
