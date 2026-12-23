// SPDX-License-Identifier: MPL-2.0

//! The API server.
//!
//! It serves the store's gRPC services (`store::api`) on `store::API_PORT`
//! and passes each call it allows to `stored` on the store's socket: reads,
//! watches and conditions, config apply and read, and reboot, shutdown and
//! upgrade, which change the node's power and version, not its state. It
//! passes `inference.v1.Inference` to the inference plugin's socket, as it
//! came: running a model changes no state either. It
//! refuses everything that writes directly, opening a writer included: off
//! the node, desired state changes only through config.
//!
//! It serves only TLS, as the node, with the certificate the organization's
//! node CA signed at install, and only to clients that show a certificate
//! its access CA signed, which it knows from the trust anchors stamped
//! into its image: see `keys`. Each call needs its permission
//! in that certificate, letters and a reach (`pki::may`): the store checks
//! r on each type it reads, w on each config document and x on each intent,
//! as the certificate carries them. The same store checks edit scope,
//! logs (`r:node.Log`), attestation (`r:node.Attestation`) and upgrades
//! (`x:boot.Upgrade`) for local and remote callers. Inference runs on a
//! separate socket, so the API checks `x:inference.Generation` for decoding
//! and `x:inference.Embedding` for embedding here.
//! Other nodes, whose certificates the node CA signed, may only ask it to
//! attest, as members of its cluster do, and, once this node has appraised
//! them as affirming members, for the files it holds: see `held`. It takes each session itself
//! (`store::tls::sessions`), so each call knows its client and the
//! session's exporter value, which an attestation is quoted over.
//!
//! A node with no identity and no applied config is in install mode, and
//! api serves the install alone, as a temporary certificate: see
//! `install`.

mod held;
mod install;
mod keys;
mod members;

use std::{
    path::PathBuf,
    pin::Pin,
    process,
    sync::{Arc, Mutex},
    time::Duration,
};

use config::schema::{Described, Nature, Observed, Shape};
use store::tls::Peer;
use store::{
    API_PORT, INFERENCE_SOCKET, SOCKET,
    api::{
        MAX_MESSAGE,
        config::{self as config_api, config_client::ConfigClient, config_server::ConfigServer},
        denied,
        holder::holder_server::HolderServer,
        inference::{
            self as inference_api, inference_client::InferenceClient,
            inference_server::InferenceServer,
        },
        node::{self as node_api, node_client::NodeClient, node_server::NodeServer},
        store::{self as store_api, store_client::StoreClient, store_server::StoreServer},
    },
    client,
};
use tokio_stream::StreamExt;
use tonic::{Request, Response, Status, Streaming, transport::Channel};

/// Why break-glass recovery is refused off the node.
const CONSOLE_ONLY: &str = "recovery is only at the node's console";

/// Why a direct write is refused.
const CONFIG_ONLY: &str = "the API changes the node only through config apply";
/// Why a sensitive read is refused here.
const SENSITIVE: &str =
    "a sensitive value is read only by its owner, on the node; every read through the API masks it";

fn main() {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(err) => {
            println!("api: starting failed: {err}");
            process::exit(1)
        }
    };
    let anchors = match keys::anchors() {
        Ok(anchors) => anchors,
        Err(err) => {
            println!("api: {err}");
            process::exit(1)
        }
    };
    let node = match keys::load() {
        Ok(node) => node,
        // Nothing installed, and no config: waiting to be installed.
        Err(err) if install::waiting() => {
            println!("api: {err}");
            if let Err(err) = runtime.block_on(install::serve()) {
                println!("api: {err}");
            }
            process::exit(1)
        }
        Err(err) => {
            println!("api: {err}");
            process::exit(1)
        }
    };
    if let Err(err) = runtime.block_on(serve(node, anchors)) {
        println!("api: {err}");
        process::exit(1)
    }
}

