// SPDX-License-Identifier: MPL-2.0

//! The store's gRPC contract, generated from `proto/` by `build.rs`, and
//! the conversions between its messages and the store's own types.
//!
//! Three services: `store.v1.Store` (records, writers, watches and
//! conditions), `config.v1.Config` (apply and read back) and `node.v1.Node`
//! (power and upgrades). `server` serves them over the store's Unix socket;
//! `apid` serves them off the node. A fourth, `inference.v1.Inference`
//! (running a model), the inference plugin serves on its own socket with
//! `server::serve_inference`, and apid passes it on too.

mod navigation;
use prost::Message;
use tonic::{Code, Status};

use crate::{Collection, Condition, Error, Event, Key, Phase, Record, Verdict};

#[allow(clippy::all, clippy::pedantic)]
pub mod store {
    // Config refers to a Store reservation by its full package path.
    // Keep the version visible to generated code in both packages.
    pub mod v1 {
        tonic::include_proto!("store.v1");
    }
    pub use v1::*;
}

#[allow(clippy::all, clippy::pedantic)]
pub mod config {
    pub mod v1 {
        tonic::include_proto!("config.v1");
    }
    pub use v1::*;
}

#[allow(clippy::all, clippy::pedantic)]
pub mod node {
    tonic::include_proto!("node.v1");
}

#[allow(clippy::all, clippy::pedantic)]
pub mod inference {
    tonic::include_proto!("inference.v1");

    /// Running an encoder and requesting generation are separate permissions.
    pub const EMBEDDING: &str = "inference.Embedding.v1";
    pub const GENERATION: &str = "inference.Generation.v1";

    /// Bound a unary request before tokenization. The encoder also checks
    /// its own (usually much smaller) limit after adding special tokens.
    pub const MAX_EMBED_BYTES: usize = 64 << 10;

    pub fn encoder_name(name: &str) -> Result<(), &'static str> {
        if name.is_empty() || name.len() > 256 {
            return Err("an encoder name must be 1 to 256 bytes");
        }
        Ok(())
    }

    impl EmbedRequest {
        pub fn validate(&self) -> Result<(), &'static str> {
            encoder_name(&self.model)?;
            if self.sha256.len() != 64
                || !self
                    .sha256
                    .bytes()
                    .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            {
                return Err("supply the encoder's SHA-256 in lowercase hex");
            }
            if self.text.len() > MAX_EMBED_BYTES {
                return Err("embedding text exceeds 64 KiB");
            }
            Ok(())
        }
    }

    impl Embedding {
        /// The portable recall client accepts a nonzero finite vector with
        /// at most 16,384 entries. Never mix vectors from different files.
        pub fn validate(&self, expected: &str) -> Result<(), &'static str> {
            if self.sha256 != expected {
                return Err("the encoder's SHA-256 changed");
            }
            if self.values.len() > 16_384
                || !self.values.iter().all(|v| v.is_finite())
                || !self.values.iter().any(|&v| v != 0.0)
            {
                return Err("invalid embedding vector");
            }
            Ok(())
        }
    }
}

pub mod trust {
    tonic::include_proto!("trust.v1");
}

pub mod holder {
    tonic::include_proto!("holder.v1");
}

/// The metadata a write carries its writer's ID in: see `Store.Open`.
pub const WRITER: &str = "writer";

/// The largest message either side takes: a snapshot of the whole store
/// is one message.
pub const MAX_MESSAGE: usize = 64 << 20;

impl From<crate::request::Reservation> for store::Reservation {
    fn from(receipt: crate::request::Reservation) -> Self {
        Self {
            request: Some(receipt.request.into()),
            result: Some(receipt.result.into()),
            engine: receipt.engine.to_vec(),
            admission: receipt.admission.to_vec(),
        }
    }
}

impl store::Reservation {
    /// The server checks the shape here and checks identity with the
    /// live reservation under the store lock. Missing identities cannot
    /// fall back to matching addresses alone.
    pub(crate) fn candidate(self) -> Result<Option<crate::request::Reservation>, Status> {
        let (Some(request), Some(result)) = (self.request, self.result) else {
            return Err(Status::invalid_argument("a reservation needs both keys"));
        };
        let (Ok(engine), Ok(admission)) = (self.engine.try_into(), self.admission.try_into())
        else {
            return Ok(None);
        };
        if engine == [0; 16] || admission == [0; 16] {
            return Ok(None);
        }
        Ok(Some(crate::request::Reservation {
            request: request.into(),
            result: result.into(),
            engine,
            admission,
        }))
    }
}

impl From<Key> for store::Key {
    fn from(key: Key) -> Self {
        Self {
            namespace: key.namespace().to_owned(),
            r#type: key.r#type.clone(),
            id: key.id,
        }
    }
}

