// SPDX-License-Identifier: MPL-2.0

//! Serves a store over gRPC on a Unix socket: the services in [`api`];
//! for the inference plugin, `inference.v1.Inference` on its own; and for
//! trustd, `trust.v1.Trust`.

mod application;
pub use application::Application;
mod authority;
mod startup;
pub(crate) use startup::Peers;
pub use startup::{Production, Roles, Services};
pub(crate) mod archive;
pub(crate) mod disclosure;
mod operations;
use authority::Grant;
#[cfg(test)]
use disclosure::{unsourced, unsourced_condition};
pub use operations::{EditScope, direct_outputs};

use std::{
    io,
    os::unix::net::UnixListener,
    path::PathBuf,
    pin::Pin,
    sync::{Arc, mpsc},
    task::{Context, Poll},
    thread,
};

use tokio_stream::{Stream, wrappers::ReceiverStream, wrappers::UnixListenerStream};
use tonic::{Request, Response, Status, Streaming, transport::Server};

use crate::{
    Event, Store, Verdict, Writer,
    api::{
        self, MAX_MESSAGE, WRITER,
        config::{self as config_api, config_server::ConfigServer},
        denied,
        holder::{self as holder_api, holder_server::HolderServer},
        inference::{self as inference_api, inference_server::InferenceServer},
        node::{self as node_api, node_server::NodeServer},
        refusal,
        store::{self as store_api, store_server::StoreServer},
        trust::{self as trust_api, trust_server::TrustServer},
    },
};

/// How many events a watch's call holds for its reader, past the store's
/// own queue.
const WATCH_BUFFER: usize = 64;

/// Serves a single host user. The node uses [Production] instead.
pub fn serve(store: Arc<Store>, listener: UnixListener) -> io::Result<()> {
    serve_with_intake(store, listener, None)
}

/// What an apply was edited from: the config a client read, one
/// namespace's or all of it, as [`Intake::config`] gave it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Base {
    pub namespace: Option<String>,
    /// The parent's hash (`store::parent`).
    pub parent: String,
}

/// One apply config kept, as it was taken: its documents, what it was
/// edited from, and its signature.
#[derive(Clone)]
pub struct Kept {
    pub text: String,
    pub base: Option<Base>,
    pub signed: Option<Signed>,
}

/// A refusal cannot carry a reservation. Either affirmative state
/// can identify an admitted request. The intake retains any pending
/// publication independently of the connection sending the reply.
pub type Admission = protocol::client::submission::Decision<
    (Vec<Verdict>, Option<crate::request::Reservation>),
    Vec<Verdict>,
>;

/// What handles config for a store. The store itself knows nothing of
/// config; `stored` passes the `config` library's intake.
pub trait Intake: Send + Sync {
    /// Applies documents, given as text, for `caller`: config, if the
    /// applied config is still `base`, when there is one; or an intent.
    /// Returns whether they became active, and each one's verdict.
    fn apply(&self, text: &str, base: Option<&Base>, caller: &Caller) -> (bool, Vec<Verdict>);

    /// Carry the original evidence across the intake queue. A reporting
    /// hook can inspect the caller. An intake reserving work must consume
    /// the application and return that exact reservation.
    fn submit(&self, text: &str, base: Option<&Base>, application: Application) -> Admission {
        let (taken, verdicts) = self.apply(text, base, application.caller());
        if taken {
            Admission::Accepted((verdicts, None))
        } else {
            Admission::Refused(verdicts)
        }
    }

    /// Puts back the config kept across a reboot, in one step: `kept`, the
    /// applies config kept, in order, each with its parent and signature.
    /// Unless the intake says otherwise, each applied in turn.
    fn restore(&self, kept: &[Kept], caller: &Caller) -> (bool, Vec<Verdict>) {
        let mut verdicts = Vec::new();
        for apply in kept {
            let caller = Caller {
                signed: apply.signed.clone(),
                ..caller.clone()
            };
            let (taken, said) = self.apply(&apply.text, apply.base.as_ref(), &caller);
            verdicts.extend(said);
            if !taken {
                return (false, verdicts);
            }
        }
        (true, verdicts)
    }

    /// Render only the settings selected by the service. The authority
    /// check, settings and sensitive field masks share a single snapshot.
    fn config(&self, scope: EditScope<'_>) -> String;
}

/// Taking a new OS image to install. The store itself can't: `stored`
/// passes what stages it for the boot plugin.
pub trait Upgrade: Send + Sync {
    /// Starts receiving an image of `size` bytes, from the release
    /// `manifest`, which `signature` signs.
    fn begin(
        &self,
        release: Release,
    ) -> Result<Box<dyn Receiving<crate::upload::Published>>, String>;
}

/// Taking a whole node to install, in install mode: what `stored` passes
/// stages it for the install plugin.
pub trait Install: Send + Sync {
    /// Whether an install to `disk`, with `erase` as given, would be
    /// taken, before any of it is sent: refused as `begin` would refuse it;
    /// if so, what the node has that an install needs (`Done.answer`).
    fn check(&self, disk: &str, erase: bool) -> Result<String, String>;
    /// Starts receiving the image of `size` bytes, from the release
    /// `manifest`, which `signature` signs, with the node's `identity`, its
    /// first `config` and the `disk` to install it on, and `erase`, whether
    /// the person confirmed erasing a node already on it.
    fn begin(
        &self,
        release: Release,
        identity: &[u8],
        config: &[u8],
        disk: &str,
        state: Option<u64>,
        erase: bool,
    ) -> Result<Box<dyn Receiving>, String>;
}

/// What an install's or an upgrade's first chunk says of its release.
pub struct Release<'a> {
    pub size: u64,
    pub manifest: &'a [u8],
    pub signature: &'a [u8],
    /// The release key's certificate, in PEM, if the release carries it.
    pub certificate: Option<&'a [u8]>,
    /// A stamped release's stamp and db's signature over it.
    pub stamp: Option<(&'a [u8], &'a [u8])>,
}

/// An image being received.
pub trait Receiving<Completion = ()>: Send {
    /// The next part of the image.
    fn write(&mut self, chunk: &[u8]) -> Result<(), String>;
    /// What came so far is whole, and the extension `name` follows, `size`
    /// bytes of it, as it goes on an extensions partition: its EROFS image,
    /// padded to a 4096-byte block, then its dm-verity hash tree.
    fn extension(&mut self, name: &str, size: u64) -> Result<(), String> {
        let _ = (name, size);
        Err("this node takes no extensions with an upgrade".to_owned())
    }
    /// The image, and any extensions, are whole: hand them on to be
    /// installed.
    fn finish(self: Box<Self>) -> Result<Completion, String>;
}

/// What a store's node does beyond the store: config, power and upgrades,
/// which `stored` passes in.
#[derive(Clone, Default)]
pub struct Node {
    pub intake: Option<Arc<dyn Intake>>,
    pub upgrade: Option<Arc<dyn Upgrade>>,
    pub install: Option<Arc<dyn Install>>,
    /// Where the node's programs' logs are (`journal::DIR`), to answer
    /// `Node.Logs`.
    pub logs: Option<PathBuf>,
    pub attestor: Option<Arc<dyn Attestor>>,
    pub recovery: Option<Arc<dyn Recovery>>,
    /// The API's user, whose `permissions` metadata a fetch believes: apid
    /// names there what the client's certificate permits. Only the API
    /// can present those permissions to consume a waiting secret.
    pub api: Option<u32>,
    /// The console program's user, whose break-glass edits a signing node
    /// takes unsigned once recovery was opened.
    pub console: Option<u32>,
    /// Who may claim in each namespace, by user, as the signed image's
    /// plugin declarations say: a claim from anyone else, in a namespace
    /// declared or not, is refused. A private host may omit the table,
    /// as tests and the host do.
    pub owners: Option<std::collections::BTreeMap<String, Vec<u32>>>,
    /// Each type's one writer, as the declarations' `type=` lines say,
    /// by namespace and type: only it claims the type, and it reads what
    /// it writes. `None` with `owners`, as tests and the host do.
    pub writers: Option<std::collections::BTreeMap<(String, String), u32>>,
    /// Explicit authority to judge configuration in each exact namespace.
    pub judges: std::collections::BTreeMap<String, u32>,
    /// Signed user, program name and exact collection for cleanup.
    pub cleanup: std::collections::BTreeSet<(u32, String, String)>,
    /// What each user on the node may do, as its declaration's
    /// `permission=` lines say: a user declaring none, or not declared,
    /// may apply nothing. Only a single-user host can omit this table.
    pub permissions: Option<std::collections::BTreeMap<u32, Vec<String>>>,
    /// The users that may apply intents for their callers, with the
    /// callers' permissions (`delegate=yes`). `None` to let anyone, as
    /// tests and the host do.
    pub delegates: Option<std::collections::BTreeSet<u32>>,
    /// config's user, which alone puts back what the history kept
    /// (`Restore`).
    pub restorer: Option<u32>,
    /// Store program's declared identity and local encoder socket.
    pub indexing: Option<(u32, std::path::PathBuf)>,
}

/// The metadata apid sends a fetch or an apply with: the client's
/// permissions, comma separated.
pub const PERMISSIONS: &str = "permissions";
// A carried read keeps both authorities until the store knows the
// subject's class. A plain intersection alone cannot encode the
// distinction between a namespace read and a named secret read.
const MEMBER_READS: &str = "member-reads";
const PROGRAM_READS: &str = "program-reads";

/// Replace client-supplied authority on a read forwarded by apid. Leave
/// the ordinary grant empty on a carried call, so a missing half of the
/// pair cannot turn a restricted read into an unrestricted member read.
pub fn forward_read<T>(
    request: &mut Request<T>,
    granted: &[String],
    program: Option<&[String]>,
) -> Result<(), Status> {
    let metadata = request.metadata_mut();
    for name in [PERMISSIONS, MEMBER_READS, PROGRAM_READS] {
        metadata.remove(name);
    }
    let mut put = |name: &'static str, lines: &[String]| -> Result<(), Status> {
        if lines
            .iter()
            .any(|line| pki::letters_and_reach(line).is_err())
        {
            return Err(Status::invalid_argument("invalid read permission"));
        }
        metadata.insert(
            name,
            lines
                .join(",")
                .parse()
                .map_err(|_| Status::invalid_argument("a permission isn't text"))?,
        );
        Ok(())
    };
    match program {
        None => put(PERMISSIONS, granted),
        Some(program) => {
            put(PERMISSIONS, &[])?;
            put(MEMBER_READS, granted)?;
            put(PROGRAM_READS, program)
        }
    }
}

/// The metadata apid sends an apply with: who the client's certificate
/// names.
pub const REQUESTER: &str = "requester";
/// The metadata apid puts its client's certificate's serial number in, so
/// the store records the credentials the first time they're used.
pub const SERIAL: &str = "serial";
/// The metadata a delegate (`delegate=yes`) sends an apply for someone
/// else with: what vouches for them, never who they are or what they may
/// do, which the delegate can't say ([`OnBehalf`]).
pub const ON_BEHALF: &str = "on-behalf";
/// The address of the Agent document a delegate reads and acts as, a
/// config record: the store holds it to that document's own
/// `permissions` lines as well as its asker's.
pub const AGENT: &str = "agent";
/// The metadata apid sends inference a call with: the ID of the grant it
/// wrote for that call ([`GRANT`]), which a delegate acting for the caller
/// names.
pub const GRANT_ID: &str = "grant";

/// The metadata api sets on a call from another node, a member of this
/// node's cluster: its name, as its Member document gives it. Believed
/// only from api.
pub const MEMBER: &str = "member";
/// apid's grants, one a chat or generation while it runs, under a random
/// ID: `requester=` and `permissions=`, what the client's certificate
/// names and permits. apid alone writes them, and removes each when its
/// call ends.
pub const GRANT: &str = "api.Grant.v1.state";

/// What vouches for whom a delegate acts for: each is written by a part
/// the delegate isn't, so a delegate can name only someone who asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OnBehalf {
    /// A call through apid, by the grant apid wrote for it.
    Grant(String),
    /// An intent with a lifetime, such as an ask, whose requester and
    /// permissions the intake recorded in it.
    Intent(crate::Key),
    /// The node's own, with the delegate's declared permissions.
    Node,
    /// A signed config document of a namespace the delegate owns: only the
    /// intents its fields marked `grants` name, with `x` on each
    /// ([`crate::links::GRANTS`]).
    Document(crate::Key),
}

impl OnBehalf {
    /// As the metadata says it: `grant:<id>`, `intent:<address>` or `node`.
    pub fn text(&self) -> String {
        match self {
            Self::Grant(id) => format!("grant:{id}"),
            Self::Intent(key) => format!("intent:{key}"),
            Self::Node => "node".to_owned(),
            Self::Document(key) => format!("document:{key}"),
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        if text == "node" {
            return Some(Self::Node);
        }
        if let Some(id) = text.strip_prefix("grant:") {
            return Some(Self::Grant(id.to_owned()));
        }
        if let Some(address) = text.strip_prefix("document:") {
            return crate::links::key(address).map(Self::Document);
        }
        crate::links::key(text.strip_prefix("intent:")?).map(Self::Intent)
    }
}

/// The requester and permissions a grant or an intent records, as YAML:
/// `requester`, and `permissions`, a list, a comma text, or `all`. `None`
/// for permissions is all; a record without both vouches for no one.
pub(crate) fn vouched(spec: &[u8]) -> Option<(String, Option<Vec<String>>)> {
    let read = crate::Read::of(spec);
    let requester = read.get("requester")?.to_owned();
    let permissions = match read.value("permissions")? {
        yaml::Value::Scalar(all) if all == "all" => None,
        yaml::Value::Scalar(listed) => Some(
            listed
                .split(',')
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .collect(),
        ),
        yaml::Value::List(_) => Some(read.all("permissions").map(str::to_owned).collect()),
        yaml::Value::Map(_) => return None,
    };
    Some((requester, permissions))
}

/// Who applies: what they may do, `None` for all of it, and who they are,
/// as an intent records it; their user on the node, if they're on it; and
/// the apply's signature, if it was signed.
#[derive(Clone)]
pub struct Caller {
    pub permissions: Option<Vec<String>>,
    pub requester: String,
    pub user: Option<u32>,
    pub signed: Option<Signed>,
    /// Address of the record whose proposal it applies.
    pub memory: Option<String>,
    /// Whether it's the console program, whose break-glass recovery edits
    /// are the one config a signing node takes unsigned.
    pub console: bool,
    /// Whether a delegate applies it for someone else, which only an
    /// intent may be: config stays a person's, signed.
    pub on_behalf: bool,
    /// Whether it's config putting back what it kept, at boot: applies
    /// taken before, signed, which it can't have made itself.
    pub replays: bool,
    /// The only intent types it may apply, when it acts for a document.
    pub only: Option<Vec<String>>,
    /// The member of this node's cluster it comes from, as api says: a
    /// courier of envelopes, which the signer's permissions authorize.
    pub member: Option<String>,
}

/// An apply's signature, and the certificate whose key made it.
#[derive(Clone)]
pub struct Signed {
    pub signature: Vec<u8>,
    pub signer: String,
    /// An envelope's header, which the signature is over in place of the
    /// documents, the content it names by its SHA-256.
    pub envelope: Option<String>,
}

/// Break-glass recovery, which `stored` keeps with the TPM.
pub trait Recovery: Send + Sync {
    /// Checks `phrase`; if it's right, records its use and replaces it.
    fn recover(&self, phrase: &str) -> Result<(), String>;
}

/// Evidence of what the node runs, from its TPM. The store itself can't:
/// `stored` passes what reads the TPM and the logs.
pub trait Attestor: Send + Sync {
    /// A quote over `nonce` and `exporter`, the asking session's exporter
    /// value (`attest::qualifying`), and what goes with it.
    fn attest(&self, nonce: &[u8], exporter: &[u8]) -> Result<trust_api::Evidence, String>;
}

/// Like [`serve`], with `intake` answering apply requests. Without one, an
/// apply is denied. A store for one user, as on a host: its own user, who
/// made the socket, puts kept config back, as config does on a node.
pub fn serve_with_intake(
    store: Arc<Store>,
    listener: UnixListener,
    intake: Option<Arc<dyn Intake>>,
) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let restorer = listener
        .local_addr()
        .ok()
        .and_then(|address| address.as_pathname().map(std::path::Path::to_owned))
        .and_then(|path| std::fs::metadata(path).ok())
        .map(|socket| socket.uid());
    serve_with(
        store,
        listener,
        Node {
            intake,
            restorer,
            ..Node::default()
        },
    )
}

/// Like [`serve`], with `node` answering config, power and upgrade
/// requests. What it leaves out is denied.
///
/// For tests: the store over TCP on `listener`, pinging each connection
/// every `ping` and dropping one that doesn't answer within `answer`, as
/// `tls::server` does with its own times; each connection it takes is
/// counted in `taken`.
#[cfg(test)]
pub(crate) fn serve_pinging(
    store: Arc<Store>,
    listener: std::net::TcpListener,
    (ping, answer): (std::time::Duration, std::time::Duration),
    taken: Arc<std::sync::atomic::AtomicUsize>,
) -> io::Result<()> {
    use tokio_stream::StreamExt;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        listener.set_nonblocking(true)?;
        let incoming = tokio_stream::wrappers::TcpListenerStream::new(
            tokio::net::TcpListener::from_std(listener)?,
        )
        .map(move |connection| {
            taken.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            connection
        });
        let service = Service {
            store,
            node: Node::default(),
            writers: Arc::new(crate::writer::Endpoint::Test),
        };
        Server::builder()
            .http2_keepalive_interval(Some(ping))
            .http2_keepalive_timeout(Some(answer))
            .add_service(StoreServer::new(service))
            .serve_with_incoming(incoming)
            .await
            .map_err(io::Error::other)
    })
}