async fn serve(node: pki::Node, anchors: pki::Anchors) -> Result<(), String> {
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", API_PORT))
        .await
        .map_err(|err| format!("listening on port {API_PORT} failed: {err}"))?;
    let revoked = revocations();
    members::follow();
    let sessions = store::tls::sessions(
        listener,
        &node.server,
        &node.server_key,
        &anchors.access,
        anchors.node.as_deref(),
        Arc::new(move |certificate: &[u8]| {
            serial(certificate).is_some_and(|serial| {
                revoked
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .contains(&serial)
            })
        }),
    )
    .map_err(|err| format!("setting up TLS: {err}"))?;
    // stored may not be up yet.
    let channel = loop {
        match client::channel(PathBuf::from(SOCKET)).await {
            Ok(channel) => break channel,
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    };
    let relay = Relay {
        store: StoreClient::new(channel.clone())
            .max_decoding_message_size(MAX_MESSAGE)
            .max_encoding_message_size(MAX_MESSAGE),
        config: ConfigClient::new(channel.clone()),
        node: NodeClient::new(channel),
    };

    // Exercise the same channel that carries management reads. Merely
    // starting a process or binding a socket cannot witness this exchange.
    relay
        .store
        .clone()
        .conditions(store_api::ConditionsRequest {
            namespace: Some("node".into()),
        })
        .await
        .map_err(|err| format!("checking the management connection: {err}"))?;
    println!("api: serving the API on port {API_PORT}, to clients the access CA signed");
    store::tls::server()
        .add_service(
            StoreServer::new(relay.clone())
                .max_decoding_message_size(MAX_MESSAGE)
                .max_encoding_message_size(MAX_MESSAGE),
        )
        .add_service(ConfigServer::new(relay.clone()))
        .add_service(
            HolderServer::new(held::Held {
                store: relay.store.clone(),
            })
            .max_decoding_message_size(MAX_MESSAGE)
            .max_encoding_message_size(MAX_MESSAGE),
        )
        .add_service(NodeServer::new(relay))
        .add_service(InferenceServer::new(Inference {
            grants: Grants::start().await?,
        }))
        .serve_with_incoming(sessions)
        .await
        .map_err(|err| format!("serving on port {API_PORT} failed: {err}"))
}

/// Each allowed call, passed on to `stored` as it came.
#[derive(Clone)]
struct Relay {
    store: StoreClient<Channel>,
    config: ConfigClient<Channel>,
    node: NodeClient<Channel>,
}

type Answer<T> = Result<Response<T>, Status>;

#[tonic::async_trait]
impl store_api::store_server::Store for Relay {
    type OpenStream = Streaming<store_api::Writer>;
    type WatchStream = Streaming<store_api::Event>;
    type WatchAllStream = Streaming<store_api::Event>;

    async fn get(&self, mut request: Request<store_api::Key>) -> Answer<store_api::Found> {
        // The store checks r on each type, as the certificate carries it.
        forward_read(&mut request)?;
        self.store.clone().get(request).await
    }

    type ArchiveStream = Streaming<store_api::ArchiveDemand>;
    async fn archive(
        &self,
        _: Request<Streaming<store_api::ArchivePart>>,
    ) -> Answer<Self::ArchiveStream> {
        Err(Status::permission_denied("local history owner only"))
    }

    async fn read_retained(
        &self,
        mut request: Request<store_api::SearchHit>,
    ) -> Answer<store_api::RetainedValue> {
        forward_read(&mut request)?;
        self.store.clone().read_retained(request).await
    }

    async fn index_cache(
        &self,
        _: Request<store_api::CacheRequest>,
    ) -> Answer<store_api::CachePage> {
        Err(Status::permission_denied("local history owner only"))
    }

    async fn recall(
        &self,
        mut request: Request<store_api::RecallRequest>,
    ) -> Answer<store_api::RecallPage> {
        forward_read(&mut request)?;
        self.store.clone().recall(request).await
    }

    async fn search(
        &self,
        mut request: Request<store_api::SearchRequest>,
    ) -> Answer<store_api::SearchPage> {
        forward_read(&mut request)?;
        self.store.clone().search(request).await
    }

    async fn navigate(
        &self,
        mut request: Request<store_api::Navigation>,
    ) -> Answer<store_api::NavigationPage> {
        forward_read(&mut request)?;
        self.store.clone().navigate(request).await
    }

    async fn report(
        &self,
        mut request: Request<store_api::Reservation>,
    ) -> Answer<store_api::Found> {
        forward_read(&mut request)?;
        self.store.clone().report(request).await
    }

    async fn outcome(
        &self,
        mut request: Request<store_api::Reservation>,
    ) -> Answer<store_api::Observation> {
        forward_read(&mut request)?;
        self.store.clone().outcome(request).await
    }

    /// A secret goes to a client whose certificate holds the permission
    /// its type names, which stored checks: apid tells it what the
    /// certificate permits, over anything the client sent.
    async fn fetch(&self, mut request: Request<store_api::Key>) -> Answer<store_api::Found> {
        forward_read(&mut request)?;
        self.store.clone().fetch(request).await
    }

    async fn list(
        &self,
        mut request: Request<store_api::ListRequest>,
    ) -> Answer<store_api::Listed> {
        forward_read(&mut request)?;
        self.store.clone().list(request).await
    }

    async fn types(
        &self,
        mut request: Request<store_api::TypesRequest>,
    ) -> Answer<store_api::TypeCounts> {
        forward_read(&mut request)?;
        self.store.clone().types(request).await
    }

    async fn watch(
        &self,
        mut request: Request<store_api::Collection>,
    ) -> Answer<Self::WatchStream> {
        forward_read(&mut request)?;
        self.store.clone().watch(request).await
    }

    async fn watch_all(
        &self,
        mut request: Request<store_api::WatchAllRequest>,
    ) -> Answer<Self::WatchAllStream> {
        forward_read(&mut request)?;
        self.store.clone().watch_all(request).await
    }

    async fn conditions(
        &self,
        mut request: Request<store_api::ConditionsRequest>,
    ) -> Answer<store_api::ConditionList> {
        forward_read(&mut request)?;
        self.store.clone().conditions(request).await
    }

    async fn open(&self, _: Request<store_api::OpenRequest>) -> Answer<Self::OpenStream> {
        Err(denied(CONFIG_ONLY))
    }

    // A sensitive value is its owner's on the node alone: over the API,
    // every read masks it.
    async fn get_sensitive(&self, _: Request<store_api::Key>) -> Answer<store_api::Found> {
        Err(denied(SENSITIVE))
    }

    async fn list_sensitive(&self, _: Request<store_api::Collection>) -> Answer<store_api::Listed> {
        Err(denied(SENSITIVE))
    }

    async fn claim(&self, _: Request<store_api::ClaimRequest>) -> Answer<store_api::Done> {
        Err(denied(CONFIG_ONLY))
    }

    async fn restore(&self, _: Request<store_api::Listed>) -> Answer<store_api::Done> {
        Err(denied(CONFIG_ONLY))
    }

    async fn create(&self, _: Request<store_api::CreateRequest>) -> Answer<store_api::Record> {
        Err(denied(CONFIG_ONLY))
    }

    async fn update(&self, _: Request<store_api::UpdateRequest>) -> Answer<store_api::Record> {
        Err(denied(CONFIG_ONLY))
    }

    async fn delete(&self, _: Request<store_api::DeleteRequest>) -> Answer<store_api::Done> {
        Err(denied(CONFIG_ONLY))
    }

    async fn add_finalizer(
        &self,
        _: Request<store_api::FinalizerRequest>,
    ) -> Answer<store_api::Done> {
        Err(denied(CONFIG_ONLY))
    }

    async fn remove_finalizer(
        &self,
        _: Request<store_api::FinalizerRequest>,
    ) -> Answer<store_api::Done> {
        Err(denied(CONFIG_ONLY))
    }

    async fn set_condition(
        &self,
        _: Request<store_api::SetConditionRequest>,
    ) -> Answer<store_api::Condition> {
        Err(denied(CONFIG_ONLY))
    }

    async fn describe(&self, _: Request<store_api::DescribeRequest>) -> Answer<store_api::Done> {
        Err(denied(CONFIG_ONLY))
    }
}

#[tonic::async_trait]
impl config_api::config_server::Config for Relay {
    /// The intake judges what each document needs: `apply` for config, an
    /// action's own permission for an action. apid tells it what the
    /// client's certificate permits, and whom it names, over anything the
    /// client sent.
    async fn apply(
        &self,
        mut request: Request<config_api::ApplyRequest>,
    ) -> Answer<config_api::Applied> {
        let permitted = permissions(&request).join(",");
        let requester = requester(&request);
        for (name, value) in [
            (store::server::PERMISSIONS, permitted),
            (store::server::REQUESTER, requester),
        ] {
            let value = value
                .parse()
                .map_err(|_| Status::invalid_argument("a certificate's name isn't text"))?;
            request.metadata_mut().insert(name, value);
        }
        // From another node: the member it is, which the intake holds to
        // a courier's permission, over anything the client sent.
        request.metadata_mut().remove(store::server::MEMBER);
        if let Some(peer) = request.extensions().get::<Peer>()
            && peer.node
            && let Some(member) = members::of(&peer.certificate)
        {
            let value = member
                .name
                .parse()
                .map_err(|_| Status::invalid_argument("a member's name isn't text"))?;
            request.metadata_mut().insert(store::server::MEMBER, value);
        }
        self.config.clone().apply(request).await
    }

    /// The kept config is config's own to put back, at boot: never over
    /// the API.
    async fn restore(&self, _: Request<config_api::KeptApplies>) -> Answer<config_api::Applied> {
        Err(denied("only config puts back the kept config, on the node"))
    }

    /// The config, as it would be edited: with `read`, or for one
    /// namespace with any apply scope in it, all of it with bare `apply`
    /// (`pki::may_read_config`).
    async fn read(
        &self,
        mut request: Request<config_api::ReadRequest>,
    ) -> Answer<config_api::Documents> {
        forward_read(&mut request)?;
        self.config.clone().read(request).await
    }
}

#[tonic::async_trait]
impl node_api::node_server::Node for Relay {
    type LogsStream = Streaming<node_api::LogEntry>;

    async fn recover(&self, _: Request<node_api::Phrase>) -> Answer<node_api::Done> {
        Err(denied(CONSOLE_ONLY))
    }

    /// Open to the clients who may read, and to other nodes: their cluster
    /// appraises this one. The quote is over this session's exporter
    /// value, which api puts in, whatever the client sent.
    async fn attest(
        &self,
        mut request: Request<node_api::AttestRequest>,
    ) -> Answer<node_api::Attestation> {
        let peer = request
            .extensions()
            .get::<Peer>()
            .cloned()
            .ok_or_else(|| Status::internal("a call with no session"))?;
        if peer.node {
            // Nodes need a quote before they can appraise one another.
            // This session proves only that read. A program carried by
            // the node remains bound to its declaration as well.
            let program = store::carry::restriction(&request);
            store::server::forward_read(
                &mut request,
                &["r:node.Attestation".to_owned()],
                program.as_deref(),
            )?;
            forward_identity(&mut request)?;
        } else {
            forward_read(&mut request)?;
        }
        request.get_mut().exporter = peer.exporter.to_vec();
        self.node.clone().attest(request).await
    }

    async fn logs(&self, mut request: Request<node_api::LogsRequest>) -> Answer<Self::LogsStream> {
        forward_read(&mut request)?;
        self.node.clone().logs(request).await
    }

    /// Only in install mode: see `install`.
    async fn install(&self, _: Request<Streaming<node_api::Chunk>>) -> Answer<node_api::Done> {
        Err(denied("this node is installed: send it an upgrade"))
    }

    async fn upgrade(
        &self,
        mut request: Request<Streaming<node_api::Chunk>>,
    ) -> Answer<node_api::Done> {
        forward_read(&mut request)?;
        // A failed stream ends here. The receiver requires the sender's
        // explicit final chunk even when the last part arrived whole.
        let request = request.map(|chunks| chunks.map_while(Result::ok));
        self.node.clone().upgrade(request).await
    }
}

/// Running models through the inference plugin's socket. Each operation
/// checks the caller's permission here and again on that socket.
struct Inference {
    grants: Grants,
}

/// A stream of answers, which holds the call's grant until it ends.
type Answers<T> = Pin<Box<dyn tokio_stream::Stream<Item = Result<T, Status>> + Send>>;

#[tonic::async_trait]
impl inference_api::inference_server::Inference for Inference {
    type GenerateStream = Answers<inference_api::Token>;
    type ChatStream = Answers<inference_api::Reply>;
    type SeatStream = Answers<inference_api::Next>;

    async fn embed(
        &self,
        mut request: Request<inference_api::EmbedRequest>,
    ) -> Answer<inference_api::Embedding> {
        permit(&request, 'x', inference_api::EMBEDDING, pki::Class::Intent)?;
        request
            .get_ref()
            .validate()
            .map_err(Status::invalid_argument)?;
        forward_permissions(&mut request)?;
        let _grant = self.grants.issue(&mut request).await?;
        InferenceClient::new(plugin().await?).embed(request).await
    }

    async fn seat(
        &self,
        mut request: Request<Streaming<inference_api::Feed>>,
    ) -> Result<Response<Self::SeatStream>, Status> {
        permit(&request, 'x', inference_api::GENERATION, pki::Class::Intent)?;
        forward_permissions(&mut request)?;
        let grant = self.grants.issue(&mut request).await?;
        let channel = plugin().await?;
        let request = request.map(|feeds| feeds.map_while(Result::ok));
        let answers = InferenceClient::new(channel)
            .max_decoding_message_size(store::api::MAX_MESSAGE)
            .max_encoding_message_size(store::api::MAX_MESSAGE)
            .seat(request)
            .await?
            .into_inner();
        Ok(Response::new(held(answers, grant)))
    }

    async fn chat(
        &self,
        mut request: Request<Streaming<inference_api::Turn>>,
    ) -> Result<Response<Self::ChatStream>, Status> {
        permit(&request, 'x', inference_api::GENERATION, pki::Class::Intent)?;
        forward_permissions(&mut request)?;
        let grant = self.grants.issue(&mut request).await?;
        let channel = plugin().await?;
        let request = request.map(|turns| turns.map_while(Result::ok));
        let answers = InferenceClient::new(channel)
            .max_decoding_message_size(store::api::MAX_MESSAGE)
            .max_encoding_message_size(store::api::MAX_MESSAGE)
            .chat(request)
            .await?
            .into_inner();
        Ok(Response::new(held(answers, grant)))
    }

    async fn generate(
        &self,
        mut request: Request<inference_api::GenerateRequest>,
    ) -> Result<Response<Self::GenerateStream>, Status> {
        permit(&request, 'x', inference_api::GENERATION, pki::Class::Intent)?;
        forward_permissions(&mut request)?;
        let grant = self.grants.issue(&mut request).await?;
        let channel = plugin().await?;
        let answers = InferenceClient::new(channel)
            .max_decoding_message_size(store::api::MAX_MESSAGE)
            .max_encoding_message_size(store::api::MAX_MESSAGE)
            .generate(request)
            .await?
            .into_inner();
        Ok(Response::new(held(answers, grant)))
    }
}

/// `answers`, keeping `grant` until the stream ends or the client goes.
fn held<T: Send + 'static>(answers: Streaming<T>, grant: Grant) -> Answers<T> {
    Box::pin(answers.map(move |answer| {
        let _held = &grant;
        answer
    }))
}

