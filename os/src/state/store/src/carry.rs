// SPDX-License-Identifier: MPL-2.0

//! The cluster's way out to its members: a program on this node reaches a
//! member by connecting to that member's socket here
//! ([`crate::member_socket`]) and making the store's calls it already
//! knows, reads, watches and applies, which [`serve_carry`] carries to the
//! member's api as this node, over mutual TLS with the node's own
//! certificate. Only the program serving it holds that certificate's key.
//!
//! A member's socket is here only while [`Carrier::members`] lists it:
//! while it affirms and isn't quarantined. Every session to it is pinned
//! to the certificate it attested over, so a node that took its address
//! can't answer for it. Each call carries what the calling program's
//! declaration permits ([`CARRIED`]), which the member intersects with
//! what this node's signed `cluster.Member.v1.configuration` grants it, and who on this
//! node asked ([`CARRIED_FOR`]), which names the change there. Files a
//! member holds are carried too (`holder.v1.Holder`). Writes,
//! secrets, sensitive reads and kept-config restores are never carried.

use std::{
    collections::BTreeMap,
    io,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context, Poll},
    time::Duration,
};

use hyper_util::rt::TokioIo;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio_stream::wrappers::ReceiverStream;
use tonic::{
    Request, Response, Status, Streaming,
    transport::{Channel, Endpoint, Server, Uri, server::Connected},
};

use crate::api::{
    MAX_MESSAGE,
    config::{self as config_api, config_client::ConfigClient, config_server::ConfigServer},
    holder::{self as holder_api, holder_client::HolderClient, holder_server::HolderServer},
    store::{self as store_api, store_client::StoreClient, store_server::StoreServer},
};

/// The metadata a carried call says, to the member, what the program that
/// asked declares it may do: a narrowing, which the member intersects with
/// what this node's Member document grants (`pki::intersect`).
pub const CARRIED: &str = "carried-permissions";

/// The metadata a carried call names, to the member, who on this node
/// asked: the program, as its declaration names it.
pub const CARRIED_FOR: &str = "carried-for";

/// Read a member's program restriction. Only a member call with neither
/// header is a direct call. Missing, repeated or malformed permissions
/// must never remove a restriction.
pub fn restriction<T>(request: &Request<T>) -> Option<Vec<String>> {
    let metadata = request.metadata();
    let mut headers = metadata.get_all(CARRIED).iter();
    match (headers.next(), headers.next()) {
        (None, None) if !metadata.contains_key(CARRIED_FOR) => None,
        (Some(value), None) => Some(
            value
                .to_str()
                .ok()
                .and_then(|lines| {
                    lines
                        .split(',')
                        .map(|line| pki::letters_and_reach(line).ok().map(|_| line.to_owned()))
                        .collect()
                })
                .unwrap_or_default(),
        ),
        _ => Some(Vec::new()),
    }
}

/// A member calls may be carried to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    /// Its name, as its document gives it, which names its socket.
    pub name: String,
    /// Where its api listens.
    pub address: String,
    /// The SHA-256 of the certificate it attested over.
    pub certificate: [u8; 32],
}

/// What decides where calls go and for whom, in plain Rust: the program
/// serving [`serve_carry`].
pub trait Carrier: Send + Sync + 'static {
    /// The members calls may go to now: those affirming, unquarantined.
    fn members(&self) -> Vec<Member>;
    /// What the program running as `caller` declares it may do; nothing
    /// for a user no declaration names.
    fn permissions(&self, caller: u32) -> Vec<String>;
    /// The program running as `caller`, by its declaration's name.
    fn program(&self, caller: u32) -> String;
}

