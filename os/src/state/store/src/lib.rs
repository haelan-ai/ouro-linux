// SPDX-License-Identifier: MPL-2.0

//! The record store.
//!
//! Every record has an address, a body and a revision. A correction
//! must name the revision its writer read. Replacing a record at the
//! same address advances that number, even after removal.
//!
//! A participant can register a cleanup obligation, called a finalizer.
//! Withdrawal freezes the record. The writer has asked for removal as
//! soon as the last holder finishes. The Engine checks both the revision
//! and the participant before accepting that completion.
//!
//! Every type has one writer. A writer claims the types it writes in each
//! namespace, the store refuses a second claim on them, and it refuses any
//! write to a type the writer hasn't claimed.
//!
//! ```text
//! let store = Store::new();
//! let writer = store.writer();
//! store.claim_described(writer, &[Collection::of("network.Link.v1.configuration")], "description: a link\n")?;
//! let key = Key::of("network.Link.v1.configuration", "eth0");
//! let eth0 = store.create(writer, key.clone(), up)?;     // version 1
//! store.update(writer, &key, eth0.version, down)?;       // version 2
//! store.update(writer, &key, eth0.version, up);          // Err(Conflict)
//! ```
//!
//! The store checks each type’s schema and publishes it with the claim.
//!
//! Other processes reach a store over gRPC on a Unix socket: [`api`] is the
//! contract, [`server`] serves one, and [`client`] talks to one.

mod admission;
mod lifecycle;
use lifecycle::Cause as MutationCause;
pub use lifecycle::Decision;
use protocol::records::Expect;
pub mod api;
pub mod audit;
pub mod carry;
pub mod configuration;
mod continuity;
pub mod described;
pub mod features;
pub mod links;
mod navigation;
pub mod observation;
mod observing;
mod published;
mod recovery;
pub mod request;
mod review;
pub use review::ConfigurationReview;
pub mod series;
pub mod split;
pub mod telemetry;
pub mod upload;
mod writer;
pub use writer::Writer;

/// The most a record's spec may be, and about the most a page of a listing,
/// or a part of a watch's opening snapshot, carries: well under the gRPC
/// limit on one message.
pub const PAGE: usize = 4 << 20;

/// Refuses a claim of any `.schema` type: the store publishes every
/// schema record itself from what it checked, so no writer claims one.
fn refuse_schema(collections: &[Collection]) -> Result<()> {
    if let Some(wanted) = collections.iter().find(|c| c.r#type.ends_with(".schema")) {
        return Err(Error::Denied(format!(
            "{wanted} is a schema type, which the store publishes itself: no writer claims it"
        )));
    }
    Ok(())
}

/// Refuses a record over [`PAGE`].
fn bounded(key: &Key, spec: &[u8]) -> Result<()> {
    if spec.len() > PAGE {
        return Err(Error::Denied(format!(
            "{key} is {} bytes: a record is at most {PAGE}",
            spec.len()
        )));
    }
    Ok(())
}

/// The history's orderly index and its checkpoint index, each once it has
/// been extended.
pub type Indexes = (Option<[u8; 32]>, Option<[u8; 32]>);

/// An apply's parent: the SHA-256, in lowercase hex, of `config`, the text
/// `Client::config` gave, which the edit was made from.
pub fn parent(config: &str) -> String {
    release::hex(&protocol::sha256(config.as_bytes()))
}

/// What a signed apply's signature covers: its documents, after a line
/// naming its parent when it has one (`parent <namespace or *> <hash>`),
/// so the same signature can't be replayed onto another config.
pub fn signed(parent: Option<&str>, namespace: Option<&str>, documents: &str) -> String {
    match parent {
        Some(parent) => format!("parent {} {parent}\n{documents}", namespace.unwrap_or("*")),
        None => documents.to_owned(),
    }
}
pub mod client;
pub mod sensitive;
pub mod server;
pub mod tls;

/// Where a node's store is served. `/run/node` mirrors the root's layout
/// for what the node writes, so this is the socket's place in `/run`.
pub const SOCKET: &str = "/run/node/run/state/store.sock";

/// Where the inference plugin serves `inference.v1.Inference`.
pub const INFERENCE_SOCKET: &str = "/run/node/run/inference/inference.sock";

/// Where trustd serves `trust.v1.Trust`: the node's TPM and the
/// cryptography unprivileged programs need.
pub const TRUST_SOCKET: &str = "/run/node/run/trust/trust.sock";

/// Where the cluster's holdings program serves `holder.v1.Holder` to the
/// node's own programs: files fetched from the cluster's members, each
/// program's only for the namespaces its declaration owns.
pub const HOLDINGS_SOCKET: &str = "/run/node/run/holdings/holdings.sock";

/// Where the cluster's carrier keeps a socket for each member it reaches,
/// `<member>.sock`, while the member affirms and isn't quarantined.
pub const MEMBERS_DIR: &str = "/run/node/run/carrier";

/// The socket a program reaches cluster member `name` on: the store's calls
/// made there are carried to the member (`carry`).
pub fn member_socket(name: &str) -> String {
    format!("{MEMBERS_DIR}/{name}.sock")
}

/// Where the program that claims `namespace`'s holdings (types published
/// `holding: yes`) serves `holder.v1.Holder`: the files it holds, to api,
/// which passes members' fetches to it. It is in the namespace's own
/// folder, `/run/node/run/<namespace>`, which the holder's declaration
/// makes writable (`writable=`), so serving files needs no write on the
/// folder every program's sockets share.
pub fn holder_socket(namespace: &str) -> String {
    format!("/run/node/run/{namespace}/holder.sock")
}

/// The line a type's published class carries when each of its records is
/// a file its writer holds, named by its SHA-256 in hex, and serves on its
/// holder socket.
pub const HOLDING: &str = "holding: yes";

/// The TCP port `apid` relays the store's protocol on, for clients off the
/// node.
pub const API_PORT: u16 = 50000;

pub use protocol::names;

use std::{
    collections::BTreeMap,
    error, fmt,
    sync::{
        Mutex, MutexGuard,
        mpsc::{self, Receiver, SyncSender},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

pub use protocol::record::{Collection, RecordName, ScopedAddress as Key};

/// The transport keeps the encoded body until the appropriate schema
/// decodes it. Identity and revision metadata belong to the Foundation.
pub type Record = protocol::record::Stored<Vec<u8>, Phase>;

/// Where a record is in its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Active,
    /// Deleted, and waiting for its finalizers to be released.
    Deleting,
}

/// An ordered observation uses the same event vocabulary as a sampled
/// reader. This service supplies encoded rows and namespace conditions.
pub type Event = protocol::client::watch::Event<Record, Condition>;

/// A named yes-or-no fact about a namespace, such as whether the network
/// is online. Conditions belong to the namespace itself, as its status,
/// not to anything in it. A writer holding any claim in the namespace sets
/// them; the store keeps `since`, when the status last changed, and drops
/// a writer's conditions when it goes, since no one stands behind them
/// then.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Condition {
    pub namespace: String,
    pub name: String,
    pub status: bool,
    /// Why, mostly when the status is false.
    pub reason: String,
    /// When the status last changed, in UTC, as RFC 3339 writes it.
    pub since: String,
    /// What its verdict was judged from: addresses of records, their
    /// fields, every record of a type, or conditions ([`links::any`]). A
    /// change of it alone is news, but doesn't move `since`.
    pub source: Vec<String>,
}