/// apid's grants (`store::server::GRANT`): for each chat or generation, a
/// record of who the client is and what its certificate permits, which an
/// agent acting for the client names, so it can't claim anyone else's
/// permissions. apid alone writes them, and each goes when its call ends.
#[derive(Clone)]
struct Grants(Arc<Mutex<client::Client>>);

/// One call's grant: removed when dropped.
struct Grant {
    grants: Grants,
    key: store::Key,
}

/// A call's grant, and each field it holds.
const GRANT: Described = Described::new(
    "api.Grant.v1.state",
    "a call through the API that's under way: who made it, and what their certificate lets them do",
    &[
        Observed {
            name: "requester",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "who made the call, as their certificate names them",
        },
        Observed {
            name: "permissions",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "what their certificate lets them do, separated by commas",
        },
    ],
);

/// The api namespace, as it says what it is.
pub(crate) const API: config::schema::Namespace = config::schema::Namespace::new(
    "api",
    "the API's own records: a grant for each call it carries, and while the node waits to be installed, what that install shows",
);

const CONNECTED: config::schema::Condition = config::schema::Condition::new(
    "connected",
    "the API bound its listener, prepared TLS and completed a local store read at startup",
);

impl Grants {
    /// Claims the grants' type and removes any a stopped apid left.
    async fn start() -> Result<Self, String> {
        tokio::task::spawn_blocking(|| {
            let mut store = client::Client::connect_waiting(SOCKET, Duration::from_secs(30))
                .map_err(|err| format!("reaching the store for grants: {err}"))?;
            let grants = store::Collection::of(store::server::GRANT);
            // Unmarked: each lives only as long as its call, so a known-good
            // mark, and an agent comparing the node with one, leave them out.
            store
                .claim_unmarked_described(
                    std::slice::from_ref(&grants),
                    &format!("reference: no\n{}", GRANT.published(&[], &[])),
                )
                .map_err(|err| format!("claiming {}: {err}", store::server::GRANT))?;
            API.describe(&mut store, &[CONNECTED])
                .map_err(|err| format!("describing api: {err}"))?;
            store
                .set_condition("api", CONNECTED.name(), true, "")
                .map_err(|err| format!("reporting the management connection: {err}"))?;
            for left in store.list(&grants).unwrap_or_default() {
                let _ = store.delete(&left.key, left.version);
            }
            Ok(Self(Arc::new(Mutex::new(store))))
        })
        .await
        .map_err(|err| err.to_string())?
    }