/// A host or a test can supply only the services it needs. The listener
/// admits the host's own user alone, even if its socket is shared.
pub fn serve_with(store: Arc<Store>, listener: UnixListener, node: Node) -> io::Result<()> {
    serve_store(store, listener, node, crate::writer::Endpoint::Unix)
}

fn serve_store(
    store: Arc<Store>,
    listener: UnixListener,
    node: Node,
    endpoint: crate::writer::Endpoint,
) -> io::Result<()> {
    node.check_roles(store.configuration())
        .map_err(io::Error::other)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let incoming = startup::incoming(listener, &endpoint)?;
        let service = Service {
            store,
            node,
            writers: Arc::new(endpoint),
        };
        service.start_recall()?;
        Server::builder()
            .add_service(
                StoreServer::new(service.clone())
                    .max_decoding_message_size(MAX_MESSAGE)
                    .max_encoding_message_size(MAX_MESSAGE),
            )
            .add_service(ConfigServer::new(service.clone()))
            .add_service(NodeServer::new(service))
            .serve_with_incoming(incoming)
            .await
            .map_err(io::Error::other)
    })
}

/// The three services, over one store.
#[derive(Clone)]
struct Service {
    store: Arc<Store>,
    node: Node,
    /// A writer belongs to exactly one listener. The store keeps its
    /// enrollment and current claims under one lock.
    writers: Arc<crate::writer::Endpoint>,
}

impl Service {
    fn production(&self) -> bool {
        matches!(*self.writers, crate::writer::Endpoint::Production(_))
    }

    /// What a read by `request` is held to, if anything: a call through
    /// the API, what its certificate carries; a program on the node, its
    /// own namespaces and what its declaration permits. Every authenticated
    /// Unix peer faces the same check, including a process running as the
    /// store's own user. A single-user host can omit the permission table.
    fn readers<R>(&self, request: &Request<R>) -> Option<Grant> {
        let who = match self.peer(request) {
            Ok(Some(user)) => user,
            Ok(None) => return None,
            Err(_) => return Some(Grant::default()),
        };
        self.readers_for(request, who)
    }

    /// Resolve an authenticated Unix user. Forwarded restrictions are
    /// meaningful only on the API's own connection.
    fn readers_for<R>(&self, request: &Request<R>, who: u32) -> Option<Grant> {
        if Some(who) == self.node.api
            && [PERMISSIONS, MEMBER_READS, PROGRAM_READS]
                .iter()
                .any(|name| request.metadata().contains_key(*name))
        {
            // A client's call, which apid passes on with what its
            // certificate carries.
            let held = Grant::forwarded(request);
            // The credentials, recorded the first time they're used.
            let text = |name: &str| {
                request
                    .metadata()
                    .get(name)
                    .and_then(|value| value.to_str().ok())
                    .map(str::to_owned)
            };
            if let Some(serial) = text(SERIAL) {
                let requester = text(REQUESTER).unwrap_or_default();
                crate::audit::login(&self.store, &serial, &requester, &held);
            }
            return Some(held);
        }
        // A program on the node, apid's own reads among them; reading for
        // someone, or as an agent, also held to what they hold.
        let acting =
            request.metadata().get(ON_BEHALF).is_some() || request.metadata().get(AGENT).is_some();
        let evidence = if acting {
            let Some(pins) = disclosure::Evidence::capture(&self.store.state(), request) else {
                return Some(Grant::default());
            };
            pins
        } else {
            disclosure::Evidence::default()
        };
        let limits = if acting {
            self.read_limits(request)
                .unwrap_or_else(|_| vec![Vec::new()])
        } else {
            Vec::new()
        };
        let declared = self.node.permissions.as_ref();
        if declared.is_none() {
            if self.production() {
                return Some(Grant::default());
            }
            return acting.then(|| Grant {
                evidence,
                permissions: vec![pki::ALL.to_owned()],
                who: None,
                limits,
            });
        }
        let declared = declared?;
        Some(Grant {
            evidence,
            limits,
            permissions: declared.get(&who).cloned().unwrap_or_default(),
            who: Some(who),
        })
    }

    /// A delegate reading as an agent remains subject to both the
    /// caller's and agent's grants as well as their historical overlap.
    fn read_limits<R>(&self, request: &Request<R>) -> Result<Vec<Vec<String>>, Status> {
        let caller = self.unheld_caller(request)?.permissions;
        let agent = self.agent_lines(request)?;
        Ok(match (caller, agent) {
            (Some(caller), Some(agent)) => vec![pki::intersect(&caller, &agent), caller, agent],
            (Some(lines), None) | (None, Some(lines)) => vec![lines],
            (None, None) => vec![Vec::new()],
        })
    }

