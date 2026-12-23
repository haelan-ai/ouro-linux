// SPDX-License-Identifier: MPL-2.0

//! An address may move to another installation. A filed node already
//! names an issuer and a serial. A raw address learns both on first use.
//! Either way, once a connection succeeds, every worker must see exactly
//! the same leaf certificate for the rest of this operation.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use protocol::{client::connection::Session, sha256};

use crate::{fleet, nodes};

type Digest = [u8; 32];

#[derive(Debug, PartialEq, Eq)]
struct Filed {
    organization: PathBuf,
    issuer: Digest,
    serial: String,
}

#[derive(Debug, PartialEq, Eq)]
struct Peer {
    issuer: Digest,
    serial: String,
    leaf: Digest,
}

#[derive(Debug, Default)]
pub(super) struct Identity {
    filed: Option<Filed>,
    // One selection spans several TLS sessions. Each handshake has a
    // fresh exporter, so only the authenticated peer belongs here.
    peer: Session<Peer>,
}

// Endpoint equality describes the user's selection and stays stable as
// workers connect. Only check_peer establishes continuity between calls.
impl PartialEq for Identity {
    fn eq(&self, other: &Self) -> bool {
        self.filed == other.filed
    }
}

impl Eq for Identity {}

/// Match the entire trust anchor supplied to TLS. Accepting another
/// certificate appended to the same file would widen the selection.
fn issuer(organization: &Path) -> io::Result<Digest> {
    let file = organization.join("public/node-ca.crt");
    let ca = fs::read_to_string(&file)
        .map_err(|err| io::Error::new(err.kind(), format!("{}: {err}", file.display())))?;
    Ok(sha256(ca.trim().as_bytes()))
}

fn refused(why: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, why.into())
}

impl Identity {
    pub(super) fn leaf(&self) -> Option<Digest> {
        self.peer.get().map(|peer| peer.leaf)
    }

    pub(super) fn named(organization: &Path, serial: &str) -> io::Result<Self> {
        Ok(Self {
            filed: Some(Filed {
                organization: organization.to_owned(),
                issuer: issuer(organization)?,
                serial: serial.to_owned(),
            }),
            peer: Session::default(),
        })
    }

    /// A person can change their credentials. Those credentials must
    /// still authenticate the selected organization's nodes.
    pub(super) fn check_issuer(&self, ca: &str) -> io::Result<Digest> {
        let actual = sha256(ca.trim().as_bytes());
        if self
            .filed
            .as_ref()
            .is_some_and(|file| file.issuer != actual)
            || self.peer.get().is_some_and(|peer| peer.issuer != actual)
        {
            return Err(refused("the credentials name a different node CA"));
        }
        Ok(actual)
    }

    /// Called only after TLS has authenticated this leaf. The full serial
    /// is compared before the first peer can become the shared selection.
    pub(super) fn check_peer(
        &self,
        address: &str,
        issuer: Digest,
        certificate: &[u8],
    ) -> io::Result<()> {
        let serial = platform::release::serial(certificate)
            .filter(|serial| !serial.is_empty())
            .ok_or_else(|| {
                refused(format!(
                    "the node at {address} showed no certificate serial"
                ))
            })?;
        let peer = Peer {
            issuer,
            serial,
            leaf: sha256(certificate),
        };
        if let Some(file) = &self.filed
            && (file.issuer != peer.issuer || file.serial != peer.serial)
        {
            return Err(refused(format!(
                "expected node {} at {address}, received node {}, so nothing was sent",
                nodes::short(&file.serial),
                nodes::short(&peer.serial)
            )));
        }
        if !self.peer.bind(peer) {
            return Err(refused(format!(
                "the certificate at {address} changed during this operation, so nothing was sent on this connection"
            )));
        }
        Ok(())
    }

    pub(super) fn filed_node(&self) -> Option<(PathBuf, fleet::Node)> {
        let organizations = match &self.filed {
            Some(file) => vec![file.organization.clone()],
            None => crate::home::all_organizations(),
        };
        self.find(organizations)
    }

