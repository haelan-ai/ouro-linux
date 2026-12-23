// SPDX-License-Identifier: MPL-2.0

//! How the API's TLS is set up, the same for apid and every client: TLS
//! 1.3 only, and a key exchange that stays secret against a quantum
//! computer, the hybrid X25519MLKEM768 (X25519 with ML-KEM-768, FIPS 203),
//! and nothing else. Its secrets hold as long as either half does.
//!
//! The crypto is rustls's aws-lc-rs provider, AWS-LC underneath, which has
//! ML-KEM.

use std::{
    io,
    pin::Pin,
    sync::{Arc, OnceLock},
    task::{Context, Poll},
    time::Duration,
};

use rustls::{
    ClientConfig, RootCertStore, ServerConfig,
    crypto::{CryptoProvider, aws_lc_rs},
    pki_types::{CertificateDer, PrivateKeyDer, ServerName, pem::PemObject},
    server::WebPkiClientVerifier,
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
};
use tokio_rustls::{TlsAcceptor, TlsConnector};
use tokio_stream::wrappers::ReceiverStream;
use tonic::transport::server::Connected;

/// Makes our provider the process's: TLS 1.3's cipher suites, and only the
/// hybrid key exchange. tonic builds its TLS from the process's provider.
/// Once per process; later calls do nothing.
pub fn install() {
    static INSTALLED: OnceLock<()> = OnceLock::new();
    INSTALLED.get_or_init(|| {
        // Another provider already installed is left as it is.
        let _ = provider().install_default();
    });
}

/// TLS 1.3's cipher suites on aws-lc-rs, and only the hybrid key
/// exchange.
fn provider() -> CryptoProvider {
    let default = aws_lc_rs::default_provider();
    CryptoProvider {
        cipher_suites: default
            .cipher_suites
            .iter()
            .filter(|suite| suite.version() == &rustls::version::TLS13)
            .copied()
            .collect(),
        kx_groups: vec![aws_lc_rs::kx_group::X25519MLKEM768],
        ..default
    }
}

/// What both ends of a session derive from it to name it: the TLS
/// exporter (RFC 5705, RFC 8446's for TLS 1.3) under this label, 32 bytes.
/// Only the two ends of one session can compute it, so evidence quoted
/// over it can't be relayed into another session.
pub const EXPORTER: &[u8] = b"EXPORTER-node-attestation";

/// The session's exporter value.
fn exporter<D>(connection: &rustls::ConnectionCommon<D>) -> io::Result<[u8; 32]> {
    connection
        .export_keying_material([0u8; 32], EXPORTER, None)
        .map_err(io::Error::other)
}

/// A certificate chain and its key, from PEM.
fn identity(
    certificate: &str,
    key: &str,
) -> io::Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>)> {
    let invalid =
        |err: rustls::pki_types::pem::Error| io::Error::new(io::ErrorKind::InvalidData, err);
    let chain = CertificateDer::pem_slice_iter(certificate.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(invalid)?;
    Ok((
        chain,
        PrivateKeyDer::from_pem_slice(key.as_bytes()).map_err(invalid)?,
    ))
}

/// A root store holding each CA in `cas`, PEM.
fn roots(cas: &[&str]) -> io::Result<RootCertStore> {
    let mut roots = RootCertStore::empty();
    for ca in cas {
        let certificate = CertificateDer::from_pem_slice(ca.as_bytes())
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        roots.add(certificate).map_err(io::Error::other)?;
    }
    Ok(roots)
}

/// Who is at the other end of a session the API accepted, as the API
/// knows it: tonic hands it to each call in the request's extensions.
#[derive(Clone, Debug)]
pub struct Peer {
    /// The client's certificate, DER.
    pub certificate: Vec<u8>,
    /// Whether the node CA signed it, not the access CA: another node.
    pub node: bool,
    /// The session's exporter value.
    pub exporter: [u8; 32],
}

/// A session the API accepted: TLS over TCP, and who is at the other end.
pub struct Session {
    stream: tokio_rustls::server::TlsStream<TcpStream>,
    peer: Peer,
}

impl Connected for Session {
    type ConnectInfo = Peer;

    fn connect_info(&self) -> Peer {
        self.peer.clone()
    }
}

impl AsyncRead for Session {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        Pin::new(&mut self.stream).poll_read(cx, buf)
    }
}