    /// Fetch consumes a secret. Check every restriction before touching
    /// the waiting record, even when one party holds an exact kind grant.
    fn fetch_for(
        &self,
        who: u32,
        held: &Grant,
        asker: &str,
        key: crate::Key,
    ) -> Result<Option<crate::Record>, Status> {
        if !self.store.secret(&key.collection()) {
            return Err(refusal(crate::Error::NotSecret(key)));
        }
        let allowed = Some(who) == self.node.api
            && held.allows(false, |lines| {
                pki::may(lines, 'r', &key.r#type, pki::Class::Secret)
            });
        if !allowed {
            crate::audit::refused(&self.store, asker, &key.r#type, 'r', held);
            return Ok(None);
        }
        self.store.fetch(&key).map_err(refusal)
    }

    /// The `permissions` lines of the Agent document `request` names
    /// (`AGENT`), if it names one: a config record, so signed, and only a
    /// person's apply changes it. One that isn't there, or isn't config,
    /// holds nothing.
    fn agent_lines<R>(&self, request: &Request<R>) -> Result<Option<Vec<String>>, Status> {
        let Some(address) = authority::single(request, AGENT)? else {
            return Ok(None);
        };
        let Some(key) = crate::links::key(address) else {
            return Err(Status::invalid_argument("an agent is named by its address"));
        };
        let config = matches!(self.store.intent(&key.collection()), Some(None));
        let Some(record) = self.store.get(&key).filter(|_| config) else {
            return Ok(Some(Vec::new()));
        };
        Ok(Some(listed(
            &String::from_utf8_lossy(&record.spec),
            "permissions",
        )))
    }

    fn unheld_caller<R>(&self, request: &Request<R>) -> Result<Caller, Status> {
        let who = caller(request)?;
        let metadata = |name| authority::single(request, name).map(|text| text.map(str::to_owned));
        if Some(who) == self.node.api {
            Ok(Caller {
                permissions: Some(
                    metadata(PERMISSIONS)?
                        .unwrap_or_default()
                        .split(',')
                        .filter(|p| !p.is_empty())
                        .map(str::to_owned)
                        .collect(),
                ),
                requester: metadata(REQUESTER)?.unwrap_or_else(|| "a client".to_owned()),
                user: None,
                signed: None,
                memory: None,
                console: false,
                on_behalf: false,
                replays: false,
                only: None,
                member: metadata(MEMBER)?,
            })
        } else {
            let declared = self
                .node
                .permissions
                .as_ref()
                .map(|declared| declared.get(&who).cloned().unwrap_or_default());
            // A delegate acting for someone: their permissions, as what
            // vouches for them recorded, or for the node's own, its own
            // declared ones, never more.
            if let Some(vouch) = metadata(ON_BEHALF)? {
                if self
                    .node
                    .delegates
                    .as_ref()
                    .is_some_and(|delegates| !delegates.contains(&who))
                {
                    return Err(Status::permission_denied(format!(
                        "user {who} may not act for another: its declaration doesn't say delegate=yes"
                    )));
                }
                let refused = |why: &str| Status::permission_denied(why.to_owned());
                let mut only = None;
                let (requester, permissions) = match OnBehalf::parse(&vouch) {
                    Some(OnBehalf::Document(key)) => {
                        // A config document, of a namespace the delegate's
                        // declaration owns.
                        if !matches!(self.store.intent(&key.collection()), Some(None)) {
                            return Err(refused("acting for a document names a config document"));
                        }
                        // A delegation can only come from a namespace
                        // the release assigned to this Unix identity.
                        let owns = self.node.owners.as_ref().is_some_and(|owners| {
                            owners
                                .get(key.namespace())
                                .is_some_and(|users| users.contains(&who))
                        });
                        if !owns {
                            return Err(refused(
                                "a delegate acts only for documents of its own namespaces",
                            ));
                        }
                        let record = self
                            .store
                            .get(&key)
                            .ok_or_else(|| refused("there's no document at that address"))?;
                        // What it may do is what its kind's schema marks:
                        // the intents its fields marked `grants: x` name.
                        let schema = self
                            .store
                            .get(&crate::Key::new(
                                key.namespace(),
                                &format!("{}.schema", key.r#type),
                                "default",
                            ))
                            .and_then(|schema| {
                                yaml::parse(&String::from_utf8_lossy(&schema.spec))
                                    .ok()
                                    .and_then(|mut documents| documents.pop())
                                    .map(|(_, value)| value)
                            });
                        let values = crate::Read::of(&record.spec).values;
                        let mut intents: Vec<String> = schema
                            .iter()
                            .flat_map(|shape| crate::request::granted(shape, &values))
                            .map(|(_, intent)| intent)
                            .collect();
                        intents.sort();
                        intents.dedup();
                        let mut permissions = Vec::new();
                        for intent in &intents {
                            let namespace = crate::names::namespace(intent);
                            if !matches!(
                                self.store
                                    .intent(&crate::Collection::new(namespace, intent)),
                                Some(Some(_))
                            ) {
                                return Err(refused(&format!(
                                    "the document names {intent}, which isn't an intent the node offers now"
                                )));
                            }
                            permissions.push(format!("x:{}", crate::names::qualified_kind(intent)));
                        }
                        only = Some(intents);
                        (key.to_string(), Some(permissions))
                    }
                    Some(OnBehalf::Node) => ("the node".to_owned(), declared),
                    Some(OnBehalf::Grant(id)) => self
                        .store
                        .get(&crate::Key::of(GRANT, &id))
                        .filter(|grant| grant.phase == crate::Phase::Active)
                        .and_then(|grant| vouched(&grant.spec))
                        .ok_or_else(|| refused("no call through the API has that grant"))?,
                    Some(OnBehalf::Intent(key)) => {
                        // Only the intake writes an intent with a lifetime.
                        if !matches!(self.store.intent(&key.collection()), Some(Some(_))) {
                            return Err(refused(
                                "only an intent with a lifetime vouches for someone",
                            ));
                        }
                        if !self.owns(who, &key.collection()) {
                            return Err(refused("a delegate acts only for its own intents"));
                        }
                        let intent = self.store.delegated(&key, |output| self.owns(who, output))
                            .ok_or_else(|| refused(
                                "that intent is answered, expired or not taken yet: it vouches only while its answer runs",
                            ))?;
                        vouched(&intent.spec).ok_or_else(|| {
                            refused("that intent isn't there, or names no requester")
                        })?
                    }
                    None => {
                        return Err(refused(
                            "acting for someone names a grant, an intent, a document or the node",
                        ));
                    }
                };
                return Ok(Caller {
                    permissions,
                    only,
                    requester: format!("{requester}, through user {who} on the node"),
                    user: Some(who),
                    signed: None,
                    memory: None,
                    console: false,
                    on_behalf: true,
                    replays: false,
                    member: None,
                });
            }
            // A program may say it holds less than its declaration permits,
            // never more: what it names that the declaration covers.
            let permissions = match metadata(PERMISSIONS)? {
                None => declared,
                Some(named) => {
                    let named = named
                        .split(',')
                        .filter(|p| !p.is_empty())
                        .map(str::to_owned);
                    Some(match &declared {
                        // Root, or no declarations: all, so all it names.
                        None => named.collect(),
                        Some(declared) => named
                            .filter(|p| declared.iter().any(|d| pki::covers(d, p)))
                            .collect(),
                    })
                }
            };
            Ok(Caller {
                permissions,
                requester: format!("user {who} on the node"),
                user: Some(who),
                signed: None,
                memory: None,
                console: Some(who) == self.node.console,
                on_behalf: false,
                // Only a restore puts back what was taken before.
                replays: false,
                only: None,
                member: None,
            })
        }
    }

    // A Unix call without a peer credential is never a call from root.
    fn peer<T>(&self, request: &Request<T>) -> Result<Option<u32>, Status> {
        match &*self.writers {
            crate::writer::Endpoint::Unix | crate::writer::Endpoint::Production(_) => {
                caller(request).map(Some)
            }
            #[cfg(test)]
            crate::writer::Endpoint::Test => Ok(None),
        }
    }

    /// The writer named by the request must still belong to this peer.
    fn writer<T>(&self, request: &Request<T>) -> Result<Writer, Status> {
        let id = authority::single(request, WRITER)?
            .and_then(|id| id.parse().ok())
            .ok_or_else(|| Status::failed_precondition("a write needs a writer: call Open"))?;
        self.store
            .resume(&self.writers, self.peer(request)?, id)
            .ok_or_else(|| {
                Status::permission_denied(format!("writer {id} is not open for this program"))
            })
    }
}

/// A writer held open: its one message, then nothing until the caller
/// goes, when dropping it releases everything the writer held.
struct Held {
    first: Option<store_api::Writer>,
    service: Service,
    writer: Writer,
}

impl Stream for Held {
    type Item = Result<store_api::Writer, Status>;

    fn poll_next(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        match self.get_mut().first.take() {
            Some(writer) => Poll::Ready(Some(Ok(writer))),
            // Nothing more, ever: the call ends only from the caller's side.
            None => Poll::Pending,
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.service.store.release(self.writer);
    }
}

/// Who makes `request`, as apid names its client.
fn asker<R>(request: &Request<R>) -> String {
    request
        .metadata()
        .get(REQUESTER)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("a client")
        .to_owned()
}

/// The items of a YAML list `field` in a document's spec, as plain text:
/// `field:` then a `- item` line each.
fn listed(spec: &str, field: &str) -> Vec<String> {
    let mut lines = spec.lines();
    let Some(indent) = lines.by_ref().find_map(|line| {
        (line.trim_start() == format!("{field}:")).then(|| line.len() - line.trim_start().len())
    }) else {
        return Vec::new();
    };
    lines
        .take_while(|line| line.len() - line.trim_start().len() > indent || line.trim().is_empty())
        .filter_map(|line| line.trim_start().strip_prefix("- "))
        .map(|item| item.trim().trim_matches('"').to_owned())
        .collect()
}

// Transport only. No raw event enters this queue from a socket read.
fn events(
    (events, initial_conditions): (mpsc::Receiver<Event>, Option<u32>),
) -> ReceiverStream<Result<store_api::Event, Status>> {
    let (sender, receiver) = tokio::sync::mpsc::channel(WATCH_BUFFER);
    thread::spawn(move || {
        for event in events {
            // An opening snapshot in parts of about `crate::PAGE` bytes.
            if let Event::Snapshot(records) = event {
                let mut parts: Vec<Vec<crate::Record>> = vec![Vec::new()];
                let mut bytes = 0;
                for record in records {
                    let current = parts.last_mut().expect("one part at least");
                    if !current.is_empty() && bytes + record.spec.len() > crate::PAGE {
                        parts.push(Vec::new());
                        bytes = 0;
                    }
                    bytes += record.spec.len();
                    parts.last_mut().expect("one part at least").push(record);
                }
                let count = parts.len();
                // One that fits in one message goes as it always has, so a
                // client from before parts reads it.
                if count == 1 {
                    let mut event =
                        store_api::Event::from(Event::Snapshot(parts.pop().unwrap_or_default()));
                    event.initial_conditions = initial_conditions;
                    if sender.blocking_send(Ok(event)).is_err() {
                        break;
                    }
                    continue;
                }
                let mut gone = false;
                for (n, part) in parts.into_iter().enumerate() {
                    let event = store_api::Event {
                        initial_conditions: if n + 1 == count {
                            initial_conditions
                        } else {
                            None
                        },
                        event: Some(store_api::event::Event::SnapshotPart(
                            store_api::SnapshotPart {
                                records: part.into_iter().map(Into::into).collect(),
                                last: n + 1 == count,
                            },
                        )),
                    };
                    if sender.blocking_send(Ok(event)).is_err() {
                        gone = true;
                        break;
                    }
                }
                if gone {
                    break;
                }
                continue;
            }
            if sender.blocking_send(Ok(event.into())).is_err() {
                break;
            }
        }
    });
    ReceiverStream::new(receiver)
}

fn done(result: crate::Result<()>) -> Result<Response<store_api::Done>, Status> {
    result
        .map(|()| Response::new(store_api::Done {}))
        .map_err(refusal)
}

fn written(result: crate::Result<crate::Record>) -> Result<Response<store_api::Record>, Status> {
    result
        .map(|record| Response::new(record.into()))
        .map_err(refusal)
}

#[tonic::async_trait]
impl store_api::store_server::Store for Service {
    type OpenStream = Held;
    type WatchStream = ReceiverStream<Result<store_api::Event, Status>>;
    type WatchAllStream = ReceiverStream<Result<store_api::Event, Status>>;

    async fn get(
        &self,
        request: Request<store_api::Key>,
    ) -> Result<Response<store_api::Found>, Status> {
        let readers = self.readers(&request);
        let asker = asker(&request);
        let record = self.read_one(readers.as_ref(), &asker, request.into_inner().into(), None)?;
        Ok(Response::new(store_api::Found {
            record: record.map(Into::into),
        }))
    }

    type ArchiveStream = ReceiverStream<Result<store_api::ArchiveDemand, Status>>;

    async fn archive(
        &self,
        request: Request<Streaming<store_api::ArchivePart>>,
    ) -> Result<Response<Self::ArchiveStream>, Status> {
        if Some(caller(&request)?) != self.node.restorer {
            return Err(Status::permission_denied(
                "only the history owner supplies the archive",
            ));
        }
        Ok(Response::new(
            self.store.archive.connect(request.into_inner()),
        ))
    }

    async fn read_retained(
        &self,
        request: Request<store_api::SearchHit>,
    ) -> Result<Response<store_api::RetainedValue>, Status> {
        let grant = self.readers(&request);
        self.read_source(grant, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn index_cache(
        &self,
        request: Request<store_api::CacheRequest>,
    ) -> Result<Response<store_api::CachePage>, Status> {
        let who = Some(caller(&request)?);
        if who != self.node.restorer
            || who == self.node.api
            || request.metadata().contains_key(ON_BEHALF)
            || request.metadata().contains_key(AGENT)
        {
            return Err(Status::permission_denied("local history owner only"));
        }
        self.store
            .recall
            .exchange(request.into_inner())
            .map(Response::new)
    }

    async fn recall(
        &self,
        request: Request<store_api::RecallRequest>,
    ) -> Result<Response<store_api::RecallPage>, Status> {
        let service = self.clone();
        let grant = self.readers(&request);
        let asker = asker(&request);
        tokio::task::spawn_blocking(move || {
            service.recall_page(grant, &asker, request.into_inner())
        })
        .await
        .map_err(|_| Status::internal("recall interrupted"))?
        .map(Response::new)
    }

    async fn search(
        &self,
        request: Request<store_api::SearchRequest>,
    ) -> Result<Response<store_api::SearchPage>, Status> {
        let grant = self.readers(&request);
        self.search_page(grant, request.into_inner())
            .await
            .map(Response::new)
    }

    async fn navigate(
        &self,
        request: Request<store_api::Navigation>,
    ) -> Result<Response<store_api::NavigationPage>, Status> {
        let grant = self.readers(&request);
        let result =
            self.read_navigation(grant.as_ref(), &asker(&request), request.into_inner())?;
        Ok(Response::new(result))
    }

    async fn report(
        &self,
        request: Request<store_api::Reservation>,
    ) -> Result<Response<store_api::Found>, Status> {
        let readers = self.readers(&request);
        let asker = asker(&request);
        let record = request
            .into_inner()
            .candidate()?
            .and_then(|receipt| self.read_report(readers.as_ref(), &asker, &receipt));
        Ok(Response::new(store_api::Found {
            record: record.map(Into::into),
        }))
    }

    async fn outcome(
        &self,
        request: Request<store_api::Reservation>,
    ) -> Result<Response<store_api::Observation>, Status> {
        let readers = self.readers(&request);
        let asker = asker(&request);
        let Some(receipt) = request.into_inner().candidate()? else {
            return Ok(Response::new(store_api::Observation::default()));
        };
        let Some((stage, record)) = self.read_outcome(readers.as_ref(), &asker, &receipt) else {
            return Ok(Response::new(store_api::Observation::default()));
        };
        Ok(Response::new(store_api::Observation {
            reservation: Some(receipt.into()),
            stage: stage.label().to_owned(),
            record: record.map(Into::into),
        }))
    }

    async fn get_sensitive(
        &self,
        request: Request<store_api::Key>,
    ) -> Result<Response<store_api::Found>, Status> {
        let writer = self.writer(&request)?;
        let record = self.read_one(
            self.readers(&request).as_ref(),
            &asker(&request),
            request.into_inner().into(),
            Some(writer),
        )?;
        Ok(Response::new(store_api::Found {
            record: record.map(Into::into),
        }))
    }

    async fn list_sensitive(
        &self,
        request: Request<store_api::Collection>,
    ) -> Result<Response<store_api::Listed>, Status> {
        let writer = self.writer(&request)?;
        let records = self.read_list(
            self.readers(&request).as_ref(),
            &asker(&request),
            &request.into_inner().into(),
            Some(writer),
        )?;
        Ok(Response::new(store_api::Listed {
            records: records.into_iter().map(Into::into).collect(),
            next: None,
        }))
    }

    async fn fetch(
        &self,
        request: Request<store_api::Key>,
    ) -> Result<Response<store_api::Found>, Status> {
        let who = caller(&request)?;
        let asker = asker(&request);
        let held = Grant::forwarded(&request);
        let record = self.fetch_for(who, &held, &asker, request.into_inner().into())?;
        Ok(Response::new(store_api::Found {
            record: record.map(Into::into),
        }))
    }

    async fn list(
        &self,
        request: Request<store_api::ListRequest>,
    ) -> Result<Response<store_api::Listed>, Status> {
        // A secret type lists what waits to be fetched, without specs.
        let readers = self.readers(&request);
        let asker = asker(&request);
        let request = request.into_inner();
        let collection = crate::Collection::new(&request.namespace, &request.r#type);
        // The disclosure step yields only this reader's rows in address
        // order. Even the continuation must be based on that projection.
        let visible = self.read_list(readers.as_ref(), &asker, &collection, None)?;
        let page = protocol::client::Page::select(
            visible,
            &collection,
            request.after.as_deref(),
            request.limit,
            Some(crate::PAGE),
            |record| record.spec.len(),
        );
        Ok(Response::new(store_api::Listed {
            records: page.rows.into_iter().map(Into::into).collect(),
            next: page.next,
        }))
    }

    async fn types(
        &self,
        request: Request<store_api::TypesRequest>,
    ) -> Result<Response<store_api::TypeCounts>, Status> {
        let readers = self.readers(&request);
        let namespace = request.into_inner().namespace;
        if namespace.is_none()
            && !self
                .store
                .lifecycle()
                .admits(protocol::upgrade::lifecycle::Work::BulkRead)
        {
            return Err(Status::unavailable("catalog deferred during checkpoint"));
        }
        let catalog = self.catalog(readers.as_ref(), namespace.as_deref());
        let types = catalog
            .counts()
            .into_iter()
            .map(|(collection, records, bytes)| store_api::TypeCount {
                namespace: collection.namespace().to_owned(),
                r#type: collection.r#type,
                records,
                bytes,
            })
            .collect();
        Ok(Response::new(store_api::TypeCounts { types }))
    }

    async fn open(
        &self,
        request: Request<store_api::OpenRequest>,
    ) -> Result<Response<Self::OpenStream>, Status> {
        let writer = self
            .store
            .connect(&self.writers, self.peer(&request)?)
            .map_err(refusal)?;
        Ok(Response::new(Held {
            first: Some(store_api::Writer { id: writer.0 }),
            service: self.clone(),
            writer,
        }))
    }

    async fn claim(
        &self,
        request: Request<store_api::ClaimRequest>,
    ) -> Result<Response<store_api::Done>, Status> {
        let writer = self.writer(&request)?;
        let who = if self.node.owners.is_some() || self.node.writers.is_some() {
            let who = caller(&request)?;
            for wanted in &request.get_ref().collections {
                let namespace = &wanted.namespace;
                if !self.may_claim(who, namespace, &wanted.r#type, request.get_ref()) {
                    let what = if wanted.r#type.is_empty() {
                        format!("in {namespace}: it writes nothing there")
                    } else {
                        format!(
                            "{}: no declaration of that user names it (type=)",
                            crate::Collection::new(namespace, &wanted.r#type)
                        )
                    };
                    return Err(Status::permission_denied(format!(
                        "user {who} may not claim {what}"
                    )));
                }
            }
            Some(who)
        } else {
            None
        };
        let reads = self.definition_reader(self.readers(&request));
        let applicant = crate::admission::Applicant {
            writer,
            reads: &reads,
        };
        let request = request.into_inner();
        let claims: Vec<_> = request.collections.into_iter().map(Into::into).collect();
        // Reject an incompatible lifetime before acquiring a claim.
        if request.persist
            && !protocol::enforcement::can_persist(
                request.schema.is_some(),
                claims.iter().any(crate::admission::definition_collection),
                request.secret,
                request.intent.is_some(),
            )
        {
            return Err(Status::permission_denied(
                "only described state can persist",
            ));
        }
        match (request.secret, request.intent) {
            (true, _) => done(self.store.claim_secret_for(
                applicant,
                &claims,
                request.schema.as_deref().unwrap_or_default(),
            )),
            (false, Some(intent)) => done(self.store.claim_intent_for(
                applicant,
                &claims,
                intent.lifetime.map(std::time::Duration::from_secs),
                intent.schema.as_deref().unwrap_or_default(),
                |output| who.is_none_or(|user| self.owns(user, output)),
            )),
            (false, None) if request.unmarked || request.schema.is_some() => {
                done(self.store.claim_checked(
                    applicant,
                    &claims,
                    request.unmarked,
                    request.schema.as_deref().unwrap_or_default(),
                ))
            }
            (false, None) => done(self.store.claim(writer, &claims)),
        }?;
        if request.persist {
            self.store.persist(writer, &claims).map_err(refusal)?;
        }
        if request.holding {
            self.store.hold(writer, &claims).map_err(refusal)?;
        }
        Ok(Response::new(store_api::Done {}))
    }

    async fn restore(
        &self,
        request: Request<store_api::Listed>,
    ) -> Result<Response<store_api::Done>, Status> {
        let who = caller(&request)?;
        if Some(who) != self.node.restorer {
            return Err(Status::permission_denied(
                "only config puts back what the history kept",
            ));
        }
        if request.get_ref().next.is_some() {
            return Err(Status::invalid_argument(
                "recovery requires the complete snapshot",
            ));
        }
        let records = request
            .into_inner()
            .records
            .into_iter()
            .map(crate::Record::from)
            .map(|record| (record.key, record.spec))
            .collect();
        self.store.restore_history(records);
        Ok(Response::new(store_api::Done {}))
    }

    async fn create(
        &self,
        request: Request<store_api::CreateRequest>,
    ) -> Result<Response<store_api::Record>, Status> {
        let writer = self.writer(&request)?;
        let reads = self.definition_reader(self.readers(&request));
        let request = request.into_inner();
        written(self.store.create_for(
            crate::admission::Applicant {
                writer,
                reads: &reads,
            },
            api::key(request.key),
            crate::api::written(request.spec),
        ))
    }

    async fn update(
        &self,
        request: Request<store_api::UpdateRequest>,
    ) -> Result<Response<store_api::Record>, Status> {
        let writer = self.writer(&request)?;
        let request = request.into_inner();
        let key = api::key(request.key);
        written(self.store.update(
            writer,
            &key,
            request.version,
            crate::api::written(request.spec),
        ))
    }

    async fn delete(
        &self,
        request: Request<store_api::DeleteRequest>,
    ) -> Result<Response<store_api::Done>, Status> {
        let writer = self.writer(&request)?;
        let request = request.into_inner();
        done(
            self.store
                .delete(writer, &api::key(request.key), request.version),
        )
    }

    async fn add_finalizer(
        &self,
        request: Request<store_api::FinalizerRequest>,
    ) -> Result<Response<store_api::Done>, Status> {
        self.cleanup(request, false)
    }

    async fn remove_finalizer(
        &self,
        request: Request<store_api::FinalizerRequest>,
    ) -> Result<Response<store_api::Done>, Status> {
        self.cleanup(request, true)
    }

    async fn watch(
        &self,
        request: Request<store_api::Collection>,
    ) -> Result<Response<Self::WatchStream>, Status> {
        let readers = self.readers(&request);
        let asker = asker(&request);
        let records: crate::Collection = request.into_inner().into();
        // A type it can't read watches as one no one has: empty, and quiet.
        if let Some(held) = &readers
            && !records.r#type.is_empty()
        {
            // A refusal writes to the same store. Drop the read lock first.
            let permitted = self
                .reader(&mut self.store.state(), Some(held))
                .permits(&records);
            if !permitted {
                crate::audit::refused(&self.store, &asker, &records.r#type, 'r', held);
            }
        }
        let stream = self
            .store
            .open_watch(Some(records), Some(self.subscription(readers)));
        Ok(Response::new(events(stream)))
    }

    async fn watch_all(
        &self,
        request: Request<store_api::WatchAllRequest>,
    ) -> Result<Response<Self::WatchAllStream>, Status> {
        use store_api::watch_all_request::Opening;
        let readers = self.readers(&request);
        let opening = Opening::try_from(request.get_ref().opening)
            .map_err(|_| Status::invalid_argument("unknown store opening"))?;
        // Keep the local history subscriber and persistent snapshot path
        // open. Reject new bulk work before materializing a single row.
        if (opening == Opening::Marked
            || (opening == Opening::Follow && self.peer(&request)? == self.node.api))
            && !self
                .store
                .lifecycle()
                .admits(protocol::upgrade::lifecycle::Work::BulkRead)
        {
            return Err(Status::unavailable("snapshot deferred during checkpoint"));
        }
        if opening != Opening::Follow {
            let rows = {
                let mut state = self.store.state();
                let reader = self.reader(&mut state, readers.as_ref());
                match opening {
                    Opening::Marked => reader.marked_snapshot(),
                    Opening::Persisted => reader.persisted_snapshot(),
                    Opening::Follow => unreachable!(),
                }
            };
            let (sender, receiver) = mpsc::channel();
            sender
                .send(Event::Snapshot(rows))
                .expect("receiver is local");
            drop(sender);
            return Ok(Response::new(events((receiver, Some(0)))));
        }
        let stream = self
            .store
            .open_watch(None, Some(self.subscription(readers)));
        Ok(Response::new(events(stream)))
    }

    async fn set_condition(
        &self,
        request: Request<store_api::SetConditionRequest>,
    ) -> Result<Response<store_api::Condition>, Status> {
        let writer = self.writer(&request)?;
        let request = request.into_inner();
        self.store
            .set_condition_from(
                writer,
                &request.namespace,
                &request.name,
                request.status,
                &request.reason,
                &request.source,
            )
            .map(|condition| Response::new(condition.into()))
            .map_err(refusal)
    }

    async fn describe(
        &self,
        request: Request<store_api::DescribeRequest>,
    ) -> Result<Response<store_api::Done>, Status> {
        let writer = self.writer(&request)?;
        let request = request.into_inner();
        let conditions: Vec<(String, String)> = request
            .conditions
            .into_iter()
            .map(|c| (c.name, c.description))
            .collect();
        self.store
            .describe(
                writer,
                &request.namespace,
                &request.description,
                &conditions,
            )
            .map(|()| Response::new(store_api::Done {}))
            .map_err(refusal)
    }

    async fn conditions(
        &self,
        request: Request<store_api::ConditionsRequest>,
    ) -> Result<Response<store_api::ConditionList>, Status> {
        let readers = self.readers(&request);
        let namespace = request.into_inner().namespace;
        let conditions = self
            .reader(&mut self.store.state(), readers.as_ref())
            .conditions(namespace.as_deref());
        Ok(Response::new(store_api::ConditionList {
            conditions: conditions.into_iter().map(Into::into).collect(),
        }))
    }
}

#[tonic::async_trait]
impl config_api::config_server::Config for Service {
    async fn apply(
        &self,
        request: Request<config_api::ApplyRequest>,
    ) -> Result<Response<config_api::Applied>, Status> {
        let intake = self
            .node
            .intake
            .clone()
            .ok_or_else(|| denied("this store takes no config"))?;
        let mut application = self.application(&request)?;
        let (text, base) = application.documents(request.into_inner())?;
        // An apply waits on every owner's verdict, so it waits off the
        // runtime's threads.
        let decision =
            tokio::task::spawn_blocking(move || intake.submit(&text, base.as_ref(), application))
                .await
                .map_err(|err| Status::internal(err.to_string()))?;
        let (committed, awaiting_publication, verdicts, receipt) = match decision {
            Admission::Accepted((rows, receipt)) => (true, false, rows, receipt),
            Admission::AwaitingPublication((rows, receipt)) => (true, true, rows, receipt),
            Admission::Refused(rows) => (false, false, rows, None),
        };
        Ok(Response::new(config_api::Applied {
            committed,
            awaiting_publication,
            verdicts: verdicts.into_iter().map(Into::into).collect(),
            receipt: receipt.map(Into::into),
        }))
    }

    async fn restore(
        &self,
        request: Request<config_api::KeptApplies>,
    ) -> Result<Response<config_api::Applied>, Status> {
        let intake = self
            .node
            .intake
            .clone()
            .ok_or_else(|| denied("this store takes no config"))?;
        let application = self.application(&request)?;
        let caller = application.caller();
        let restorer = caller
            .user
            .is_some_and(|who| Some(who) == self.node.restorer);
        if !restorer || caller.on_behalf {
            return Err(denied("only config puts back the kept config"));
        }
        let kept: Vec<Kept> = request
            .into_inner()
            .applies
            .into_iter()
            .map(|apply| Kept {
                text: apply.documents,
                base: apply.parent.map(|parent| Base {
                    namespace: apply.parent_namespace,
                    parent,
                }),
                signed: apply
                    .signature
                    .zip(apply.signer)
                    .map(|(signature, signer)| Signed {
                        signature,
                        signer,
                        envelope: apply.envelope,
                    }),
            })
            .collect();
        let (committed, verdicts) =
            tokio::task::spawn_blocking(move || intake.restore(&kept, application.caller()))
                .await
                .map_err(|err| Status::internal(err.to_string()))?;
        Ok(Response::new(config_api::Applied {
            committed,
            awaiting_publication: false,
            verdicts: verdicts.into_iter().map(Into::into).collect(),
            receipt: None,
        }))
    }

    async fn read(
        &self,
        request: Request<config_api::ReadRequest>,
    ) -> Result<Response<config_api::Documents>, Status> {
        let text = self.edit_document(&request)?;
        Ok(Response::new(config_api::Documents { text }))
    }
}

#[tonic::async_trait]
impl node_api::node_server::Node for Service {
    type LogsStream = ReceiverStream<Result<node_api::LogEntry, Status>>;

    async fn recover(
        &self,
        request: Request<node_api::Phrase>,
    ) -> Result<Response<node_api::Done>, Status> {
        // Only the console asks: every wrong phrase spends the TPM's
        // allowance of wrong guesses, which no other program may burn.
        let who = caller(&request)?;
        if Some(who) != self.node.console {
            return Err(Status::permission_denied(
                "only the console may try a recovery phrase",
            ));
        }
        let recovery = self.recovery()?;
        let phrase = request.into_inner().phrase.unwrap_or_default();
        // The TPM takes its time: off the runtime's threads.
        tokio::task::spawn_blocking(move || recovery.recover(&phrase))
            .await
            .map_err(|err| Status::internal(err.to_string()))?
            .map_err(denied)?;
        Ok(Response::new(node_api::Done::default()))
    }

    async fn attest(
        &self,
        request: Request<node_api::AttestRequest>,
    ) -> Result<Response<node_api::Attestation>, Status> {
        let attestor = self.attestor_for(&request)?;
        let request = request.into_inner();
        // The TPM takes its time: off the runtime's threads.
        let evidence = tokio::task::spawn_blocking(move || {
            let result = attestor.get()?.attest(&request.nonce, &request.exporter);
            attestor.get()?;
            result.map_err(Status::unavailable)
        })
        .await
        .map_err(|err| Status::internal(err.to_string()))??;
        Ok(Response::new(node_api::Attestation {
            attest: evidence.attest,
            r: evidence.r,
            s: evidence.s,
            key: evidence.key,
            firmware_log: evidence.firmware_log,
            ima_log: evidence.ima_log,
            history_attest: evidence.history.as_ref().map(|c| c.attest.clone()),
            history_r: evidence.history.as_ref().map(|c| c.r.clone()),
            history_s: evidence.history.as_ref().map(|c| c.s.clone()),
            checkpoint_attest: evidence.checkpoint.as_ref().map(|c| c.attest.clone()),
            checkpoint_r: evidence.checkpoint.as_ref().map(|c| c.r.clone()),
            checkpoint_s: evidence.checkpoint.as_ref().map(|c| c.s.clone()),
            // The release it booted, as the boot plugin says it.
            shown: self
                .store
                .get(&crate::Key::of("boot.Release.v1.state", "booted"))
                .map(|record| record.spec),
        }))
    }

    async fn logs(
        &self,
        request: Request<node_api::LogsRequest>,
    ) -> Result<Response<Self::LogsStream>, Status> {
        let dir = self.logs_for(&request)?;
        let request = request.into_inner();
        let (sender, receiver) = tokio::sync::mpsc::channel(WATCH_BUFFER);
        thread::spawn(move || {
            send_logs(
                &dir,
                request.program.as_deref(),
                request.tail as usize,
                request.follow,
                &sender,
            );
        });
        Ok(Response::new(ReceiverStream::new(receiver)))
    }

    async fn upgrade(
        &self,
        request: Request<Streaming<node_api::Chunk>>,
    ) -> Result<Response<node_api::Done>, Status> {
        let upgrade = self.upgrade_for(&request)?;
        let mut chunks = request.into_inner();
        let first = chunks
            .message()
            .await?
            .ok_or_else(|| Status::invalid_argument("no image"))?;
        let size = first
            .size
            .ok_or_else(|| Status::invalid_argument("the first chunk gives no size"))?;
        if first.extension.is_some() {
            return Err(Status::invalid_argument(
                "the image comes before extensions",
            ));
        }
        if first.stamp.is_some() != first.stamp_signature.is_some() {
            return Err(Status::invalid_argument(
                "the upgrade needs both the stamp and its signature",
            ));
        }
        let receiver = upgrade
            .get()?
            .begin(Release {
                size,
                manifest: first.manifest.as_deref().unwrap_or_default(),
                signature: first.signature.as_deref().unwrap_or_default(),
                certificate: first.certificate.as_deref(),
                stamp: first.stamp.as_deref().zip(first.stamp_signature.as_deref()),
            })
            .map_err(denied)?;
        let published = receive(chunks, first, size, receiver, upgrade).await?;
        Ok(Response::new(node_api::Done {
            transfer: Some(published.transfer().to_owned()),
            ..Default::default()
        }))
    }

    async fn install(
        &self,
        request: Request<Streaming<node_api::Chunk>>,
    ) -> Result<Response<node_api::Done>, Status> {
        let install = self.install_for(&request)?;
        let mut chunks = request.into_inner();
        let first = chunks
            .message()
            .await?
            .ok_or_else(|| Status::invalid_argument("no image"))?;
        let missing =
            |what: &str| Status::invalid_argument(format!("the first chunk gives no {what}"));
        // Only asking, before the release is sent.
        if first.ask == Some(true) {
            let disk = first.disk.as_deref().ok_or_else(|| missing("disk"))?;
            let answer = install
                .get()?
                .check(disk, first.erase.unwrap_or(false))
                .map_err(denied)?;
            return Ok(Response::new(node_api::Done {
                answer: Some(answer),
                ..Default::default()
            }));
        }
        let size = first.size.ok_or_else(|| missing("size"))?;
        if first.extension.is_some() {
            return Err(Status::invalid_argument(
                "the image comes before extensions",
            ));
        }
        let release = Release {
            size,
            manifest: first.manifest.as_deref().unwrap_or_default(),
            signature: first.signature.as_deref().unwrap_or_default(),
            certificate: first.certificate.as_deref(),
            stamp: first.stamp.as_deref().zip(first.stamp_signature.as_deref()),
        };
        let identity = first
            .identity
            .as_deref()
            .ok_or_else(|| missing("identity"))?;
        let config = first
            .config
            .as_deref()
            .ok_or_else(|| missing("first config"))?;
        let disk = first.disk.as_deref().ok_or_else(|| missing("disk"))?;
        let erase = first.erase.unwrap_or(false);
        let receiver = install
            .get()?
            .begin(release, identity, config, disk, first.state, erase)
            .map_err(denied)?;
        receive(chunks, first, size, receiver, install).await?;
        Ok(Response::new(node_api::Done::default()))
    }
}

// The type of receipt determines the wire contract. A caller cannot
// turn off the final-chunk check for an upgrade by passing a flag.
trait Completion: Send + 'static {
    const EXPLICIT_END: bool;
}

impl Completion for crate::upload::Published {
    const EXPLICIT_END: bool = true;
}

// The install endpoint reads the original stream directly.
impl Completion for () {
    const EXPLICIT_END: bool = false;
}

/// Receives an image of `size` bytes, starting with `first`, then each
/// extension after it, into `receiver`, and finishes it once all came as
/// long as they said.
async fn receive<T: Send + 'static, C: Completion>(
    mut chunks: Streaming<node_api::Chunk>,
    first: node_api::Chunk,
    size: u64,
    mut receiver: Box<dyn Receiving<C>>,
    permit: operations::Permit<T>,
) -> Result<C, Status> {
    {
        // What is coming, its size, and how much of it has come.
        let (mut part, mut size, mut sent) = ("the image".to_owned(), size, 0);
        let mut chunk = Some(first);
        let mut complete = false;
        while let Some(next) = chunk {
            permit.get()?;
            if next.complete {
                let end = node_api::Chunk {
                    complete: true,
                    ..Default::default()
                };
                if !C::EXPLICIT_END || next != end || chunks.message().await?.is_some() {
                    return Err(Status::invalid_argument("invalid end of release"));
                }
                complete = true;
                break;
            }
            if let Some(name) = &next.extension {
                if sent != size {
                    return Err(denied(format!(
                        "{part} is {sent} bytes, not the {size} it said"
                    )));
                }
                if !plain_name(name) {
                    return Err(Status::invalid_argument(format!(
                        "{name:?} is not an extension's name"
                    )));
                }
                size = next.size.ok_or_else(|| {
                    Status::invalid_argument(format!("extension {name} gives no size"))
                })?;
                receiver.extension(name, size).map_err(denied)?;
                (part, sent) = (format!("extension {name}"), 0);
            }
            sent += next.data.len() as u64;
            if sent > size {
                return Err(denied(format!("{part} is longer than it said")));
            }
            receiver.write(&next.data).map_err(denied)?;
            chunk = chunks.message().await?;
        }
        if sent != size {
            return Err(denied(format!(
                "{part} is {sent} bytes, not the {size} it said"
            )));
        }
        // An interrupted relay can close between two complete parts.
        // Only the sender knows whether another extension was due.
        if C::EXPLICIT_END && !complete {
            return Err(Status::invalid_argument(
                "the upgrade ended before its final chunk",
            ));
        }
        // Finishing may wait on others, as an install waits for its disk
        // to be written: off the runtime's threads.
        tokio::task::spawn_blocking(move || {
            permit.get()?;
            receiver.finish().map_err(denied)
        })
        .await
        .map_err(|err| Status::internal(err.to_string()))?
    }
}

/// Whether `name` can name an extension: lowercase letters, digits and
/// dashes, as its folder and its pin are named.
fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// How often a followed log is looked at for new lines.
const LOG_POLL: std::time::Duration = std::time::Duration::from_millis(200);

/// Sends `program`'s log lines in `dir`, or every program's merged by time:
/// the last `tail` (or all), then, with `follow`, each new one, until the
/// caller goes.
fn send_logs(
    permit: &operations::Permit<PathBuf>,
    program: Option<&str>,
    tail: usize,
    follow: bool,
    sender: &tokio::sync::mpsc::Sender<Result<node_api::LogEntry, Status>>,
) {
    let check = || match permit.get() {
        Ok(dir) => Some(dir.as_path()),
        Err(status) => {
            let _ = sender.blocking_send(Err(status));
            None
        }
    };
    let Some(dir) = check() else { return };
    let programs = |dir| match program {
        Some(program) => vec![program.to_owned()],
        None => journal::programs(dir),
    };
    let mut followers: std::collections::BTreeMap<String, journal::Follower> = programs(dir)
        .into_iter()
        .map(|name| (name.clone(), journal::Follower::new(dir, &name)))
        .collect();
    let mut kept: Vec<journal::Entry> = followers
        .keys()
        .flat_map(|name| journal::read(dir, name))
        .collect();
    kept.sort_by_key(|entry| entry.time);
    let skip = if tail == 0 {
        0
    } else {
        kept.len().saturating_sub(tail)
    };
    for entry in kept.into_iter().skip(skip) {
        if check().is_none() || sender.blocking_send(Ok(log_entry(entry))).is_err() {
            return;
        }
    }
    while follow && !sender.is_closed() {
        thread::sleep(LOG_POLL);
        if check().is_none() {
            return;
        }
        // A program that starts logging later is followed from its start.
        for name in programs(dir) {
            followers.entry(name.clone()).or_insert_with(|| {
                let mut follower = journal::Follower::new(dir, &name);
                follower.rewind();
                follower
            });
        }
        let mut new: Vec<journal::Entry> = followers
            .values_mut()
            .flat_map(journal::Follower::written)
            .collect();
        new.sort_by_key(|entry| entry.time);
        for entry in new {
            if check().is_none() || sender.blocking_send(Ok(log_entry(entry))).is_err() {
                return;
            }
        }
    }
}

fn log_entry(entry: journal::Entry) -> node_api::LogEntry {
    node_api::LogEntry {
        program: entry.program,
        time: entry.time.as_micros() as u64,
        stream: match entry.stream {
            journal::Stream::Out => node_api::Stream::Stdout,
            journal::Stream::Err => node_api::Stream::Stderr,
        }
        .into(),
        facility: entry.facility.map(u32::from),
        text: entry.text,
    }
}

impl Service {
    fn recovery(&self) -> Result<Arc<dyn Recovery>, Status> {
        self.node
            .recovery
            .clone()
            .ok_or_else(|| denied("this node has no break-glass recovery"))
    }
}

/// Running models, for the inference plugin to serve with
/// [`serve_inference`] without speaking gRPC itself.
pub trait Models: Send + Sync + 'static {
    /// Embed one bounded text. A generation-only implementation refuses it.
    fn embed(
        &self,
        _request: &inference_api::EmbedRequest,
        _asker: &Asker,
    ) -> Result<inference_api::Embedding, String> {
        Err("this service has no encoder".to_owned())
    }

    /// Generates from `request`, giving each token to `emit` as it is made,
    /// until done or until `emit` returns false, when the caller has gone.
    /// Fails, with why, if it can't start, such as for a model that isn't
    /// loaded.
    /// `asker` is who calls and what they may do, which an agent acting for
    /// them never goes beyond.
    fn generate(
        &self,
        request: &inference_api::GenerateRequest,
        asker: &Asker,
        emit: &mut dyn FnMut(inference_api::Token) -> bool,
    ) -> Result<(), String>;

    /// Holds a conversation that `first` starts: answers it, then each turn
    /// `next` gives, until it gives none, giving each reply to `emit`;
    /// `emit` returns false when the caller has gone. Fails, with why, if
    /// it can't go on.
    fn chat(
        &self,
        first: inference_api::Turn,
        asker: &Asker,
        next: &mut dyn FnMut() -> Option<String>,
        emit: &mut dyn FnMut(inference_api::Reply) -> bool,
    ) -> Result<(), String>;

    /// Holds a seat at `model`: answers with its vocabulary, then each feed
    /// `next` gives, until it gives none, giving each answer to `emit`;
    /// `emit` returns false, and `closed` says so, once the caller has gone,
    /// which stops a feed under way. Fails, with why, for a feed it can't
    /// take, which ends the seat.
    fn seat(
        &self,
        model: &str,
        asker: &Asker,
        next: &mut dyn FnMut() -> Option<inference_api::Feed>,
        emit: &mut dyn FnMut(inference_api::Next) -> bool,
        closed: &dyn Fn() -> bool,
    ) -> Result<(), String>;
}

/// Serves `models` as `inference.v1.Inference` to everyone who connects
/// to `listener`, each call on a thread of its own. Returns only if the
/// listener fails.
/// `api` is apid's user, whose `permissions` metadata, what the client's
/// certificate permits, the models are given with each call; a program on
/// the node is given what `declared` says it may do (`None` to give every
/// one all, as a single-user host may do).
pub fn serve_inference(
    models: impl Models,
    listener: UnixListener,
    api: Option<u32>,
    declared: Option<std::collections::BTreeMap<u32, Vec<String>>>,
) -> io::Result<()> {
    serve_models(
        models,
        listener,
        api,
        declared,
        crate::writer::Endpoint::Unix,
    )
}

/// Serving other programs requires the same checked inventory as state.
pub fn serve_node_inference(
    models: impl Models,
    listener: UnixListener,
    api: u32,
    inventory: &plugin::Inventory,
) -> io::Result<()> {
    let declared = inventory.permissions();
    let relay = declared.contains_key(&api).then_some(api);
    serve_models(
        models,
        listener,
        relay,
        Some(declared),
        crate::writer::Endpoint::Production(Peers::admitted(inventory)),
    )
}

fn serve_models(
    models: impl Models,
    listener: UnixListener,
    api: Option<u32>,
    declared: Option<std::collections::BTreeMap<u32, Vec<String>>>,
    endpoint: crate::writer::Endpoint,
) -> io::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        let incoming = startup::incoming(listener, &endpoint)?;
        Server::builder()
            .add_service(
                InferenceServer::new(Serving(Arc::new(models), api, Arc::new(declared)))
                    .max_decoding_message_size(MAX_MESSAGE),
            )
            .serve_with_incoming(incoming)
            .await
            .map_err(io::Error::other)
    })
}

/// How many tokens a call holds for its reader.
const TOKEN_BUFFER: usize = 64;

/// How many feeds wait for a seat's thread.
const SEAT_FEEDS: usize = 4;

/// Why `feed` can't be taken, if a part of its text doesn't say whether
/// it's plain: no part is read as the caller's own unless it says so.
fn unsaid(feed: &inference_api::Feed) -> Option<String> {
    use inference_api::feed::What;
    let parts = match &feed.what {
        Some(What::Text(text)) => &text.parts,
        Some(What::Encode(encode)) => &encode.parts,
        _ => return None,
    };
    parts
        .iter()
        .any(|part| part.plain.is_none())
        .then(|| "a part of a text says whether it's plain".to_owned())
}

/// Who calls inference: their name, as an intent's requester is written
/// (the client's certificate's, as apid says, or `user <uid> on the node`),
/// and their permissions: an API client's certificate's, a program's
/// declared ones. Only a single-user host can omit the table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Asker {
    pub requester: String,
    pub permissions: Option<Vec<String>>,
    /// For a call through apid, the grant apid wrote for it, which an agent
    /// acting for the caller names (`OnBehalf::Grant`).
    pub grant: Option<String>,
}

struct Serving<M>(
    Arc<M>,
    Option<u32>,
    Arc<Option<std::collections::BTreeMap<u32, Vec<String>>>>,
);

impl<M> Serving<M> {
    /// The socket and the relay require the same intent for each operation.
    fn permitted<R>(&self, request: &Request<R>, intent: &str) -> Result<Asker, Status> {
        let asker = self.asker(request)?;
        if let Some(held) = &asker.permissions
            && !pki::may(held, 'x', intent, pki::Class::Intent)
        {
            return Err(Status::permission_denied(format!(
                "{} may not run a model: that needs x on {intent}",
                asker.requester
            )));
        }
        Ok(asker)
    }

