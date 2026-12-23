// SPDX-License-Identifier: MPL-2.0

//! Where a node's store is reached: its API's address over TCP, or the store's
//! own Unix socket on this computer.

use std::{
    fmt, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use store::client::Client;

mod identity;
use identity::Identity;

/// Where the store is served.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Endpoint {
    /// All workers on this endpoint must reach the same installation.
    Network(Arc<Network>),
    /// A Unix socket, such as one `churn` serves.
    Socket(PathBuf),
}

/// A network destination and the evidence that makes it safe to revisit.
/// A clone shares the first authenticated peer, even if two workers race
/// to connect before either one has received an answer.
#[derive(Debug, PartialEq, Eq)]
pub struct Network {
    address: String,
    file: PathBuf,
    identity: Identity,
}

impl Endpoint {
    /// With only a host and port, the first authenticated connection picks
    /// the peer for this operation. A separate resolution starts afresh.
    pub fn address(address: String, file: PathBuf) -> Self {
        Self::Network(Arc::new(Network {
            address,
            file,
            identity: Identity::default(),
        }))
    }

    /// A filed node already has an identity before the first connection.
    pub fn named(
        address: String,
        file: PathBuf,
        organization: &Path,
        serial: &str,
    ) -> io::Result<Self> {
        Ok(Self::Network(Arc::new(Network {
            address,
            file,
            identity: Identity::named(organization, serial)?,
        })))
    }

    /// Address and credentials for display or for reaching other peers.
    /// Reuse this endpoint to return to the same peer.
    pub fn remote(&self) -> Option<(&str, &Path)> {
        match self {
            Self::Network(network) => Some((&network.address, &network.file)),
            Self::Socket(_) => None,
        }
    }

    /// Stable across sessions for this installation. A local socket carries
    /// no TLS certificate, so it cannot authorize an automatic pin.
    pub(crate) fn certificate(&self) -> Option<[u8; 32]> {
        match self {
            Self::Network(network) => network.identity.leaf(),
            Self::Socket(_) => None,
        }
    }

    /// The authenticated peer's file, if exactly one is known.
    pub fn filed_node(&self) -> Option<(PathBuf, crate::fleet::Node)> {
        match self {
            Self::Network(network) => network.identity.filed_node(),
            Self::Socket(_) => None,
        }
    }

    /// The API on this computer, where `cargo xtask boot` forwards it: what
    /// `--node` is unless given.
    pub fn local() -> Self {
        Self::address(format!("127.0.0.1:{}", store::API_PORT), credentials_file())
    }

    /// Reads an endpoint from the command line: anything with a `/` in it
    /// is a socket's path, and anything else is a host and port.
    pub fn parse(arg: &str) -> Self {
        if arg.contains('/') {
            Self::Socket(PathBuf::from(arg))
        } else {
            Self::address(arg.to_owned(), credentials_file())
        }
    }

    /// A client of the store there, whose calls each wait at most
    /// `timeout`; `None` waits for ever.
    pub fn connect(&self, timeout: Option<Duration>) -> io::Result<Client> {
        self.connect_with(timeout, |path| Client::connect(path))
    }

    /// A review binds the caller to the connection on which it read the
    /// proposal. TLS already does this. Keep local reviews on one stream too.
    pub fn connect_once(&self, timeout: Option<Duration>) -> io::Result<Client> {
        self.connect_with(timeout, |path| Client::connect_once(path))
    }

    fn connect_with(
        &self,
        timeout: Option<Duration>,
        local: impl FnOnce(&Path) -> io::Result<Client>,
    ) -> io::Result<Client> {
        match self {
            Self::Network(network) => {
                let Network {
                    address,
                    file,
                    identity,
                } = network.as_ref();
                let credentials = credentials(file)?;
                let issuer = identity.check_issuer(&credentials.ca)?;
                let client =
                    Client::connect_tls(address, &credentials, timeout).map_err(|err| {
                        let said = err.to_string();
                        if said.contains("invalid peer certificate") {
                            return io::Error::new(
                                io::ErrorKind::PermissionDenied,
                                not_ours(address, file),
                            );
                        }
                        let hint = "name it with --node NAME, or HOST:PORT";
                        io::Error::new(
                            err.kind(),
                            format!("no node answered at {address} ({said}); {hint}"),
                        )
                    })?;
                // No RPC, even a read, can use the client before its own
                // authenticated certificate has met the selection.
                identity.check_peer(address, issuer, &client.certificate())?;
                Ok(client)
            }
            Self::Socket(path) => {
                let mut client = local(path).map_err(|err| {
                    io::Error::new(
                        err.kind(),
                        format!("no store answered at {} ({err})", path.display()),
                    )
                })?;
                client.set_timeout(timeout);
                Ok(client)
            }
        }
    }
}