/// Why a write was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// A record with this key exists already.
    Exists(Key),
    /// No record has this key.
    NotFound(Key),
    /// The record has changed since the caller read it: it is at
    /// `current`, not the version the caller gave.
    Conflict { key: Key, current: u64 },
    /// The writer has not claimed the type it tried to write.
    Unclaimed(Key),
    /// Another writer has claimed these records already.
    Claimed(Collection),
    /// The record is being deleted, so it can't be updated or take a new
    /// finalizer.
    Deleting(Key),
    /// Not allowed on this connection, such as a direct write through the
    /// API, where changes come only through config.
    Denied(String),
    /// The record is a secret, which only a fetch takes.
    Secret(Key),
    /// The record isn't a secret, so a fetch can't take it.
    NotSecret(Key),
    /// The record is an intent, which only an apply writes.
    Intent(Key),
}

/// The report for one document in an admission decision.
pub use protocol::client::submission::Verdict;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Exists(key) => write!(f, "{key} exists already"),
            Self::NotFound(key) => write!(f, "{key} not found"),
            Self::Conflict { key, current } => {
                write!(f, "{key} has changed: it is at version {current}")
            }
            Self::Unclaimed(key) => {
                write!(
                    f,
                    "{key} is not this writer's to write: its type is unclaimed"
                )
            }
            Self::Claimed(collection) => write!(f, "{collection} has another writer"),
            Self::Deleting(key) => write!(f, "{key} is being deleted"),
            Self::Denied(why) => write!(f, "denied: {why}"),
            Self::Secret(key) => write!(f, "{key} is a secret: fetch it"),
            Self::NotSecret(key) => write!(f, "{key} isn't a secret: get it"),
            Self::Intent(key) => write!(f, "{key} is an intent: apply it"),
        }
    }
}

impl error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;

/// The collection, and who watches them. Safe to share between threads.
#[derive(Default)]
pub struct Store {
    recall: server::disclosure::recall::Recall,
    archive: server::archive::Archive,
    search: server::disclosure::SearchCache,
    prerequisites: std::collections::BTreeSet<Collection>,
    configuration: configuration::Bindings,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    notice: Option<server::disclosure::recall::Notice>,
    library: admission::Library,
    records: lifecycle::Inventory,
    /// Who writes each namespace and type.
    claims: protocol::authority::Claims<Collection, Writer>,
    /// The secret types: a fetch needs a permission naming the kind.
    secrets: std::collections::BTreeSet<Collection>,
    /// The intent types, with how long one is kept: config, with none,
    /// until it's replaced. Applying one needs x on its type.
    intents: BTreeMap<Collection, Option<Duration>>,
    /// What a reader is served of the types, namespaces and conditions:
    /// the schemas the store publishes itself, each state or secret type's
    /// shape, and each namespace as described ([`published`]).
    published: published::Published,
    /// A live request type's one result type, and each admitted instance.
    results: BTreeMap<Collection, Collection>,
    /// Live reservations belong to one engine. Recovery does not restore
    /// this identity, even if it restores the same records at the same keys.
    request_engine: Option<request::Identity>,
    asked: BTreeMap<Key, request::Pending>,
    transition: Option<request::Transition>,
    /// Exact result key to the request holding it until expiry.
    answers: BTreeMap<Key, Key>,
    /// The types whose records persist: kept in the history, and past their
    /// writer.
    persisted: std::collections::BTreeSet<Collection>,
    /// Boot evidence awaiting a matching live writer, invisible to readers.
    pending_restore: BTreeMap<Collection, recovery::Saved>,
    /// Only the trusted restorer can say which work this boot must finish.
    restoration: recovery::Restoration,
    // Retention can outlive a claim. Permission to accept history cannot.
    recovering: std::collections::BTreeSet<Collection>,
    /// Credentials of current participants, checked at the claim boundary.
    writers: writer::Writers,
    /// The sensitive fields, as the schemas held say, kept until a schema
    /// changes.
    sensitive: Option<std::sync::Arc<sensitive::Sensitive>>,
    /// The recent past of every state record's measurement fields, in
    /// memory only ([`series`]).
    series: series::Series,
    watches: Vec<Watch>,
}

/// One watcher: what it follows, and where to send.
struct Watch {
    /// What it follows: one namespace and type, or everything.
    collection: Option<Collection>,
    events: SyncSender<Event>,
    // Trusted in-process observers use the raw stream. A socket always
    // has a reader, including one with unrestricted ordinary access.
    reader: Option<Box<server::disclosure::Subscription>>,
}

/// How many events a watcher may leave unread. One that falls further
/// behind is dropped, and its receiver ends after the events it holds.
/// A fresh watch restores the current view. A change that happened
/// entirely during the interruption cannot be reconstructed from it.
pub const WATCH_QUEUE: usize = 1024;

/// A record's spec as the described writer made it: its fields, each a
/// name and a value (text, a list or a map), in order, its cause, `source`,
/// last. The store's `create` and `update` take one, and make its bytes at
/// one edge, [`Written::to_bytes`]: YAML, which the store alone writes, so
/// the form records take on the wire and on disk changes there alone.
/// config's `Described` makes them, through [`door`]; a type that holds
/// text, not fields, keeps its text as it is.
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Written {
    fields: Vec<(String, yaml::Value)>,
    /// Text as it is, for a type that holds text, not fields, and bytes as
    /// they came over the API: kept exactly.
    raw: Option<Vec<u8>>,
}

impl Written {
    /// Its bytes, as the store keeps and serves them: its fields as block
    /// YAML, a name a line, a list's items under it, text with a line
    /// break as a block, an empty value a bare key; a type's text as it is.
    pub fn to_bytes(&self) -> Vec<u8> {
        if let Some(raw) = &self.raw {
            return raw.clone();
        }
        if self.fields.is_empty() {
            return Vec::new();
        }
        yaml::render(&yaml::Value::Map(self.fields.clone())).into_bytes()
    }

    /// The same record: every record's last line ends now. Kept until the
    /// writers that asked for it stop asking.
    pub fn ended(self) -> Self {
        self
    }

    /// Its text, for a log line or to compare: its bytes, as UTF-8.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.to_bytes()).into_owned()
    }

    /// Its fields as text, a value each: a list's items each under its
    /// name, its cause left out.
    pub fn fields(&self) -> Vec<(String, String)> {
        flat(&self.fields)
    }

    /// Its fields as they are, its cause among them; none for a type's
    /// text or bytes as they came.
    pub fn values(&self) -> Option<&[(String, yaml::Value)]> {
        self.raw.is_none().then_some(self.fields.as_slice())
    }
}

/// `values` a text value each, in order: a list's items each under its
/// name; maps and the cause left out.
fn flat(values: &[(String, yaml::Value)]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (name, value) in values {
        if name == "source" {
            continue;
        }
        match value {
            yaml::Value::Scalar(text) => out.push((name.clone(), text.clone())),
            yaml::Value::List(items) => out.extend(
                items
                    .iter()
                    .filter_map(yaml::Value::as_str)
                    .map(|text| (name.clone(), text.to_owned())),
            ),
            yaml::Value::Map(_) => {}
        }
    }
    out
}

