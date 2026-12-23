// SPDX-License-Identifier: MPL-2.0

//! Install mode: a node with no identity and no applied config serves one
//! call, `Node.Install`, over TLS, so it can be installed from the
//! network (the Claude Doc "Install mode").
//!
//! With nothing installed there is no certificate a node CA signed, so api
//! makes a temporary key, in memory, and a certificate for it signed by
//! itself (`pki::install_certificate`), the one key a node makes of its own
//! (approved by the designer, 2026-12-13). It is never written and never
//! the node's identity, and it goes when api does. A person knows the node
//! by its code (`pki::code`), which api publishes as
//! `api.Install.v1.state/default` for the console to show, and ouro
//! shows from the certificate the node presents, for them to compare
//! before anything is sent. What an install carries is checked by its
//! signatures, against the anchors stamped into the image, before it's
//! written; so any client may send one, with no certificate of its own.

use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use aws_lc_rs::{
    digest,
    rand::{self, SystemRandom},
    signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair},
};
use config::schema::{Described, Nature, Observed, Shape};
use store::{
    API_PORT, Collection, Key, SOCKET,
    api::{
        denied,
        node::{self as node_api, node_client::NodeClient, node_server::NodeServer},
    },
    client,
};
use tokio_stream::StreamExt;
use tonic::{Request, Response, Status, Streaming, transport::Channel};

/// Where api says it is in install mode, with the code.
const INSTALL: &str = "api.Install.v1.state";

/// Why every call but the install is refused.
const INSTALL_ONLY: &str = "this node is in install mode: it takes only an install";

/// Whether the node is in install mode: the config program has looked and
/// says why there's no applied config (`config.Saved.v1.state/default`'s
/// `why=`). Watches for it to say, up to a minute.
pub fn waiting() -> bool {
    let Ok(mut store) = client::Client::connect_waiting(SOCKET, Duration::from_secs(30)) else {
        return false;
    };
    store.set_timeout(Some(Duration::from_secs(60)));
    let Ok(mut saved) = store.watch(&Collection::new("config", "config.Saved.v1.state")) else {
        return false;
    };
    loop {
        let records = match saved.next_event() {
            Ok(store::Event::Snapshot(records)) => records,
            Ok(store::Event::Created(record) | store::Event::Updated(record)) => vec![record],
            Ok(_) => continue,
            // No word in a minute, or the store went: not in install mode.
            Err(_) => return false,
        };
        if let Some(record) = records.iter().find(|record| record.key.id == "default") {
            return store::Read::of(&record.spec).get("why").is_some();
        }
    }
}

/// A temporary key and its certificate, both PEM, and the certificate's
/// code.
fn temporary() -> Result<(String, String, String), String> {
    let random = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &random)
        .map_err(|err| format!("making a key: {err}"))?;
    let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref())
        .map_err(|err| format!("reading the key: {err}"))?;
    let mut serial = [0; 16];
    rand::fill(&mut serial).map_err(|err| err.to_string())?;
    let tbs = pki::install_certificate(key.public_key().as_ref(), serial);
    let signature = key
        .sign(&random, &tbs)
        .map_err(|err| format!("signing the certificate: {err}"))?;
    let certificate = pki::signed(&tbs, signature.as_ref());
    let code = pki::code(&certificate, |bytes| {
        let mut hash = [0; 32];
        hash.copy_from_slice(digest::digest(&digest::SHA256, bytes).as_ref());
        hash
    });
    Ok((
        pki::der::pem("CERTIFICATE", &certificate),
        pki::der::pem("PRIVATE KEY", pkcs8.as_ref()),
        code,
    ))
}

/// Install mode's state, and each field it may hold.
const INSTALLING: Described = Described::new(
    "api.Install.v1.state",
    "install mode's temporary certificate, for a person to check before sending an install, and how much of one has come",
    &[
        Observed {
            name: "code",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the first 80 bits of the certificate's SHA-256, in four groups of four, which the console shows",
        },
        Observed {
            name: "received",
            shape: Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            nature: Nature::Fact,
            description: "how much of the install has come, in bytes",
        },
        Observed {
            name: "receiving",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the part of the install coming now",
        },
    ],
);

/// Publishes the code, for the console, and keeps the claim while api
/// runs; then, as an install comes, how much of it has (`received=`, in
/// bytes), which the console shows.
fn publish(code: &str) -> Result<client::Client, String> {
    let mut store = client::Client::connect_waiting(SOCKET, Duration::from_secs(30))
        .map_err(|err| format!("reaching the store: {err}"))?;
    store
        .claim_described(
            &[Collection::new("api", INSTALL)],
            &INSTALLING.published(&[], &[]),
        )
        .map_err(|err| format!("claiming {INSTALL}: {err}"))?;
    crate::API
        .describe(&mut store, &[])
        .map_err(|err| format!("describing api: {err}"))?;
    let spec = INSTALLING.write(
        &[(config::field!(INSTALLING, "code"), code.to_string())],
        "config/config.Saved.v1.state/default",
    );
    store
        .create(Key::new("api", INSTALL, "default"), spec)
        .map_err(|err| format!("publishing {INSTALL}: {err}"))?;
    Ok(store)
}

