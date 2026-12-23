// SPDX-License-Identifier: MPL-2.0

//! Talks to a store over gRPC: on its Unix socket, or through `apid` over
//! TCP. Calls block: each client runs its own small runtime underneath, so
//! plugins stay plain threads.

mod connection;
pub mod navigation;
mod prefix;
mod query;
pub mod recall;
mod staging;
pub use protocol::upgrade::Selection;
pub use staging::{Restored, Staged, same_trial, trial_id};
mod submission;
pub use protocol::client::review;
pub use protocol::request::{Reply, Stage};
pub use submission::{
    Acceptance, Decision, Edit, Failure, Kept, Observation, PENDING, Receipt, Submission,
};
mod watch;
pub use watch::Watch;

use std::{
    error, fmt,
    future::Future,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use hyper_util::rt::TokioIo;
use tokio::runtime::Runtime;
use tokio_stream::wrappers::ReceiverStream;
use tonic::{
    Status, Streaming,
    metadata::MetadataValue,
    service::interceptor::InterceptedService,
    transport::{Channel, Endpoint, Uri},
};

use crate::{
    Collection, Condition, Event, Key, Record,
    api::{
        self, MAX_MESSAGE, WRITER,
        config::{self as config_api, config_client::ConfigClient},
        holder::{self as holder_api, holder_client::HolderClient},
        inference::{self as inference_api, inference_client::InferenceClient},
        node::{self as node_api, node_client::NodeClient},
        store::{self as store_api, store_client::StoreClient},
        trust::{self as trust_api, trust_client::TrustClient},
    },
};

/// The most of an image one upgrade message carries.
pub const UPGRADE_CHUNK: usize = 1 << 20;

/// How many chunks of an upgrade wait to be sent while the next is read.
const UPGRADE_QUEUE: usize = 4;

/// The pieces a file goes to trust in to be hashed, and how many may wait.
const HASH_CHUNK: usize = 4 << 20;
const HASH_QUEUE: usize = 4;

/// What trustd verified together against a single boot image.
pub struct VerifiedStamp {
    release: String,
    image: String,
    measurement: String,
}

impl VerifiedStamp {
    pub fn release(&self) -> &str {
        &self.release
    }
    pub fn image(&self) -> &str {
        &self.image
    }
    pub fn measurement(&self) -> &str {
        &self.measurement
    }
}

/// Reads until `buf` is full or the reader ends, and says how much it read.
fn read_up_to(reader: &mut impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut len = 0;
    while len < buf.len() {
        match reader.read(&mut buf[len..]) {
            Ok(0) => break,
            Ok(n) => len += n,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
    Ok(len)
}

/// An extension to send with an upgrade: its name, as its pin in the
/// image names it, and `size` bytes, read from `bytes`, as it goes on an
/// extensions partition: its EROFS image, padded to a 4096-byte block,
/// then its dm-verity hash tree.
pub struct Extension {
    pub name: String,
    pub size: u64,
    pub bytes: Box<dyn Read>,
}

/// What signs a client's applies: a function of the documents.
type Signing = Box<dyn Fn(&[u8]) -> Vec<u8> + Send + Sync>;

/// How often a client over TLS pings a node that's said nothing, and how
/// long it waits for the answer before taking the connection for dead.
const KEEPALIVE: Duration = Duration::from_secs(5);

/// A connection to a store.
pub struct Client {
    store: StoreClient<InterceptedService<Channel, Stamp>>,
    /// What every call to the store's service also says: whom it reads
    /// for and as which agent (`read_for`).
    stamp: Stamp,
    config: ConfigClient<Channel>,
    node: NodeClient<InterceptedService<Channel, Stamp>>,
    inference: InferenceClient<Channel>,
    trust: TrustClient<Channel>,
    holder: HolderClient<Channel>,
    /// The writer this client opened on its first write, and the call
    /// that holds it open.
    writer: Option<(u64, Streaming<store_api::Writer>)>,
    /// A writer named in its place, by [`name_writer`](Self::name_writer).
    named: Option<u64>,
    /// How long a call may take.
    timeout: Option<Duration>,
    /// What signs this client's applies, if it signs them: a function of
    /// the documents, and the signer's certificate in PEM.
    signer: Option<(Signing, String)>,
    /// The permissions a fetch says it has, as apid says a client's: for
    /// a program running as apid's user, such as a test standing in for it.
    permissions: Option<String>,
    /// Whether the node runs a release from before applies named their
    /// parent by its hash, found once, on the first signed apply.
    older: Option<bool>,
    /// Only a verified TLS session or a local service can issue a live receipt.
    transport: connection::Transport,
    /// Last, so everything above goes before the runtime under it.
    runtime: Runtime,
}

/// Why a call failed: the connection broke, or the store refused it.
#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Store(crate::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "{err}"),
            Self::Store(err) => write!(f, "{err}"),
        }
    }
}

impl error::Error for Error {}

