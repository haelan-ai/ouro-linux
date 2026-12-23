// SPDX-License-Identifier: MPL-2.0

//! One client talks through one authenticated TLS session. A new
//! connection gets a fresh identity check before it can follow any work.
//! Local calls rely on access to a protected socket and on the issuing
//! store's reservation. A clear TCP test server supplies no such evidence.
#[cfg(test)]
mod tests;
use super::{Client, Endpoint, KEEPALIVE, Reach, TokioIo, Uri, block_within, ready};
use protocol::client::connection::{Connection, Session};
use std::{io, path::PathBuf, sync::Arc, time::Duration};

#[derive(Clone, Eq, PartialEq)]
pub(super) enum Peer {
    Socket(PathBuf),
    Tls { issuer: String, leaf: Vec<u8> },
}

// Keeping these together prevents a quote on one session being paired
// with a certificate learned on another. No credential key is retained.
#[derive(Eq, PartialEq)]
pub(super) struct Evidence {
    peer: Peer,
    exporter: [u8; 32],
}

pub(super) enum Transport {
    Unverified,
    Socket(PathBuf),
    Tls {
        // Captured when the channel finishes opening. Any attempt to
        // replace evidence under this handle must fail the comparison.
        current: [u8; 32],
        session: Arc<Session<Evidence>>,
    },
}

impl Transport {
    fn tls(&self) -> Option<&Evidence> {
        match self {
            Self::Tls { current, session } => session.get().filter(|e| &e.exporter == current),
            _ => None,
        }
    }

    /// Compare the receipt's peer before sending its keys anywhere. A
    /// local socket name scopes the call. Only the store at the far end
    /// can establish continuity of its Engine and the specific admission.
    pub(super) fn checked(
        &self,
        expected: Option<&Peer>,
    ) -> Option<Connection<Peer, Option<[u8; 32]>>> {
        match self {
            Self::Unverified => None,
            Self::Socket(path) => {
                let peer = Peer::Socket(path.clone());
                Connection::verify(expected.unwrap_or(&peer), &None, Some((&peer, &None)))
            }
            Self::Tls { current, session } => {
                let shown = session.get()?;
                Connection::verify(
                    expected.unwrap_or(&shown.peer),
                    &Some(*current),
                    Some((&shown.peer, &Some(shown.exporter))),
                )
            }
        }
    }
}

// A connector lives as long as its channel. Give it exactly one dial.
// For TLS, taking the future also removes the client's private key
// from the retained connector. For a local review the connector receives
// the open stream without the path needed to open another one.
type Dial<T> = std::pin::Pin<Box<dyn std::future::Future<Output = io::Result<T>> + Send>>;

fn once<F, T>(dial: F) -> impl FnMut(Uri) -> Dial<T>
where
    F: std::future::Future<Output = io::Result<T>> + Send + 'static,
    T: Send + 'static,
{
    let mut pending = Some(dial);
    move |_| match pending.take() {
        Some(dial) => Box::pin(dial),
        None => Box::pin(std::future::ready(Err(disconnected()))),
    }
}

fn disconnected() -> io::Error {
    io::Error::new(
        io::ErrorKind::NotConnected,
        "the connection ended. Open a new client and verify the node again",
    )
}

/// Open the path first so an absent or inaccessible socket retains its
/// original error. The channel can claim this one stream exactly once.
pub(super) async fn socket_once(path: PathBuf) -> io::Result<tonic::transport::Channel> {
    let stream = tokio::net::UnixStream::connect(path).await?;
    let connect = once(async move { Ok(TokioIo::new(stream)) });
    Endpoint::from_static("http://store")
        .connect_with_connector(tower::service_fn(connect))
        .await
        .map_err(io::Error::other)
}

impl Client {
    /// Authenticate the server against the organization's node CA. A
    /// named caller also compares the resulting certificate to the filed
    /// identity before issuing any RPCs. Each call inherits the timeout.
    pub fn connect_tls(
        address: &str,
        credentials: &pki::Credentials,
        timeout: Option<Duration>,
    ) -> io::Result<Self> {
        // Keep watches responsive even when a quiet peer loses power.
        // The connector uses the resolved addresses and ignores the URI.
        let endpoint = Endpoint::from_static("http://node")
            .http2_keep_alive_interval(KEEPALIVE)
            .keep_alive_timeout(KEEPALIVE)
            .keep_alive_while_idle(true);
        let addresses = crate::tls::resolve(address)?;
        let mut client = Self::open(Reach::Network, |runtime| {
            // Startup retries are safe while no caller has received the
            // channel. Each attempt returns its own matching evidence.
            let (channel, session) = block_within(
                runtime,
                timeout,
                ready(|| attempt(&endpoint, &addresses, credentials)),
            )??;
            let current = session.get().ok_or_else(disconnected)?.exporter;
            Ok((channel, Transport::Tls { current, session }))
        })?;
        client.set_timeout(timeout);
        Ok(client)
    }

    /// The exporter ties attestation evidence to this TLS session.
    /// A local socket has no TLS exporter.
    pub fn exporter(&self) -> Vec<u8> {
        self.transport
            .tls()
            .map(|e| e.exporter.to_vec())
            .unwrap_or_default()
    }

    /// The exact server certificate from this session, in DER.
    pub fn certificate(&self) -> Vec<u8> {
        match self.transport.tls().map(|e| &e.peer) {
            Some(Peer::Tls { leaf, .. }) => leaf.clone(),
            _ => Vec::new(),
        }
    }
}

// Return the channel and evidence together. The session is published
// only after certificate validation succeeds on the very stream we use.
async fn attempt(
    endpoint: &Endpoint,
    addresses: &[std::net::SocketAddr],
    credentials: &pki::Credentials,
) -> std::result::Result<(tonic::transport::Channel, Arc<Session<Evidence>>), tonic::transport::Error>
{
    let address = addresses.to_vec();
    let credentials = credentials.clone();
    let session = Arc::new(Session::default());
    let held = Arc::clone(&session);
    let dial = async move {
        let (stream, exporter) = crate::tls::connect(&address[..], &credentials).await?;
        let leaf = stream
            .get_ref()
            .1
            .peer_certificates()
            .and_then(|chain| chain.first())
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::PermissionDenied, "missing node certificate")
            })?
            .to_vec();
        let peer = Peer::Tls {
            issuer: credentials.ca.trim().to_owned(),
            leaf,
        };
        if !held.bind(Evidence { peer, exporter }) {
            return Err(disconnected());
        }
        Ok(TokioIo::new(stream))
    };
    let channel = endpoint
        .connect_with_connector(tower::service_fn(once(dial)))
        .await?;
    Ok((channel, session))
}