    /// Who calls: for an API client, apid's word; for a program on the
    /// node, its user and declared permissions.
    fn asker<R>(&self, request: &Request<R>) -> Result<Asker, Status> {
        let who = caller(request)?;
        let metadata = |name: &str| {
            request
                .metadata()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
        };
        if Some(who) != self.1 {
            return Ok(Asker {
                grant: None,
                requester: format!("user {who} on the node"),
                permissions: self
                    .2
                    .as_ref()
                    .as_ref()
                    .map(|declared| declared.get(&who).cloned().unwrap_or_default()),
            });
        }
        Ok(Asker {
            grant: metadata(GRANT_ID),
            requester: metadata(REQUESTER).unwrap_or_else(|| "a client".to_owned()),
            permissions: Some(
                metadata(PERMISSIONS)
                    .unwrap_or_default()
                    .split(',')
                    .filter(|p| !p.is_empty())
                    .map(str::to_owned)
                    .collect(),
            ),
        })
    }
}

#[tonic::async_trait]
impl<M: Models> inference_api::inference_server::Inference for Serving<M> {
    type GenerateStream = ReceiverStream<Result<inference_api::Token, Status>>;
    type ChatStream = ReceiverStream<Result<inference_api::Reply, Status>>;
    type SeatStream = ReceiverStream<Result<inference_api::Next, Status>>;