impl From<io::Error> for Error {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

impl From<Status> for Error {
    fn from(status: Status) -> Self {
        match api::refused(&status) {
            Some(err) => Self::Store(err),
            None => Self::Io(failed(&status)),
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Where a client's server is: on this machine, over a Unix socket, which
/// nothing pings; or across the network, whose server pings it.
#[derive(Clone, Copy)]
enum Reach {
    Local,
    Network,
}

/// How long a staged release has to be checked and written to its slot.
const STAGE_WAIT: std::time::Duration = std::time::Duration::from_secs(600);

impl Client {
    /// Connects to the store's Unix socket at `path`.
    pub fn connect(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::local(path.as_ref(), channel)
    }

    /// Keep a review on its original Unix stream. If the service exits,
    /// a replacement listening at the same path needs its own review.
    pub fn connect_once(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::local(path.as_ref(), connection::socket_once)
    }

    fn local<F: Future<Output = io::Result<Channel>>>(
        path: &Path,
        connect: impl FnOnce(PathBuf) -> F,
    ) -> io::Result<Self> {
        let path = path.to_owned();
        let named = path.clone();
        Self::open(Reach::Local, |runtime| {
            let channel = runtime.block_on(connect(path.clone()))?;
            Ok((channel, connection::Transport::Socket(path)))
        })
        .map_err(|err| {
            // A refusal names the socket, and what may have refused it: the
            // program's reach, which Landlock holds it to.
            let hint = match err.kind() {
                io::ErrorKind::PermissionDenied => ": refused; is its program in this one's reach?",
                _ => "",
            };
            io::Error::new(err.kind(), format!("{}: {err}{hint}", named.display()))
        })
    }

    /// Connects to the socket at `path` as [`Client::connect`] does,
    /// waiting up to `wait` for whoever serves it to start.
    pub fn connect_waiting(path: impl AsRef<Path>, wait: Duration) -> io::Result<Self> {
        let deadline = std::time::Instant::now() + wait;
        loop {
            match Self::connect(path.as_ref()) {
                Err(_) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                connected => return connected,
            }
        }
    }

    /// Connects over TCP to `address` without TLS, waiting for it as
    /// [`Client::connect_tls`] does. apid takes only TLS: this is for a
    /// store served in the clear, such as in a test.
    pub fn connect_tcp(address: &str, timeout: Option<Duration>) -> io::Result<Self> {
        let endpoint = Endpoint::from_shared(format!("http://{address}"))
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
        let mut client = Self::open(Reach::Network, |runtime| {
            let channel = block_within(runtime, timeout, ready(|| endpoint.connect()))??;
            Ok((channel, connection::Transport::Unverified))
        })?;
        client.set_timeout(timeout);
        Ok(client)
    }

    /// The temporary certificate of the node in install mode at `address`,
    /// DER, waiting up to `timeout` for it to answer: its code
    /// (`pki::code`) is what its console shows, for a person to compare
    /// before anything is sent.
    pub fn install_certificate(address: &str, timeout: Duration) -> io::Result<Vec<u8>> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let deadline = std::time::Instant::now() + timeout;
        loop {
            match runtime.block_on(crate::tls::connect_install(address, None)) {
                Ok((_, certificate)) => return Ok(certificate),
                Err(err) if std::time::Instant::now() >= deadline => return Err(err),
                Err(_) => std::thread::sleep(Duration::from_millis(500)),
            }
        }
    }

    /// Connects to the node in install mode at `address`, over TLS, taking
    /// its certificate only if it is `certificate`, the one a person
    /// approved. Such a node answers only [`Client::install`].
    pub fn connect_install(
        address: &str,
        certificate: &[u8],
        timeout: Option<Duration>,
    ) -> io::Result<Self> {
        let endpoint = Endpoint::from_static("http://node");
        let connector = {
            let (address, certificate) = (address.to_owned(), certificate.to_vec());
            tower::service_fn(move |_: Uri| {
                let (address, certificate) = (address.clone(), certificate.clone());
                async move {
                    let (stream, _) =
                        crate::tls::connect_install(&address, Some(&certificate)).await?;
                    Ok::<_, io::Error>(TokioIo::new(stream))
                }
            })
        };
        let mut client = Self::open(Reach::Network, |runtime| {
            let channel = block_within(
                runtime,
                timeout,
                ready(|| endpoint.connect_with_connector(connector.clone())),
            )??;
            Ok((channel, connection::Transport::Unverified))
        })?;
        client.set_timeout(timeout);
        Ok(client)
    }

    fn open(
        reach: Reach,
        connect: impl FnOnce(&Runtime) -> io::Result<(Channel, connection::Transport)>,
    ) -> io::Result<Self> {
        let runtime = match reach {
            Reach::Local => tokio::runtime::Builder::new_current_thread(),
            // A server across the network pings its peers and drops one
            // that doesn't answer (`tls::server`): a thread of its own
            // keeps the connection answering between calls, so a client
            // that's quiet, as a person in a chat is, isn't taken for gone.
            Reach::Network => {
                let mut builder = tokio::runtime::Builder::new_multi_thread();
                builder.worker_threads(1);
                builder
            }
        }
        .enable_all()
        .build()?;
        let (channel, transport) = connect(&runtime)?;
        let stamp = Stamp::default();
        Ok(Self {
            store: StoreClient::with_interceptor(channel.clone(), stamp.clone())
                .max_decoding_message_size(MAX_MESSAGE)
                .max_encoding_message_size(MAX_MESSAGE),
            stamp: stamp.clone(),
            config: ConfigClient::new(channel.clone()),
            node: NodeClient::with_interceptor(channel.clone(), stamp),
            inference: InferenceClient::new(channel.clone())
                .max_decoding_message_size(MAX_MESSAGE)
                .max_encoding_message_size(MAX_MESSAGE),
            holder: HolderClient::new(channel.clone()).max_decoding_message_size(MAX_MESSAGE),
            trust: TrustClient::new(channel).max_encoding_message_size(MAX_MESSAGE),
            writer: None,
            named: None,
            signer: None,
            permissions: None,
            older: None,
            timeout: None,
            transport,
            runtime,
        })
    }

    /// Bounds how long each call may take, or lifts the bound. A call that
    /// runs out fails with `TimedOut`. A watch made from this client keeps
    /// the bound for each event.
    pub fn set_timeout(&mut self, timeout: Option<Duration>) {
        self.timeout = timeout;
    }

    /// Borrow this connection as a reader. The reader cannot open a
    /// writer, fetch a secret or change who the connection represents.
    pub fn reader(
        &mut self,
    ) -> protocol::client::Client<impl navigation::Routes<Item = Record, Error = Error> + '_> {
        protocol::client::Client::new(query::Connection(self))
    }

    /// Read one record through the same client as a local system.
    pub fn get(&mut self, key: &Key) -> Result<Option<Record>> {
        self.reader().get(key)
    }

    /// Read the entire collection, discarding any partial answer on error.
    pub fn list(&mut self, collection: &Collection) -> Result<Vec<Record>> {
        self.reader().list(collection)
    }

    /// Continue after the previous page's last address. A zero count
    /// leaves the transport's byte limit in effect.
    pub fn list_page(
        &mut self,
        collection: &Collection,
        after: Option<&str>,
        limit: u32,
    ) -> Result<(Vec<Record>, Option<String>)> {
        let page = self.reader().page(collection, after, limit)?;
        Ok((page.rows, page.next))
    }

    /// Keep the wire's exact counts for consumers that display encoded
    /// sizes. A missing byte count would be different from zero bytes.
    pub fn types(&mut self, namespace: Option<&str>) -> Result<Vec<(Collection, u64, u64)>> {
        self.reader()
            .catalog(namespace)?
            .into_iter()
            .map(|entry| {
                let bytes = entry.bytes.ok_or_else(|| {
                    io::Error::new(io::ErrorKind::InvalidData, "missing encoded size")
                })?;
                Ok((entry.collection, entry.records, bytes))
            })
            .collect()
    }

    /// The record at `key` with its sensitive values as they are, for its
    /// owner to apply: only a client holding a claim in the namespace it
    /// belongs to gets them; anyone else, and every other read, gets
    /// `sensitive::MASK` in their place. An agent's reads never come here.
    pub fn get_sensitive(&mut self, key: &Key) -> Result<Option<Record>> {
        let mut store = self.store.clone();
        let request = self.as_writer(store_api::Key::from(key.clone()))?;
        let found = self.call(async move { store.get_sensitive(request).await })?;
        Ok(found.record.map(Into::into))
    }

    /// Every one of `collection`, as [`get_sensitive`](Self::get_sensitive)
    /// reads each.
    pub fn list_sensitive(&mut self, collection: &Collection) -> Result<Vec<Record>> {
        let mut store = self.store.clone();
        let request = self.as_writer(store_api::Collection::from(collection.clone()))?;
        let listed = self.call(async move { store.list_sensitive(request).await })?;
        Ok(listed.records.into_iter().map(Into::into).collect())
    }

    /// Claims `records` for this client: from now on only it writes
    /// them, until it is dropped. Either every claim is taken or none is.
    pub fn claim(&mut self, collections: &[Collection]) -> Result<()> {
        self.claim_as(collections, false, None, false, None, false)
    }

    /// Claims `records` as [`claim`](Self::claim) does, publishing
    /// `schema` after their class: their fields, each a fact or a
    /// measurement, as `config::schema::Described` publishes them.
    pub fn claim_described(&mut self, collections: &[Collection], schema: &str) -> Result<()> {
        self.claim_as(
            collections,
            false,
            None,
            false,
            Some(schema.to_owned()),
            false,
        )
    }

    /// Claims `records` as [`claim_described`](Self::claim_described)
    /// does, as state that known-good marks leave out, published `mark:
    /// no`.
    pub fn claim_unmarked_described(
        &mut self,
        collections: &[Collection],
        schema: &str,
    ) -> Result<()> {
        self.claim_as(
            collections,
            false,
            None,
            true,
            Some(schema.to_owned()),
            false,
        )
    }

    /// Claims `records` as config, intent types kept until replaced, as
    /// `Store::claim_intent` does: what a client applies, which only the
    /// intake writes, with w on its type, publishing `schema` after their
    /// class. One with a lifetime uses
    /// [`claim_intent_described`](Self::claim_intent_described).
    pub fn claim_intent(&mut self, collections: &[Collection], schema: &str) -> Result<()> {
        let intent = store_api::Intent {
            lifetime: None,
            schema: (!schema.is_empty()).then(|| schema.to_owned()),
        };
        self.claim_as(collections, false, Some(intent), false, None, false)
    }

    /// Claims `records` as intent types with a `lifetime`, as
    /// [`claim_intent`](Self::claim_intent) does, publishing `schema` after
    /// their class: a `description:` line and their fields, as
    /// `config::schema::published` writes them.
    pub fn claim_intent_described(
        &mut self,
        collections: &[Collection],
        lifetime: Duration,
        schema: &str,
    ) -> Result<()> {
        let intent = store_api::Intent {
            lifetime: Some(lifetime.as_secs()),
            schema: Some(schema.to_owned()),
        };
        self.claim_as(collections, false, Some(intent), false, None, false)
    }

    /// Resolve where a request is answered using the schema this node serves.
    pub fn request_binding(&mut self, request: &Collection) -> Result<crate::request::Binding> {
        let schema = Key::new(
            request.namespace(),
            &format!("{}.schema", request.r#type),
            "default",
        );
        self.get(&schema)?
            .and_then(|r| crate::request::Binding::read(request, &r.spec))
            .ok_or_else(|| {
                Error::Store(crate::Error::Denied(format!(
                    "no request schema for {request}"
                )))
            })
    }

    /// Advertise the result alongside the request's fields. Both endpoints
    /// still need their own writer grant and claim.
    pub fn claim_request(
        &mut self,
        request: &Collection,
        lifetime: Duration,
        schema: &str,
        result: &str,
    ) -> Result<()> {
        let field = yaml::render(&yaml::Value::Map(vec![(
            "result".to_owned(),
            yaml::Value::Scalar(result.to_owned()),
        )]));
        self.claim_intent_described(
            std::slice::from_ref(request),
            lifetime,
            &format!("{field}{schema}"),
        )
    }

    /// Claims `records` as secret types, publishing `schema` after their
    /// class: only [`fetch`](Self::fetch) serves them, to a client whose
    /// permission names the kind, and reads and watches never show them.
    /// They and their records go with this client.
    pub fn claim_secret_described(
        &mut self,
        collections: &[Collection],
        schema: &str,
    ) -> Result<()> {
        self.claim_as(
            collections,
            true,
            None,
            false,
            Some(schema.to_owned()),
            false,
        )
    }

    /// Claims `collections` as state whose records persist: kept across
    /// reboots, and past this client, as `Store::persist` says; unmarked
    /// too when `unmarked`; publishing `schema` after their class, as
    /// [`claim_described`](Self::claim_described) does.
    pub fn claim_persisted_described(
        &mut self,
        collections: &[Collection],
        unmarked: bool,
        schema: &str,
    ) -> Result<()> {
        self.claim_as(
            collections,
            false,
            None,
            unmarked,
            Some(schema.to_owned()),
            true,
        )
    }

    /// Claims `collections` as [`claim_persisted_described`](Self::claim_persisted_described)
    /// does, each record a file this client's program holds, named by its
    /// SHA-256 in hex, and serves on its holder socket
    /// ([`crate::holder_socket`]): published `holding: yes`.
    pub fn claim_holdings(
        &mut self,
        collections: &[Collection],
        unmarked: bool,
        schema: &str,
    ) -> Result<()> {
        self.claim_holding(
            collections,
            false,
            None,
            unmarked,
            Some(schema.to_owned()),
            true,
            true,
        )
    }

    /// Puts back what the history kept, at boot: config's alone.
    pub fn restore(&mut self, records: Vec<(Key, Vec<u8>)>) -> Result<()> {
        let request = store_api::Listed {
            records: records
                .into_iter()
                .map(|(key, spec)| {
                    Record {
                        key,
                        version: 1,
                        spec,
                        phase: crate::Phase::Active,
                        finalizers: Vec::new(),
                    }
                    .into()
                })
                .collect(),
            next: None,
        };
        let mut store = self.store.clone();
        self.call(async move { store.restore(request).await })?;
        Ok(())
    }

    fn claim_as(
        &mut self,
        collections: &[Collection],
        secret: bool,
        intent: Option<store_api::Intent>,
        unmarked: bool,
        schema: Option<String>,
        persist: bool,
    ) -> Result<()> {
        self.claim_holding(
            collections,
            secret,
            intent,
            unmarked,
            schema,
            persist,
            false,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn claim_holding(
        &mut self,
        collections: &[Collection],
        secret: bool,
        intent: Option<store_api::Intent>,
        unmarked: bool,
        schema: Option<String>,
        persist: bool,
        holding: bool,
    ) -> Result<()> {
        let request = self.as_writer(store_api::ClaimRequest {
            collections: collections.iter().cloned().map(Into::into).collect(),
            secret,
            intent,
            unmarked,
            schema,
            persist,
            holding,
        })?;
        let mut store = self.store.clone();
        self.call(async move { store.claim(request).await })?;
        Ok(())
    }

    /// Reads, from now on, for whom `on_behalf` vouches, and as the agent
    /// whose document is at `agent`, if one: the store holds every read,
    /// and every intent applied for them, to what the asker and the
    /// agent's own `permissions` lines both allow.
    pub fn read_for(&mut self, on_behalf: &crate::server::OnBehalf, agent: Option<&Key>) {
        let mut stamped = self.stamp.0.lock().unwrap_or_else(|p| p.into_inner());
        stamped.clear();
        stamped.push((crate::server::ON_BEHALF, on_behalf.text()));
        if let Some(agent) = agent {
            stamped.push((crate::server::AGENT, agent.to_string()));
        }
    }

    /// The agent this client reads as, if `read_for` named one.
    fn agent(&self) -> Option<String> {
        self.stamp
            .0
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .find(|(name, _)| *name == crate::server::AGENT)
            .map(|(_, value)| value.clone())
    }

    /// Says, with each fetch and apply, that this client holds only
    /// `permissions`: from apid's user, what a client's certificate
    /// permits; from any other program on the node, a narrowing of what
    /// its declaration permits, never more, so a program that means only
    /// to read, such as the console, can't be made to apply.
    pub fn set_permissions(&mut self, permissions: &[&str]) {
        self.permissions = Some(permissions.join(","));
    }

    /// Takes the secret at `key`: the node hands it over and forgets it,
    /// so a second fetch finds nothing.
    pub fn fetch(&mut self, key: &Key) -> Result<Option<Record>> {
        let mut request = tonic::Request::new(store_api::Key::from(key.clone()));
        if let Some(permissions) = &self.permissions {
            let value = permissions
                .parse()
                .map_err(|_| Error::Io(io::Error::other("a permission isn't text")))?;
            request
                .metadata_mut()
                .insert(crate::server::PERMISSIONS, value);
        }
        let mut store = self.store.clone();
        let found = self.call(async move { store.fetch(request).await })?;
        Ok(found.record.map(Into::into))
    }

    pub fn create(&mut self, key: Key, spec: impl Into<crate::Written>) -> Result<Record> {
        let request = self.as_writer(store_api::CreateRequest {
            key: Some(key.into()),
            spec: Some(crate::api::of_written(&spec.into())),
        })?;
        let mut store = self.store.clone();
        Ok(self
            .call(async move { store.create(request).await })?
            .into())
    }

    pub fn update(
        &mut self,
        key: &Key,
        version: u64,
        spec: impl Into<crate::Written>,
    ) -> Result<Record> {
        let request = self.as_writer(store_api::UpdateRequest {
            key: Some(key.clone().into()),
            version,
            spec: Some(crate::api::of_written(&spec.into())),
        })?;
        let mut store = self.store.clone();
        Ok(self
            .call(async move { store.update(request).await })?
            .into())
    }

    pub fn delete(&mut self, key: &Key, version: u64) -> Result<()> {
        let request = self.as_writer(store_api::DeleteRequest {
            key: Some(key.clone().into()),
            version,
        })?;
        let mut store = self.store.clone();
        self.call(async move { store.delete(request).await })?;
        Ok(())
    }

    /// Reserve cleanup at the revision currently visible to this client.
    pub fn add_finalizer(&mut self, key: &Key, name: &str) -> Result<()> {
        let record = self
            .get(key)?
            .ok_or_else(|| Error::Store(crate::Error::NotFound(key.clone())))?;
        self.hold_at(&record, name)
    }

    /// Reserve cleanup against the report that triggered reconciliation.
    pub fn hold_at(&mut self, record: &Record, name: &str) -> Result<()> {
        let request = self.as_writer(finalizer(record, name))?;
        let mut store = self.store.clone();
        self.call(async move { store.add_finalizer(request).await })?;
        Ok(())
    }

    /// Complete this client's obligation on the currently visible record.
    pub fn remove_finalizer(&mut self, key: &Key, name: &str) -> Result<()> {
        let record = self
            .get(key)?
            .ok_or_else(|| Error::Store(crate::Error::NotFound(key.clone())))?;
        self.finish_at(&record, name)
    }

    /// Finish against the frozen revision on which the work was performed.
    pub fn finish_at(&mut self, record: &Record, name: &str) -> Result<()> {
        let request = self.as_writer(finalizer(record, name))?;
        let mut store = self.store.clone();
        self.call(async move { store.remove_finalizer(request).await })?;
        Ok(())
    }

    /// Waits until `namespace`'s condition `name` holds, as a watch of the
    /// whole store hears it, for at most `wait`: whether it did. What a
    /// program that needs another's work done asks, instead of polling.
    pub fn wait_for_condition(self, namespace: &str, name: &str, wait: Duration) -> bool {
        let deadline = std::time::Instant::now() + wait;
        let Ok(mut watch) = self.watch_all() else {
            return false;
        };
        loop {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            if left.is_zero() {
                return false;
            }
            watch.set_timeout(Some(left));
            match watch.next_event() {
                Ok(Event::Condition(condition))
                    if condition.namespace == namespace
                        && condition.name == name
                        && condition.status =>
                {
                    return true;
                }
                Ok(_) => {}
                Err(_) => return false,
            }
        }
    }

    /// The applied config, as one multi-document text: all of it, or one
    /// namespace's.
    pub fn config(&mut self, namespace: Option<&str>) -> Result<String> {
        // Config also carries signed edits, which have their own explicit
        // delegation. Apply the read context to this read alone.
        let mut request = tonic::Request::new(config_api::ReadRequest {
            namespace: namespace.map(str::to_owned),
        });
        self.stamp.attach(request.metadata_mut())?;
        let mut config = self.config.clone();
        Ok(self.call(async move { config.read(request).await })?.text)
    }

    /// Sets the condition `name` of `namespace`, which this client must
    /// hold a claim in, and returns it as the store keeps it.
    pub fn set_condition(
        &mut self,
        namespace: &str,
        name: &str,
        status: bool,
        reason: &str,
    ) -> Result<Condition> {
        self.set_condition_from(namespace, name, status, reason, &[])
    }

    /// Sets a condition as [`set_condition`](Self::set_condition) does,
    /// with `source`, what its verdict was judged from: addresses of
    /// records, their fields (`#<field>`), every record of a type (`*`), or
    /// conditions. Name only what decides it; an empty source is honest.
    pub fn set_condition_from(
        &mut self,
        namespace: &str,
        name: &str,
        status: bool,
        reason: &str,
        source: &[String],
    ) -> Result<Condition> {
        let request = self.as_writer(store_api::SetConditionRequest {
            namespace: namespace.to_owned(),
            name: name.to_owned(),
            status,
            reason: reason.to_owned(),
            source: source.to_vec(),
        })?;
        let mut store = self.store.clone();
        Ok(self
            .call(async move { store.set_condition(request).await })?
            .into())
    }

    /// Says what `namespace` is and each condition in `conditions` this
    /// client sets there, each `(name, description)`, as
    /// `Store::describe` takes them: needed before setting a condition.
    pub fn describe(
        &mut self,
        namespace: &str,
        description: &str,
        conditions: &[(&str, &str)],
    ) -> Result<()> {
        let request = self.as_writer(store_api::DescribeRequest {
            namespace: namespace.to_owned(),
            description: description.to_owned(),
            conditions: conditions
                .iter()
                .map(|(name, description)| store_api::DeclaredCondition {
                    name: (*name).to_owned(),
                    description: (*description).to_owned(),
                })
                .collect(),
        })?;
        let mut store = self.store.clone();
        self.call(async move { store.describe(request).await })?;
        Ok(())
    }

    /// Every condition, or one namespace's.
    pub fn conditions(&mut self, namespace: Option<&str>) -> Result<Vec<Condition>> {
        let request = store_api::ConditionsRequest {
            namespace: namespace.map(str::to_owned),
        };
        let mut store = self.store.clone();
        let list = self.call(async move { store.conditions(request).await })?;
        Ok(list.conditions.into_iter().map(Into::into).collect())
    }

    /// Seals `secret`, through trustd, so it unseals only while the PCRs in
    /// `pcrs` hold what they hold now and those in `expected` the values
    /// given, with `password` too if there is one. The sealed secret, as
    /// trust encodes it.
    pub fn seal(
        &mut self,
        secret: &[u8],
        pcrs: &[u32],
        expected: &[(u32, [u8; 32])],
        password: Option<&[u8]>,
    ) -> Result<Vec<u8>> {
        let request = trust_api::SealRequest {
            secret: secret.to_vec(),
            pcrs: pcrs.to_vec(),
            expected: expected
                .iter()
                .map(|(index, value)| trust_api::Pcr {
                    index: *index,
                    value: value.to_vec(),
                })
                .collect(),
            password: password.unwrap_or_default().to_vec(),
        };
        let mut trust = self.trust.clone();
        let sealed = match password {
            Some(_) => self.call(async move { trust.seal_with_password(request).await })?,
            None => self.call(async move { trust.seal(request).await })?,
        };
        Ok(sealed.sealed)
    }

    /// The secret `sealed` holds, through trustd, if the PCRs in `pcrs` hold
    /// what they did, and `password` is its password if it has one.
    pub fn unseal(
        &mut self,
        sealed: &[u8],
        pcrs: &[u32],
        password: Option<&[u8]>,
    ) -> Result<Vec<u8>> {
        let request = trust_api::UnsealRequest {
            sealed: sealed.to_vec(),
            pcrs: pcrs.to_vec(),
            password: password.unwrap_or_default().to_vec(),
        };
        let mut trust = self.trust.clone();
        let secret = match password {
            Some(_) => self.call(async move { trust.unseal_with_password(request).await })?,
            None => self.call(async move { trust.unseal(request).await })?,
        };
        Ok(secret.secret)
    }

    /// Opens break-glass recovery with `phrase`, through trust: what the
    /// state program does for the console's `Node.Recover`.
    pub fn open_recovery(&mut self, phrase: &str) -> Result<()> {
        let request = trust_api::RecoverRequest {
            phrase: phrase.to_owned(),
        };
        let mut trust = self.trust.clone();
        self.call(async move { trust.recover(request).await })?;
        Ok(())
    }

    /// Extends the history's NV index with a change's hash, through trust.
    pub fn extend_history(&mut self, change: [u8; 32]) -> Result<()> {
        let request = trust_api::Digest {
            sha256: change.to_vec(),
        };
        let mut trust = self.trust.clone();
        self.call(async move { trust.extend_history(request).await })?;
        Ok(())
    }

    /// Who signed `documents`, through trust, if `signature` is by
    /// `signer` and the node's config CA issued it.
    pub fn verify_config(
        &mut self,
        documents: &[u8],
        signature: &[u8],
        signer: &str,
    ) -> Result<String> {
        let request = trust_api::SignedConfig {
            documents: documents.to_vec(),
            signature: signature.to_vec(),
            signer: signer.to_owned(),
        };
        let mut trust = self.trust.clone();
        Ok(self
            .call(async move { trust.verify_config(request).await })?
            .name)
    }

    /// Whom the node identity `node` (`pki::Node::encode`) names, through
    /// trust, if the node CA in the anchors issued its certificate and its
    /// key is the certificate's.
    pub fn verify_identity(&mut self, node: &[u8]) -> Result<String> {
        let request = trust_api::Identity {
            node: node.to_vec(),
        };
        let mut trust = self.trust.clone();
        Ok(self
            .call(async move { trust.verify_identity(request).await })?
            .name)
    }

    /// The history's NV index, through trust: `None` before the first
    /// change.
    /// UEFI variable `name` of `vendor` (its GUID, as text), through
    /// trust, one at a time with the TPM: its attributes and data, or
    /// `None` if there's none.
    pub fn get_variable(&mut self, name: &str, vendor: &str) -> Result<Option<(u32, Vec<u8>)>> {
        let mut trust = self.trust.clone();
        let request = trust_api::Variable {
            name: name.to_owned(),
            vendor: vendor.to_owned(),
        };
        let answer = self.call(async move { trust.get_variable(request).await })?;
        Ok(answer.data.map(|data| (answer.attributes, data)))
    }

    /// Sets UEFI variable `name` of `vendor`, through trust: the boot
    /// plugin's, and only its boot entries, as trust's table allows.
    pub fn set_variable(
        &mut self,
        name: &str,
        vendor: &str,
        attributes: u32,
        data: &[u8],
    ) -> Result<()> {
        let mut trust = self.trust.clone();
        let request = trust_api::VariableWrite {
            name: name.to_owned(),
            vendor: vendor.to_owned(),
            attributes,
            data: data.to_vec(),
        };
        self.call(async move { trust.set_variable(request).await })?;
        Ok(())
    }

    /// Stages `update`, an authenticated write (`.auth`) of the Secure Boot
    /// variable `variable`, through trust: the boot plugin's alone.
    pub fn stage_secure_boot(&mut self, variable: &str, update: &[u8]) -> Result<()> {
        let mut trust = self.trust.clone();
        let request = trust_api::SecureBootUpdate {
            variable: variable.to_owned(),
            update: update.to_vec(),
        };
        self.call(async move { trust.stage_secure_boot(request).await })?;
        Ok(())
    }

    /// `secret` sealed ahead, to PCR 7 as the staged Secure Boot update
    /// leaves it, through trust, if one is staged: the volume plugin's.
    pub fn seal_ahead(&mut self, secret: &[u8]) -> Result<Option<Vec<u8>>> {
        let mut trust = self.trust.clone();
        let request = trust_api::SealAheadRequest {
            secret: secret.to_vec(),
        };
        Ok(self
            .call(async move { trust.seal_ahead(request).await })?
            .sealed)
    }

    /// Where the staged Secure Boot update stands, through trust, writing
    /// it if `write`, which says every disk was sealed ahead this boot: its
    /// variable, phase and reason. The boot plugin's.
    pub fn write_secure_boot(&mut self, write: bool) -> Result<(String, String, String)> {
        let mut trust = self.trust.clone();
        let request = trust_api::SecureBootWrite { write };
        let state = self.call(async move { trust.write_secure_boot(request).await })?;
        Ok((state.variable, state.phase, state.reason))
    }

    pub fn history_index(&mut self) -> Result<Option<[u8; 32]>> {
        Ok(self.history_indexes()?.0)
    }

    /// The history's orderly index and its checkpoint index, through
    /// trust, each once it has been extended.
    pub fn history_indexes(&mut self) -> Result<crate::Indexes> {
        let mut trust = self.trust.clone();
        let answer = self.call(async move { trust.history(trust_api::Done {}).await })?;
        let index = |value: Vec<u8>| {
            <[u8; 32]>::try_from(value)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid TPM index size"))
        };
        Ok((
            answer.value.map(index).transpose()?,
            answer.checkpoint.map(index).transpose()?,
        ))
    }

    /// Commit a replacement installation after syncing its first slot.
    pub fn commit_installation(&mut self, before: [u8; 32], slot: [u8; 32]) -> Result<()> {
        let request = trust_api::Installation {
            before: before.to_vec(),
            slot: slot.to_vec(),
        };
        let mut trust = self.trust.clone();
        self.call(async move { trust.commit_installation(request).await })?;
        Ok(())
    }

    /// Starts the history's orderly index again from zeros, through trust:
    /// config's, at boot, to rebuild it from the history it keeps.
    pub fn reset_history(&mut self) -> Result<()> {
        let mut trust = self.trust.clone();
        self.call(async move { trust.reset_history(trust_api::Done {}).await })?;
        Ok(())
    }

    /// Extends the history's checkpoint index with `change`, through
    /// trust. History checkpoints at boot, hourly and before a trial reboot.
    pub fn extend_checkpoint(&mut self, change: [u8; 32]) -> Result<()> {
        let request = trust_api::Digest {
            sha256: change.to_vec(),
        };
        let mut trust = self.trust.clone();
        self.call(async move { trust.extend_checkpoint(request).await })?;
        Ok(())
    }

    /// Extends PCR `pcr` with `digest`, through trustd.
    pub fn extend(&mut self, pcr: u32, digest: [u8; 32]) -> Result<()> {
        let request = trust_api::ExtendRequest {
            pcr,
            digest: digest.to_vec(),
        };
        let mut trust = self.trust.clone();
        self.call(async move { trust.extend(request).await })?;
        Ok(())
    }

    /// The node's evidence for `nonce`, asked over the session whose
    /// exporter value is `exporter`, through trustd: its quote and logs.
    pub fn evidence(&mut self, nonce: &[u8], exporter: &[u8]) -> Result<trust_api::Evidence> {
        let request = trust_api::AttestRequest {
            nonce: nonce.to_vec(),
            exporter: exporter.to_vec(),
        };
        let mut trust = self.trust.clone();
        self.call(async move { trust.attest(request).await })
    }

    /// This node's vouch for `digest`, through trust: its word that it saw
    /// it, in the state its PCRs say, which `attest::verify_vouch` checks.
    /// The inference plugin's alone.
    pub fn vouch(&mut self, digest: &[u8; 32]) -> Result<trust_api::Evidence> {
        let request = trust_api::Digest {
            sha256: digest.to_vec(),
        };
        let mut trust = self.trust.clone();
        self.call(async move { trust.vouch(request).await })
    }

    /// What another node ran, through trust, if `evidence`, which it sent
    /// for `nonce` over the session whose exporter value is `exporter`,
    /// verifies, as `attest::verify` gives it less the
    /// programs; or why it doesn't. The outer error is the call's.
    pub fn verify_evidence(
        &mut self,
        evidence: trust_api::Evidence,
        nonce: &[u8],
        exporter: &[u8],
    ) -> Result<std::result::Result<trust_api::Verified, String>> {
        use trust_api::verification::Result as Checked;
        let request = trust_api::EvidenceCheck {
            evidence: Some(evidence),
            nonce: nonce.to_vec(),
            exporter: exporter.to_vec(),
        };
        let mut trust = self.trust.clone();
        let verification = self.call(async move { trust.verify_evidence(request).await })?;
        match verification.result {
            Some(Checked::Verified(verified)) => Ok(Ok(verified)),
            Some(Checked::Refuted(why)) => Ok(Err(why)),
            None => Err(io::Error::new(io::ErrorKind::InvalidData, "trust gave no result").into()),
        }
    }

    /// The chunk list of the file named `sha256`, a record of `held`, from
    /// the holder this client reached: on its socket, or through another
    /// node's API. `weight` is this node's in the file's herd, when it
    /// wants the file; 0 otherwise.
    pub fn chunks(
        &mut self,
        held: &Collection,
        sha256: &[u8; 32],
        weight: u64,
    ) -> Result<holder_api::ChunkList> {
        let mut holder = self.holder.clone();
        let request = holder_api::File {
            weight,
            ..held_file(held, sha256)
        };
        self.call(async move { holder.chunks(request).await })
    }

    /// `length` bytes from `offset` of the file named `sha256`, a record of
    /// `held`, from the holder this client reached, each piece given to
    /// `piece` as it comes.
    pub fn read_held(
        &mut self,
        held: &Collection,
        sha256: &[u8; 32],
        offset: u64,
        length: u64,
        piece: &mut dyn FnMut(&[u8]) -> io::Result<()>,
    ) -> Result<()> {
        let mut holder = self.holder.clone();
        let request = holder_api::Range {
            file: Some(held_file(held, sha256)),
            offset,
            length,
        };
        let mut pieces = self.call(async move { holder.read(request).await })?;
        while let Some(next) = self.within(pieces.message())? {
            piece(&next.data)?;
        }
        Ok(())
    }

    /// The SHA-256 of everything `reader` gives, through trustd.
    pub fn sha256(&mut self, reader: &mut (impl Read + Send)) -> Result<[u8; 32]> {
        // The bytes are read on a thread of their own while the call runs
        // here the whole time, so neither waits on the other: on this
        // runtime, a call moves only while something here waits on it.
        let (chunks, queue) = tokio::sync::mpsc::channel(HASH_QUEUE);
        let mut trust = self.trust.clone();
        let call = trust.hash(ReceiverStream::new(queue));
        let digest = std::thread::scope(|scope| {
            let reading = scope.spawn(move || -> io::Result<()> {
                loop {
                    let mut buf = vec![0; HASH_CHUNK];
                    let len = read_up_to(reader, &mut buf)?;
                    if len == 0 {
                        return Ok(());
                    }
                    buf.truncate(len);
                    if chunks
                        .blocking_send(trust_api::Chunk { data: buf })
                        .is_err()
                    {
                        return Ok(());
                    }
                }
            });
            let digest = self.runtime.block_on(call);
            let read = reading
                .join()
                .map_err(|_| io::Error::other("the reader failed"));
            (digest, read)
        });
        let (digest, read) = digest;
        read??;
        let digest = digest?.into_inner();
        digest
            .sha256
            .try_into()
            .map_err(|_| Error::Io(io::Error::other("trustd gave a digest that isn't SHA-256")))
    }

    /// The release that names `image`, through trustd, if `signature` is
    /// the release key's over `manifest`: the key stamped into the image
    /// the node booted.
    pub fn verify_release(
        &mut self,
        manifest: &[u8],
        signature: &[u8],
        certificate: Option<&[u8]>,
        image: &[u8],
    ) -> Result<String> {
        self.verify_candidate(manifest, signature, certificate, None, image)
            .map(|release| release.release)
    }

    /// Both signers must name the submitted bytes. Only trustd can return
    /// the measured identity used to select a slot for an upgrade.
    pub fn verify_stamped(
        &mut self,
        manifest: &[u8],
        signature: &[u8],
        certificate: Option<&[u8]>,
        stamp: (&[u8], &[u8]),
        image: &[u8],
    ) -> Result<VerifiedStamp> {
        let checked =
            self.verify_candidate(manifest, signature, certificate, Some(stamp), image)?;
        let measurement = checked
            .measurement
            .ok_or_else(|| Error::Io(io::Error::other("trustd didn't verify the stamp")))?;
        Ok(VerifiedStamp {
            release: checked.release,
            image: checked.image,
            measurement,
        })
    }

    fn verify_candidate(
        &mut self,
        manifest: &[u8],
        signature: &[u8],
        certificate: Option<&[u8]>,
        stamp: Option<(&[u8], &[u8])>,
        image: &[u8],
    ) -> Result<trust_api::Release> {
        let (chunks, queue) = tokio::sync::mpsc::channel(UPGRADE_QUEUE);
        let mut trust = self.trust.clone();
        let call = self
            .runtime
            .spawn(async move { trust.verify_release(ReceiverStream::new(queue)).await });
        let mut parts = image.chunks(UPGRADE_CHUNK).peekable();
        let mut first = true;
        while first || parts.peek().is_some() {
            let chunk = trust_api::ReleaseChunk {
                manifest: first.then(|| manifest.to_vec()),
                signature: first.then(|| signature.to_vec()),
                certificate: first.then(|| certificate.map(<[u8]>::to_vec)).flatten(),
                stamp: stamp.filter(|_| first).map(|(text, _)| text.to_vec()),
                stamp_signature: stamp
                    .filter(|_| first)
                    .map(|(_, signature)| signature.to_vec()),
                image: parts.next().unwrap_or_default().to_vec(),
            };
            first = false;
            if self.runtime.block_on(chunks.send(chunk)).is_err() {
                break;
            }
        }
        drop(chunks);
        let release = self
            .runtime
            .block_on(call)
            .map_err(|err| Error::Io(io::Error::other(err)))??
            .into_inner();
        Ok(release)
    }

    /// Sends `image`, `size` bytes of a new OS image, to install as the next
    /// version, in chunks of at most [`UPGRADE_CHUNK`], read as they are
    /// sent, so it can stream straight from a file, with its release's
    /// `manifest`, the release key's `signature`, and the organization's
    /// `stamp` and signature. Boot verifies and stages that composition
    /// before this client asks for a trial.
    pub fn upgrade(
        &mut self,
        image: impl Read,
        size: u64,
        manifest: &[u8],
        signature: &[u8],
        certificate: Option<&[u8]>,
        stamp: (&[u8], &[u8]),
    ) -> Result<()> {
        self.upgrade_with_extensions(
            image,
            size,
            manifest,
            signature,
            certificate,
            Some(stamp),
            Vec::new(),
        )
        .map(drop)
    }

    /// As [`Client::upgrade`], with the extensions the image pins after it,
    /// each streamed the same way. The node writes them to the extensions
    /// partition it isn't running from, where the new image finds them.
    /// Requests exactly the transfer returned by [Client::stage_selection]
    /// and returns the accepted request's ID.
    #[allow(clippy::too_many_arguments)]
    pub fn upgrade_with_extensions(
        &mut self,
        image: impl Read,
        size: u64,
        manifest: &[u8],
        signature: &[u8],
        certificate: Option<&[u8]>,
        stamp: Option<(&[u8], &[u8])>,
        extensions: Vec<Extension>,
    ) -> Result<String> {
        let staged = self.stage_selection(
            image,
            size,
            manifest,
            signature,
            certificate,
            stamp,
            extensions,
        )?;
        self.ask_staged(&staged)
    }

    /// Installs a whole node on the node in install mode this client
    /// reached ([`Client::connect_install`]): the release, as an upgrade
    /// sends it, with the node's `identity` (as the pki partition keeps
    /// it), its first `config` (as a saved slot keeps it) and the `disk` to
    /// install it on, by its name under `/dev/disk/by-id`; `state`, the
    /// size of its `state` partition, when not its board's; and `erase`,
    /// that the person confirmed erasing a node already on that disk, which
    /// the node otherwise refuses to. Returns once the node has written
    /// them, or says why it didn't.
    #[allow(clippy::too_many_arguments)]
    pub fn install(
        &mut self,
        image: impl Read,
        size: u64,
        manifest: &[u8],
        signature: &[u8],
        certificate: Option<&[u8]>,
        stamp: Option<(&[u8], &[u8])>,
        extensions: Vec<Extension>,
        identity: &[u8],
        config: &[u8],
        disk: &str,
        state: Option<u64>,
        erase: bool,
    ) -> Result<()> {
        let install = node_api::Chunk {
            identity: Some(identity.to_vec()),
            config: Some(config.to_vec()),
            disk: Some(disk.to_owned()),
            state,
            erase: Some(erase),
            ..Default::default()
        };
        self.send_release(
            image,
            size,
            manifest,
            signature,
            certificate,
            stamp,
            extensions,
            Some(install),
        )
        .map(drop)
    }

    /// Asks the node in install mode this client reached whether it would
    /// take an install to `disk`, with `erase` as given, before any of the
    /// release is sent: `Ok` if it would, or why not, as the install
    /// would be refused, such as the layout's `HOLDS_NODE` for a disk that
    /// holds a node, unconfirmed.
    pub fn ask_install(&mut self, disk: &str, erase: bool) -> Result<String> {
        let ask = node_api::Chunk {
            disk: Some(disk.to_owned()),
            erase: Some(erase),
            ask: Some(true),
            ..Default::default()
        };
        let mut node = self.node.clone();
        self.call(async move { node.install(tokio_stream::iter([ask])).await })
            .map(|done| done.answer.unwrap_or_default())
    }

    /// Sends a release's bytes: the transport alone, without waiting for
    /// the node to stage it; as an install, with what `install`'s first
    /// chunk gives, or as an upgrade.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn send_release(
        &mut self,
        mut image: impl Read,
        size: u64,
        manifest: &[u8],
        signature: &[u8],
        certificate: Option<&[u8]>,
        stamp: Option<(&[u8], &[u8])>,
        extensions: Vec<Extension>,
        install: Option<node_api::Chunk>,
    ) -> Result<node_api::Done> {
        let (chunks, queue) = tokio::sync::mpsc::channel(UPGRADE_QUEUE);
        let mut node = self.node.clone();
        let installing = install.is_some();
        let call = self.runtime.spawn(async move {
            let queue = ReceiverStream::new(queue);
            if installing {
                node.install(queue).await
            } else {
                node.upgrade(queue).await
            }
        });

        let mut buf = vec![0; UPGRADE_CHUNK];
        let first = node_api::Chunk {
            size: Some(size),
            manifest: Some(manifest.to_vec()),
            signature: Some(signature.to_vec()),
            certificate: certificate.map(<[u8]>::to_vec),
            stamp: stamp.map(|(stamp, _)| stamp.to_vec()),
            stamp_signature: stamp.map(|(_, signature)| signature.to_vec()),
            ..install.unwrap_or_default()
        };
        let mut sending = self.send_part(&chunks, &mut buf, first, &mut image, size, "the image");
        for mut extension in extensions {
            if !matches!(sending, Ok(true)) {
                break;
            }
            let first = node_api::Chunk {
                size: Some(extension.size),
                extension: Some(extension.name.clone()),
                ..Default::default()
            };
            let part = format!("extension {}", extension.name);
            sending = self.send_part(
                &chunks,
                &mut buf,
                first,
                extension.bytes.as_mut(),
                extension.size,
                &part,
            );
        }
        let sent = match sending {
            Err(err) => {
                if installing {
                    call.abort();
                } else {
                    // Without the terminal chunk boot cannot receive a
                    // partial upgrade. Let the receiver reject the first
                    // chunk if, for example, it declares an impossible size.
                    drop(chunks);
                    if let Ok(Err(refusal)) = self.runtime.block_on(call) {
                        return Err(refusal.into());
                    }
                }
                return Err(err);
            }
            Ok(sent) => sent,
        };
        // Transport EOF alone cannot distinguish a whole upload from
        // a disconnect between the image and its next extension.
        let complete = sent
            && (installing
                || self
                    .runtime
                    .block_on(chunks.send(node_api::Chunk {
                        complete: true,
                        ..Default::default()
                    }))
                    .is_ok());
        drop(chunks);
        let done = self
            .runtime
            .block_on(call)
            .map_err(|err| Error::Io(io::Error::other(err)))??;
        if !complete {
            return Err(Error::Io(io::Error::other(
                "the node stopped reading before the transfer finished",
            )));
        }
        Ok(done.into_inner())
    }

    /// Sends `size` bytes read from `part`, its first chunk with `first`'s
    /// fields. Each send waits for room, running the call meanwhile. False
    /// once the call has ended, which then says why.
    fn send_part(
        &self,
        chunks: &tokio::sync::mpsc::Sender<node_api::Chunk>,
        buf: &mut [u8],
        mut first: node_api::Chunk,
        part: &mut dyn Read,
        size: u64,
        what: &str,
    ) -> Result<bool> {
        if size == 0 {
            return Err(Error::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{what} is empty"),
            )));
        }
        let mut sent = 0;
        while sent < size {
            let want = buf.len().min((size - sent) as usize);
            let len = part.read(&mut buf[..want])?;
            if len == 0 {
                return Err(Error::Io(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    format!("{what} ended early"),
                )));
            }
            let chunk = node_api::Chunk {
                data: buf[..len].to_vec(),
                ..std::mem::take(&mut first)
            };
            // A send fails only once the call has ended, which says why.
            if self.runtime.block_on(chunks.send(chunk)).is_err() {
                return Ok(false);
            }
            sent += len as u64;
        }
        Ok(true)
    }