/// Serves the install alone, as the temporary certificate.
pub async fn serve() -> Result<(), String> {
    let (certificate, key, code) = temporary()?;
    let published = tokio::task::spawn_blocking({
        let code = code.clone();
        move || publish(&code)
    })
    .await
    .map_err(|err| err.to_string())??;
    let progress = Arc::new(Progress {
        store: Mutex::new(published),
        code: code.clone(),
        received: AtomicU64::new(0),
        receiving: std::sync::atomic::AtomicBool::new(false),
    });
    let listener = tokio::net::TcpListener::bind(("0.0.0.0", API_PORT))
        .await
        .map_err(|err| format!("listening on port {API_PORT} failed: {err}"))?;
    let sessions = store::tls::install_sessions(listener, &certificate, &key)
        .map_err(|err| format!("setting up TLS: {err}"))?;
    let channel = loop {
        match client::channel(PathBuf::from(SOCKET)).await {
            Ok(channel) => break channel,
            Err(_) => tokio::time::sleep(Duration::from_millis(100)).await,
        }
    };
    println!("api: install mode: serving only an install on port {API_PORT}; its code is {code}");
    store::tls::server()
        .add_service(NodeServer::new(InstallOnly {
            node: NodeClient::new(channel),
            progress,
        }))
        .serve_with_incoming(sessions)
        .await
        .map_err(|err| format!("serving on port {API_PORT} failed: {err}"))
}

/// The node service in install mode: the install, passed on to `stored`,
/// and nothing else.
struct InstallOnly {
    node: NodeClient<Channel>,
    progress: Arc<Progress>,
}

/// How much of an install has come, said in `api.Install.v1.state`.
struct Progress {
    store: Mutex<client::Client>,
    code: String,
    received: AtomicU64,
    /// Whether an install is coming in now.
    receiving: std::sync::atomic::AtomicBool,
}

/// How often the progress is said: every this many bytes.
const STEP: u64 = 8 << 20;

impl Progress {
    /// Counts `bytes` more, and says so each `STEP`, off the runtime.
    fn count(self: &Arc<Self>, bytes: u64) {
        let before = self.received.fetch_add(bytes, Ordering::Relaxed);
        if (before + bytes) / STEP != before / STEP {
            let progress = Arc::clone(self);
            tokio::task::spawn_blocking(move || progress.say());
        }
    }

    fn say(&self) {
        let received = self.received.load(Ordering::Relaxed);
        let receiving = self.receiving.load(Ordering::Relaxed);
        let spec = INSTALLING.write(
            &[
                (config::field!(INSTALLING, "code"), self.code.to_string()),
                (config::field!(INSTALLING, "received"), received.to_string()),
                (
                    config::field!(INSTALLING, "receiving"),
                    receiving.to_string(),
                ),
            ],
            "config/config.Saved.v1.state/default",
        );
        let key = Key::new("api", INSTALL, "default");
        let mut store = self.store.lock().unwrap_or_else(|p| p.into_inner());
        if let Ok(Some(old)) = store.get(&key) {
            let _ = store.update(&key, old.version, spec);
        }
    }
}

type Answer<T> = Result<Response<T>, Status>;

#[tonic::async_trait]
impl node_api::node_server::Node for InstallOnly {
    type LogsStream = Streaming<node_api::LogEntry>;

    async fn install(
        &self,
        request: Request<Streaming<node_api::Chunk>>,
    ) -> Answer<node_api::Done> {
        // A chunk that fails to arrive ends the image there; stored then
        // refuses it as shorter than it said.
        self.progress.received.store(0, Ordering::Relaxed);
        self.progress.receiving.store(true, Ordering::Relaxed);
        let progress = Arc::clone(&self.progress);
        let _ = tokio::task::spawn_blocking(move || progress.say()).await;
        let progress = Arc::clone(&self.progress);
        // Installation is authorized by this listener's active claim.
        // Never carry caller-supplied identity metadata onto the local socket.
        let request = Request::new(request.into_inner()).map(|chunks| {
            chunks.map_while(Result::ok).map(move |chunk| {
                progress.count(chunk.data.len() as u64);
                chunk
            })
        });
        let answer = self.node.clone().install(request).await;
        // The last of it, whatever became of it.
        self.progress.receiving.store(false, Ordering::Relaxed);
        let progress = Arc::clone(&self.progress);
        let _ = tokio::task::spawn_blocking(move || progress.say()).await;
        answer
    }

    async fn upgrade(&self, _: Request<Streaming<node_api::Chunk>>) -> Answer<node_api::Done> {
        Err(denied(INSTALL_ONLY))
    }

    async fn logs(&self, _: Request<node_api::LogsRequest>) -> Answer<Self::LogsStream> {
        Err(denied(INSTALL_ONLY))
    }

    async fn attest(&self, _: Request<node_api::AttestRequest>) -> Answer<node_api::Attestation> {
        Err(denied(INSTALL_ONLY))
    }

    async fn recover(&self, _: Request<node_api::Phrase>) -> Answer<node_api::Done> {
        Err(denied(INSTALL_ONLY))
    }
}