    async fn embed(
        &self,
        request: Request<inference_api::EmbedRequest>,
    ) -> Result<Response<inference_api::Embedding>, Status> {
        let asker = self.permitted(&request, inference_api::EMBEDDING)?;
        let request = request.into_inner();
        request.validate().map_err(Status::invalid_argument)?;
        let models = Arc::clone(&self.0);
        let answer = tokio::task::spawn_blocking(move || {
            let answer = models.embed(&request, &asker)?;
            answer.validate(&request.sha256).map_err(str::to_owned)?;
            Ok::<_, String>(answer)
        })
        .await
        .map_err(|_| Status::internal("embedding worker failed"))?
        .map_err(Status::failed_precondition)?;
        Ok(Response::new(answer))
    }

    async fn seat(
        &self,
        request: Request<Streaming<inference_api::Feed>>,
    ) -> Result<Response<Self::SeatStream>, Status> {
        let asker = self.permitted(&request, inference_api::GENERATION)?;
        let mut feeds = request.into_inner();
        let model = match feeds.message().await?.and_then(|feed| feed.what) {
            Some(inference_api::feed::What::Open(model)) => model,
            _ => {
                return Err(Status::failed_precondition(
                    "open the seat first, naming its model",
                ));
            }
        };
        // Feeds wait here, a few at most, for the seat's thread, so a
        // caller faster than the model is held back; the stream's end is
        // the caller gone.
        let closed = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (send, mut receive) = tokio::sync::mpsc::channel(SEAT_FEEDS);
        let gone = Arc::clone(&closed);
        tokio::spawn(async move {
            while let Ok(Some(feed)) = feeds.message().await {
                if send.send(feed).await.is_err() {
                    break;
                }
            }
            gone.store(true, std::sync::atomic::Ordering::Relaxed);
        });
        let models = Arc::clone(&self.0);
        let (sender, receiver) = tokio::sync::mpsc::channel(TOKEN_BUFFER);
        thread::spawn(move || {
            // A feed that doesn't say how to read its text ends the seat.
            let mut refused = None;
            let mut next = || {
                let feed = receive.blocking_recv()?;
                match unsaid(&feed) {
                    Some(why) => {
                        refused = Some(why);
                        None
                    }
                    None => Some(feed),
                }
            };
            let mut emit = |answer| sender.blocking_send(Ok(answer)).is_ok();
            let ended = || closed.load(std::sync::atomic::Ordering::Relaxed) || sender.is_closed();
            let seated = models.seat(&model, &asker, &mut next, &mut emit, &ended);
            if let Some(why) = refused.or(seated.err()) {
                let _ = sender.blocking_send(Err(Status::failed_precondition(why)));
            }
        });
        Ok(Response::new(ReceiverStream::new(receiver)))
    }

    async fn chat(
        &self,
        request: Request<Streaming<inference_api::Turn>>,
    ) -> Result<Response<Self::ChatStream>, Status> {
        let asker = self.permitted(&request, inference_api::GENERATION)?;
        let mut turns = request.into_inner();
        let first = turns
            .message()
            .await?
            .ok_or_else(|| Status::invalid_argument("no turn"))?;
        // Turns arrive here and wait for the conversation's thread.
        let (send, receive) = std::sync::mpsc::channel();
        tokio::spawn(async move {
            while let Ok(Some(turn)) = turns.message().await {
                if send.send(turn.text).is_err() {
                    return;
                }
            }
        });
        let models = Arc::clone(&self.0);
        let (sender, receiver) = tokio::sync::mpsc::channel(TOKEN_BUFFER);
        thread::spawn(move || {
            let mut next = || receive.recv().ok();
            let mut emit = |reply| sender.blocking_send(Ok(reply)).is_ok();
            if let Err(why) = models.chat(first, &asker, &mut next, &mut emit) {
                let _ = sender.blocking_send(Err(Status::failed_precondition(why)));
            }
        });
        Ok(Response::new(ReceiverStream::new(receiver)))
    }

    async fn generate(
        &self,
        request: Request<inference_api::GenerateRequest>,
    ) -> Result<Response<Self::GenerateStream>, Status> {
        let asker = self.permitted(&request, inference_api::GENERATION)?;
        let request = request.into_inner();
        let models = Arc::clone(&self.0);
        let (sender, receiver) = tokio::sync::mpsc::channel(TOKEN_BUFFER);
        thread::spawn(move || {
            let mut emit = |token| sender.blocking_send(Ok(token)).is_ok();
            if let Err(why) = models.generate(&request, &asker, &mut emit) {
                let _ = sender.blocking_send(Err(Status::failed_precondition(why)));
            }
        });
        Ok(Response::new(ReceiverStream::new(receiver)))
    }
}

/// Files a program holds, each named by its SHA-256, for [`serve_holder`]
/// to serve without the program speaking gRPC itself.
pub trait Holder: Send + Sync + 'static {
    /// Whether `file` may go to who asks, asked before every call: the
    /// file's audience. `file.member` is the cluster member api asks for,
    /// which api puts in, or empty for a program on this node; `caller` is
    /// the user that asked on the socket. Fails, with why, for one it
    /// isn't for.
    fn may(&self, file: &holder_api::File, caller: u32) -> Result<(), String>;

    /// The chunk list of the file named `sha256`, a record of `held`, for
    /// an asker whose weight in the file's herd is `weight`. Fails, with
    /// why, for one it doesn't hold.
    fn chunks(
        &self,
        held: &crate::Collection,
        sha256: [u8; 32],
        weight: u64,
    ) -> Result<holder_api::ChunkList, String>;

    /// How many bytes the file named `sha256` holds, which bounds every
    /// read of it. Fails, with why, for one it doesn't hold.
    fn length(&self, held: &crate::Collection, sha256: [u8; 32]) -> Result<u64, String>;

    /// `length` bytes of the file named `sha256` from `offset`, given to
    /// `emit` in pieces, in order, until done or until `emit` returns
    /// false, when the caller has gone. [`serve_holder`] asks only for a
    /// range within the file, and passes on no more than `length` bytes.
    /// Fails, with why, for a range it doesn't hold.
    fn read(
        &self,
        held: &crate::Collection,
        sha256: [u8; 32],
        offset: u64,
        length: u64,
        emit: &mut dyn FnMut(Vec<u8>) -> bool,
    ) -> Result<(), String>;
}

/// Serves `holder` as `holder.v1.Holder` on `listener`, a Unix socket, to
/// root and the users in `callers` alone (api, which passes members'
/// fetches on), each call on a thread of its own, until it fails.
pub fn serve_holder(
    holder: impl Holder,
    listener: UnixListener,
    callers: Vec<u32>,
) -> io::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        listener.set_nonblocking(true)?;
        let incoming = UnixListenerStream::new(tokio::net::UnixListener::from_std(listener)?);
        Server::builder()
            .add_service(HolderServer::new(Holding(Arc::new(holder), callers)))
            .serve_with_incoming(incoming)
            .await
            .map_err(io::Error::other)
    })
}

/// How many pieces a read holds for its reader.
const PIECE_BUFFER: usize = 16;

struct Holding<H>(Arc<H>, Vec<u32>);

impl<H> Holding<H> {
    /// The file a request names, if it may: root and the callers alone,
    /// for a member the holder says the file is for.
    async fn allowed<R>(
        &self,
        request: &Request<R>,
        file: Option<&holder_api::File>,
    ) -> Result<(crate::Collection, [u8; 32]), Status>
    where
        H: Holder,
    {
        let who = caller(request)?;
        if who != 0 && !self.1.contains(&who) {
            return Err(Status::permission_denied(format!(
                "user {who} may not read held files"
            )));
        }
        let file = file.ok_or_else(|| Status::invalid_argument("a range names no file"))?;
        let sha256: [u8; 32] = file
            .sha256
            .as_slice()
            .try_into()
            .map_err(|_| Status::invalid_argument("a file is named by its 32-byte SHA-256"))?;
        let held = crate::Collection::new(&file.namespace, &file.r#type);
        let (holder, file) = (Arc::clone(&self.0), file.clone());
        tokio::task::spawn_blocking(move || holder.may(&file, who))
            .await
            .map_err(|err| Status::internal(err.to_string()))?
            .map_err(Status::permission_denied)?;
        Ok((held, sha256))
    }
}

#[tonic::async_trait]
impl<H: Holder> holder_api::holder_server::Holder for Holding<H> {
    type ReadStream = ReceiverStream<Result<holder_api::Piece, Status>>;

    async fn chunks(
        &self,
        request: Request<holder_api::File>,
    ) -> Result<Response<holder_api::ChunkList>, Status> {
        let (held, sha256) = self.allowed(&request, Some(request.get_ref())).await?;
        let (holder, weight) = (Arc::clone(&self.0), request.get_ref().weight);
        tokio::task::spawn_blocking(move || holder.chunks(&held, sha256, weight))
            .await
            .map_err(|err| Status::internal(err.to_string()))?
            .map(Response::new)
            .map_err(Status::not_found)
    }

    async fn read(
        &self,
        request: Request<holder_api::Range>,
    ) -> Result<Response<Self::ReadStream>, Status> {
        let (held, sha256) = self
            .allowed(&request, request.get_ref().file.as_ref())
            .await?;
        let range = request.into_inner();
        let holder = Arc::clone(&self.0);
        // The reader picks the range: only one within the file is read.
        let (asked, named) = (Arc::clone(&holder), held.clone());
        let whole = tokio::task::spawn_blocking(move || asked.length(&named, sha256))
            .await
            .map_err(|err| Status::internal(err.to_string()))?
            .map_err(Status::not_found)?;
        if range
            .offset
            .checked_add(range.length)
            .is_none_or(|end| end > whole)
        {
            return Err(Status::out_of_range(format!(
                "{} bytes from {} run past the file's {whole} bytes",
                range.length, range.offset
            )));
        }
        let (sender, receiver) = tokio::sync::mpsc::channel(PIECE_BUFFER);
        thread::spawn(move || {
            // No more than was asked for, whatever the holder gives.
            let mut left = range.length;
            let mut emit = |mut data: Vec<u8>| {
                data.truncate(left.min(data.len() as u64) as usize);
                left -= data.len() as u64;
                !data.is_empty() && sender.blocking_send(Ok(holder_api::Piece { data })).is_ok()
            };
            if let Err(why) = holder.read(&held, sha256, range.offset, range.length, &mut emit) {
                let _ = sender.blocking_send(Err(Status::not_found(why)));
            }
        });
        Ok(Response::new(ReceiverStream::new(receiver)))
    }
}

/// What trustd does, for [`serve_trust`], which speaks gRPC for it. Each
/// call gets the caller's user, which the kernel gave the connection
/// (`SO_PEERCRED`), to decide whether that program may make it; a refusal
/// is `Err` with why, given back as `PermissionDenied`, and a failure is
/// `Ok(Err)`.
pub trait Trust: Send + Sync + 'static {
    fn seal(&self, caller: u32, request: trust_api::SealRequest) -> Answered<Vec<u8>>;
    fn unseal(&self, caller: u32, request: trust_api::UnsealRequest) -> Answered<Vec<u8>>;
    fn seal_with_password(&self, caller: u32, request: trust_api::SealRequest)
    -> Answered<Vec<u8>>;
    fn unseal_with_password(
        &self,
        caller: u32,
        request: trust_api::UnsealRequest,
    ) -> Answered<Vec<u8>>;
    fn extend(&self, caller: u32, pcr: u32, digest: [u8; 32]) -> Answered<()>;
    /// Break-glass recovery: checks `phrase`, typed at the console.
    fn recover(&self, caller: u32, phrase: &str) -> Answered<()>;
    /// Extends the history's NV index with a change's hash.
    fn extend_history(&self, caller: u32, change: [u8; 32]) -> Answered<()>;
    /// Extends the history's checkpoint index with `change`, the newest.
    fn extend_checkpoint(&self, caller: u32, change: [u8; 32]) -> Answered<()>;
    /// Commit the first slot of a verified replacement installation.
    fn commit_installation(&self, caller: u32, before: [u8; 32], slot: [u8; 32]) -> Answered<()>;
    /// Starts the history's orderly index again from zeros.
    fn reset_history(&self, caller: u32) -> Answered<()>;
    /// The history's orderly NV index and its checkpoint index, each once
    /// it has been extended.
    fn history(&self, caller: u32) -> Answered<crate::Indexes>;
    /// Who signed `documents`, if `signature` is by `signer` and the config
    /// CA in the anchors issued it.
    fn verify_config(
        &self,
        caller: u32,
        documents: &[u8],
        signature: &[u8],
        signer: &str,
    ) -> Answered<String>;
    /// Whom `node`'s server certificate names, if the node CA in the
    /// anchors issued it and its key is the certificate's.
    fn verify_identity(&self, caller: u32, node: &[u8]) -> Answered<String>;
    /// A quote over `nonce` and `exporter` (`attest::qualifying`).
    fn attest(&self, caller: u32, nonce: &[u8], exporter: &[u8]) -> Answered<trust_api::Evidence>;
    /// Stages `update`, an authenticated write of the Secure Boot variable
    /// `variable`, for the next two boots.
    fn stage_secure_boot(&self, caller: u32, variable: &str, update: &[u8]) -> Answered<()>;
    /// `secret` sealed ahead, to PCR 7 as the staged update leaves it, if
    /// one is staged and not yet in force.
    fn seal_ahead(&self, caller: u32, secret: &[u8]) -> Answered<Option<Vec<u8>>>;
    /// Writes the staged update, once it was sealed ahead this boot: its
    /// phase, as `SecureBootState` says it.
    fn write_secure_boot(&self, caller: u32, write: bool) -> Answered<trust_api::SecureBootState>;
    /// A vouch for `digest`: a quote of `attest::VOUCH_PCRS` for
    /// `attest::vouching(digest)`, with the logs.
    fn vouch(&self, caller: u32, digest: &[u8; 32]) -> Answered<trust_api::Evidence>;
    /// What another node ran, if `evidence` verifies for `nonce` over the
    /// session whose exporter value is `exporter`, or why not, as its own
    /// answer: a refusal is the call's.
    fn verify_evidence(
        &self,
        caller: u32,
        evidence: trust_api::Evidence,
        nonce: &[u8],
        exporter: &[u8],
    ) -> Answered<Result<trust_api::Verified, String>>;
    /// UEFI variable `name` of `vendor`: its attributes and data, or
    /// `None` if there's none.
    fn get_variable(
        &self,
        caller: u32,
        name: &str,
        vendor: &str,
    ) -> Answered<Option<(u32, Vec<u8>)>>;
    /// Sets UEFI variable `name` of `vendor`.
    fn set_variable(
        &self,
        caller: u32,
        name: &str,
        vendor: &str,
        attributes: u32,
        data: &[u8],
    ) -> Answered<()>;
    /// A SHA-256 to feed what a `Hash` call streams.
    fn hasher(&self, caller: u32) -> Result<Box<dyn Hasher>, String>;
    /// Verify the project's release and, when supplied, the organization's
    /// stamp against the same image bytes.
    fn verify_release(
        &self,
        caller: u32,
        release: Release<'_>,
        image: &[u8],
    ) -> Answered<trust_api::Release>;
}

/// A refusal (`Err`), or the call's own result.
pub type Answered<T> = Result<Result<T, String>, String>;

/// A SHA-256 being fed.
pub trait Hasher: Send {
    fn update(&mut self, bytes: &[u8]);
    fn finish(self: Box<Self>) -> [u8; 32];
}

/// How much of a call's stream trust takes in before the caller must wait
/// for it: several of the pieces a file is hashed in.
const HASH_WINDOW: u32 = 16 << 20;

/// The pieces that may wait to be hashed while more arrive.
const HASH_PIECES: usize = 4;

/// The largest HTTP/2 frame trust takes, the most its protocol allows, so
/// a piece arrives in few frames.
const HASH_FRAME: u32 = (1 << 24) - 1;