    /// Evidence of what the node booted and has run since, quoted by its TPM
    /// over `nonce` and this session's exporter value, as the API carries
    /// it: check it with `attest::verify(&attestation.into(), nonce,
    /// &client.exporter())`.
    pub fn attest(&mut self, nonce: &[u8]) -> Result<node_api::Attestation> {
        // api puts in the session's own exporter value, whatever is sent.
        let request = node_api::AttestRequest {
            nonce: nonce.to_vec(),
            exporter: Vec::new(),
        };
        let mut node = self.node.clone();
        self.call(async move { node.attest(request).await })
    }

    /// Opens break-glass recovery with `phrase`, at the node's console. A
    /// new phrase then waits to be fetched.
    pub fn recover(&mut self, phrase: &str) -> Result<()> {
        let request = node_api::Phrase {
            phrase: Some(phrase.to_owned()),
        };
        let mut node = self.node.clone();
        self.call(async move { node.recover(request).await })?;
        Ok(())
    }

    /// What the node's programs wrote: `program`'s lines, or every
    /// program's merged by time, the last `tail` of them (0 for all kept),
    /// oldest first.
    pub fn logs(&mut self, program: Option<&str>, tail: u32) -> Result<Vec<journal::Entry>> {
        let mut entries = self.open_logs(program, tail, false)?;
        let mut kept = Vec::new();
        while let Some(entry) = self.within(entries.message())? {
            kept.push(from_api(entry));
        }
        Ok(kept)
    }