/// The refusal of a node whose certificate the credentials' node CA
/// didn't issue: what was used, what was shown, and whose node it is, if
/// another organization in this home issued it.
fn not_ours(address: &str, file: &Path) -> String {
    let organization = file
        .parent()
        .filter(|dir| {
            crate::home::all_organizations()
                .iter()
                .any(|known| known == dir)
        })
        .and_then(|dir| dir.file_name())
        .map(|name| name.to_string_lossy().into_owned());
    let whose = organization
        .as_deref()
        .map_or("these credentials'".to_owned(), |name| format!("{name}'s"));
    let used = credentials(file)
        .ok()
        .and_then(|credentials| {
            let der = platform::release::der(&credentials.certificate)?;
            Some(format!(
                "{} ({})",
                platform::pki::name(&der)?,
                crate::nodes::short(&platform::release::serial(&der)?)
            ))
        })
        .unwrap_or_else(|| file.display().to_string());
    let mut lines = vec![
        format!("refused: the node at {address} is not one of {whose}"),
        match &organization {
            Some(organization) => {
                format!("  used   organization {organization}, credentials {used}")
            }
            None => format!("  used   credentials {used}, {}", file.display()),
        },
        format!("  shown  a certificate {whose} node CA did not issue"),
    ];
    // Another organization here may have: its credentials would reach it.
    let other = crate::home::all_organizations()
        .into_iter()
        .find_map(|other| {
            let credentials = other.join("admin.pki");
            if credentials == file || !crate::organization::exists(&credentials) {
                return None;
            }
            let client = Client::connect_tls(
                address,
                &self::credentials(&credentials).ok()?,
                Some(Duration::from_secs(10)),
            )
            .ok()?;
            let serial = platform::release::serial(&client.certificate())?;
            Some((other, serial))
        });
    lines.push(match other {
        Some((other, serial)) => {
            match crate::nodes::all()
                .into_iter()
                .find(|(organization, node)| organization == &other && node.serial == serial)
            {
                Some((organization, node)) => {
                    let full = crate::nodes::label(&organization, &node);
                    format!(
                        "  it is {full}, node {}: {} --node {full}",
                        crate::nodes::short(&serial),
                        crate::NAME
                    )
                }
                None => format!(
                    "  it is a node of {}'s, {}, not filed: {} node add {address}",
                    other
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    crate::nodes::short(&serial),
                    crate::NAME
                ),
            }
        }
        None => match crate::home::locked_note() {
            // A locked organization wasn't asked: it may be its.
            Some(note) => format!("  no open organization here issued it. {note}"),
            None => format!(
                "  no organization in this home issued it. Another home is {}",
                crate::variable("HOME")
            ),
        },
    });
    lines.join("\n")
}

/// Where the person's credentials are: see `home::credentials`.
fn credentials_file() -> PathBuf {
    crate::home::credentials()
}

/// The credentials in `file`: the node CA, which signs every node's server
/// certificate, and a client certificate the access CA signed.
fn credentials(file: &Path) -> io::Result<platform::pki::Credentials> {
    let path = file.display();
    let text = crate::organization::read(file).map_err(|err| {
        io::Error::new(
            err.kind(),
            format!(
                concat!(
                    "reading credentials from {path}: {err}; name them with --credentials or ",
                    env!("CLI_VARIABLE"),
                    "_CREDENTIALS, or the organization with ",
                    env!("CLI_VARIABLE"),
                    "_ORGANIZATION"
                ),
                err = err,
                path = path
            ),
        )
    })?;
    platform::pki::Credentials::decode(&text).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{path} holds no credentials"),
        )
    })
}

impl Endpoint {
    /// Who these credentials say cli is, and what they permit: the
    /// certificate's name and its permissions, scopes included. `None` on
    /// a socket, which needs none, or if they can't be read.
    pub fn access(&self) -> Option<(String, Vec<String>)> {
        let (_, file) = self.remote()?;
        let credentials = credentials(file).ok()?;
        let der = platform::release::der(&credentials.certificate)?;
        Some((platform::pki::name(&der)?, platform::pki::permissions(&der)))
    }
}

impl fmt::Display for Endpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network(network) => f.write_str(&network.address),
            Self::Socket(path) => write!(f, "{}", path.display()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_a_socket_and_anything_else_an_address() {
        assert_eq!(
            Endpoint::parse("/tmp/node-store.sock"),
            Endpoint::Socket(PathBuf::from("/tmp/node-store.sock"))
        );
        assert_eq!(
            Endpoint::parse("./store.sock"),
            Endpoint::Socket(PathBuf::from("./store.sock"))
        );
        assert_eq!(
            Endpoint::parse("10.0.2.15:50000"),
            Endpoint::address("10.0.2.15:50000".to_owned(), credentials_file())
        );
        assert_eq!(Endpoint::local().to_string(), "127.0.0.1:50000");
    }
}
