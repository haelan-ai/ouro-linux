// SPDX-License-Identifier: MPL-2.0

//! Pinned, local encoder adapter shared by indexing and query.

use super::{Client, inference_api::EmbedRequest};
use protocol::{
    client::recall::{Embedding, Encoder, Error},
    history::Hash,
};
use std::io;

/// A signed model selection names a collection and one scalar, never
/// a wildcard, document, query or remote URL.
pub fn selection(s: &str) -> Option<(crate::Collection, String)> {
    let (kind, field) = s.split_once('/')?;
    if kind.len() > 4096
        || field.len() > 4096
        || !crate::names::is_type(kind)
        || !protocol::record::names::word(field, false)
    {
        return None;
    }
    Some((
        crate::Collection::new(crate::names::namespace(kind), kind),
        field.to_owned(),
    ))
}

/// Immutable selection made by the host. The file includes vocabulary,
/// normalization and pooling. No prefix or other preprocessing is added.
#[derive(Clone, PartialEq, Eq)]
pub struct Model {
    name: String,
    identity: [u8; 32],
}

impl Model {
    pub fn new(name: &str, sha256: &str) -> Result<Self, Error> {
        let request = EmbedRequest {
            model: name.into(),
            sha256: sha256.into(),
            text: String::new(),
        };
        request.validate().map_err(|_| Error::Model)?;
        Ok(Self {
            name: name.into(),
            identity: Hash::parse(sha256).ok_or(Error::Model)?.0,
        })
    }

    pub fn identity(&self) -> [u8; 32] {
        self.identity
    }

    /// Use the existing authenticated inference connection. The host must
    /// have authorized this provider to see both queries and passages.
    pub fn bind<'a>(&'a self, client: &'a mut Client) -> impl Encoder + 'a {
        Bound(self, client)
    }

    fn encode(&self, client: &mut Client, text: &str) -> io::Result<Embedding> {
        let reply = client
            .embed(EmbedRequest {
                model: self.name.clone(),
                sha256: Hash(self.identity).to_string(),
                text: text.to_owned(),
            })
            .map_err(super::into_io)?;
        Ok(Embedding {
            model: self.identity,
            values: reply.values,
        })
    }
}

struct Bound<'a>(&'a Model, &'a mut Client);
impl Encoder for Bound<'_> {
    fn query(&mut self, text: &str) -> Result<Embedding, Error> {
        self.0.encode(self.1, text).map_err(|_| Error::Model)
    }

    fn passage(&mut self, text: &str) -> Result<Option<Embedding>, Error> {
        self.query(text).map(Some)
    }
}