impl Written {
    /// A record's bytes as they came over the store's API, kept exactly:
    /// what a client sent, until the API carries named fields. The store's
    /// server hands these on, and the test programs write them to test the
    /// store's refusals; nothing else may (`cargo xtask layers`).
    pub fn sent(bytes: Vec<u8>) -> Written {
        Self {
            raw: Some(bytes),
            ..Self::default()
        }
    }
}

/// Bytes as a record, in the store's own tests.
#[cfg(test)]
impl From<Vec<u8>> for Written {
    fn from(bytes: Vec<u8>) -> Self {
        Self::sent(bytes)
    }
}

/// How config's `Described` makes a [`Written`]: the one door into the
/// store from code. Nothing but `src/state/config` calls it.
#[doc(hidden)]
pub mod door {
    use super::Written;
    use yaml::Value;

    /// A record of named fields, `fields` in order (a name given again is
    /// another item of a list), then `sections`, each a field of text, then
    /// `source` its cause, if one.
    pub fn fields(
        fields: Vec<(String, String)>,
        source: Option<String>,
        sections: Vec<(String, String)>,
    ) -> Written {
        let mut values: Vec<(String, Value)> = Vec::new();
        for (name, text) in fields.into_iter().chain(sections) {
            match values.iter_mut().find(|(other, _)| *other == name) {
                Some((_, Value::List(items))) => items.push(Value::Scalar(text)),
                Some((_, first)) => {
                    let first = std::mem::replace(first, Value::List(Vec::new()));
                    if let Some((_, Value::List(items))) =
                        values.iter_mut().find(|(other, _)| *other == name)
                    {
                        items.push(first);
                        items.push(Value::Scalar(text));
                    }
                }
                None => values.push((name, Value::Scalar(text))),
            }
        }
        self::values(values, source)
    }

    /// A record of `values`, each a name and its value as it is, in order,
    /// then `source` its cause, if one.
    pub fn values(mut values: Vec<(String, Value)>, source: Option<String>) -> Written {
        // A record leaves an unset field out, empty text or an empty list,
        // at any depth: a map's, and a map's in a list.
        leave_out_unset(&mut values);
        values.retain(|(name, _)| name != "source");
        values.extend(source.map(|cause| ("source".to_owned(), Value::Scalar(cause))));
        Written {
            fields: values,
            raw: None,
        }
    }

    /// `values` with every unset field left out, at any depth.
    fn leave_out_unset(values: &mut Vec<(String, Value)>) {
        for (_, value) in values.iter_mut() {
            match value {
                Value::Map(inner) => leave_out_unset(inner),
                Value::List(items) => {
                    for item in items {
                        if let Value::Map(inner) = item {
                            leave_out_unset(inner);
                        }
                    }
                }
                Value::Scalar(_) => {}
            }
        }
        values.retain(|(_, value)| !yaml::shape::unset(value));
    }

    /// The first name `values` gives twice, at any depth, by its path:
    /// `a`, `a.b`, `a[0].b`.
    pub fn repeated(values: &[(String, Value)], path: &str) -> Option<String> {
        for (at, (name, value)) in values.iter().enumerate() {
            let here = if path.is_empty() {
                name.clone()
            } else {
                format!("{path}.{name}")
            };
            if values[..at].iter().any(|(other, _)| other == name) {
                return Some(here);
            }
            let deeper = match value {
                Value::Map(inner) => repeated(inner, &here),
                Value::List(items) => items.iter().enumerate().find_map(|(n, item)| match item {
                    Value::Map(inner) => repeated(inner, &format!("{here}[{n}]")),
                    _ => None,
                }),
                Value::Scalar(_) => None,
            };
            if deeper.is_some() {
                return deeper;
            }
        }
        None
    }

    /// `read`, a record read back, written again as it was, or as its
    /// reader edited it.
    pub fn read(read: super::Read) -> Written {
        Written {
            fields: read.values,
            raw: None,
        }
    }

    /// A record of a type that holds text, not fields, as it is.
    pub fn text(text: String) -> Written {
        Written {
            fields: Vec::new(),
            raw: Some(text.into_bytes()),
        }
    }
}

/// A record's spec as read back: its fields, each a name and its value, in
/// order, its cause among them; the mirror of [`Written`], from any record's
/// bytes. A type's text that isn't fields reads as none.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Read {
    pub values: Vec<(String, yaml::Value)>,
}

impl Read {
    /// A published declaration must be one mapping with unique keys.
    /// Never select a role by the order of documents or duplicate fields.
    pub fn declaration(spec: &[u8]) -> Option<yaml::Value> {
        let mut docs = yaml::parse(std::str::from_utf8(spec).ok()?).ok()?;
        if docs.len() != 1 {
            return None;
        }
        let (_, shape) = docs.pop()?;
        let yaml::Value::Map(entries) = &shape else {
            return None;
        };
        let mut seen = std::collections::BTreeSet::new();
        if !entries.iter().all(|(key, _)| seen.insert(key)) {
            return None;
        }
        Some(shape)
    }

    /// `spec`, a record's YAML, as its fields.
    pub fn of(spec: &[u8]) -> Self {
        let text = String::from_utf8_lossy(spec);
        let values = match yaml::parse(&text).ok().and_then(|mut d| d.pop()) {
            Some((_, yaml::Value::Map(values))) => values,
            _ => Vec::new(),
        };
        Self { values }
    }

    /// The value of `name`, as it is.
    pub fn value(&self, name: &str) -> Option<&yaml::Value> {
        self.values
            .iter()
            .find(|(field, _)| field == name)
            .map(|(_, value)| value)
    }

    /// The first value of `name`: its text, or a list's first item.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.all(name).next()
    }

    /// Every value of `name`: its text, or each item of its list.
    pub fn all(&self, name: &str) -> impl Iterator<Item = &str> {
        let value = self.value(name);
        let one = match value {
            Some(yaml::Value::Scalar(text)) => Some(text.as_str()),
            _ => None,
        };
        let items = match value {
            Some(yaml::Value::List(items)) => items.as_slice(),
            _ => &[],
        };
        one.into_iter()
            .chain(items.iter().filter_map(yaml::Value::as_str))
    }

    /// Its cause.
    /// Whether it gives each field its wanted value: for a list, one of
    /// its items.
    pub fn holds(&self, wanted: &[(&str, &str)]) -> bool {
        wanted
            .iter()
            .all(|(name, value)| self.all(name).any(|held| held == *value))
    }

    pub fn source(&self) -> Option<&str> {
        self.get("source")
    }

    /// Its fields as text, a value each, its cause left out.
    pub fn fields(&self) -> Vec<(String, String)> {
        flat(&self.values)
    }

    /// Sets `name` to the text `value`: in its place, or before its cause
    /// when it has none.
    pub fn set(&mut self, name: &str, value: String) {
        match self.values.iter_mut().find(|(field, _)| field == name) {
            Some((_, old)) => *old = yaml::Value::Scalar(value),
            None => {
                let at = self
                    .values
                    .iter()
                    .position(|(field, _)| field == "source")
                    .unwrap_or(self.values.len());
                self.values
                    .insert(at, (name.to_owned(), yaml::Value::Scalar(value)));
            }
        }
    }

    /// Its fields whose text has line breaks, each a name and its text, as
    /// sections were.
    pub fn sections(&self) -> Vec<(String, String)> {
        self.fields()
            .into_iter()
            .filter(|(_, text)| text.contains('\n'))
            .collect()
    }
}