/// Whether `name` may name a socket: letters, digits, `.`, `-` and `_`,
/// not starting with `.`.
pub fn nameable(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// How often the members are looked at again.
const LOOK: Duration = Duration::from_secs(2);

/// How long a member has to answer a carried call's connection.
const KEEPALIVE: Duration = Duration::from_secs(5);

/// Serves `carrier`'s members, each on its own socket in `dir`, carrying
/// calls as `credentials`' holder, this node. Returns only if serving
/// fails.
pub fn serve_carry(
    carrier: impl Carrier,
    credentials: pki::Credentials,
    dir: &Path,
) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    // Sockets left from before are no one's now.
    for entry in std::fs::read_dir(dir)?.flatten() {
        let _ = std::fs::remove_file(entry.path());
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let carrier = Arc::new(carrier);
    let relay = Relay {
        carrier: Arc::clone(&carrier),
        credentials: Arc::new(credentials),
        channels: Arc::default(),
    };
    let dir = dir.to_owned();
    runtime.block_on(async move {
        let (sender, receiver) = tokio::sync::mpsc::channel::<io::Result<Carried>>(16);
        tokio::spawn(follow(carrier, dir, sender));
        Server::builder()
            .add_service(
                StoreServer::new(relay.clone())
                    .max_decoding_message_size(MAX_MESSAGE)
                    .max_encoding_message_size(MAX_MESSAGE),
            )
            .add_service(ConfigServer::new(relay.clone()))
            .add_service(
                HolderServer::new(relay)
                    .max_decoding_message_size(MAX_MESSAGE)
                    .max_encoding_message_size(MAX_MESSAGE),
            )
            .serve_with_incoming(ReceiverStream::new(receiver))
            .await
            .map_err(io::Error::other)
    })
}

/// Keeps a socket in `dir` for each member `carrier` lists, accepting on
/// each into `sender`, and takes away each one it no longer lists, or
/// that now attests over another certificate.
async fn follow<C: Carrier>(
    carrier: Arc<C>,
    dir: PathBuf,
    sender: tokio::sync::mpsc::Sender<io::Result<Carried>>,
) {
    let mut serving: BTreeMap<String, ([u8; 32], tokio::task::JoinHandle<()>)> = BTreeMap::new();
    loop {
        let listed = {
            let carrier = Arc::clone(&carrier);
            tokio::task::spawn_blocking(move || carrier.members())
                .await
                .unwrap_or_default()
        };
        serving.retain(|name, (certificate, accepting)| {
            let still = listed
                .iter()
                .any(|member| member.name == *name && member.certificate == *certificate);
            if !still {
                accepting.abort();
                let _ = std::fs::remove_file(dir.join(format!("{name}.sock")));
                println!("carry: {name} is no longer reached");
            }
            still
        });
        for member in &listed {
            if serving.contains_key(&member.name) {
                continue;
            }
            if !nameable(&member.name) {
                println!("carry: {:?} can't name a socket", member.name);
                continue;
            }
            let path = dir.join(format!("{}.sock", member.name));
            let _ = std::fs::remove_file(&path);
            let listener = match tokio::net::UnixListener::bind(&path) {
                Ok(listener) => listener,
                Err(err) => {
                    println!("carry: {}: {err}", path.display());
                    continue;
                }
            };
            // Any program connects; each call is held to what its own
            // declaration permits.
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o666));
            let (name, sender) = (member.name.clone(), sender.clone());
            let accepting = tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    let caller = stream.peer_cred().ok().map(|peer| peer.uid());
                    let carried = Carried {
                        stream,
                        info: Info {
                            member: name.clone(),
                            caller,
                        },
                    };
                    if sender.send(Ok(carried)).await.is_err() {
                        return;
                    }
                }
            });
            println!("carry: {} is reached at {}", member.name, path.display());
            serving.insert(member.name.clone(), (member.certificate, accepting));
        }
        tokio::time::sleep(LOOK).await;
    }
}

/// A connection to one member's socket.
struct Carried {
    stream: tokio::net::UnixStream,
    info: Info,
}

/// Which member a connection is to, and the user that made it.
#[derive(Clone, Debug)]
struct Info {
    member: String,
    caller: Option<u32>,
}

impl Connected for Carried {
    type ConnectInfo = Info;

    fn connect_info(&self) -> Info {
        self.info.clone()
    }
}

impl AsyncRead for Carried {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for Carried {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.stream).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_shutdown(cx)
    }
}