    /// Turns this client into a follow of the node's logs: the last `tail`
    /// lines of `program`'s, or every program's (0 for all kept), then
    /// each new one as it is written. The client's timeout bounds the wait
    /// for each.
    pub fn follow_logs(mut self, program: Option<&str>, tail: u32) -> io::Result<Logs> {
        let entries = self.open_logs(program, tail, true).map_err(into_io)?;
        Ok(Logs {
            entries,
            timeout: self.timeout,
            runtime: self.runtime,
        })
    }

    fn open_logs(
        &mut self,
        program: Option<&str>,
        tail: u32,
        follow: bool,
    ) -> Result<Streaming<node_api::LogEntry>> {
        let request = node_api::LogsRequest {
            program: program.map(str::to_owned),
            tail,
            follow,
        };
        let mut node = self.node.clone();
        self.call(async move { node.logs(request).await })
    }

    /// Embeds one text with the exact encoder the caller selected. The
    /// client's timeout bounds the entire call.
    pub fn embed(
        &mut self,
        request: inference_api::EmbedRequest,
    ) -> Result<inference_api::Embedding> {
        request.validate().map_err(io::Error::other)?;
        let expected = request.sha256.clone();
        let mut inference = self.inference.clone();
        let embedding = self.call(async move { inference.embed(request).await })?;
        embedding.validate(&expected).map_err(io::Error::other)?;
        Ok(embedding)
    }