    fn find(&self, organizations: Vec<PathBuf>) -> Option<(PathBuf, fleet::Node)> {
        let peer = self.peer.get()?;
        let mut matches = organizations.into_iter().filter_map(|organization| {
            if issuer(&organization).ok() != Some(peer.issuer) {
                return None;
            }
            let node = fleet::all(&organization)
                .into_iter()
                .find(|node| node.serial == peer.serial)?;
            Some((organization, node))
        });
        let entry = matches.next()?;
        matches.next().is_none().then_some(entry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::endpoint::Endpoint;

    // A fresh key lets us test replacing a certificate while repeating
    // its serial. TLS authentication itself belongs to the transport.
    fn leaf(last: u8) -> Vec<u8> {
        let mut params = rcgen::CertificateParams::new(vec!["node".to_owned()]).unwrap();
        params.serial_number = Some(vec![1, 2, 3, 4, last].into());
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        params.self_signed(&key).unwrap().der().to_vec()
    }

    #[test]
    fn workers_share_the_first_peer_but_a_new_selection_can_reach_a_new_installation() {
        let select = || Endpoint::address("garden:50000".into(), "admin.pki".into());
        let chosen = select();
        let worker = chosen.clone();
        let peer = leaf(1);
        let replacement = leaf(1);
        let check = |endpoint: &Endpoint, cert: &[u8]| {
            let Endpoint::Network(network) = endpoint else {
                unreachable!()
            };
            network.identity.check_peer(&network.address, [1; 32], cert)
        };
        assert!(check(&chosen, &[]).is_err());
        check(&worker, &peer).unwrap();
        assert_eq!(chosen, select());
        assert!(check(&chosen, &replacement).is_err());
        assert!(check(&worker, &leaf(2)).is_err());
        check(&chosen, &peer).unwrap();
        check(&select(), &replacement).unwrap();
    }

    #[test]
    fn a_named_peer_requires_its_issuer_and_whole_serial_before_binding() {
        let identity = Identity {
            filed: Some(Filed {
                organization: "garden".into(),
                issuer: sha256(b"expected"),
                serial: "0102030405".into(),
            }),
            ..Identity::default()
        };
        let peer = leaf(5);
        let issuer = identity.check_issuer("expected\n").unwrap();
        assert!(identity.check_issuer("another").is_err());
        assert!(identity.check_peer("here", [0; 32], &peer).is_err());
        assert!(identity.check_peer("here", issuer, &leaf(6)).is_err());
        assert!(identity.peer.get().is_none());
        identity.check_peer("here", issuer, &peer).unwrap();
        identity.check_peer("moved", issuer, &peer).unwrap();
        assert!(identity.check_peer("here", issuer, &leaf(5)).is_err());
    }

    #[test]
    fn a_pin_follows_the_authenticated_node_when_addresses_or_serials_overlap() {
        let root = std::env::temp_dir().join(format!("endpoint-pin-{}", std::process::id()));
        let first = root.join("first");
        let other = root.join("other");
        for (folder, ca) in [(&first, "alpha"), (&other, "beta")] {
            fs::create_dir_all(folder.join("public")).unwrap();
            fs::write(folder.join("public/node-ca.crt"), ca).unwrap();
            fleet::record(folder, "0102030405", &[("address", "old")]).unwrap();
            fleet::record(folder, "0102030406", &[("address", "new")]).unwrap();
        }
        let all = || vec![other.clone(), first.clone()];
        let peer = leaf(5);
        let identity = Identity::default();
        assert!(identity.find(all()).is_none());
        let ca = identity.check_issuer("alpha").unwrap();
        identity.check_peer("new", ca, &peer).unwrap();
        let (folder, node) = identity.find(all()).unwrap();
        assert_eq!(folder, first);
        assert_eq!(node.serial, "0102030405");
        assert!(identity.check_issuer("beta").is_err());

        // The same installation can be filed in two copies of an
        // organization. Only an explicit selection disambiguates them.
        fs::write(other.join("public/node-ca.crt"), "alpha").unwrap();
        assert!(identity.find(all()).is_none());
        let endpoint =
            Endpoint::named("new".into(), "admin.pki".into(), &first, &node.serial).unwrap();
        let Endpoint::Network(network) = &endpoint else {
            unreachable!()
        };
        network.identity.check_peer("new", ca, &peer).unwrap();
        let pin = crate::trust::Pin {
            key: "key".into(),
            image: "image".into(),
        };
        crate::trust::pin(&endpoint, &pin).unwrap();
        assert_eq!(crate::trust::pinned(&endpoint).unwrap().key, "key");
        let replacement = crate::trust::Pin {
            key: "different".into(),
            image: "image".into(),
        };
        assert!(crate::trust::pin(&endpoint, &replacement).is_err());
        assert!(
            fleet::all(&other)
                .iter()
                .all(|node| node.get("key").is_none())
        );
        assert!(
            fleet::all(&first)
                .iter()
                .filter(|node| node.serial == "0102030406")
                .all(|node| node.get("key").is_none())
        );
        fs::remove_dir_all(root).unwrap();
    }
}