/// Each allowed call, carried to the member its socket is for.
struct Relay<C> {
    carrier: Arc<C>,
    credentials: Arc<pki::Credentials>,
    /// A channel to each member, kept while it attests over the same
    /// certificate at the same address.
    channels: Arc<Mutex<BTreeMap<String, (Member, Channel)>>>,
}

impl<C> Clone for Relay<C> {
    fn clone(&self) -> Self {
        Self {
            carrier: Arc::clone(&self.carrier),
            credentials: Arc::clone(&self.credentials),
            channels: Arc::clone(&self.channels),
        }
    }
}

type Answer<T> = Result<Response<T>, Status>;

impl<C: Carrier> Relay<C> {
    /// The member `request` came in for, still reachable, a channel to it,
    /// and `request`'s message as it goes there: with what the program
    /// that asked may do, and its name, and nothing else of its own
    /// metadata.
    async fn carry<T>(&self, request: Request<T>) -> Result<(Channel, Request<T>), Status> {
        let info = request
            .extensions()
            .get::<Info>()
            .cloned()
            .ok_or_else(|| Status::internal("a call came in on no member's socket"))?;
        let caller = info
            .caller
            .ok_or_else(|| Status::permission_denied("the caller's user is unknown"))?;
        let carrier = Arc::clone(&self.carrier);
        let (members, permissions, program) = tokio::task::spawn_blocking(move || {
            (
                carrier.members(),
                carrier.permissions(caller),
                carrier.program(caller),
            )
        })
        .await
        .map_err(|err| Status::internal(err.to_string()))?;
        let member = members
            .into_iter()
            .find(|member| member.name == info.member)
            .ok_or_else(|| {
                Status::unavailable(format!(
                    "{} doesn't affirm here now: nothing is carried to it",
                    info.member
                ))
            })?;
        if permissions.is_empty() {
            return Err(Status::permission_denied(format!(
                "{program} declares no permission, so it may carry nothing to {}",
                member.name
            )));
        }
        let channel = self.channel(&member);
        let mut carried = Request::new(request.into_inner());
        for (name, value) in [(CARRIED, permissions.join(",")), (CARRIED_FOR, program)] {
            let value = value
                .parse()
                .map_err(|_| Status::internal("a declaration isn't text"))?;
            carried.metadata_mut().insert(name, value);
        }
        Ok((channel, carried))
    }

    /// A channel to `member`, made once while it stays as it is: each
    /// session's certificate must be the one it attested over.
    fn channel(&self, member: &Member) -> Channel {
        let mut channels = self.channels.lock().unwrap_or_else(|p| p.into_inner());
        if let Some((kept, channel)) = channels.get(&member.name)
            && kept == member
        {
            return channel.clone();
        }
        let (address, credentials, pinned) = (
            member.address.clone(),
            Arc::clone(&self.credentials),
            member.certificate,
        );
        let connector = tower::service_fn(move |_: Uri| {
            let (address, credentials) = (address.clone(), Arc::clone(&credentials));
            async move {
                let (stream, _) = crate::tls::connect(&address, &credentials).await?;
                let shown = stream
                    .get_ref()
                    .1
                    .peer_certificates()
                    .and_then(|chain| chain.first())
                    .map(|first| first.to_vec())
                    .unwrap_or_default();
                if protocol::sha256(&shown) != pinned {
                    return Err(io::Error::other(format!(
                        "the node at {address} showed another certificate than the one it attested over"
                    )));
                }
                Ok::<_, io::Error>(TokioIo::new(stream))
            }
        });
        let channel = Endpoint::from_static("http://node")
            .http2_keep_alive_interval(KEEPALIVE)
            .keep_alive_timeout(KEEPALIVE)
            .keep_alive_while_idle(true)
            .connect_with_connector_lazy(connector);
        channels.insert(member.name.clone(), (member.clone(), channel.clone()));
        channel
    }

    fn store(channel: Channel) -> StoreClient<Channel> {
        StoreClient::new(channel)
            .max_decoding_message_size(MAX_MESSAGE)
            .max_encoding_message_size(MAX_MESSAGE)
    }
}