    /// Runs a model: gives each token of its continuation of the prompt to
    /// `each` as it comes, until the model ends it or `each` returns
    /// false, which stops it. Over apid, or on the node through
    /// [`crate::INFERENCE_SOCKET`]. The client's timeout bounds the wait
    /// for each token.
    pub fn generate(
        &mut self,
        request: inference_api::GenerateRequest,
        mut each: impl FnMut(inference_api::Token) -> bool,
    ) -> Result<()> {
        let mut inference = self.inference.clone();
        let mut tokens = self.call(async move { inference.generate(request).await })?;
        while let Some(token) = self.within(tokens.message())? {
            if !each(token) {
                break;
            }
        }
        Ok(())
    }

    /// Turns this client into a conversation with `model`, the name config
    /// gives it, picking tokens at `temperature` from `seed`, each answer at
    /// most `tokens` long (0 leaves it to the node). Nothing is sent until
    /// the first turn.
    pub fn chat(self, model: &str, temperature: f32, seed: u64, tokens: u32) -> io::Result<Chat> {
        let (turns, queue) = tokio::sync::mpsc::channel(1);
        Ok(Chat {
            first: Some(inference_api::Turn {
                model: model.to_owned(),
                temperature,
                seed,
                tokens,
                text: String::new(),
            }),
            turns,
            queue: Some(queue),
            inference: self.inference,
            replies: None,
            timeout: self.timeout,
            runtime: self.runtime,
        })
    }