    /// Writes a grant for `request`'s client, and tells inference its ID.
    async fn issue<T>(&self, request: &mut Request<T>) -> Result<Grant, Status> {
        let requester = requester(request);
        let spec = GRANT.write_fields(&[
            (config::field!(GRANT, "requester"), requester),
            (
                config::field!(GRANT, "permissions"),
                permissions(request).join(","),
            ),
        ]);
        let id = random_id().map_err(|err| Status::internal(format!("a grant's ID: {err}")))?;
        let key = store::Key::of(store::server::GRANT, &id);
        let grants = self.clone();
        let written = key.clone();
        tokio::task::spawn_blocking(move || {
            let mut store = grants.0.lock().unwrap_or_else(|p| p.into_inner());
            store.create(written, spec).map(drop)
        })
        .await
        .map_err(|err| Status::internal(err.to_string()))?
        .map_err(|err| Status::internal(format!("writing the call's grant: {err}")))?;
        let value = id
            .parse()
            .map_err(|_| Status::internal("a grant's ID isn't text"))?;
        request
            .metadata_mut()
            .insert(store::server::GRANT_ID, value);
        Ok(Grant {
            grants: self.clone(),
            key,
        })
    }
}

impl Drop for Grant {
    fn drop(&mut self) {
        let (grants, key) = (self.grants.clone(), self.key.clone());
        std::thread::spawn(move || {
            let mut store = grants.0.lock().unwrap_or_else(|p| p.into_inner());
            if let Ok(Some(grant)) = store.get(&key) {
                let _ = store.delete(&key, grant.version);
            }
        });
    }
}