impl From<store::Key> for Key {
    fn from(key: store::Key) -> Self {
        Self::new(&key.namespace, &key.r#type, &key.id)
    }
}

impl From<Collection> for store::Collection {
    fn from(collection: Collection) -> Self {
        Self {
            namespace: collection.namespace().to_owned(),
            r#type: collection.r#type,
        }
    }
}

impl From<store::Collection> for Collection {
    fn from(records: store::Collection) -> Self {
        Self::new(&records.namespace, &records.r#type)
    }
}

/// A key a message left out, which no store key is: refused where it's
/// used.
pub fn key(key: Option<store::Key>) -> Key {
    key.map(Key::from).unwrap_or_default()
}

/// `spec`, a record's bytes as the store keeps them, as the API carries
/// them: its fields, where its bytes are fields as the store writes them
/// (YAML that reads back to the same bytes), else its text as it is.
pub fn body(spec: &[u8]) -> store::Body {
    let text = String::from_utf8_lossy(spec);
    if let Ok(mut documents) = yaml::parse(&text)
        && let Some((_, yaml::Value::Map(fields))) = documents.pop()
        && documents.is_empty()
        && yaml::render(&yaml::Value::Map(fields.clone())).as_bytes() == spec
    {
        return store::Body {
            form: Some(store::body::Form::Fields(to_fields(&fields))),
        };
    }
    store::Body {
        form: Some(store::body::Form::Text(spec.to_vec())),
    }
}

/// `body`, as the API carried it, as the record's bytes the store keeps:
/// its fields as YAML, or its text.
pub fn spec(body: Option<store::Body>) -> Vec<u8> {
    match body.and_then(|body| body.form) {
        Some(store::body::Form::Fields(fields)) => {
            yaml::render(&yaml::Value::Map(from_fields(fields))).into_bytes()
        }
        Some(store::body::Form::Text(text)) => text,
        None => Vec::new(),
    }
}

/// `body` as what a writer hands the store: its fields, or its text.
pub fn written(body: Option<store::Body>) -> crate::Written {
    match body.and_then(|body| body.form) {
        Some(store::body::Form::Fields(fields)) => {
            let values = from_fields(fields);
            let source = values
                .iter()
                .find(|(name, _)| name == "source")
                .and_then(|(_, value)| value.as_str())
                .map(str::to_owned);
            crate::door::values(values, source)
        }
        Some(store::body::Form::Text(text)) => crate::Written::sent(text),
        None => crate::Written::sent(Vec::new()),
    }
}

/// `written`, what a writer made, as the API carries it.
pub fn of_written(written: &crate::Written) -> store::Body {
    match written.values() {
        Some(values) => store::Body {
            form: Some(store::body::Form::Fields(to_fields(values))),
        },
        None => store::Body {
            form: Some(store::body::Form::Text(written.to_bytes())),
        },
    }
}

fn to_fields(values: &[(String, yaml::Value)]) -> store::Fields {
    store::Fields {
        fields: values
            .iter()
            .map(|(name, value)| store::Field {
                name: name.clone(),
                value: Some(to_value(value)),
            })
            .collect(),
    }
}

fn to_value(value: &yaml::Value) -> store::Value {
    let kind = match value {
        yaml::Value::Scalar(text) => store::value::Kind::Text(text.clone()),
        yaml::Value::List(items) => store::value::Kind::List(store::Values {
            items: items.iter().map(to_value).collect(),
        }),
        yaml::Value::Map(fields) => store::value::Kind::Map(to_fields(fields)),
    };
    store::Value { kind: Some(kind) }
}

fn from_fields(fields: store::Fields) -> Vec<(String, yaml::Value)> {
    fields
        .fields
        .into_iter()
        .map(|field| (field.name, from_value(field.value)))
        .collect()
}

fn from_value(value: Option<store::Value>) -> yaml::Value {
    match value.and_then(|value| value.kind) {
        Some(store::value::Kind::Text(text)) => yaml::Value::Scalar(text),
        Some(store::value::Kind::List(list)) => yaml::Value::List(
            list.items
                .into_iter()
                .map(|item| from_value(Some(item)))
                .collect(),
        ),
        Some(store::value::Kind::Map(fields)) => yaml::Value::Map(from_fields(fields)),
        None => yaml::Value::Scalar(String::new()),
    }
}

impl From<Record> for store::Record {
    fn from(record: Record) -> Self {
        Self {
            key: Some(record.key.into()),
            version: record.version,
            spec: Some(body(&record.spec)),
            phase: match record.phase {
                Phase::Active => store::Phase::Active,
                Phase::Deleting => store::Phase::Deleting,
            }
            .into(),
            finalizers: record.finalizers,
        }
    }
}

impl From<store::Record> for Record {
    fn from(record: store::Record) -> Self {
        let phase = match record.phase() {
            store::Phase::Active => Phase::Active,
            store::Phase::Deleting => Phase::Deleting,
        };
        Self {
            key: key(record.key),
            version: record.version,
            spec: spec(record.spec),
            phase,
            finalizers: record.finalizers,
        }
    }
}

impl From<Condition> for store::Condition {
    fn from(condition: Condition) -> Self {
        Self {
            namespace: condition.namespace,
            name: condition.name,
            status: condition.status,
            reason: condition.reason,
            since: condition.since,
            source: condition.source,
        }
    }
}

impl From<store::Condition> for Condition {
    fn from(condition: store::Condition) -> Self {
        Self {
            namespace: condition.namespace,
            name: condition.name,
            status: condition.status,
            reason: condition.reason,
            since: condition.since,
            source: condition.source,
        }
    }
}

impl From<Event> for store::Event {
    fn from(event: Event) -> Self {
        use store::event::Event as E;
        let event = match event {
            Event::Snapshot(records) => E::Snapshot(store::Listed {
                records: records.into_iter().map(Into::into).collect(),
                next: None,
            }),
            Event::Created(record) => E::Created(record.into()),
            Event::Updated(record) => E::Updated(record.into()),
            Event::Deleted(record) => E::Deleted(record.into()),
            Event::Condition(condition) => E::Condition(condition.into()),
            Event::Cleared(condition) => E::Cleared(condition.into()),
        };
        Self {
            event: Some(event),
            initial_conditions: None,
        }
    }
}

impl TryFrom<store::Event> for Event {
    type Error = Status;