/// Serves `trust` on `listener`, a Unix socket, until it fails.
pub fn serve_trust(trust: impl Trust, listener: UnixListener) -> io::Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async move {
        listener.set_nonblocking(true)?;
        let incoming = UnixListenerStream::new(tokio::net::UnixListener::from_std(listener)?);
        // Windows wide enough that a file streamed in to be hashed never
        // waits on the window between its pieces.
        Server::builder()
            .initial_stream_window_size(Some(HASH_WINDOW))
            .initial_connection_window_size(Some(2 * HASH_WINDOW))
            .max_frame_size(Some(HASH_FRAME))
            .add_service(
                TrustServer::new(Trusted(Arc::new(trust))).max_decoding_message_size(MAX_MESSAGE),
            )
            .serve_with_incoming(incoming)
            .await
            .map_err(io::Error::other)
    })
}

struct Trusted<T>(Arc<T>);

/// The calling program's user, from its connection.
fn caller<R>(request: &Request<R>) -> Result<u32, Status> {
    request
        .extensions()
        .get::<tonic::transport::server::UdsConnectInfo>()
        .and_then(|info| info.peer_cred)
        .map(|credentials| credentials.uid())
        .ok_or_else(|| Status::permission_denied("the caller's user is unknown"))
}

/// Runs `call` off the runtime, and maps its answer to gRPC's.
async fn answer<T: Send + 'static>(
    call: impl FnOnce() -> Answered<T> + Send + 'static,
) -> Result<T, Status> {
    tokio::task::spawn_blocking(call)
        .await
        .map_err(|err| Status::internal(err.to_string()))?
        .map_err(Status::permission_denied)?
        .map_err(Status::failed_precondition)
}

#[tonic::async_trait]
impl<T: Trust> trust_api::trust_server::Trust for Trusted<T> {
    async fn seal(
        &self,
        request: Request<trust_api::SealRequest>,
    ) -> Result<Response<trust_api::Sealed>, Status> {
        let (who, trust) = (caller(&request)?, Arc::clone(&self.0));
        let request = request.into_inner();
        let sealed = answer(move || trust.seal(who, request)).await?;
        Ok(Response::new(trust_api::Sealed { sealed }))
    }

    async fn unseal(
        &self,
        request: Request<trust_api::UnsealRequest>,
    ) -> Result<Response<trust_api::Secret>, Status> {
        let (who, trust) = (caller(&request)?, Arc::clone(&self.0));
        let request = request.into_inner();
        let secret = answer(move || trust.unseal(who, request)).await?;
        Ok(Response::new(trust_api::Secret { secret }))
    }

    async fn seal_with_password(
        &self,
        request: Request<trust_api::SealRequest>,
    ) -> Result<Response<trust_api::Sealed>, Status> {
        let (who, trust) = (caller(&request)?, Arc::clone(&self.0));
        let request = request.into_inner();
        let sealed = answer(move || trust.seal_with_password(who, request)).await?;
        Ok(Response::new(trust_api::Sealed { sealed }))
    }

    async fn unseal_with_password(
        &self,
        request: Request<trust_api::UnsealRequest>,
    ) -> Result<Response<trust_api::Secret>, Status> {
        let (who, trust) = (caller(&request)?, Arc::clone(&self.0));
        let request = request.into_inner();
        let secret = answer(move || trust.unseal_with_password(who, request)).await?;
        Ok(Response::new(trust_api::Secret { secret }))
    }

    async fn extend_history(
        &self,
        request: Request<trust_api::Digest>,
    ) -> Result<Response<trust_api::Done>, Status> {
        let (who, trust) = (caller(&request)?, Arc::clone(&self.0));
        let change: [u8; 32] = request
            .into_inner()
            .sha256
            .try_into()
            .map_err(|_| Status::invalid_argument("a change's hash is 32 bytes"))?;
        answer(move || trust.extend_history(who, change)).await?;
        Ok(Response::new(trust_api::Done {}))
    }

    async fn reset_history(
        &self,
        request: Request<trust_api::Done>,
    ) -> Result<Response<trust_api::Done>, Status> {
        let (who, trust) = (caller(&request)?, Arc::clone(&self.0));
        answer(move || trust.reset_history(who)).await?;
        Ok(Response::new(trust_api::Done {}))
    }

    async fn extend_checkpoint(
        &self,
        request: Request<trust_api::Digest>,
    ) -> Result<Response<trust_api::Done>, Status> {
        let (who, trust) = (caller(&request)?, Arc::clone(&self.0));
        let change: [u8; 32] = request
            .into_inner()
            .sha256
            .try_into()
            .map_err(|_| Status::invalid_argument("a change's hash is 32 bytes"))?;
        answer(move || trust.extend_checkpoint(who, change)).await?;
        Ok(Response::new(trust_api::Done {}))
    }

    async fn commit_installation(
        &self,
        request: Request<trust_api::Installation>,
    ) -> Result<Response<trust_api::Done>, Status> {
        let (who, trust) = (caller(&request)?, Arc::clone(&self.0));
        let request = request.into_inner();
        let before = request
            .before
            .try_into()
            .map_err(|_| Status::invalid_argument("a checkpoint is 32 bytes"))?;
        let slot = request
            .slot
            .try_into()
            .map_err(|_| Status::invalid_argument("a slot hash is 32 bytes"))?;
        answer(move || trust.commit_installation(who, before, slot)).await?;
        Ok(Response::new(trust_api::Done {}))
    }

    async fn verify_config(
        &self,
        request: Request<trust_api::SignedConfig>,
    ) -> Result<Response<trust_api::Signer>, Status> {
        let (who, trust) = (caller(&request)?, Arc::clone(&self.0));
        let signed = request.into_inner();
        let name = answer(move || {
            trust.verify_config(who, &signed.documents, &signed.signature, &signed.signer)
        })
        .await?;
        Ok(Response::new(trust_api::Signer { name }))
    }

    async fn verify_identity(
        &self,
        request: Request<trust_api::Identity>,
    ) -> Result<Response<trust_api::Signer>, Status> {
        let (who, trust) = (caller(&request)?, Arc::clone(&self.0));
        let node = request.into_inner().node;
        let name = answer(move || trust.verify_identity(who, &node)).await?;
        Ok(Response::new(trust_api::Signer { name }))
    }

    async fn verify_evidence(
        &self,
        request: Request<trust_api::EvidenceCheck>,
    ) -> Result<Response<trust_api::Verification>, Status> {
        use trust_api::verification::Result as Checked;
        let (who, trust) = (caller(&request)?, Arc::clone(&self.0));
        let check = request.into_inner();
        let evidence = check
            .evidence
            .ok_or_else(|| Status::invalid_argument("no evidence"))?;
        let result = match answer(move || {
            trust.verify_evidence(who, evidence, &check.nonce, &check.exporter)
        })
        .await?
        {
            Ok(verified) => Checked::Verified(verified),
            Err(why) => Checked::Refuted(why),
        };
        Ok(Response::new(trust_api::Verification {
            result: Some(result),
        }))
    }

    async fn get_variable(
        &self,
        request: Request<trust_api::Variable>,
    ) -> Result<Response<trust_api::VariableData>, Status> {
        let (who, trust) = (caller(&request)?, Arc::clone(&self.0));
        let variable = request.into_inner();
        let found =
            answer(move || trust.get_variable(who, &variable.name, &variable.vendor)).await?;
        Ok(Response::new(match found {
            Some((attributes, data)) => trust_api::VariableData {
                data: Some(data),
                attributes,
            },
            None => trust_api::VariableData::default(),
        }))
    }

    async fn set_variable(
        &self,
        request: Request<trust_api::VariableWrite>,
    ) -> Result<Response<trust_api::Done>, Status> {
        let (who, trust) = (caller(&request)?, Arc::clone(&self.0));
        let write = request.into_inner();
        answer(move || {
            trust.set_variable(
                who,
                &write.name,
                &write.vendor,
                write.attributes,
                &write.data,
            )
        })
        .await?;
        Ok(Response::new(trust_api::Done {}))
    }

    async fn stage_secure_boot(
        &self,
        request: Request<trust_api::SecureBootUpdate>,
    ) -> Result<Response<trust_api::Done>, Status> {
        let (who, trust) = (caller(&request)?, Arc::clone(&self.0));
        let update = request.into_inner();
        answer(move || trust.stage_secure_boot(who, &update.variable, &update.update)).await?;
        Ok(Response::new(trust_api::Done {}))
    }

    async fn seal_ahead(
        &self,
        request: Request<trust_api::SealAheadRequest>,
    ) -> Result<Response<trust_api::SealedAhead>, Status> {
        let (who, trust) = (caller(&request)?, Arc::clone(&self.0));
        let secret = request.into_inner().secret;
        let sealed = answer(move || trust.seal_ahead(who, &secret)).await?;
        Ok(Response::new(trust_api::SealedAhead { sealed }))
    }

    async fn write_secure_boot(
        &self,
        request: Request<trust_api::SecureBootWrite>,
    ) -> Result<Response<trust_api::SecureBootState>, Status> {
        let (who, trust) = (caller(&request)?, Arc::clone(&self.0));
        let write = request.into_inner().write;
        Ok(Response::new(
            answer(move || trust.write_secure_boot(who, write)).await?,
        ))
    }

    async fn history(
        &self,
        request: Request<trust_api::Done>,
    ) -> Result<Response<trust_api::HistoryValue>, Status> {
        let (who, trust) = (caller(&request)?, Arc::clone(&self.0));
        let (value, checkpoint) = answer(move || trust.history(who)).await?;
        Ok(Response::new(trust_api::HistoryValue {
            value: value.map(|value| value.to_vec()),
            checkpoint: checkpoint.map(|value| value.to_vec()),
        }))
    }

    async fn recover(
        &self,
        request: Request<trust_api::RecoverRequest>,
    ) -> Result<Response<trust_api::Done>, Status> {
        let (who, trust) = (caller(&request)?, Arc::clone(&self.0));
        let phrase = request.into_inner().phrase;
        answer(move || trust.recover(who, &phrase)).await?;
        Ok(Response::new(trust_api::Done {}))
    }

    async fn extend(
        &self,
        request: Request<trust_api::ExtendRequest>,
    ) -> Result<Response<trust_api::Done>, Status> {
        let (who, trust) = (caller(&request)?, Arc::clone(&self.0));
        let request = request.into_inner();
        let digest: [u8; 32] = request
            .digest
            .try_into()
            .map_err(|_| Status::invalid_argument("a SHA-256 digest is 32 bytes"))?;
        answer(move || trust.extend(who, request.pcr, digest)).await?;
        Ok(Response::new(trust_api::Done {}))
    }

    async fn attest(
        &self,
        request: Request<trust_api::AttestRequest>,
    ) -> Result<Response<trust_api::Evidence>, Status> {
        let (who, trust) = (caller(&request)?, Arc::clone(&self.0));
        let request = request.into_inner();
        Ok(Response::new(
            answer(move || trust.attest(who, &request.nonce, &request.exporter)).await?,
        ))
    }

    async fn vouch(
        &self,
        request: Request<trust_api::Digest>,
    ) -> Result<Response<trust_api::Evidence>, Status> {
        let (who, trust) = (caller(&request)?, Arc::clone(&self.0));
        let digest: [u8; 32] = request
            .into_inner()
            .sha256
            .try_into()
            .map_err(|_| Status::invalid_argument("a vouch is for a SHA-256"))?;
        Ok(Response::new(
            answer(move || trust.vouch(who, &digest)).await?,
        ))
    }

    async fn hash(
        &self,
        request: Request<Streaming<trust_api::Chunk>>,
    ) -> Result<Response<trust_api::Digest>, Status> {
        let who = caller(&request)?;
        let mut hasher = self.0.hasher(who).map_err(Status::permission_denied)?;
        let mut chunks = request.into_inner();
        // Hashed on a thread of its own while the next pieces arrive, so
        // the stream and the hashing take as long as the slower.
        let (pieces, mut heard) = tokio::sync::mpsc::channel::<Vec<u8>>(HASH_PIECES);
        let hashing = tokio::task::spawn_blocking(move || {
            while let Some(piece) = heard.blocking_recv() {
                hasher.update(&piece);
            }
            hasher.finish()
        });
        while let Some(chunk) = chunks.message().await? {
            if pieces.send(chunk.data).await.is_err() {
                break;
            }
        }
        drop(pieces);
        let digest = hashing
            .await
            .map_err(|err| Status::internal(err.to_string()))?;
        Ok(Response::new(trust_api::Digest {
            sha256: digest.to_vec(),
        }))
    }

    async fn verify_release(
        &self,
        request: Request<Streaming<trust_api::ReleaseChunk>>,
    ) -> Result<Response<trust_api::Release>, Status> {
        let (who, trust) = (caller(&request)?, Arc::clone(&self.0));
        let mut chunks = request.into_inner();
        let first = chunks
            .message()
            .await?
            .ok_or_else(|| Status::invalid_argument("missing release"))?;
        let mut image = first.image;
        while let Some(chunk) = chunks.message().await? {
            if chunk.manifest.is_some()
                || chunk.signature.is_some()
                || chunk.certificate.is_some()
                || chunk.stamp.is_some()
                || chunk.stamp_signature.is_some()
            {
                return Err(Status::invalid_argument(
                    "release metadata must occur only in the first chunk",
                ));
            }
            image.extend_from_slice(&chunk.image);
        }
        let release = answer(move || {
            let stamp = match (first.stamp.as_deref(), first.stamp_signature.as_deref()) {
                (None, None) => None,
                (Some(text), Some(signature)) => Some((text, signature)),
                _ => return Err("the stamp and its signature must travel together".to_owned()),
            };
            trust.verify_release(
                who,
                Release {
                    size: image.len() as u64,
                    manifest: first.manifest.as_deref().unwrap_or_default(),
                    signature: first.signature.as_deref().unwrap_or_default(),
                    certificate: first.certificate.as_deref(),
                    stamp,
                },
                &image,
            )
        })
        .await?;
        Ok(Response::new(release))
    }
}

#[cfg(test)]
mod hiding {
    /// Every intent, config or one with a lifetime, is served as applied:
    /// `unsourced` hides no link in one, while a state record naming the
    /// same loses it.
    #[test]
    fn unsourced_leaves_every_intent_as_applied() {
        use crate::{Collection, Key, Store};
        let store = Store::new();
        let writer = store.writer();
        let hidden = "hidden.Thing.v1.state/a";
        let config = Collection::of("lab.Pointer.v1");
        let asks = Collection::of("lab.Ask.v1");
        let states = Collection::of("lab.Thing.v1.state");
        store
            .claim_intent(
                writer,
                std::slice::from_ref(&config),
                None,
                "description: a pointer for the test\nfields:\n  - name: name\n    type: text\n    description: its name\n  - name: target\n    type: text\n    link: record\n    description: what it points to\n",
            )
            .unwrap();
        store
            .claim_intent(
                writer,
                std::slice::from_ref(&asks),
                Some(std::time::Duration::from_secs(3600)),
                "description: an ask for the test\nresult: lab.Ask.v1.state\n",
            )
            .unwrap();
        store
            .claim_described(
                writer,
                std::slice::from_ref(&states),
                "description: a type for the test\n",
            )
            .unwrap();
        let spec = format!("name: p\ntarget: {hidden}\nsource: {hidden}\n").into_bytes();
        store
            .write_intents(
                std::slice::from_ref(&config),
                &[(Key::of("lab.Pointer.v1", "p"), spec.clone())],
            )
            .unwrap();
        let asked = format!("target: {hidden}\nsource: {hidden}\n").into_bytes();
        store
            .ask(Key::of("lab.Ask.v1", "1"), asked.clone())
            .unwrap();
        store
            .create(
                writer,
                Key::of("lab.Thing.v1.state", "a"),
                format!("x: 1\nsource: {hidden}\n").into_bytes(),
            )
            .unwrap();
        let reads = |key: &Key| key.namespace() != "hidden";
        let served = |key: Key| super::unsourced(&store, store.get(&key).unwrap(), reads).spec;
        assert_eq!(served(Key::of("lab.Pointer.v1", "p")), spec);
        assert_eq!(served(Key::of("lab.Ask.v1", "1")), asked);
        assert_eq!(served(Key::of("lab.Thing.v1.state", "a")), b"x: 1\n");
    }

    /// A condition's source loses each address its reader can't read, and
    /// keeps what names nothing, and what the reader may read.
    #[test]
    fn a_conditions_source_hides_what_its_reader_cant_read() {
        let condition = crate::Condition {
            namespace: "node".into(),
            name: "ready".into(),
            status: false,
            reason: String::new(),
            since: String::new(),
            source: vec![
                "network/online".into(),
                "trust.Tpm.v1.state#nv-writes".into(),
                "network.Link.v1.state/*".into(),
            ],
        };
        // A reader of network alone.
        let reads = |key: &crate::Key| key.namespace() == "network";
        let shown = super::unsourced_condition(condition, reads);
        assert_eq!(shown.source, ["network/online", "network.Link.v1.state/*"]);
    }
}

#[cfg(test)]
mod addresses {
    use super::OnBehalf;
    use crate::Key;

    /// Who a call is made for, as its metadata names it, pinned.
    #[test]
    fn on_behalf_reads_as_it_did() {
        let document = Key::of("lab.Duty.v1", "d");
        let intent = Key::of("inference.Ask.v1", "1797263245.10");
        assert!(matches!(OnBehalf::parse("node"), Some(OnBehalf::Node)));
        assert!(matches!(OnBehalf::parse("grant:ab"), Some(OnBehalf::Grant(id)) if id == "ab"));
        assert!(
            matches!(OnBehalf::parse("document:lab.Duty.v1/d"), Some(OnBehalf::Document(key)) if key == document)
        );
        assert!(
            matches!(OnBehalf::parse("intent:inference.Ask.v1/1797263245.10"), Some(OnBehalf::Intent(key)) if key == intent)
        );
        for text in ["document:a/b", "intent:a", "nobody", "document:"] {
            assert!(OnBehalf::parse(text).is_none(), "{text}");
        }
        // Inputs no writer makes, which can't be addressed.
        for text in [
            "document:a/b.C.v1/c#d",
            "intent:a/b.C.v1/*",
            "intent:a.x/b.C.v1/c",
        ] {
            assert!(OnBehalf::parse(text).is_none(), "{text}");
        }
    }
}