/// The serials the organization revoked (`trust.Revocation.v1.configuration`), kept up
/// to date as config changes, which the API refuses clients by.
fn revocations() -> Arc<Mutex<std::collections::BTreeSet<String>>> {
    let revoked = Arc::new(Mutex::new(std::collections::BTreeSet::new()));
    let kept = Arc::clone(&revoked);
    std::thread::spawn(move || {
        let collection = store::Collection::of("trust.Revocation.v1.configuration");
        loop {
            let watched = client::Client::connect_waiting(SOCKET, Duration::from_secs(30))
                .and_then(|store| store.watch(&collection));
            let Ok(mut watch) = watched else {
                std::thread::sleep(Duration::from_secs(1));
                continue;
            };
            let mut all: std::collections::BTreeMap<String, String> = Default::default();
            while let Ok(event) = watch.next_event() {
                match event {
                    store::Event::Snapshot(records) => {
                        all = records
                            .into_iter()
                            .filter_map(|r| Some((r.key.id.clone(), serial_of(&r.spec)?)))
                            .collect();
                    }
                    store::Event::Created(r) | store::Event::Updated(r) => {
                        if let Some(serial) = serial_of(&r.spec) {
                            all.insert(r.key.id.clone(), serial);
                        }
                    }
                    store::Event::Deleted(r) => {
                        all.remove(&r.key.id);
                    }
                    _ => {}
                }
                *kept.lock().unwrap_or_else(|p| p.into_inner()) = all.values().cloned().collect();
            }
        }
    });
    revoked
}