impl AsyncWrite for Session {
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

/// How long a client has to finish its handshake.
const HANDSHAKE: Duration = Duration::from_secs(10);

/// How often a server for peers across the network asks each connection
/// whether its peer is still there.
pub const PING: Duration = Duration::from_secs(30);
/// How long it waits for the answer before it takes the peer for gone.
pub const PING_ANSWER: Duration = Duration::from_secs(20);

/// A server for peers across the network: it pings every connection every
/// `PING`, and closes one whose peer doesn't answer within `PING_ANSWER`.
/// A peer can vanish without closing its connection, as a computer that
/// sleeps or changes networks does; every call it held then ends, as if it
/// had hung up, and so does all a call holds, such as a grant and a
/// model. Without it, such a call stays open for as long as the node runs.
pub fn server() -> tonic::transport::Server {
    tonic::transport::Server::builder()
        .http2_keepalive_interval(Some(PING))
        .http2_keepalive_timeout(Some(PING_ANSWER))
}

/// Whether a client's certificate, in DER, is refused a session: one the
/// organization revoked.
pub type Refused = Arc<dyn Fn(&[u8]) -> bool + Send + Sync>;

/// The sessions clients open on `listener`, as the node with `certificate`
/// and `key`: only clients whose certificate the access CA, `access`,
/// signed, or the node CA, `node`, when given, and that `refused` doesn't
/// refuse. Each handshake runs on its own, so a slow client holds up no
/// other; one that fails is dropped.
pub fn sessions(
    listener: TcpListener,
    certificate: &str,
    key: &str,
    access: &str,
    node: Option<&str>,
    refused: Refused,
) -> io::Result<ReceiverStream<io::Result<Session>>> {
    let provider = Arc::new(provider());
    let (chain, key) = identity(certificate, key)?;
    let cas: Vec<&str> = [Some(access), node].into_iter().flatten().collect();
    let clients =
        WebPkiClientVerifier::builder_with_provider(Arc::new(roots(&cas)?), Arc::clone(&provider))
            .build()
            .map_err(io::Error::other)?;
    let mut config = ServerConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(io::Error::other)?
        .with_client_cert_verifier(clients)
        .with_single_cert(chain, key)
        .map_err(io::Error::other)?;
    config.alpn_protocols = vec![b"h2".to_vec()];
    let acceptor = TlsAcceptor::from(Arc::new(config));
    // A node certificate is one whose issuer is the node CA's subject.
    let node_subject = match node {
        Some(node) => Some(
            release::der(node)
                .and_then(|der| release::certificate(&der).map(|c| c.subject.to_vec()))
                .ok_or_else(|| {
                    io::Error::new(
                        io::ErrorKind::InvalidData,
                        "the node CA isn't a certificate",
                    )
                })?,
        ),
        None => None,
    };
    let (sender, receiver) = tokio::sync::mpsc::channel(16);
    tokio::spawn(async move {
        loop {
            let (tcp, _) = match listener.accept().await {
                Ok(accepted) => accepted,
                Err(err) => {
                    if sender.send(Err(err)).await.is_err() {
                        return;
                    }
                    continue;
                }
            };
            let (acceptor, sender, node_subject, refused) = (
                acceptor.clone(),
                sender.clone(),
                node_subject.clone(),
                Arc::clone(&refused),
            );
            tokio::spawn(async move {
                let Ok(Ok(stream)) = tokio::time::timeout(HANDSHAKE, acceptor.accept(tcp)).await
                else {
                    return;
                };
                let connection = stream.get_ref().1;
                let Some(certificate) = connection
                    .peer_certificates()
                    .and_then(|chain| chain.first())
                    .map(|certificate| certificate.to_vec())
                else {
                    return;
                };
                // A certificate the organization revoked gets no session.
                if refused(&certificate) {
                    return;
                }
                let Ok(exporter) = exporter(connection) else {
                    return;
                };
                let node = node_subject.is_some_and(|subject| {
                    release::certificate(&certificate)
                        .is_some_and(|c| c.issuer == subject.as_slice())
                });
                let _ = sender
                    .send(Ok(Session {
                        stream,
                        peer: Peer {
                            certificate,
                            node,
                            exporter,
                        },
                    }))
                    .await;
            });
        }
    });
    Ok(ReceiverStream::new(receiver))
}

/// The sessions clients open on `listener` to a node in install mode, as
/// its temporary `certificate`, self-signed, and `key`: any client, with
/// no certificate of its own, since a node with nothing installed has
/// nothing to keep from anyone, and what an install carries is checked by
/// its signatures. Clients know the node by its certificate's code
/// (`pki::code`), which its console shows.
pub fn install_sessions(
    listener: TcpListener,
    certificate: &str,
    key: &str,
) -> io::Result<ReceiverStream<io::Result<Session>>> {
    let (chain, key) = identity(certificate, key)?;
    let mut config = ServerConfig::builder_with_provider(Arc::new(provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(io::Error::other)?
        .with_no_client_auth()
        .with_single_cert(chain, key)
        .map_err(io::Error::other)?;
    config.alpn_protocols = vec![b"h2".to_vec()];
    let acceptor = TlsAcceptor::from(Arc::new(config));
    let (sender, receiver) = tokio::sync::mpsc::channel(16);
    tokio::spawn(async move {
        loop {
            let (tcp, _) = match listener.accept().await {
                Ok(accepted) => accepted,
                Err(err) => {
                    if sender.send(Err(err)).await.is_err() {
                        return;
                    }
                    continue;
                }
            };
            let (acceptor, sender) = (acceptor.clone(), sender.clone());
            tokio::spawn(async move {
                let Ok(Ok(stream)) = tokio::time::timeout(HANDSHAKE, acceptor.accept(tcp)).await
                else {
                    return;
                };
                let Ok(exporter) = exporter(stream.get_ref().1) else {
                    return;
                };
                let peer = Peer {
                    certificate: Vec::new(),
                    node: false,
                    exporter,
                };
                let _ = sender.send(Ok(Session { stream, peer })).await;
            });
        }
    });
    Ok(ReceiverStream::new(receiver))
}

/// Takes a node's certificate as it is, when it is `pinned`, or any, when
/// none is: a node in install mode has only a temporary, self-signed one,
/// which a person checks by its code. The handshake's signature is still
/// checked, so the node holds the certificate's key.
#[derive(Debug)]
struct Pinned {
    pinned: Option<Vec<u8>>,
    provider: Arc<CryptoProvider>,
}

impl rustls::client::danger::ServerCertVerifier for Pinned {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        match &self.pinned {
            Some(pinned) if pinned.as_slice() != end_entity.as_ref() => Err(
                rustls::Error::General("the node's certificate isn't the one approved".into()),
            ),
            _ => Ok(rustls::client::danger::ServerCertVerified::assertion()),
        }
    }

    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        Err(rustls::Error::PeerIncompatible(
            rustls::PeerIncompatible::Tls12NotOffered,
        ))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signed: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            certificate,
            signed,
            &self.provider.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.provider
            .signature_verification_algorithms
            .supported_schemes()
    }
}

/// Opens a session to a node in install mode at `address`, taking its
/// certificate only if it is `pinned`, or any when none is, and gives it
/// with that certificate, DER.
pub async fn connect_install(
    address: &str,
    pinned: Option<&[u8]>,
) -> io::Result<(tokio_rustls::client::TlsStream<TcpStream>, Vec<u8>)> {
    let provider = Arc::new(provider());
    let verifier = Pinned {
        pinned: pinned.map(<[u8]>::to_vec),
        provider: Arc::clone(&provider),
    };
    let mut config = ClientConfig::builder_with_provider(provider)
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(io::Error::other)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    config.alpn_protocols = vec![b"h2".to_vec()];
    let name = ServerName::try_from(pki::SERVER_NAME).map_err(io::Error::other)?;
    let tcp = TcpStream::connect(address).await?;
    let stream = TlsConnector::from(Arc::new(config))
        .connect(name, tcp)
        .await?;
    let certificate = stream
        .get_ref()
        .1
        .peer_certificates()
        .and_then(|chain| chain.first())
        .map(|certificate| certificate.to_vec())
        .ok_or_else(|| io::Error::other("the node gave no certificate"))?;
    Ok((stream, certificate))
}

/// Opens a session to the node at `address` as `credentials`' holder,
/// checking the node's certificate against their CA for `pki::SERVER_NAME`,
/// and gives it with its exporter value.
/// Every address `address` (`HOST:PORT`) names, IPv4 first, since a node
/// serves IPv4: asked once, as a name such as `rosey.local` can take the
/// system's resolver seconds to answer, waiting on an IPv6 answer that
/// never comes.
pub fn resolve(address: &str) -> io::Result<Vec<std::net::SocketAddr>> {
    use std::{
        collections::HashMap,
        net::ToSocketAddrs,
        sync::{LazyLock, Mutex},
        time::Instant,
    };
    // What each name resolved to, for a minute: a command's connections
    // ask once, and one that runs long, as a console does, asks again.
    type Known = HashMap<String, (Instant, Vec<std::net::SocketAddr>)>;
    static KNOWN: LazyLock<Mutex<Known>> = LazyLock::new(Default::default);
    const FOR: std::time::Duration = std::time::Duration::from_secs(60);
    if let Some((when, addresses)) = KNOWN.lock().unwrap_or_else(|p| p.into_inner()).get(address)
        && when.elapsed() < FOR
    {
        return Ok(addresses.clone());
    }
    let mut addresses: Vec<std::net::SocketAddr> = address
        .to_socket_addrs()
        .map_err(|err| io::Error::new(err.kind(), format!("{address} names no address: {err}")))?
        .collect();
    addresses.sort_by_key(std::net::SocketAddr::is_ipv6);
    addresses.dedup();
    if addresses.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{address} names no address"),
        ));
    }
    KNOWN
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(address.to_owned(), (Instant::now(), addresses.clone()));
    Ok(addresses)
}

/// A session with the node at `address`, each of its addresses tried in
/// turn until one answers.
pub async fn connect(
    address: impl tokio::net::ToSocketAddrs,
    credentials: &pki::Credentials,
) -> io::Result<(tokio_rustls::client::TlsStream<TcpStream>, [u8; 32])> {
    let (chain, key) = identity(&credentials.certificate, &credentials.key)?;
    let mut config = ClientConfig::builder_with_provider(Arc::new(provider()))
        .with_protocol_versions(&[&rustls::version::TLS13])
        .map_err(io::Error::other)?
        .with_root_certificates(roots(&[&credentials.ca])?)
        .with_client_auth_cert(chain, key)
        .map_err(io::Error::other)?;
    config.alpn_protocols = vec![b"h2".to_vec()];
    let name = ServerName::try_from(pki::SERVER_NAME).map_err(io::Error::other)?;
    let tcp = TcpStream::connect(address).await?;
    let stream = TlsConnector::from(Arc::new(config))
        .connect(name, tcp)
        .await?;
    let exporter = exporter(stream.get_ref().1)?;
    Ok((stream, exporter))
}