    fn try_from(event: store::Event) -> Result<Self, Status> {
        use store::event::Event as E;
        Ok(match event.event {
            Some(E::Snapshot(listed)) if listed.next.is_none() => {
                Self::Snapshot(listed.records.into_iter().map(Into::into).collect())
            }
            Some(E::Created(record)) => Self::Created(record.into()),
            Some(E::Updated(record)) => Self::Updated(record.into()),
            Some(E::Deleted(record)) => Self::Deleted(record.into()),
            Some(E::Condition(condition)) => Self::Condition(condition.into()),
            Some(E::Cleared(condition)) => Self::Cleared(condition.into()),
            // Only the ordered receiver can prove a multipart opening is
            // complete. A paged list cannot serve as a snapshot either.
            Some(E::SnapshotPart(_) | E::Snapshot(_)) => {
                return Err(Status::invalid_argument("incomplete watch snapshot"));
            }
            None => return Err(Status::invalid_argument("an event with nothing in it")),
        })
    }
}

impl From<Verdict> for config::Verdict {
    fn from(verdict: Verdict) -> Self {
        Self {
            document: verdict.document,
            rejection: verdict.rejection,
        }
    }
}

impl From<config::Verdict> for Verdict {
    fn from(verdict: config::Verdict) -> Self {
        Self {
            document: verdict.document,
            rejection: verdict.rejection,
        }
    }
}

/// The store's refusal as a gRPC status: the nearest code, the reason as
/// its message, and the refusal itself in its details, for clients that
/// want the particulars.
pub fn refusal(err: Error) -> Status {
    use store::refusal::Refusal as R;
    let message = err.to_string();
    let (code, refusal) = match err {
        Error::Exists(key) => (Code::AlreadyExists, R::Exists(key.into())),
        Error::NotFound(key) => (Code::NotFound, R::NotFound(key.into())),
        Error::Conflict { key, current } => (
            Code::Aborted,
            R::Conflict(store::Conflict {
                key: Some(key.into()),
                current,
            }),
        ),
        Error::Unclaimed(key) => (Code::FailedPrecondition, R::Unclaimed(key.into())),
        Error::Claimed(records) => (Code::FailedPrecondition, R::Claimed(records.into())),
        Error::Deleting(key) => (Code::FailedPrecondition, R::Deleting(key.into())),
        Error::Denied(why) => (Code::PermissionDenied, R::Denied(why)),
        Error::Secret(key) => (Code::FailedPrecondition, R::Secret(key.into())),
        Error::NotSecret(key) => (Code::FailedPrecondition, R::NotSecret(key.into())),
        Error::Intent(key) => (Code::FailedPrecondition, R::Intent(key.into())),
    };
    let details = store::Refusal {
        refusal: Some(refusal),
    }
    .encode_to_vec();
    Status::with_details(code, message, details.into())
}

/// The store's refusal in `status`, if it carries one.
pub fn refused(status: &Status) -> Option<Error> {
    use store::refusal::Refusal as R;
    let refusal = store::Refusal::decode(status.details()).ok()?.refusal?;
    Some(match refusal {
        R::Exists(key) => Error::Exists(key.into()),
        R::NotFound(key) => Error::NotFound(key.into()),
        R::Conflict(conflict) => Error::Conflict {
            key: self::key(conflict.key),
            current: conflict.current,
        },
        R::Unclaimed(key) => Error::Unclaimed(key.into()),
        R::Claimed(records) => Error::Claimed(records.into()),
        R::Deleting(key) => Error::Deleting(key.into()),
        R::Denied(why) => Error::Denied(why),
        R::Secret(key) => Error::Secret(key.into()),
        R::NotSecret(key) => Error::NotSecret(key.into()),
        R::Intent(key) => Error::Intent(key.into()),
    })
}

/// A refusal of `why`, as the store gives it.
pub fn denied(why: impl Into<String>) -> Status {
    refusal(Error::Denied(why.into()))
}
