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

use super::navigation::{Position, Question, Routes, Steps};
use std::num::NonZeroU32;

impl Routes for Connection<'_> {
    fn schema(&self, c: &Collection) -> Key {
        super::navigation::schema_key(c)
    }

    fn navigate(
        &mut self,
        question: &Question,
        position: Option<Position>,
        limit: NonZeroU32,
    ) -> Result<Steps> {
        let mut store = self.0.store.clone();
        let request = store_api::Navigation {
            question: Some(question.into()),
            after: position.map(Into::into),
            limit: limit.get(),
        };
        let response = self.0.call(async move { store.navigate(request).await })?;
        response.checked().ok_or_else(|| Invalid::Scope.into())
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
            namespace: collection.namespace().to_owned(),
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

impl Client {
    /// Rank only the current reader's disclosed records.
    pub fn recall(&mut self, request: store_api::RecallRequest) -> Result<store_api::RecallPage> {
        let mut store = self.store.clone();
        self.call(async move { store.recall(request).await })
    }

    /// The private recovery writer exchanges only derived encoder data.
    pub fn index_cache(
        &mut self,
        request: store_api::CacheRequest,
    ) -> Result<store_api::CachePage> {
        let mut store = self.store.clone();
        self.call(async move { store.index_cache(request).await })
    }

    /// Read locations with this connection's normal grants, including delegation.
    pub fn search(&mut self, request: store_api::SearchRequest) -> Result<store_api::SearchPage> {
        let mut store = self.store.clone();
        self.call(async move { store.search(request).await })
    }

    /// Reauthorize a retained location. No value means missing or hidden.
    pub fn read_retained(&mut self, hit: store_api::SearchHit) -> Result<Option<Vec<u8>>> {
        let mut store = self.store.clone();
        Ok(self
            .call(async move { store.read_retained(hit).await })?
            .spec)
    }

    /// Serve the history owner's private stream on its own connection.
    /// The only input is a previously received generation. The callback
    /// never receives a remote user's query, key, grant or file name.
    pub fn serve_archive(
        &mut self,
        active: impl Fn() -> bool,
        mut supply: impl FnMut(
            Option<u64>,
            &mut dyn FnMut(store_api::ArchivePart) -> bool,
        ) -> Option<u64>,
    ) -> Result<()> {
        let mut store = self.store.clone();
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        let mut requests = self.call(async move {
            store
                .archive(tokio_stream::wrappers::ReceiverStream::new(rx))
                .await
        })?;
        while active() {
            let demand = self.runtime.block_on(async {
                tokio::time::timeout(std::time::Duration::from_secs(2), requests.message()).await
            });
            let Ok(demand) = demand else { continue };
            let Some(demand) = demand? else { break };
            let mut send = |part| self.runtime.block_on(tx.send(part)).is_ok();
            let complete = supply(demand.generation, &mut send);
            if !send(store_api::ArchivePart {
                complete,
                unavailable: complete.is_none(),
                ..Default::default()
            }) {
                break;
            }
        }
        Ok(())
    }
}