    /// Turns this client into a seat at `model`, the name config gives it:
    /// opens it, and gives back what the model is, its vocabulary. While
    /// every place at the model is held, it waits, telling `waiting` who
    /// holds them; the client's timeout bounds each answer, not that wait.
    pub fn seat(self, model: &str, mut waiting: impl FnMut(&str)) -> Result<Seat> {
        let (feeds, queue) = tokio::sync::mpsc::channel(1);
        let open = inference_api::Feed {
            what: Some(inference_api::feed::What::Open(model.to_owned())),
            ..Default::default()
        };
        self.runtime
            .block_on(feeds.send(open))
            .map_err(|_| Error::Io(io::Error::other("the seat has closed")))?;
        let mut inference = self.inference.clone();
        let call = async move {
            inference
                .seat(tokio_stream::wrappers::ReceiverStream::new(queue))
                .await
        };
        let answers = block_within(&self.runtime, self.timeout, call)??.into_inner();
        let mut seat = Seat {
            feeds,
            answers,
            timeout: self.timeout,
            runtime: self.runtime,
            vocabulary: inference_api::Vocabulary::default(),
        };
        loop {
            let next = seat.runtime.block_on(seat.answers.message())?;
            match next {
                Some(next) if !next.waiting.is_empty() => waiting(&next.waiting),
                Some(next) => {
                    seat.vocabulary = next.vocabulary.unwrap_or_default();
                    return Ok(seat);
                }
                None => {
                    return Err(Error::Io(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "the node closed the seat",
                    )));
                }
            }
        }
    }