/// The store's own condition in every namespace a part wrote in without
/// describing it: unmet, with the store's refusal as its reason.
pub const DESCRIBED: &str = "described";

/// The store's judgment on the complete boot snapshot, never replayed.
pub const RESTORED: &str = "restored";

/// The store's own condition in every namespace of a program the node
/// carries: whether every type its programs want has a producer on this
/// node, nothing is produced twice and no waits loop
/// (`plugin::satisfied`), its reason naming each program, want and why.
pub const SATISFIED: &str = "satisfied";

impl Store {
    pub fn new() -> Self {
        Self::default()
    }

    /// The same immutable configuration protocol serves every connection,
    /// the intake and the schema-based masking cache.
    pub fn with_configuration(configuration: configuration::Bindings) -> Self {
        Self {
            configuration,
            ..Self::default()
        }
    }

    pub fn configuration(&self) -> configuration::Bindings {
        self.configuration
    }

    /// `result` for a claim of `collections`, as [`State::gated`] keeps a
    /// refusal of rule 1: as each one's namespace's `described`.
    fn gate<T>(&self, collections: &[Collection], result: Result<T>) -> Result<T> {
        if result.is_err() {
            let mut state = self.state();
            if let Some(first) = collections.first() {
                let every = first.every();
                return state.gated(first.namespace(), &[every], result);
            }
        }
        result
    }

    /// Claims `records` for `writer`: from now on only it writes them.
    /// Either every claim is taken or, if any has another writer already,
    /// none is. Only a namespace alone is claimed so: every type is claimed
    /// with the schema that describes it
    /// ([`claim_described`](Self::claim_described),
    /// [`claim_intent`](Self::claim_intent),
    /// [`claim_secret_described`](Self::claim_secret_described)), and no
    /// writer claims a `.schema` type.
    pub fn claim(&self, writer: Writer, collections: &[Collection]) -> Result<()> {
        refuse_schema(collections)?;
        if let Some(wanted) = collections.iter().find(|c| !c.r#type.is_empty()) {
            let refused = Error::Denied(format!(
                "{wanted} isn't described: claim it with the schema that describes it"
            ));
            return self.gate(std::slice::from_ref(wanted), Err(refused));
        }
        let mut state = self.state();
        state.take(writer, collections)?;
        state.refresh_views();
        Ok(())
    }

    /// Claims `collections` for `writer` as a state type whose schema,
    /// `schema`, is checked to describe it and every field, then published
    /// after `header`, its class, as the store renders what it checked.
    fn claim_checked(
        &self,
        applicant: admission::Applicant<'_>,
        collections: &[Collection],
        unmarked: bool,
        schema: &str,
    ) -> Result<()> {
        refuse_schema(collections)?;
        let header = if unmarked {
            "class: state\nmark: no\n"
        } else {
            "class: state\n"
        };
        // The forward and reverse checks hold the same lock as admission.
        let checked = self.gate(
            collections,
            published::Schema::checked(collections, header, schema),
        )?;
        self.check_prerequisites(collections, Some(&checked))?;
        let mut state = self.state();
        state.check_outputs(applicant.writer, collections, Some(&checked))?;
        let mut schemas = Vec::new();
        for wanted in collections {
            let mut schema = checked.clone();
            schema.bind(
                self.configuration.role(wanted.namespace(), &wanted.r#type),
                self.prerequisites.contains(wanted),
            );
            state.check_continuity(wanted, Some(&schema))?;
            schemas.push(schema);
        }
        for admitted in state.admit(applicant, collections, schemas)? {
            state.publish(admitted);
        }
        state.refresh_views();
        Ok(())
    }

    /// Claims `records` for `writer` as [`claim`](Self::claim) does,
    /// publishing `schema` after their class: their fields, each a fact or a
    /// measurement, so a client, or an agent, knows what each says.
    pub fn claim_described(
        &self,
        writer: Writer,
        collections: &[Collection],
        schema: &str,
    ) -> Result<()> {
        self.claim_checked(writer.into(), collections, false, schema)
    }

    /// Claims `records` for `writer` as [`claim_described`](Self::claim_described)
    /// does, as state that known-good marks leave out, published `mark:
    /// no`: what changes all the time, such as processes, or the history's
    /// own records, which would only repeat what it holds.
    pub fn claim_unmarked_described(
        &self,
        writer: Writer,
        collections: &[Collection],
        schema: &str,
    ) -> Result<()> {
        self.claim_checked(writer.into(), collections, true, schema)
    }

    /// Claims `records` for `writer` as secret types, publishing `schema`
    /// after their class: only [`fetch`](Self::fetch) serves them, to a
    /// caller whose permission names the kind, and reads, listings and
    /// watches never show them. They and their records go when the writer
    /// does.
    pub fn claim_secret_described(
        &self,
        writer: Writer,
        collections: &[Collection],
        schema: &str,
    ) -> Result<()> {
        self.claim_secret_for(writer.into(), collections, schema)
    }

    fn claim_secret_for(
        &self,
        applicant: admission::Applicant<'_>,
        collections: &[Collection],
        schema: &str,
    ) -> Result<()> {
        refuse_schema(collections)?;
        self.check_prerequisites(collections, None)?;
        let checked = self.gate(
            collections,
            published::Schema::checked(collections, "class: secret\n", schema),
        )?;
        let mut state = self.state();
        state.check_outputs(applicant.writer, collections, None)?;
        for wanted in collections {
            state.check_continuity(wanted, None)?;
        }
        let admitted = state.admit(applicant, collections, vec![checked; collections.len()])?;
        for claimed in collections {
            state.secrets.insert(claimed.clone());
        }
        for schema in admitted {
            state.publish(schema);
        }
        state.refresh_views();
        Ok(())
    }

    /// The secrets of `records` waiting to be fetched, each without its
    /// spec: which there are, never what they hold.
    pub fn waiting(&self, collection: &Collection) -> Vec<Record> {
        let state = self.state();
        if !state.secrets.contains(collection) {
            return Vec::new();
        }
        state
            .listed(collection)
            .into_iter()
            .map(|record| Record {
                spec: Vec::new(),
                ..record
            })
            .collect()
    }

    /// Claims `records` for `writer` as [`claim`](Self::claim) does, as
    /// intent types: what a client applies, through the intake, with x on
    /// its type for one with a lifetime, w for config. Only the intake
    /// writes them; the writer reads them and
    /// acts. With a `lifetime`, such as a reboot, one is asked for alone
    /// ([`ask`](Self::ask)), the writer writes progress to its declared
    /// result, and the store removes both `lifetime` after it was asked
    /// for. Without one, they're config, kept until replaced
    /// ([`write_intents`](Self::write_intents)). Every intent, with or
    /// without a lifetime, carries `schema`, which the store checks and
    /// publishes after its class: a `description:` line and its fields (and
    /// what else a config kind says beside them, such as `permanent: yes`),
    /// so a client, or an agent, sees its schema as soon as the kind is
    /// claimed.
    pub fn claim_intent(
        &self,
        writer: Writer,
        collections: &[Collection],
        lifetime: Option<Duration>,
        schema: &str,
    ) -> Result<()> {
        self.claim_intent_for(writer, collections, lifetime, schema, |_| true)
    }

    fn claim_intent_for<'a>(
        &self,
        applicant: impl Into<admission::Applicant<'a>>,
        collections: &[Collection],
        lifetime: Option<Duration>,
        schema: &str,
        allowed: impl Fn(&Collection) -> bool,
    ) -> Result<()> {
        let applicant = applicant.into();
        refuse_schema(collections)?;
        self.check_prerequisites(collections, None)?;
        // Its class, from which what applying one needs follows.
        let header = match lifetime {
            Some(lifetime) => format!("class: intent\nlifetime: {}\n", lifetime.as_secs()),
            None => "class: intent\n".to_owned(),
        };
        let checked = self.gate(
            collections,
            published::Schema::intent(collections, &header, schema),
        )?;
        let mut state = self.state();
        for wanted in collections {
            state.check_continuity(wanted, None)?;
        }
        let bindings = state.check_requests(
            applicant.writer,
            collections,
            lifetime,
            &checked,
            self.configuration(),
            |output| !self.prerequisites.contains(output) && allowed(output),
        )?;
        let admitted = state.admit(applicant, collections, vec![checked; collections.len()])?;
        state.results.extend(bindings);
        for claimed in collections {
            state.intents.insert(claimed.clone(), lifetime);
        }
        for schema in admitted {
            state.publish(schema);
        }
        state.refresh_views();
        Ok(())
    }