/// What's never carried, and why.
fn uncarried(what: &str) -> Status {
    Status::permission_denied(format!(
        "{what} isn't carried to members: a member reads and applies, as any client does"
    ))
}

#[tonic::async_trait]
impl<C: Carrier> store_api::store_server::Store for Relay<C> {
    type OpenStream = Streaming<store_api::Writer>;
    type WatchStream = Streaming<store_api::Event>;
    type WatchAllStream = Streaming<store_api::Event>;

    async fn get(&self, request: Request<store_api::Key>) -> Answer<store_api::Found> {
        let (channel, request) = self.carry(request).await?;
        Self::store(channel).get(request).await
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
        request: Request<store_api::SearchHit>,
    ) -> Answer<store_api::RetainedValue> {
        let (channel, request) = self.carry(request).await?;
        Self::store(channel).read_retained(request).await
    }

    async fn index_cache(
        &self,
        _: Request<store_api::CacheRequest>,
    ) -> Answer<store_api::CachePage> {
        Err(Status::permission_denied("local history owner only"))
    }

    async fn recall(
        &self,
        request: Request<store_api::RecallRequest>,
    ) -> Answer<store_api::RecallPage> {
        let (channel, request) = self.carry(request).await?;
        Self::store(channel).recall(request).await
    }

    async fn search(
        &self,
        request: Request<store_api::SearchRequest>,
    ) -> Answer<store_api::SearchPage> {
        let (channel, request) = self.carry(request).await?;
        Self::store(channel).search(request).await
    }

    async fn navigate(
        &self,
        request: Request<store_api::Navigation>,
    ) -> Answer<store_api::NavigationPage> {
        let (channel, request) = self.carry(request).await?;
        Self::store(channel).navigate(request).await
    }

    async fn report(&self, request: Request<store_api::Reservation>) -> Answer<store_api::Found> {
        let (channel, request) = self.carry(request).await?;
        Self::store(channel).report(request).await
    }

    async fn outcome(
        &self,
        request: Request<store_api::Reservation>,
    ) -> Answer<store_api::Observation> {
        let (channel, request) = self.carry(request).await?;
        Self::store(channel).outcome(request).await
    }

    async fn list(&self, request: Request<store_api::ListRequest>) -> Answer<store_api::Listed> {
        let (channel, request) = self.carry(request).await?;
        Self::store(channel).list(request).await
    }

    async fn types(
        &self,
        request: Request<store_api::TypesRequest>,
    ) -> Answer<store_api::TypeCounts> {
        let (channel, request) = self.carry(request).await?;
        Self::store(channel).types(request).await
    }

    async fn watch(&self, request: Request<store_api::Collection>) -> Answer<Self::WatchStream> {
        let (channel, request) = self.carry(request).await?;
        Self::store(channel).watch(request).await
    }

    async fn watch_all(
        &self,
        request: Request<store_api::WatchAllRequest>,
    ) -> Answer<Self::WatchAllStream> {
        let (channel, request) = self.carry(request).await?;
        Self::store(channel).watch_all(request).await
    }

    async fn conditions(
        &self,
        request: Request<store_api::ConditionsRequest>,
    ) -> Answer<store_api::ConditionList> {
        let (channel, request) = self.carry(request).await?;
        Self::store(channel).conditions(request).await
    }

    async fn fetch(&self, _: Request<store_api::Key>) -> Answer<store_api::Found> {
        Err(uncarried("a secret"))
    }

    async fn get_sensitive(&self, _: Request<store_api::Key>) -> Answer<store_api::Found> {
        Err(uncarried("a sensitive value"))
    }

    async fn list_sensitive(&self, _: Request<store_api::Collection>) -> Answer<store_api::Listed> {
        Err(uncarried("a sensitive value"))
    }

    async fn open(&self, _: Request<store_api::OpenRequest>) -> Answer<Self::OpenStream> {
        Err(uncarried("a write"))
    }

    async fn claim(&self, _: Request<store_api::ClaimRequest>) -> Answer<store_api::Done> {
        Err(uncarried("a write"))
    }

    async fn restore(&self, _: Request<store_api::Listed>) -> Answer<store_api::Done> {
        Err(uncarried("a write"))
    }