    /// Asks the node to restart: applies the intent `node.Reboot.v1.action`.
    /// Answers once the node has taken it; it goes down soon after.
    pub fn reboot(&mut self) -> Result<()> {
        self.apply_intent("node.Reboot.v1.action")
    }

    /// Asks the node to power off, the same way: `node.Shutdown.v1.action`.
    pub fn shutdown(&mut self) -> Result<()> {
        self.apply_intent("node.Shutdown.v1.action")
    }

    fn apply_intent(&mut self, ty: &str) -> Result<()> {
        let document = crate::configuration::record_document(ty, yaml::Value::Map(Vec::new()));
        let verdicts = match self.submit(&document)? {
            Decision::Accepted(_) => return Ok(()),
            Decision::AwaitingPublication(_) => return Err(Error::Io(io::Error::other(PENDING))),
            Decision::Refused(verdicts) => verdicts,
        };
        let why = verdicts
            .into_iter()
            .find_map(|verdict| verdict.rejection)
            .unwrap_or_else(|| format!("{ty} wasn't taken"));
        Err(Error::Store(crate::Error::Denied(why)))
    }

    /// Names writer `id` on this client's writes, in place of the one it
    /// would open: the store refuses it unless `id` is this program's own,
    /// as writers are bound to who opened them. For checking that it does.
    pub fn name_writer(&mut self, id: u64) {
        self.named = Some(id);
    }

    /// `message` as a request from this client's writer, which it opens
    /// first if it hasn't yet.
    fn as_writer<T>(&mut self, message: T) -> Result<tonic::Request<T>> {
        let id = match (&self.writer, self.named) {
            (_, Some(named)) => named,
            (writer, None) => match writer {
                Some((id, _)) => *id,
                None => {
                    let mut store = self.store.clone();
                    let mut held =
                        self.call(async move { store.open(store_api::OpenRequest {}).await })?;
                    let first = self.within(held.message())?;
                    let id = first
                        .ok_or_else(|| Error::Io(io::Error::other("the store opened no writer")))?
                        .id;
                    self.writer = Some((id, held));
                    id
                }
            },
        };
        let mut request = tonic::Request::new(message);
        request
            .metadata_mut()
            .insert(WRITER, MetadataValue::from(id));
        Ok(request)
    }

    /// Runs a call to its answer.
    fn call<T>(
        &self,
        call: impl Future<Output = std::result::Result<tonic::Response<T>, Status>>,
    ) -> Result<T> {
        Ok(self.within(call)?.into_inner())
    }

    /// Runs `future`, within this client's timeout.
    fn within<T>(&self, future: impl Future<Output = std::result::Result<T, Status>>) -> Result<T> {
        Ok(block_within(&self.runtime, self.timeout, future)??)
    }
}

/// A conversation with a model on the node, which keeps it until this
/// ends.
pub struct Chat {
    /// The first turn's settings, until it is sent.
    first: Option<inference_api::Turn>,
    turns: tokio::sync::mpsc::Sender<inference_api::Turn>,
    /// The turns' stream, until the call starts with it.
    queue: Option<tokio::sync::mpsc::Receiver<inference_api::Turn>>,
    inference: InferenceClient<Channel>,
    replies: Option<Streaming<inference_api::Reply>>,
    timeout: Option<Duration>,
    runtime: Runtime,
}

impl Chat {
    /// Says `text`, a person's turn, and gives each token of the model's
    /// answer to `each` as it comes, until the end of the model's turn.
    /// The client's timeout bounds the wait for each.
    pub fn say(&mut self, text: &str, mut each: impl FnMut(inference_api::Token)) -> Result<()> {
        let turn = match self.first.take() {
            Some(first) => inference_api::Turn {
                text: text.to_owned(),
                ..first
            },
            None => inference_api::Turn {
                text: text.to_owned(),
                ..Default::default()
            },
        };
        // The call starts with the first turn queued, so the node has it
        // when it answers the call.
        self.runtime
            .block_on(self.turns.send(turn))
            .map_err(|_| Error::Io(io::Error::other("the conversation has ended")))?;
        if let Some(queue) = self.queue.take() {
            let mut inference = self.inference.clone();
            let call = async move {
                inference
                    .chat(tokio_stream::wrappers::ReceiverStream::new(queue))
                    .await
            };
            let replies = block_within(&self.runtime, self.timeout, call)??;
            self.replies = Some(replies.into_inner());
        }
        let replies = self
            .replies
            .as_mut()
            .ok_or_else(|| Error::Io(io::Error::other("the conversation has ended")))?;
        loop {
            match block_within(&self.runtime, self.timeout, replies.message())?? {
                Some(reply) if reply.end => return Ok(()),
                Some(reply) => each(reply.token.unwrap_or_default()),
                None => {
                    return Err(Error::Io(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "the node ended the conversation",
                    )));
                }
            }
        }
    }
}