/// A revocation's `serial:`.
fn serial_of(spec: &[u8]) -> Option<String> {
    String::from_utf8_lossy(spec)
        .lines()
        .find_map(|line| line.trim().strip_prefix("serial: ").map(str::to_owned))
}

/// A certificate's serial number, as lowercase hex.
fn serial(certificate: &[u8]) -> Option<String> {
    release::serial(certificate)
}

/// 16 random bytes, as hex: a grant's ID.
fn random_id() -> std::io::Result<String> {
    use std::io::Read;
    let mut bytes = [0u8; 16];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// A carried read is held to both original grants. Only the store knows
/// a record's class, including which schemas describe secrets.
fn forward_read<T>(request: &mut Request<T>) -> Result<(), Status> {
    let (granted, program) = authorities(request);
    store::server::forward_read(request, &granted, program.as_deref())?;
    forward_identity(request)
}

fn forward_permissions<T>(request: &mut Request<T>) -> Result<(), Status> {
    let granted = permissions(request);
    store::server::forward_read(request, &granted, None)?;
    forward_identity(request)
}

/// Overwrite a client's claims about its identity with the authenticated peer.
fn forward_identity<T>(request: &mut Request<T>) -> Result<(), Status> {
    let requester = requester(request);
    let peer = request.extensions().get::<Peer>();
    let serial = peer
        .and_then(|peer| release::serial(&peer.certificate))
        .unwrap_or_default();
    for (name, value) in [
        (store::server::REQUESTER, requester),
        (store::server::SERIAL, serial),
    ] {
        let value = value
            .parse()
            .map_err(|_| Status::invalid_argument("a permission or name isn't text"))?;
        request.metadata_mut().insert(name, value);
    }
    Ok(())
}

/// The overlap used for inference and configuration admission. For
/// observations and staging the store checks the original restrictions.
fn permissions<T>(request: &Request<T>) -> Vec<String> {
    let (granted, program) = authorities(request);
    match program {
        Some(program) => pki::intersect(&granted, &program),
        None => granted,
    }
}

/// A client's certificate, or a member's signed grant and any program
/// limit it carried. A member must still affirm and be free of quarantine.
fn authorities<T>(request: &Request<T>) -> (Vec<String>, Option<Vec<String>>) {
    let Some(peer) = request.extensions().get::<Peer>() else {
        return (Vec::new(), None);
    };
    if peer.node {
        let granted = members::of(&peer.certificate)
            .map(|member| member.permissions)
            .unwrap_or_default();
        // A call the member's carrier carried for one of its programs:
        // no more than that program's declaration permits, too. A
        // narrowing only, so the member's word is enough.
        return (granted, store::carry::restriction(request));
    }
    (pki::permissions(&peer.certificate), None)
}

/// What a member's carrier said of a call it carried, under `name`.
fn carried<T>(request: &Request<T>, name: &str) -> Option<String> {
    request
        .metadata()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned)
}