    /// How long an intent of `records` is kept, if it's an intent type:
    /// `Some(None)` for config, kept until replaced.
    pub fn intent(&self, collection: &Collection) -> Option<Option<Duration>> {
        self.state().intents.get(collection).copied()
    }

    /// Every intent type with a lifetime.
    pub fn asks(&self) -> Vec<Collection> {
        self.state()
            .intents
            .iter()
            .filter(|(_, lifetime)| lifetime.is_some())
            .map(|(collection, _)| collection.clone())
            .collect()
    }

    /// The writer that claimed `records`, if one has.
    pub fn claimant(&self, collection: &Collection) -> Option<Writer> {
        self.state().claims.get(collection).copied()
    }

    /// Whether `records` is a secret type.
    pub fn secret(&self, collection: &Collection) -> bool {
        self.state().secrets.contains(collection)
    }

    /// Takes the secret at `key`: returns it, if there is one, and removes
    /// it. Its writer's watch of the type sees it go, with its spec
    /// emptied.
    pub fn fetch(&self, key: &Key) -> Result<Option<Record>> {
        let mut state = self.state();
        if !state.secrets.contains(&key.collection()) {
            return Err(Error::NotSecret(key.clone()));
        }
        let taken = state.records.get(key).cloned();
        state.retire(key, MutationCause::Fetch)?;
        Ok(taken)
    }

    /// Whether `writer` holds a claim in `namespace`: owns it.
    pub fn holds(&self, writer: Writer, namespace: &str) -> bool {
        self.state()
            .claims
            .iter()
            .any(|(claimed, holder)| *holder == writer && claimed.namespace() == namespace)
    }

    /// Everything claimed, by anyone.
    pub fn claims(&self) -> Vec<Collection> {
        self.state().claims.keys().cloned().collect()
    }

    /// Everything claimed by whoever claimed `records`, or nothing if no
    /// one has.
    pub fn claimed_with(&self, collection: &Collection) -> Vec<Collection> {
        let state = self.state();
        let Some(writer) = state.claims.get(collection) else {
            return Vec::new();
        };
        state
            .claims
            .iter()
            .filter(|(_, holder)| *holder == writer)
            .map(|(claimed, _)| claimed.clone())
            .collect()
    }

    /// Whether anyone has claimed `records`.
    pub fn is_claimed(&self, collection: &Collection) -> bool {
        self.state().claims.contains_key(collection)
    }

    /// Makes the records of `collections`, which `writer` claims, persist:
    /// the history keeps them across reboots, and they stay when their
    /// writer goes. Published `persist: yes` with their class.
    pub fn persist(&self, writer: Writer, collections: &[Collection]) -> Result<()> {
        let mut state = self.state();
        for wanted in collections {
            if state.claims.get(wanted) != Some(&writer) {
                return Err(Error::Unclaimed(Key::new(
                    wanted.namespace(),
                    &wanted.r#type,
                    "",
                )));
            }
        }
        for wanted in collections {
            if !protocol::enforcement::can_persist(
                state.published.schema(wanted).is_some(),
                admission::definition_collection(wanted),
                state.secrets.contains(wanted),
                state.intents.contains_key(wanted),
            ) {
                return Err(Error::Denied(format!(
                    "{wanted}: only described state can persist"
                )));
            }
        }
        for wanted in collections {
            state.resume(wanted);
        }
        Ok(())
    }

    /// Says each record of `collections`, which `writer` claims, is a file
    /// it holds, named by its SHA-256 in hex: published `holding: yes` with
    /// their class, so a member may ask for it.
    pub fn hold(&self, writer: Writer, collections: &[Collection]) -> Result<()> {
        let mut state = self.state();
        for wanted in collections {
            if state.claims.get(wanted) != Some(&writer) {
                return Err(Error::Unclaimed(Key::new(
                    wanted.namespace(),
                    &wanted.r#type,
                    "",
                )));
            }
        }
        for wanted in collections {
            let state = &mut *state;
            if let Some(event) = state.published.add(&mut state.records, wanted, HOLDING) {
                state.notify(event);
            }
        }
        Ok(())
    }

    /// Whether `collection`'s records persist.
    pub fn persists(&self, collection: &Collection) -> bool {
        self.state().persisted.contains(collection)
    }

    /// Gives up every claim `writer` holds, such as when its connection
    /// closes, so another writer can claim them. The conditions it set go
    /// too.
    pub fn release(&self, writer: Writer) {
        let mut state = self.state();
        if !state.writers.depart(writer) {
            return;
        }
        let gone = state.claims.release(&writer);
        for claimed in &gone {
            state.recovering.remove(claimed);
            // Intents stay: config is kept until it's replaced, and an
            // intent with a lifetime until that's over. State and secrets
            // go with their writer: a secret is never left for a read to
            // find, and state no one keeps true is no longer true.
            let intent = state.intents.remove(claimed).is_some();
            // Persisted records stay too, for their writer to come back to.
            // A type's schema stays while its records do: it still says what
            // they are, and which of their fields a reader is never served.
            // Its writer's next claim replaces it.
            if intent || state.persisted.contains(claimed) {
                continue;
            }
            let dropped: Vec<Key> = state
                .records
                .keys()
                .filter(|key| key.is_in(claimed))
                .cloned()
                .collect();
            for key in dropped {
                state
                    .retire(&key, MutationCause::Release(writer))
                    .expect("claimed record");
            }
            // Keep the secret classification until the last deletion
            // has been delivered. Even the writer sees only an empty body.
            state.secrets.remove(claimed);
            state.release_schema_if_empty(claimed);
        }
        state.results.retain(|request, _| !gone.contains(request));
        for pending in state.asked.values_mut().filter(|p| p.writer == writer) {
            pending.close();
        }
        state.clear_conditions(writer);
        state.refresh_views();
    }