#[cfg(test)]
mod pilot {
    use super::{Grant, Node, Service};
    use crate::{Collection, Store};
    use std::{sync::Arc, time::Duration};

    fn forwarded(member: &[&str], program: Option<&[&str]>) -> Grant {
        let mut request = tonic::Request::new(());
        let lines = |items: &[&str]| {
            items
                .iter()
                .map(|line| line.to_string())
                .collect::<Vec<_>>()
        };
        super::forward_read(&mut request, &lines(member), program.map(lines).as_deref()).unwrap();
        Grant::forwarded(&request)
    }

    #[test]
    fn carried_reads_require_both_grants_and_preserve_partial_restrictions() {
        let ns = "lab.remote";
        // Identical kind, different classes. The facet words are arbitrary.
        let private = "lab.remote.Item.v1.report";
        let public = "lab.remote.Item.v1.secret";
        let service = Service {
            node: Node::default(),
            store: Arc::new(Store::new()),
            writers: Arc::default(),
        };
        let writer = service.store.writer();
        service
            .store
            .claim_secret_described(
                writer,
                &[Collection::new(ns, private)],
                "description: private\n",
            )
            .unwrap();
        service
            .store
            .claim_described(
                writer,
                &[Collection::new(ns, public)],
                "description: public\n",
            )
            .unwrap();
        let exact = "r:lab.remote.Item";
        let cases: &[(&[&str], &[&str], bool, bool)] = &[
            (&["r"], &[exact], true, false),
            (&["r:lab.remote"], &[exact], true, false),
            (&[exact], &[exact], true, true),
            (&[exact], &["rx:lab.remote.Item"], true, true),
            (&["r:lab"], &[exact], false, false),
            (&["r:lab.remote.Other"], &[exact], false, false),
            (&["w:lab.remote.Item"], &[exact], false, false),
            (&[], &[exact], false, false),
            (&["r", exact], &["r:lab.remote", exact], true, true),
            // Neither line covered the other before this change.
            (
                &["rx:lab.remote.Item"],
                &["rw:lab.remote.Item"],
                false,
                false,
            ),
        ];
        for &(left, right, visible, explicit) in cases {
            for (member, program) in [(left, right), (right, left)] {
                let held = forwarded(member, Some(program));
                for (ty, allowed) in [(public, visible), (private, explicit)] {
                    for target in [ty.to_owned(), format!("{ty}.schema")] {
                        assert_eq!(
                            service.reads(&held, ns, &target),
                            allowed,
                            "{target} {member:?} {program:?}"
                        );
                        assert_eq!(
                            service.sees(&held, ns, &target),
                            allowed,
                            "{target} {member:?} {program:?}"
                        );
                    }
                }
            }
        }
        for grant in ["r", "r:lab.remote", exact, "x:lab.remote.Item"] {
            let held = forwarded(&[grant], None);
            for (ty, class) in [(public, pki::Class::State), (private, pki::Class::Secret)] {
                assert_eq!(
                    service.reads(&held, ns, ty),
                    pki::may(&[grant.into()], 'r', ty, class)
                );
            }
        }
    }

    #[test]
    fn fetch_never_consumes_a_secret_without_both_exact_grants() {
        let ns = "lab.remote";
        let ty = "lab.remote.Item.v1.report";
        let exact = "r:lab.remote.Item";
        let service = Service {
            node: Node {
                api: Some(11),
                ..Node::default()
            },
            store: Arc::new(Store::new()),
            writers: Arc::default(),
        };
        let writer = service.store.writer();
        let collection = Collection::new(ns, ty);
        service
            .store
            .claim_secret_described(
                writer,
                std::slice::from_ref(&collection),
                "description: private\n",
            )
            .unwrap();
        let key = crate::Key::new(ns, ty, "default");
        let fetch =
            |who, held: &Grant| service.fetch_for(who, held, "member", key.clone()).unwrap();
        service
            .store
            .create(writer, key.clone(), b"once".to_vec())
            .unwrap();
        for held in [
            forwarded(&["r"], Some(&[exact])),
            forwarded(&[exact], Some(&["r:lab.remote"])),
            forwarded(&[exact], Some(&[])),
            forwarded(&["r"], None),
            Grant::default(),
        ] {
            assert!(fetch(11, &held).is_none());
            assert_eq!(service.store.waiting(&collection).len(), 1);
        }
        let both = forwarded(&[exact], Some(&[exact]));
        assert!(fetch(0, &both).is_none());
        assert!(fetch(12, &both).is_none());
        assert_eq!(fetch(11, &both).unwrap().spec, b"once");
        assert!(fetch(11, &both).is_none());
        service
            .store
            .create(writer, key.clone(), b"direct".to_vec())
            .unwrap();
        assert_eq!(
            fetch(11, &forwarded(&[exact], None)).unwrap().spec,
            b"direct"
        );
    }

    #[test]
    fn forwarding_replaces_supplied_headers_and_incomplete_pairs_deny_access() {
        use super::{MEMBER_READS, PERMISSIONS, PROGRAM_READS, forward_read};
        let exact = vec!["r:lab.remote.Item".to_owned()];
        let mut request = tonic::Request::new(());
        let denied = |request: &tonic::Request<()>| {
            let held = Grant::forwarded(request);
            assert!(!held.allows(false, |lines| pki::may(
                lines,
                'r',
                "lab.remote.Item.v1",
                pki::Class::State
            )));
        };
        denied(&request);
        for name in [PERMISSIONS, MEMBER_READS, PROGRAM_READS] {
            request.metadata_mut().append(name, "r".parse().unwrap());
            request
                .metadata_mut()
                .append(name, exact[0].parse().unwrap());
        }
        forward_read(&mut request, &[], None).unwrap();
        denied(&request);
        assert!(!request.metadata().contains_key(MEMBER_READS));
        assert!(!request.metadata().contains_key(PROGRAM_READS));
        for name in [PERMISSIONS, MEMBER_READS, PROGRAM_READS] {
            forward_read(&mut request, &exact, Some(&exact)).unwrap();
            request.metadata_mut().remove(name);
            denied(&request);
            forward_read(&mut request, &exact, Some(&exact)).unwrap();
            request.metadata_mut().append(name, "r".parse().unwrap());
            denied(&request);
            request.metadata_mut().insert(name, "bad".parse().unwrap());
            denied(&request);
        }
        assert!(forward_read(&mut request, &exact, Some(&["r,invalid".into()])).is_err());
        denied(&request);
    }

    #[test]
    fn namespace_schemas_have_the_same_exact_reach_in_the_catalog_and_on_read() {
        let store = Arc::new(Store::new());
        let service = Service {
            node: Node::default(),
            store,
            writers: Arc::default(),
        };
        let grant = |line: String| Grant {
            evidence: Default::default(),
            permissions: vec![line],
            who: None,
            limits: Vec::new(),
        };
        for ns in [
            "lab",
            "lab.remote",
            "lab.remote.tools",
            "lab.schema",
            "lab.series",
        ] {
            service
                .store
                .describe_declared(ns, "the namespace")
                .unwrap();
            let ty = format!("{ns}.schema");
            let key = crate::Key::new(ns, &ty, "default");
            assert!(service.store.get(&key).is_some(), "{key}");
            let exact = grant(format!("r:{ns}"));
            let mut refused = vec![
                format!("r:{ns}.Run"),
                format!("r:{ns}.schema"),
                format!("x:{ns}"),
            ];
            refused.extend(
                ns.match_indices('.')
                    .map(|(i, _)| format!("r:{}", &ns[..i])),
            );
            for target in [ty, super::authority::conditions(ns)] {
                assert!(service.sees(&exact, ns, &target));
                assert!(service.reads(&exact, ns, &target));
                for line in &refused {
                    let denied = grant(line.clone());
                    let delegated = Grant {
                        limits: vec![denied.permissions.clone()],
                        ..exact.clone()
                    };
                    for held in [&denied, &delegated] {
                        assert!(!service.sees(held, ns, &target), "{line} saw {target}");
                        assert!(!service.reads(held, ns, &target), "{line} read {target}");
                    }
                }
            }
        }
    }

    #[test]
    fn seeing_a_schema_requires_access_to_the_subject_even_for_a_delegate() {
        let ns = "lab.remote";
        let secret = "lab.remote.Key.v1.secret";
        let schema = format!("{secret}.schema");
        let store = Arc::new(Store::new());
        store
            .claim_secret_described(
                store.writer(),
                &[Collection::new(ns, secret)],
                "description: a key\n",
            )
            .unwrap();
        let service = Service {
            node: Node {
                writers: Some([((ns.to_owned(), secret.to_owned()), 11)].into()),
                ..Node::default()
            },
            store,
            writers: Arc::default(),
        };
        let broad = Grant {
            evidence: Default::default(),
            who: None,
            permissions: vec![format!("r:{ns}")],
            limits: Vec::new(),
        };
        let owner = Grant {
            evidence: Default::default(),
            who: Some(11),
            permissions: vec![],
            limits: Vec::new(),
        };
        let delegated = Grant {
            limits: vec![broad.permissions.clone()],
            ..owner.clone()
        };
        let granted = Grant {
            limits: vec![vec![format!("r:{ns}.Key")]],
            ..owner.clone()
        };
        for (held, allowed) in [
            (&owner, true),
            (&broad, false),
            (&delegated, false),
            (&granted, true),
        ] {
            assert_eq!(service.sees(held, ns, &schema), allowed);
            assert_eq!(service.reads(held, ns, &schema), allowed);
        }
    }

    #[test]
    fn the_verdict_writer_cannot_read_another_writers_result() {
        let ns = "lab.remote";
        let request = "lab.remote.Probe.v1";
        let state = "lab.remote.Probe.v1.state";
        let program = 11;
        let judge = 12;
        let store = Arc::new(Store::new());
        let writer = store.writer();
        store
            .claim_intent(
                writer,
                &[Collection::new(ns, request)],
                Some(Duration::from_secs(60)),
                &format!("description: a request\nresult: {state}\n"),
            )
            .unwrap();
        store
            .claim_unmarked_described(
                writer,
                &[Collection::new(ns, state)],
                "description: an answer\n",
            )
            .unwrap();
        let node = Node {
            judges: [(ns.to_owned(), judge)].into_iter().collect(),
            writers: Some(
                [
                    ((ns.to_owned(), request.into()), program),
                    ((ns.to_owned(), state.into()), program),
                    (
                        (ns.to_owned(), crate::configuration::verdict_type(ns)),
                        judge,
                    ),
                ]
                .into(),
            ),
            ..Node::default()
        };
        let service = Service {
            node,
            store,
            writers: Arc::default(),
        };
        let held = |who, permissions: &[&str]| Grant {
            evidence: Default::default(),
            who,
            permissions: permissions.iter().map(|s| s.to_string()).collect(),
            limits: Vec::new(),
        };
        let owner = held(Some(program), &[]);
        let verdict = held(Some(judge), &[]);
        let run = held(None, &["x:lab.remote.Probe"]);
        let read = held(None, &["r:lab.remote"]);
        let parent = held(None, &["rx:lab"]);
        for ty in [request, state] {
            assert!(service.reads(&owner, ns, ty));
            assert!(!service.sees(&parent, ns, ty));
            assert_eq!(service.sees(&run, ns, ty), ty == request);
            assert_eq!(
                service.sees(&run, ns, &format!("{ty}.schema")),
                ty == request
            );
            assert_eq!(
                service.reads(&run, ns, &format!("{ty}.schema")),
                ty == request
            );
            assert!(!service.reads(&run, ns, ty));
            // A reader learns what can be requested, never what was.
            assert_eq!(service.reads(&read, ns, ty), ty == state);
            assert_eq!(service.sees(&read, ns, ty), ty == state);
            assert!(service.reads(&read, ns, &format!("{ty}.schema")));
            assert_eq!(service.reads(&verdict, ns, ty), ty == request);
            assert_eq!(service.sees(&verdict, ns, ty), ty == request);
            let limited = Grant {
                limits: vec![run.permissions.clone()],
                ..read.clone()
            };
            for target in [ty.to_owned(), format!("{ty}.schema")] {
                for held in [&parent, &limited] {
                    assert!(!service.sees(held, ns, &target), "{target}");
                    assert!(!service.reads(held, ns, &target), "{target}");
                }
            }
        }
        // The original pilot recorded a grant for this unclaimed spelling.
        // Neither the spelling nor a schema lookup can create that grant.
        let result = "lab.remote.Probe.v1.result";
        assert!(!service.owned(Some(judge), ns, result));
        assert!(!service.reads(&verdict, ns, result));
        assert!(!service.sees(&verdict, ns, result));
        assert!(!service.reads(&verdict, ns, &format!("{result}.schema")));
        assert!(!service.owned(Some(judge), ns, state));
    }

    #[test]
    fn resolving_a_definition_obeys_every_delegated_read_limit() {
        let ns = "garden.labels";
        let ty = "garden.labels.Definition.v1.definition";
        let service = Service {
            node: Node {
                writers: Some([((ns.to_owned(), ty.to_owned()), 21)].into()),
                ..Node::default()
            },
            store: Arc::new(Store::new()),
            writers: Arc::default(),
        };
        let read = vec!["r:garden.labels.Definition".to_string()];
        let run = vec!["x:garden.labels.Definition".to_string()];
        let allowed = |who, permissions, limits| {
            service.definition_reader(Some(Grant {
                evidence: Default::default(),
                who,
                permissions,
                limits,
            }))(&service.store.state(), ns, ty)
        };
        assert!(allowed(Some(21), vec![], vec![read.clone()]));
        assert!(!allowed(Some(21), vec![], vec![read.clone(), run.clone()]));
        assert!(!allowed(Some(22), vec![], vec![read.clone()]));
        assert!(allowed(None, read.clone(), vec![read.clone()]));
        assert!(!allowed(None, read, vec![run]));
    }

    #[test]
    fn a_writer_cannot_acquire_a_judges_authority_by_name() {
        use crate::configuration::{CURRENT, Role::*};
        let ns = "lab.remote";
        let stock = CURRENT.address(ns, Verdict);
        let changed = CURRENT
            .with(&[
                (Verdict, "Decision.v3"),
                (Proposal, "Input.v2"),
                (Rule, "Requirement.v2.definition"),
                (RuleState, "Test.v7"),
                (Expanded, "Value.v1"),
                (Accepted, "Previous.v3"),
            ])
            .unwrap();
        let claim = super::store_api::ClaimRequest::default();
        let mut service = Service {
            store: Arc::new(Store::with_configuration(changed)),
            node: Node {
                writers: Some(
                    [
                        ((ns.to_owned(), stock.clone()), 1),
                        ((ns.to_owned(), changed.address(ns, Verdict)), 2),
                    ]
                    .into(),
                ),
                restorer: Some(3),
                ..Node::default()
            },
            writers: Arc::default(),
        };
        assert!(service.node.check_roles(changed).is_err());
        assert!(!service.may_claim(2, ns, &changed.address(ns, Verdict), &claim));
        service.node.judges.insert(ns.to_owned(), 1);
        assert!(service.node.check_roles(changed).is_err());
        service.node.judges.insert(ns.to_owned(), 2);
        service.node.check_roles(changed).unwrap();
        assert!(service.node.check_roles(CURRENT).is_err());
        assert!(service.may_claim(1, ns, &stock, &claim));
        assert!(!service.owned(Some(2), ns, &stock));
        for role in [Verdict, Proposal, Rule, RuleState, Accepted, Expanded] {
            let ty = changed.address(ns, role);
            assert!(service.owned(Some(2), ns, &ty));
            assert!(!service.owned(Some(1), ns, &ty));
            assert!(!service.may_claim(1, ns, &ty, &claim));
            assert_eq!(
                service.may_claim(2, ns, &ty, &claim),
                !matches!(role, Expanded | Proposal)
            );
            assert_eq!(service.may_claim(3, ns, &ty, &claim), role == Expanded);
            assert!(!service.owned(Some(2), "lab", &changed.address("lab", role)));
            let secret = super::store_api::ClaimRequest {
                secret: true,
                ..Default::default()
            };
            assert!(!service.may_claim(2, ns, &ty, &secret));
        }
    }