/// A seat at a loaded model (`inference.v1.Inference/Seat`): feed it
/// tokens or text at a position, and read back the likeliest next ones.
/// Dropping it gives the place back.
pub struct Seat {
    feeds: tokio::sync::mpsc::Sender<inference_api::Feed>,
    answers: Streaming<inference_api::Next>,
    timeout: Option<Duration>,
    runtime: Runtime,
    /// What the model is, as the seat's open answered.
    pub vocabulary: inference_api::Vocabulary,
}

impl Seat {
    /// Does `what`, with `count` of the likeliest (0 for 64), every logit if
    /// `all`, and `sum` at `temperature`, and gives the answer.
    pub fn send(
        &mut self,
        what: inference_api::feed::What,
        count: u32,
        all: bool,
        temperature: f32,
    ) -> Result<inference_api::Next> {
        let feed = inference_api::Feed {
            what: Some(what),
            count,
            all,
            temperature,
        };
        self.runtime
            .block_on(self.feeds.send(feed))
            .map_err(|_| Error::Io(io::Error::other("the seat has closed")))?;
        match block_within(&self.runtime, self.timeout, self.answers.message())?? {
            Some(next) => Ok(next),
            None => Err(Error::Io(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "the node closed the seat",
            ))),
        }
    }

    /// Feeds `ids` at `position`, and gives the `count` likeliest next
    /// tokens.
    pub fn feed(&mut self, position: u32, ids: &[u32], count: u32) -> Result<inference_api::Next> {
        let tokens = inference_api::Tokens {
            position,
            ids: ids.to_vec(),
        };
        self.send(inference_api::feed::What::Tokens(tokens), count, false, 0.0)
    }

    /// `parts`, each `(text, plain)`, as the model's tokens, feeding
    /// nothing.
    pub fn encode(&mut self, parts: &[(&str, bool)]) -> Result<Vec<u32>> {
        let parts = parts
            .iter()
            .map(|&(text, plain)| inference_api::Part {
                text: text.to_owned(),
                plain: Some(plain),
            })
            .collect();
        let next = self.send(
            inference_api::feed::What::Encode(inference_api::Parts { parts }),
            0,
            false,
            0.0,
        )?;
        Ok(next.tokens)
    }
}

/// The node's log lines, as they come.
pub struct Logs {
    entries: Streaming<node_api::LogEntry>,
    timeout: Option<Duration>,
    runtime: Runtime,
}

impl Logs {
    /// The next line, or `None` once the node has sent all it will.
    pub fn next_entry(&mut self) -> io::Result<Option<journal::Entry>> {
        let next = block_within(&self.runtime, self.timeout, self.entries.message())?;
        Ok(next.map_err(|status| failed(&status))?.map(from_api))
    }
}

fn from_api(entry: node_api::LogEntry) -> journal::Entry {
    journal::Entry {
        stream: match entry.stream() {
            node_api::Stream::Stdout => journal::Stream::Out,
            node_api::Stream::Stderr => journal::Stream::Err,
        },
        program: entry.program,
        time: Duration::from_micros(entry.time),
        facility: entry
            .facility
            .and_then(|facility| u8::try_from(facility).ok()),
        text: entry.text,
    }
}

/// A channel to the store's Unix socket at `path`, for callers that speak
/// gRPC themselves, such as `apid`.
pub async fn channel(path: PathBuf) -> io::Result<Channel> {
    // The URI is required and unused: every connection goes to `path`.
    Endpoint::from_static("http://store")
        .connect_with_connector(tower::service_fn(move |_: Uri| {
            let path = path.clone();
            async move {
                Ok::<_, io::Error>(TokioIo::new(
                    tokio::net::UnixStream::connect(path).await?,
                ))
            }
        }))
        .await
        .map_err(|err| {
            // A missing or refusing socket keeps its kind, so callers can
            // wait for the store to come up.
            match std::error::Error::source(&err).and_then(|e| e.downcast_ref::<io::Error>()) {
                Some(io) => io::Error::new(io.kind(), err.to_string()),
                None => io::Error::other(err),
            }
        })
}

/// A channel through `endpoint` once it can be reached. A connection that
/// is refused, reset or closed means the other side isn't up yet, as a
/// node isn't while it boots, so it's tried again, more slowly each time,
/// with no end of its own: the caller's timeout gives that. Anything
/// else, such as a certificate the other side refused, is the answer.
async fn ready<F, E, T>(mut connect: impl FnMut() -> F) -> io::Result<T>
where
    F: Future<Output = std::result::Result<T, E>>,
    E: std::error::Error + 'static,
{
    let mut delay = Duration::from_millis(100);
    loop {
        match connect().await {
            Ok(channel) => return Ok(channel),
            Err(err) if not_up(&err) => {
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(Duration::from_secs(1));
            }
            Err(err) => return Err(io::Error::other(describe(&err))),
        }
    }
}

/// Whether `err` says the other side isn't up yet.
fn not_up(err: &(dyn std::error::Error + 'static)) -> bool {
    use io::ErrorKind::{
        BrokenPipe, ConnectionAborted, ConnectionRefused, ConnectionReset, UnexpectedEof,
    };
    let mut cause = Some(err);
    while let Some(err) = cause {
        if let Some(io) = err.downcast_ref::<io::Error>() {
            return matches!(
                io.kind(),
                ConnectionRefused
                    | ConnectionReset
                    | ConnectionAborted
                    | BrokenPipe
                    | UnexpectedEof
            );
        }
        cause = err.source();
    }
    false
}

/// `err` with what caused it, which tonic keeps out of its own message,
/// such as a certificate the node refused.
fn describe(err: &dyn std::error::Error) -> String {
    let mut text = err.to_string();
    let mut source = err.source();
    while let Some(cause) = source {
        text.push_str(&format!(": {cause}"));
        source = cause.source();
    }
    text
}

fn block_within<T>(
    runtime: &Runtime,
    timeout: Option<Duration>,
    future: impl Future<Output = T>,
) -> io::Result<T> {
    match timeout {
        None => Ok(runtime.block_on(future)),
        Some(timeout) => runtime
            // The timer is made inside the runtime, which drives it.
            .block_on(async { tokio::time::timeout(timeout, future).await })
            .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "no answer in time")),
    }
}

fn finalizer(record: &Record, name: &str) -> store_api::FinalizerRequest {
    store_api::FinalizerRequest {
        key: Some(record.key.clone().into()),
        name: name.to_owned(),
        version: record.version,
    }
}

/// A status that isn't one of the store's refusals, as an I/O error: the
/// connection or the call failed.
fn failed(status: &Status) -> io::Error {
    use tonic::Code;
    let kind = match status.code() {
        Code::Unavailable => io::ErrorKind::ConnectionAborted,
        Code::DeadlineExceeded => io::ErrorKind::TimedOut,
        Code::PermissionDenied | Code::Unauthenticated => io::ErrorKind::PermissionDenied,
        Code::InvalidArgument => io::ErrorKind::InvalidData,
        // A call the node doesn't have, as an older release's: a client can
        // tell it from a failure, and fall back to what that release has.
        Code::Unimplemented => io::ErrorKind::Unsupported,
        _ => io::ErrorKind::Other,
    };
    // A status can come with no message, as one for a call the other side
    // doesn't have does: say what its code means instead.
    let message = match (status.message(), status.code()) {
        ("", Code::Unimplemented) => {
            "the node doesn't have this call: it runs an older release, so upgrade it".to_owned()
        }
        ("", Code::Unavailable) => "the node can't be reached".to_owned(),
        ("", code) => format!("the call failed: {code}"),
        (message, _) => message.to_owned(),
    };
    io::Error::new(kind, message)
}

fn into_io(err: Error) -> io::Error {
    match err {
        Error::Io(err) => err,
        Error::Store(err) => io::Error::other(err),
    }
}

/// The held file named `sha256`, a record of `held`.
fn held_file(held: &Collection, sha256: &[u8; 32]) -> holder_api::File {
    holder_api::File {
        namespace: held.namespace().to_owned(),
        r#type: held.r#type.clone(),
        sha256: sha256.to_vec(),
        // api names the member, whatever is sent.
        member: String::new(),
        weight: 0,
    }
}

/// Metadata stamped on every call to the store's service.
#[derive(Clone, Default)]
pub struct Stamp(Arc<Mutex<Vec<(&'static str, String)>>>);

impl Stamp {
    fn attach(
        &self,
        metadata: &mut tonic::metadata::MetadataMap,
    ) -> std::result::Result<(), Status> {
        for (name, value) in self.0.lock().unwrap_or_else(|p| p.into_inner()).iter() {
            let value = value
                .parse()
                .map_err(|_| Status::invalid_argument("invalid delegation metadata"))?;
            metadata.insert(*name, value);
        }
        Ok(())
    }
}

impl tonic::service::Interceptor for Stamp {
    fn call(
        &mut self,
        mut request: tonic::Request<()>,
    ) -> std::result::Result<tonic::Request<()>, Status> {
        self.attach(request.metadata_mut())?;
        Ok(request)
    }
}