    /// Sets the condition `name` of `namespace`. `writer` must hold a claim
    /// in the namespace: of a type in it, or of the namespace alone, as
    /// `Collection::in_namespace(namespace)`. `since` changes only when the status
    /// does. Returns the condition as it stands.
    /// Says what `namespace` is, `description`, and each condition in
    /// `conditions` that `writer` sets there, each `(name, description)`,
    /// for a writer holding a claim in it (rule 1: each part describes
    /// itself). Several writers in one namespace describe it alike: a
    /// description of the namespace, or of a condition, that differs from
    /// the one the store holds is refused. The store publishes them as
    /// `<namespace>.schema`.
    pub fn describe(
        &self,
        writer: Writer,
        namespace: &str,
        description: &str,
        conditions: &[(String, String)],
    ) -> Result<()> {
        let mut state = self.state();
        let claimed = state
            .claims
            .iter()
            .any(|(claimed, holder)| claimed.namespace() == namespace && *holder == writer);
        if !claimed {
            return Err(Error::Unclaimed(Key::new(namespace, "", "")));
        }
        let state = &mut *state;
        if let Some(event) =
            state
                .published
                .describe(&mut state.records, namespace, description, conditions)?
        {
            state.notify(event);
        }
        Ok(())
    }

    /// Says what `namespace` is, `description`, for a program that claims
    /// no type of its own and lives in the namespace its name gives: the
    /// words its signed declaration carries, which the state program reads.
    /// As [`describe`](Self::describe) does, but held by no writer.
    pub fn describe_declared(&self, namespace: &str, description: &str) -> Result<()> {
        let mut state = self.state();
        let state = &mut *state;
        if let Some(event) =
            state
                .published
                .describe(&mut state.records, namespace, description, &[])?
        {
            state.notify(event);
        }
        Ok(())
    }

    /// Sets the store's own condition `name` in `namespace`, held by no
    /// writer, as [`DESCRIBED`] is: for what the store itself knows of a
    /// namespace, such as [`SATISFIED`]. Refused, as any writer's, unless
    /// the namespace may hold it (`published::OWN`). Said again unchanged,
    /// it changes nothing.
    pub fn own_condition(
        &self,
        namespace: &str,
        name: &str,
        status: bool,
        reason: &str,
        source: &[String],
    ) -> Result<()> {
        if namespace == "node" && name == RESTORED {
            return Err(Error::Denied(
                "only recovery can report node/restored".into(),
            ));
        }
        let mut state = self.state();
        if !state.published.declares(namespace, name) {
            return Err(Error::Denied(format!(
                "{namespace}/{name} isn't a condition {namespace} declares: describe it first"
            )));
        }
        state.report_condition(Writer::STORE, namespace, name, status, reason, source)?;
        Ok(())
    }

    pub fn set_condition(
        &self,
        writer: Writer,
        namespace: &str,
        name: &str,
        status: bool,
        reason: &str,
    ) -> Result<Condition> {
        self.set_condition_from(writer, namespace, name, status, reason, &[])
    }

    /// Sets a condition as [`set_condition`](Self::set_condition) does,
    /// with `source`, what its verdict was judged from.
    pub fn set_condition_from(
        &self,
        writer: Writer,
        namespace: &str,
        name: &str,
        status: bool,
        reason: &str,
        source: &[String],
    ) -> Result<Condition> {
        let mut state = self.state();
        let claimed = state
            .claims
            .iter()
            .any(|(claimed, holder)| claimed.namespace() == namespace && *holder == writer);
        use protocol::enforcement::{self, ConditionDenial};
        enforcement::condition(
            state.writers.active(writer),
            claimed,
            published::own(namespace, name),
            state.published.declares(namespace, name),
        )
        .map_err(|reason| match reason {
            ConditionDenial::Authority => Error::Unclaimed(Key::new(namespace, "", name)),
            ConditionDenial::Reserved => Error::Denied(format!(
                "{namespace}/{name} is the store's own condition: no one else sets it"
            )),
            ConditionDenial::Undeclared => Error::Denied(format!(
                "{namespace}/{name} isn't a condition {namespace} declares: describe it first"
            )),
        })?;
        if source.iter().any(|s| links::any(s).is_none()) {
            return Err(Error::Denied(format!(
                "{namespace}/{name}: invalid evidence address"
            )));
        }
        state.report_condition(writer, namespace, name, status, reason, source)
    }

    /// Every condition, or one namespace's, in namespace and name order.
    pub fn conditions(&self, namespace: Option<&str>) -> Vec<Condition> {
        self.state()
            .records
            .judgments()
            .filter(|condition| namespace.is_none_or(|n| condition.namespace == n))
            .cloned()
            .collect()
    }

    /// The record at `key`, if there is one and it isn't a secret. A state
    /// type's address plus [`series::SUFFIX`] answers the recent past of
    /// the record's measurements, and plus `.schema` after that, what it
    /// holds.
    pub fn get(&self, key: &Key) -> Option<Record> {
        let mut state = self.state();
        if state.secrets.contains(&key.collection()) {
            return None;
        }
        if let Some(found) = state.series_of(key) {
            return found;
        }
        state.records.get(key).cloned()
    }

    /// The schema `collection` was claimed with, as a shape: its fields and
    /// their marks; for a type claimed with none, only `source`, every
    /// type's.
    pub fn shape(&self, collection: &Collection) -> yaml::Value {
        self.state().shape(collection)
    }

    /// Bounds the series of measurements: how far back, and how many
    /// points in all. With none set, none is kept.
    pub fn bound_series(&self, bound: series::Bound) {
        self.state().series.bound(bound);
    }

    /// The sensitive fields every type's schema names, for masking what a
    /// reader is served ([`sensitive`]).
    pub fn sensitive(&self) -> std::sync::Arc<sensitive::Sensitive> {
        self.masks(&mut self.state())
    }

    fn masks(&self, state: &mut State) -> std::sync::Arc<sensitive::Sensitive> {
        state.masks(self.configuration)
    }

    /// Every one of `records`, in ID order.
    pub fn list(&self, collection: &Collection) -> Vec<Record> {
        self.state().list(collection)
    }

    /// Every type there is, a namespace's or all of them, claimed or
    /// holding records: how many records each holds and how many bytes of
    /// spec.
    pub fn types(&self, namespace: Option<&str>) -> Vec<(Collection, u64, u64)> {
        let state = self.state();
        let mut counts: BTreeMap<Collection, (u64, u64)> = BTreeMap::new();
        for claimed in state.claims.keys() {
            counts.entry(claimed.clone()).or_default();
        }
        for record in state.records.values() {
            let entry = counts.entry(record.key.collection()).or_default();
            entry.0 += 1;
            entry.1 += record.spec.len() as u64;
        }
        counts
            .into_iter()
            .filter(|(collection, _)| {
                !collection.r#type.is_empty()
                    && namespace.is_none_or(|namespace| collection.namespace() == namespace)
            })
            .map(|(collection, (records, bytes))| (collection, records, bytes))
            .collect()
    }