/// Who the client is, as a change records it: the name its certificate
/// gives, or for another node, the member its document names, and the
/// program on it its carrier carried the call for.
fn requester<T>(request: &Request<T>) -> String {
    match request.extensions().get::<Peer>() {
        Some(peer) if peer.node => {
            let member = members::of(&peer.certificate)
                .map(|member| format!("member {}", member.name))
                .unwrap_or_else(|| "a node that isn't a member".to_owned());
            match carried(request, store::carry::CARRIED_FOR) {
                // A name, and nothing that could pass for more of the line.
                Some(program) => {
                    let program: String = program
                        .chars()
                        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ' '))
                        .take(64)
                        .collect();
                    format!("{member}, for {program} on it")
                }
                None => member,
            }
        }
        Some(peer) => pki::name(&peer.certificate).unwrap_or_else(|| "a client".to_owned()),
        None => "a client".to_owned(),
    }
}

/// A call that isn't about a record checked as the type it names: `letter`
/// on `type`, of `class`, as the store checks records.
fn permit<T>(
    request: &Request<T>,
    letter: char,
    r#type: &str,
    class: pki::Class,
) -> Result<(), Status> {
    let held = permissions(request);
    if pki::may(&held, letter, r#type, class) {
        return Ok(());
    }
    let kind = store::names::qualified_kind(r#type);
    Err(Status::permission_denied(format!(
        "this call needs {letter}:{kind}: this client's certificate holds {}",
        if held.is_empty() {
            "nothing".to_owned()
        } else {
            held.join(", ")
        }
    )))
}

/// A channel to the inference plugin, which may not be up, or may restart:
/// made for each call.
async fn plugin() -> Result<Channel, Status> {
    client::channel(PathBuf::from(INFERENCE_SOCKET))
        .await
        .map_err(|err| Status::unavailable(format!("the inference plugin isn't serving: {err}")))
}