    /// Exercise the writer, admission, schema lookup, read grant and
    /// serialized points. The caller has no special discovery permission.
    #[test]
    fn telemetry_decisions() {
        use crate::{Key, telemetry};
        use std::fmt::Write as _;
        let ns = "lab.remote";
        let mut rows =
            String::from("catalog\trole\tgrant\tfound\tmark\tmeasure\tseries\tpoint\tselect\n");
        for (i, facet) in [".state", ".result", ".telemetry", ""].iter().enumerate() {
            let ty = format!("{ns}.Gauge.v2{facet}");
            let schema = format!("{ty}.schema");
            let graph = format!("{ty}.series");
            let description = |role: &str| {
                format!(
                    "description: a gauge\nfields:\n  - name: reading\n    type: integer\n    description: water level\n    value: {role}\n"
                )
            };
            let public = description("measurement");
            let masked = description("measurement\n    sensitive: true");
            let fact = description("fact");
            for role in [
                "absent",
                "public",
                "unmarked",
                "excluded",
                "masked",
                "fact",
                "retracted",
                "reclassified",
                "secret",
                "config",
                "released",
            ] {
                let store = Arc::new(Store::new());
                store.bound_series(crate::series::Bound {
                    window: Duration::from_secs(60),
                    points: 64,
                });
                let w = store.writer();
                let cols = [Collection::new(ns, &ty)];
                match role {
                    "absent" => (),
                    "unmarked" => store.claim_unmarked_described(w, &cols, &public).unwrap(),
                    "excluded" => store
                        .claim_described(w, &cols, &format!("reference: no\n{public}"))
                        .unwrap(),
                    "masked" => store.claim_described(w, &cols, &masked).unwrap(),
                    "fact" => store.claim_described(w, &cols, &fact).unwrap(),
                    "secret" => store.claim_secret_described(w, &cols, &public).unwrap(),
                    "config" => store.claim_intent(w, &cols, None, &public).unwrap(),
                    _ => store.claim_described(w, &cols, &public).unwrap(),
                }
                if !matches!(role, "absent" | "config") {
                    store
                        .create(w, Key::new(ns, &ty, "west"), b"reading: 7\n".to_vec())
                        .unwrap();
                }
                match role {
                    "retracted" => store.claim_described(w, &cols, &masked).unwrap(),
                    "reclassified" => store.claim_described(w, &cols, &fact).unwrap(),
                    "released" => store.release(w),
                    _ => (),
                }
                let service = Service {
                    store,
                    node: Node {
                        writers: Some([((ns.to_owned(), ty.clone()), 11)].into_iter().collect()),
                        ..Node::default()
                    },
                    writers: Arc::default(),
                };
                for (grant, who, permission, also, allowed) in [
                    ("all", 12, "r", None, true),
                    ("space", 12, "r:lab.remote", None, true),
                    ("kind", 12, "r:lab.remote.Gauge", None, true),
                    ("sibling", 12, "r:lab.remote.Other", None, false),
                    ("parent", 12, "r:lab", None, false),
                    ("writer", 11, "", None, true),
                    ("delegated", 12, "r", Some("r:lab.remote.Gauge"), true),
                    ("restricted", 12, "r", Some("r:lab"), false),
                    ("limited-writer", 11, "", Some("r:lab"), true),
                    ("none", 12, "", None, false),
                ] {
                    let held = Grant {
                        evidence: Default::default(),
                        who: Some(who),
                        permissions: if permission.is_empty() {
                            vec![]
                        } else {
                            vec![permission.to_owned()]
                        },
                        limits: also
                            .into_iter()
                            .map(|scope: &str| vec![scope.to_owned()])
                            .collect(),
                    };
                    let get = |name: &str, id| {
                        service
                            .reads(&held, ns, name)
                            .then(|| service.store.get(&Key::new(ns, name, id)))
                            .flatten()
                    };
                    let source = get(&schema, "default");
                    let obs = source
                        .as_ref()
                        .and_then(|r| telemetry::discover(ns, &schema, "default", &r.spec));
                    let found = obs.is_some();
                    let mark = obs.as_ref().is_some_and(|o| o.marked);
                    let measure = obs
                        .as_ref()
                        .is_some_and(|o| o.measurements.contains("reading"));
                    let has = |ty: &str, id, text: &str| {
                        get(ty, id)
                            .is_some_and(|r| std::str::from_utf8(&r.spec).unwrap().contains(text))
                    };
                    let series = has(&format!("{graph}.schema"), "default", "name: reading");
                    let point = has(&graph, "west", "value: 7");
                    let visible =
                        allowed && !matches!(role, "absent" | "released" | "config" | "secret");
                    assert_eq!(found, visible, "{ty} {role} {grant}");
                    assert_eq!(mark, visible && role != "unmarked");
                    assert_eq!(measure, visible && !matches!(role, "fact" | "reclassified"));
                    assert_eq!(
                        series,
                        obs.as_ref().is_some_and(|o| o.series.contains("reading"))
                    );
                    assert_eq!(
                        point,
                        allowed
                            && grant != "limited-writer"
                            && matches!(role, "public" | "unmarked" | "excluded"),
                        "{ty} {role} {grant}"
                    );
                    let snapshot: Vec<_> = source.into_iter().chain(get(&ty, "west")).collect();
                    let select = telemetry::select(&snapshot, |o| o.input).next().is_some();
                    assert_eq!(
                        select,
                        visible && grant != "limited-writer" && role != "excluded"
                    );
                    writeln!(
                        rows,
                        "{}\t{role}\t{grant}\t{found}\t{mark}\t{measure}\t{series}\t{point}\t{select}",
                        i + 1
                    )
                    .unwrap();
                }
            }
        }
        if let Some(out) = std::env::var_os("TELEMETRY_OUT") {
            std::fs::write(out, rows).unwrap();
        }
    }

    #[test]
    fn an_observation_is_private_to_its_writer_without_a_read_grant() {
        let ns = "lab.remote";
        let program = 11;
        let judge = 12;
        let store = Arc::new(Store::new());
        let mut writers = std::collections::BTreeMap::new();
        writers.insert(
            (ns.to_owned(), crate::configuration::verdict_type(ns)),
            judge,
        );
        let observations = [
            "Reading.v1",
            "Reading.v1.state",
            "Reading.v1.result",
            "Reading.v1.telemetry",
            "Reading.v1.configuration",
            "Reading.v1.other",
        ];
        for name in observations {
            let ty = format!("{ns}.{name}");
            writers.insert((ns.to_owned(), ty.clone()), program);
            store
                .claim_described(
                    store.writer(),
                    &[Collection::new(ns, &ty)],
                    "description: a reading\n",
                )
                .unwrap();
        }
        let service = Service {
            store,
            node: Node {
                judges: [(ns.to_owned(), judge)].into_iter().collect(),
                writers: Some(writers),
                ..Node::default()
            },
            writers: Arc::default(),
        };
        let grant = |who, permissions| Grant {
            evidence: Default::default(),
            who: Some(who),
            permissions,
            limits: Vec::new(),
        };
        let owner = grant(program, vec![]);
        let judge_only = grant(judge, vec![]);
        let allowed = grant(judge, vec!["r:lab.remote.Reading".into()]);
        for name in observations {
            let ty = format!("{ns}.{name}");
            assert!(!service.sees(&judge_only, ns, &ty));
            assert!(service.sees(&owner, ns, &ty));
            assert!(service.sees(&allowed, ns, &ty));
            for suffix in ["", ".schema", ".series", ".series.schema"] {
                let key = format!("{ty}{suffix}");
                assert!(!service.reads(&judge_only, ns, &key), "{key}");
                assert!(service.reads(&allowed, ns, &key), "{key}");
                assert!(service.reads(&owner, ns, &key), "{key}");
            }
        }
        let ty = "lab.remote.Setting.v1.configuration";
        let writer = service.store.writer();
        assert!(!service.owned(Some(judge), ns, ty));
        service
            .store
            .claim_intent(
                writer,
                &[Collection::new(ns, ty)],
                None,
                "description: a setting\n",
            )
            .unwrap();
        assert!(service.owned(Some(judge), ns, ty));
        service.store.release(writer);
        assert!(!service.owned(Some(judge), ns, ty));
        assert!(!service.reads(&judge_only, ns, ty));
    }
}

#[cfg(test)]
#[test]
fn history_redaction_precedes_live_schemas_on_a_watch() {
    use crate::{Key, Phase, Record, sensitive};
    let held = Record {
        key: Key::of("history.Object.v1.state", "sample"),
        spec: sensitive::salt("field=private\n", &["field".into()].into(), None).into_bytes(),
        version: 1,
        phase: Phase::Active,
        finalizers: vec![],
    };
    let service = Service {
        store: Arc::new(Store::new()),
        node: Node::default(),
        writers: Arc::new(crate::writer::Endpoint::Test),
    };
    let mut watch = service.subscription(None);
    for mut event in [
        Event::Snapshot(vec![held.clone()]),
        Event::Created(held.clone()),
        Event::Updated(held.clone()),
        Event::Deleted(held),
    ] {
        // Each mutation begins from the corresponding disclosed view.
        if matches!(event, Event::Created(_)) {
            watch = service.subscription(None);
        }
        if let Event::Updated(r) | Event::Deleted(r) = &mut event {
            r.version += 1;
        }
        let record = match watch.project(&mut service.store.state(), &event).unwrap() {
            Event::Snapshot(mut rows) => rows.pop().unwrap(),
            Event::Created(r) | Event::Updated(r) | Event::Deleted(r) => r,
            _ => unreachable!(),
        };
        assert_eq!(
            record.spec,
            format!("field={}\n", sensitive::MASK).as_bytes()
        );
    }
}

#[cfg(test)]
mod explicit_contracts {
    #[test]
    fn explicit_decisions() {
        use std::fmt::Write as _;
        let mut table = String::from(
            "catalog\tassignment\tjudge\trole\troute\tpermission\tclaim\tpublish\tread\treference\tact\n",
        );
        let ns = "lab.remote";
        let who = 1;
        let catalogs = [
            ("lab.remote.Gauge.v1", "lab.remote.Gauge.v1.state"),
            (
                "lab.remote.Gauge.v1.telemetry",
                "lab.remote.Other.v2.result",
            ),
            ("lab.remote.Gauge.v1.configuration", "lab.remote.Reply.v1"),
        ];
        for (catalog, (ty, result)) in catalogs.into_iter().enumerate() {
            for assignment in 0..3 {
                for judge in [false, true] {
                    for role in 0..3 {
                        for route in 0..if role == 2 { 4 } else { 1 } {
                            let mut node = Node::default();
                            let mut writers = std::collections::BTreeMap::new();
                            let named = |t: &str| (ns.to_owned(), t.to_owned());
                            if assignment != 0 {
                                writers.insert(named(ty), assignment);
                            }
                            if judge {
                                node.judges.insert(ns.into(), who);
                                writers.insert(named(&crate::configuration::verdict_type(ns)), who);
                            }
                            writers.insert(named(result), if route == 2 { 2 } else { who });
                            node.writers = Some(writers);
                            node.check_roles(crate::configuration::CURRENT).unwrap();
                            let service = Service {
                                node,
                                store: Arc::new(Store::new()),
                                writers: Arc::default(),
                            };
                            let lifetime = (role == 2).then_some(60);
                            let mut schema = String::from("description: reading\n");
                            if route != 0 {
                                writeln!(
                                    &mut schema,
                                    "result: {}",
                                    if route == 3 { ty } else { result }
                                )
                                .unwrap();
                            }
                            let claim = store_api::ClaimRequest {
                                schema: (role == 0).then(|| schema.clone()),
                                intent: (role != 0).then(|| store_api::Intent {
                                    lifetime,
                                    schema: Some(schema.clone()),
                                }),
                                ..Default::default()
                            };
                            let may = service.may_claim(who, ns, ty, &claim);
                            let db = &service.store;
                            let w = db.writer();
                            let key = crate::Key::new(ns, ty, "a");
                            let input = key.collection();
                            let types = std::slice::from_ref(&input);
                            let accepted = may
                                && if role == 0 {
                                    db.claim_described(w, types, &schema).is_ok()
                                } else {
                                    db.claim_intent_for(
                                        w,
                                        types,
                                        lifetime.map(std::time::Duration::from_secs),
                                        &schema,
                                        |target| service.owns(who, target),
                                    )
                                    .is_ok()
                                };
                            let published = db
                                .get(&crate::Key::new(ns, &format!("{ty}.schema"), "default"))
                                .is_some();
                            assert_eq!(published, accepted);
                            assert_eq!(db.claimant(&input).is_some(), accepted);
                            let class = service.class(ns, ty);
                            for (perm, letters) in ["", "r", "x", "rx"].into_iter().enumerate() {
                                let client = Grant {
                                    evidence: Default::default(),
                                    who: None,
                                    limits: Vec::new(),
                                    permissions: letters
                                        .chars()
                                        .map(|l| format!("{l}:lab.remote.Gauge"))
                                        .collect(),
                                };
                                let read = published && service.reads(&client, ns, ty);
                                let reference = read && db.observes(&input);
                                let act =
                                    published && pki::may(&client.permissions, 'x', ty, class);
                                if act {
                                    let request = crate::Key::new(ns, ty, &perm.to_string());
                                    let (_, reserved) =
                                        db.ask_with_result(request, vec![]).unwrap();
                                    assert_eq!(
                                        reserved,
                                        crate::Key::new(ns, result, &perm.to_string())
                                    );
                                }
                                writeln!(table, "{catalog}\t{assignment}\t{judge}\t{role}\t{route}\t{perm}\t{may}\t{published}\t{read}\t{reference}\t{act}").unwrap();
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(table.lines().count(), 433);
        if let Some(out) = std::env::var_os("EXPLICIT_OUT") {
            std::fs::write(out, table).unwrap();
        }
    }
    use super::*;
    use crate::Collection;
    #[test]
    fn a_judge_cannot_claim_an_unassigned_observation_with_or_without_a_facet() {
        let ns = "lab.remote";
        let mut service = Service {
            store: Arc::new(Store::new()),
            node: Node {
                writers: Some(
                    [((ns.to_owned(), crate::configuration::verdict_type(ns)), 12)].into(),
                ),
                ..Node::default()
            },
            writers: Arc::default(),
        };
        service.node.judges.insert(ns.to_owned(), 12);
        let claim = store_api::ClaimRequest {
            schema: Some("description: reading\n".to_owned()),
            ..Default::default()
        };
        for ty in [
            "lab.remote.Gauge.v1",
            "lab.remote.Gauge.v1.state",
            "lab.remote.Gauge.v1.telemetry",
        ] {
            assert!(!service.may_claim(12, ns, ty, &claim), "{ty}");
        }
    }

    #[test]
    fn an_undeclared_result_has_no_route_even_when_the_usual_name_is_claimed() {
        let db = Store::new();
        let writer = db.writer();
        let req = Collection::of("lab.Probe.v1");
        let output = Collection::of("lab.Probe.v1.state");
        db.claim_described(writer, &[output], "description: decoy\n")
            .unwrap();
        assert!(
            db.claim_intent(
                writer,
                std::slice::from_ref(&req),
                Some(std::time::Duration::from_secs(60)),
                "description: probe\n"
            )
            .is_err()
        );
        assert!(db.claimant(&req).is_none());
        assert!(db.result_collection(&req).is_none());
        assert!(crate::request::Binding::read(&req, b"class: intent\nlifetime: 60\n").is_none());
    }
}

#[cfg(test)]
#[test]
fn split_views_preserve_the_writer_and_every_access_decision() {
    use crate::Collection;
    let ns = "lab.remote";
    let collection = |name| Collection::new(ns, name);
    let input = collection("lab.remote.Lookup.v1");
    let mixed = collection("lab.remote.Report.v2");
    let action = collection("lab.remote.Inspect.v3.check");
    let reply = collection("lab.remote.Receipt.v7.result");
    let node = Node {
        writers: Some(
            [&input, &mixed]
                .into_iter()
                .map(|c| ((ns.to_owned(), c.r#type.clone()), 11))
                .collect(),
        ),
        ..Node::default()
    };
    let service = Service {
        node,
        store: Arc::new(Store::new()),
        writers: Arc::default(),
    };
    let db = &service.store;
    let w = db.writer();
    db.claim_intent(
        w,
        std::slice::from_ref(&input),
        Some(std::time::Duration::from_secs(60)),
        "description: lookup\nresult: lab.remote.Report.v2\n",
    )
    .unwrap();
    db.claim_described(w, std::slice::from_ref(&mixed), "description: report\n")
        .unwrap();
    let plan = crate::split::Plan::new(db, &input, &action, &reply, &[]).unwrap();
    assert_eq!(plan.original(&collection("lab.remote.Other.v1")), None);
    let mut checked = 0;
    for (shown, old) in [(&action, &input), (&mixed, &mixed), (&reply, &mixed)] {
        let target = plan.original(shown).unwrap();
        assert_eq!(target, old);
        for user in [11, 12] {
            assert_eq!(service.owns(user, target), user == 11);
        }
        for grants in [
            "",
            "r",
            "x",
            "rx:lab.remote",
            "rx:lab",
            "x:lab.remote.Lookup",
            "r:lab.remote.Report",
            "x:lab.remote.Inspect",
            "r:lab.remote.Receipt",
        ] {
            for who in [None, Some(11), Some(12)] {
                for also in [
                    None,
                    Some(vec![]),
                    Some(vec!["r:lab.remote.Report".to_owned()]),
                ] {
                    let grant = Grant {
                        evidence: Default::default(),
                        who,
                        limits: also.into_iter().collect(),
                        permissions: grants.split_whitespace().map(str::to_owned).collect(),
                    };
                    let decide = |c: &Collection| {
                        let ty = &c.r#type;
                        let class = service.class(ns, ty);
                        (
                            service.sees(&grant, ns, ty),
                            service.reads(&grant, ns, ty),
                            pki::may(&grant.permissions, 'x', ty, class),
                        )
                    };
                    assert_eq!(decide(target), decide(old));
                    checked += 1;
                }
            }
        }
    }
    assert_eq!(checked, 243);
    // A grant naming only the display kind would give a different answer.
    let reader = Grant {
        evidence: Default::default(),
        who: None,
        limits: Vec::new(),
        permissions: vec!["r:lab.remote.Receipt".into()],
    };
    assert!(service.reads(&reader, ns, &reply.r#type));
    assert!(!service.reads(&reader, ns, &plan.original(&reply).unwrap().r#type));
}