    /// Creates a record at the next revision of this address.
    pub fn create(&self, writer: Writer, key: Key, spec: impl Into<Written>) -> Result<Record> {
        self.create_for(writer.into(), key, spec)
    }

    fn create_for(
        &self,
        applicant: admission::Applicant<'_>,
        key: Key,
        spec: impl Into<Written>,
    ) -> Result<Record> {
        Self::create_locked(&mut self.state(), applicant, key, spec.into())
    }

    fn create_locked(
        state: &mut State,
        applicant: admission::Applicant<'_>,
        key: Key,
        spec: Written,
    ) -> Result<Record> {
        let proposal = (|| {
            let allowed = state.authorize(applicant.writer, &key)?;
            let mut definition = None;
            let checked = allowed.validate(|key| {
                let spec = state.rendered(key, spec)?;
                bounded(key, &spec)?;
                let checked = state.check_described(key, &spec);
                state.gated(key.namespace(), &[key.to_string()], checked)?;
                if state.records.contains_key(key) {
                    return Err(Error::Exists(key.clone()));
                }
                // Keep the proposed language private until the corresponding
                // record has passed the Engine's vacancy and revision checks.
                let checked = state.definition(applicant, key, &spec);
                definition = state.gated(key.namespace(), &[key.to_string()], checked)?;
                Ok(lifecycle::body(key, spec))
            })?;
            Ok((checked, definition))
        })();
        state.write_report(applicant.writer, &key, "create", proposal, Expect::Vacant)
    }

    /// Replaces a record's spec, if it is still at `version`, and moves it
    /// to the next version.
    pub fn update(
        &self,
        writer: Writer,
        key: &Key,
        version: u64,
        spec: impl Into<Written>,
    ) -> Result<Record> {
        let mut state = self.state();
        let proposal = (|| {
            let allowed = state.authorize(writer, key)?;
            let checked = allowed.validate(|key| {
                let spec = state.rendered(key, spec.into())?;
                bounded(key, &spec)?;
                let checked = state.check_described(key, &spec);
                state.gated(key.namespace(), &[key.to_string()], checked)?;
                if state
                    .published
                    .schema(&key.collection())
                    .is_some_and(published::Schema::library)
                {
                    let refused =
                        Error::Denied(format!("{key}: a changed definition needs a new version"));
                    return state.gated(key.namespace(), &[key.to_string()], Err(refused));
                }
                Ok(lifecycle::body(key, spec))
            })?;
            Ok((checked, None))
        })();
        state.write_report(writer, key, "replace", proposal, Expect::Version(version))
    }

    /// Follows every one of `records`. The first event is a snapshot of
    /// them, and each change after it follows in the order it was made,
    /// with none missed and none repeated. The watch ends when the receiver
    /// is dropped, or when the watcher leaves more than [`WATCH_QUEUE`]
    /// events unread.
    pub fn watch(&self, collection: &Collection) -> Receiver<Event> {
        self.follow(Some(collection.clone()))
    }

    /// Follows every record in the store, of every namespace and type,
    /// the way [`watch`](Self::watch) follows one: a snapshot of all of
    /// them in key order, then each change.
    pub fn watch_all(&self) -> Receiver<Event> {
        self.follow(None)
    }

    fn follow(&self, collection: Option<Collection>) -> Receiver<Event> {
        self.subscribe(collection, None)
    }

    fn subscribe(
        &self,
        collection: Option<Collection>,
        reader: Option<Box<server::disclosure::Subscription>>,
    ) -> Receiver<Event> {
        self.open_watch(collection, reader).0
    }