    async fn create(&self, _: Request<store_api::CreateRequest>) -> Answer<store_api::Record> {
        Err(uncarried("a write"))
    }

    async fn update(&self, _: Request<store_api::UpdateRequest>) -> Answer<store_api::Record> {
        Err(uncarried("a write"))
    }

    async fn delete(&self, _: Request<store_api::DeleteRequest>) -> Answer<store_api::Done> {
        Err(uncarried("a write"))
    }

    async fn add_finalizer(
        &self,
        _: Request<store_api::FinalizerRequest>,
    ) -> Answer<store_api::Done> {
        Err(uncarried("a write"))
    }

    async fn remove_finalizer(
        &self,
        _: Request<store_api::FinalizerRequest>,
    ) -> Answer<store_api::Done> {
        Err(uncarried("a write"))
    }

    async fn set_condition(
        &self,
        _: Request<store_api::SetConditionRequest>,
    ) -> Answer<store_api::Condition> {
        Err(uncarried("a write"))
    }

    async fn describe(&self, _: Request<store_api::DescribeRequest>) -> Answer<store_api::Done> {
        Err(uncarried("a write"))
    }
}

#[tonic::async_trait]
impl<C: Carrier> config_api::config_server::Config for Relay<C> {
    /// Config or an intent, judged on the member by its intake, with what
    /// this node's Member document grants and the program may do, both.
    async fn apply(
        &self,
        request: Request<config_api::ApplyRequest>,
    ) -> Answer<config_api::Applied> {
        let (channel, request) = self.carry(request).await?;
        ConfigClient::new(channel).apply(request).await
    }

    async fn read(
        &self,
        request: Request<config_api::ReadRequest>,
    ) -> Answer<config_api::Documents> {
        let (channel, request) = self.carry(request).await?;
        ConfigClient::new(channel).read(request).await
    }

    async fn restore(&self, _: Request<config_api::KeptApplies>) -> Answer<config_api::Applied> {
        Err(uncarried("a restore of kept config"))
    }
}

#[tonic::async_trait]
impl<C: Carrier> holder_api::holder_server::Holder for Relay<C> {
    type ReadStream = Streaming<holder_api::Piece>;

    /// A file a member holds, as its api serves it to members: only what
    /// this node's Member document and the program both may read.
    async fn chunks(&self, request: Request<holder_api::File>) -> Answer<holder_api::ChunkList> {
        let (channel, request) = self.carry(request).await?;
        HolderClient::new(channel)
            .max_decoding_message_size(MAX_MESSAGE)
            .chunks(request)
            .await
    }

    async fn read(&self, request: Request<holder_api::Range>) -> Answer<Self::ReadStream> {
        let (channel, request) = self.carry(request).await?;
        HolderClient::new(channel)
            .max_decoding_message_size(MAX_MESSAGE)
            .read(request)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_direct_call_omits_the_program_limit() {
        let mut request = Request::new(());
        assert_eq!(restriction(&request), None);
        request
            .metadata_mut()
            .insert(CARRIED_FOR, "device".parse().unwrap());
        assert_eq!(restriction(&request), Some(vec![]));
        for invalid in ["", "r,", "unknown", "r:lab,invalid"] {
            request
                .metadata_mut()
                .insert(CARRIED, invalid.parse().unwrap());
            assert_eq!(restriction(&request), Some(vec![]));
        }
        request
            .metadata_mut()
            .insert(CARRIED, "r:lab,x:lab.Check".parse().unwrap());
        assert_eq!(
            restriction(&request),
            Some(vec!["r:lab".into(), "x:lab.Check".into()])
        );
        request.metadata_mut().append(CARRIED, "r".parse().unwrap());
        assert_eq!(restriction(&request), Some(vec![]));
    }

    #[test]
    fn only_a_plain_name_names_a_socket() {
        assert!(nameable("spark-04"));
        assert!(nameable("jetson.lab_2"));
        assert!(!nameable(""));
        assert!(!nameable(".hidden"));
        assert!(!nameable("../store"));
        assert!(!nameable("a/b"));
    }
}