    // Count only reports that pass the same disclosure check as the
    // events themselves. A second query after unlocking could observe
    // a different set of conditions.
    fn open_watch(
        &self,
        collection: Option<Collection>,
        mut reader: Option<Box<server::disclosure::Subscription>>,
    ) -> (Receiver<Event>, Option<u32>) {
        let (events, receiver) = mpsc::sync_channel(WATCH_QUEUE);

        // Under one lock: no change can fall between the snapshot and the
        // first event after it.
        let mut state = self.state();
        let snapshot = match (&mut reader, &collection) {
            (Some(scope), _) => scope.opening(&mut state, collection.as_ref()),
            (None, Some(collection)) => state.list(collection),
            (None, None) => state
                .records
                .values()
                .filter(|r| !state.secrets.contains(&r.key.collection()))
                .cloned()
                .collect(),
        };
        if events.try_send(Event::Snapshot(snapshot)).is_err() {
            return (receiver, None);
        }
        let mut initial = Vec::new();
        if collection.is_none() {
            initial.extend(state.records.judgments().cloned().map(Event::Condition));
        }
        let mut conditions = 0u32;
        for event in initial {
            let shown = match &mut reader {
                Some(scope) => scope.project(&mut state, &event),
                None => Some(event),
            };
            if let Some(event) = shown {
                // The bounded channel has no consumer yet, so at most
                // WATCH_QUEUE events can enter this opening.
                if matches!(event, Event::Condition(_)) {
                    conditions += 1;
                }
                if events.try_send(event).is_err() {
                    // The prefix cannot attest to a complete opening.
                    return (receiver, None);
                }
            }
        }
        state.watches.push(Watch {
            collection,
            events,
            reader,
        });

        (receiver, Some(conditions))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        // A panic while holding the lock leaves the map whole: every write
        // above changes it in one step. So a poisoned lock is still usable.
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl State {
    fn list(&self, collection: &Collection) -> Vec<Record> {
        if self.secrets.contains(collection) {
            return Vec::new();
        }
        self.listed(collection)
    }

    fn listed(&self, collection: &Collection) -> Vec<Record> {
        self.records
            .values()
            .filter(|record| record.key.is_in(collection))
            .cloned()
            .collect()
    }

    /// Claims `records` for `writer`: every one, or, if any has another
    /// writer already, none.
    /// `result`, and when it's a refusal of rule 1, the store's own
    /// condition `<namespace>/described` unmet with its reason, so a part
    /// that doesn't describe what it writes is seen at once, not only by
    /// its writer: node/ready rolls it up like any condition. Nothing
    /// clears it: a node with a part like that isn't ready until it's
    /// fixed.
    fn gated<T>(&mut self, namespace: &str, source: &[String], result: Result<T>) -> Result<T> {
        if let Err(Error::Denied(why)) = &result {
            let condition = Condition {
                namespace: namespace.to_owned(),
                name: DESCRIBED.to_owned(),
                status: false,
                reason: why.clone(),
                since: utc(SystemTime::now()),
                source: source.to_vec(),
            };
            if self
                .records
                .condition(namespace, DESCRIBED)
                .is_none_or(|old| old.reason != *why)
            {
                self.publish_condition(Writer::STORE, condition)?;
            }
        }
        result
    }

    /// `written` as the store keeps it at `key`: its fields in the order
    /// its type's description gives, its cause last, as YAML; the same
    /// values make the same bytes whoever sent them, in whatever order.
    /// A name given twice, at any depth, is refused by its path.
    fn rendered(&self, key: &Key, mut written: Written) -> Result<Vec<u8>> {
        if written.raw.is_none() {
            if let Some(twice) = door::repeated(&written.fields, "") {
                return Err(Error::Denied(format!(
                    "{key}: the field `{twice}` is given twice"
                )));
            }
            if let Some(Some(shape)) = self.published.shape(&key.collection()) {
                described::order(&mut written.fields, shape);
            }
        }
        Ok(written.to_bytes())
    }

    /// Refuses a spec that doesn't hold to its type's schema: a field it
    /// doesn't describe, one it requires unset, or a value its field
    /// refuses.
    fn check_described(&self, key: &Key, spec: &[u8]) -> Result<()> {
        if let Some(Some(shape)) = self.published.shape(&key.collection())
            && let Some(why) = described::refused(spec, shape)
        {
            return Err(Error::Denied(format!(
                "{key}: it doesn't hold to its schema: {why}"
            )));
        }
        Ok(())
    }

    /// Publishes `schema`, checked, as `collection`'s, through
    /// [`published`], the one way a `.schema` record of the store's own
    /// is written.
    fn publish(&mut self, schema: admission::Admitted) {
        let state = &mut *self;
        if let Some(event) = state.published.claim(&mut state.records, schema) {
            state.notify(event);
        }
    }

    // Read the session and the claim while holding the same lock as
    // installation. A record's name cannot select its admission route.
    fn authorize(
        &self,
        writer: Writer,
        key: &Key,
    ) -> Result<protocol::enforcement::Authorized<Key>> {
        use protocol::enforcement::{self, Denial, Route};
        let collection = key.collection();
        let route = if self.published.owns(key) {
            Route::Managed
        } else if self.intents.contains_key(&collection) {
            Route::Intake
        } else {
            Route::Ordinary
        };
        enforcement::Writer::claimed(
            &self.claims,
            key.clone(),
            &writer,
            self.claims.generation(&collection),
            self.writers.active(writer),
            route,
        )
        .direct()
        .map_err(|reason| match reason {
            Denial::Managed => Error::Denied(format!(
                "{key} is what the store publishes, from what was checked: no one writes it"
            )),
            Denial::Intake => Error::Intent(key.clone()),
            Denial::Authority => Error::Unclaimed(key.clone()),
        })
    }

    /// Whether `collection` is a described state type: claimed with its
    /// schema, neither a secret nor an intent.
    fn observed(&self, collection: &Collection) -> bool {
        self.claims.contains_key(collection)
            && matches!(self.published.shape(collection), Some(Some(_)))
            && !self.secrets.contains(collection)
            && !self.intents.contains_key(collection)
    }

    /// The measurement fields a series is kept of for `collection`: a state
    /// type's, as its schema marks them; none for any other class.
    fn measured(&self, collection: &Collection) -> Vec<String> {
        if !self.observed(collection) {
            return Vec::new();
        }
        let Some(Some(shape)) = self.published.shape(collection) else {
            return Vec::new();
        };
        described::series(shape)
            .into_iter()
            .filter_map(|field| field.get("name").and_then(yaml::Value::as_str))
            .map(str::to_owned)
            .collect()
    }

    /// What a series read at `key` answers, if `key` is one: its points, or
    /// its schema at `.series.schema`; else none, for an ordinary
    /// get.
    fn series_of(&mut self, key: &Key) -> Option<Option<Record>> {
        // The last segment of a namespace may itself be named series.
        if key.r#type.strip_suffix(".schema") == Some(key.namespace()) {
            return None;
        }
        let answer = |key: &Key, spec: Vec<u8>| Record {
            key: key.clone(),
            version: 0,
            spec,
            phase: Phase::Active,
            finalizers: Vec::new(),
        };
        if let Some(state) = key
            .r#type
            .strip_suffix(".schema")
            .and_then(|series| series.strip_suffix(series::SUFFIX))
        {
            let collection = Collection::new(key.namespace(), state);
            return Some(match self.published.shape(&collection) {
                Some(Some(shape)) if key.id == "default" && self.observed(&collection) => {
                    Some(answer(key, series::schema(&key.r#type, shape).into_bytes()))
                }
                _ => None,
            });
        }
        let state = key.r#type.strip_suffix(series::SUFFIX)?;
        if !self.observed(&Collection::new(key.namespace(), state)) {
            return Some(None);
        }
        let record = Key::new(key.namespace(), state, &key.id);
        let there = self.records.contains_key(&record) && !self.records.recovered(&record);
        // Recheck membership in the current set of public measurements
        // under the same lock as the points. A schema can change in place.
        let fields = self.measured(&record.collection());
        let found = self.series.read_where(
            Instant::now(),
            std::time::SystemTime::now(),
            &record,
            there,
            |field| fields.iter().any(|name| name == field),
        );
        Some(found.map(|found| answer(key, found.to_bytes())))
    }

    /// Keeps a point for each measurement field of `record`'s that changed.
    fn measure(&mut self, record: &Record, gone: bool) {
        let measured = self.measured(&record.key.collection());
        if measured.is_empty() {
            return;
        }
        let now = Instant::now();
        if gone {
            self.series.ended(now, &record.key);
            return;
        }
        let fields = std::str::from_utf8(&record.spec)
            .ok()
            .and_then(|text| yaml::parse(text).ok())
            .and_then(|mut documents| documents.pop())
            .map(|(_, value)| value);
        let values: Vec<(String, Option<String>)> = measured
            .into_iter()
            .map(|name| {
                let value = fields
                    .as_ref()
                    .and_then(|fields| fields.get(&name))
                    .map(|value| match value {
                        yaml::Value::Scalar(text) => text.clone(),
                        other => yaml::render(other).trim_end().to_owned(),
                    });
                (name, value)
            })
            .collect();
        self.series.record(now, &record.key, &values);
    }

    /// Sends `event` to everyone watching its record's namespace and type,
    /// and forgets watchers that have gone away or fallen behind. It never
    /// waits for a watcher, so a slow one can't hold up a write.
    fn notify(&mut self, event: Event) {
        self.track_result(&event);
        let key = match &event {
            Event::Created(r) | Event::Updated(r) | Event::Deleted(r) => Some(r.key.clone()),
            Event::Condition(_) | Event::Cleared(_) => None,
            Event::Snapshot(_) => unreachable!("snapshots go to one new watcher only"),
        };
        if let (Some(notice), Some(key)) = (&self.notice, &key) {
            notice.changed(key);
        }
        if key
            .as_ref()
            .is_some_and(|key| key.r#type.ends_with(".schema"))
        {
            self.sensitive = None;
        }
        match &event {
            Event::Created(record) | Event::Updated(record)
                if !self.records.recovered(&record.key) =>
            {
                self.measure(record, false)
            }
            Event::Deleted(record) => self.measure(record, true),
            _ => {}
        }
        self.broadcast(event, key.as_ref());
    }
}

#[cfg(test)]
mod tests;

/// `time` in UTC, as RFC 3339 writes it: `2026-12-12T04:30:33Z`.
pub fn utc(time: SystemTime) -> String {
    let seconds = time.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    let (year, month, day) = civil(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// The date `days` after 1970-01-01, by Howard Hinnant's `civil_from_days`.
fn civil(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    (year, month, day)
}
