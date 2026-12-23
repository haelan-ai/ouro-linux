// SPDX-License-Identifier: MPL-2.0

//! A state service can serve a single host user, or it can mediate between
//! programs with different identities. Only the latter needs the machine's
//! declarations. A read error must never switch it into single-user mode.
use super::{Attestor, Install, Intake, Node, Recovery, Store, UnixListener, Upgrade, io};
use crate::{Collection, writer::Endpoint};
use plugin::{Declaration, Inventory};
use protocol::foundation::Vocabulary;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::Arc,
};
use tokio::net::UnixStream;
use tokio_stream::{Stream, StreamExt, wrappers::UnixListenerStream};

/// Only a complete inventory can identify the programs admitted to a
/// shared listener. Membership opens the connection. Per-operation rights
/// still come from the program's declaration or an authenticated caller.
#[derive(Clone)]
pub(crate) struct Peers(BTreeSet<u32>);

impl Peers {
    pub(super) fn admitted(inventory: &Inventory) -> Self {
        Self(inventory.programs().iter().map(|p| p.user).collect())
    }

    pub(crate) fn admits(&self, uid: u32) -> bool {
        uid != 0 && self.0.contains(&uid)
    }

    #[cfg(test)]
    pub(super) fn fixture(ids: impl IntoIterator<Item = u32>) -> Self {
        Self(ids.into_iter().collect())
    }
}

/// Reserved operating system identities. A role becomes available only
/// when its user also occurs in the release's approved inventory.
pub struct Roles {
    pub api: u32,
    pub console: u32,
    pub restorer: u32,
}

/// The machine supplies the mechanisms. It cannot replace an authority
/// table while attaching its devices and configuration intake.
pub struct Services {
    pub intake: Arc<dyn Intake>,
    pub upgrade: Arc<dyn Upgrade>,
    pub install: Arc<dyn Install>,
    pub logs: PathBuf,
    pub attestor: Arc<dyn Attestor>,
    pub recovery: Arc<dyn Recovery>,
}

/// The only state server that accepts other users. The store and its
/// immutable assignments are prepared together and consumed together.
pub struct Production {
    store: Arc<Store>,
    inventory: Arc<Inventory>,
    node: Node,
}

impl Production {
    /// Admission finishes before a listener can serve the first request.
    pub fn load(vocabulary: &Vocabulary, roles: Roles) -> Result<Self, String> {
        let inventory = Inventory::load()?;
        let programs = inventory.programs();
        let store = Store::from_vocabulary(
            programs.iter().flat_map(|program| {
                program
                    .prerequisites
                    .iter()
                    .map(|ty| Collection::new(crate::names::namespace(ty), ty))
            }),
            programs
                .iter()
                .flat_map(|program| program.types.iter().map(|(ns, ty)| Collection::new(ns, ty))),
            vocabulary,
        )
        .map_err(|why| format!("checking release bindings failed: {why}"))?;

        let mut node = assignments(programs)?;
        let permissions = inventory.permissions();
        let present = |id| permissions.contains_key(&id).then_some(id);
        node.api = present(roles.api);
        node.console = present(roles.console);
        node.restorer = present(roles.restorer);
        node.indexing = inventory
            .programs()
            .iter()
            .find(|p| p.name == "state" && p.extension.is_none())
            .map(|p| (p.user, crate::INFERENCE_SOCKET.into()));
        node.permissions = Some(permissions);
        node.delegates = Some(inventory.delegates());
        node.check_roles(store.configuration())?;
        Ok(Self {
            store: Arc::new(store),
            inventory: Arc::new(inventory),
            node,
        })
    }

    /// Attach the host services to the admitted store. No later read of
    /// the installation is needed, even as extensions come and go.
    pub fn serve(
        mut self,
        listener: UnixListener,
        attach: impl FnOnce(Arc<Store>, Arc<Inventory>) -> io::Result<Services>,
    ) -> io::Result<()> {
        let peers = Peers::admitted(&self.inventory);
        let services = attach(Arc::clone(&self.store), self.inventory)?;
        self.node.intake = Some(services.intake);
        self.node.upgrade = Some(services.upgrade);
        self.node.install = Some(services.install);
        self.node.logs = Some(services.logs);
        self.node.attestor = Some(services.attestor);
        self.node.recovery = Some(services.recovery);
        super::serve_store(self.store, listener, self.node, Endpoint::Production(peers))
    }
}

// The owner of a namespace may share it. Each particular writer and
// configuration judge must be unique. A collision invalidates the set.
fn assignments(programs: &[Declaration]) -> Result<Node, String> {
    let mut owners = BTreeMap::<String, Vec<u32>>::new();
    let mut writers = BTreeMap::new();
    let mut node = Node::default();
    for program in programs {
        program.check_roles()?;
        for namespace in &program.namespaces {
            owners
                .entry(namespace.clone())
                .or_default()
                .push(program.user);
        }
        for ty in &program.cleanup {
            node.cleanup
                .insert((program.user, program.name.clone(), ty.clone()));
        }
        for namespace in &program.judges {
            if node
                .judges
                .insert(namespace.clone(), program.user)
                .is_some()
            {
                return Err(format!("{namespace} has two configuration judges"));
            }
        }
        for (ns, ty) in &program.types {
            if writers
                .insert((ns.clone(), ty.clone()), program.user)
                .is_some()
            {
                return Err(format!("{} has two writers", Collection::new(ns, ty)));
            }
        }
    }
    node.owners = Some(owners);
    node.writers = Some(writers);
    Ok(node)
}

// A local fixture can intentionally leave a policy absent. Restrict
// connections at accept, before any RPC is dispatched. A Unix socket pair
// lets the kernel identify the host even on systems without /proc.
pub(super) fn incoming(
    listener: UnixListener,
    endpoint: &Endpoint,
) -> io::Result<impl Stream<Item = io::Result<UnixStream>> + use<>> {
    let peers = match endpoint {
        Endpoint::Production(peers) => Audience::Node(peers.clone()),
        _ => {
            let (host, _peer) = UnixStream::pair()?;
            Audience::Local(host.peer_cred()?.uid())
        }
    };
    listener.set_nonblocking(true)?;
    let incoming = UnixListenerStream::new(tokio::net::UnixListener::from_std(listener)?);
    Ok(incoming.filter(move |connection| match connection {
        Ok(peer) => peer.peer_cred().is_ok_and(|cred| peers.admits(cred.uid())),
        Err(_) => true,
    }))
}

enum Audience {
    Local(u32),
    Node(Peers),
}

impl Audience {
    fn admits(&self, uid: u32) -> bool {
        match self {
            Self::Local(host) => *host == uid,
            Self::Node(users) => users.admits(uid),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_listener_cannot_turn_into_a_machine_listener() {
        let host = Audience::Local(1500);
        let node = Audience::Node(Peers::fixture([1500, 1501]));
        assert!(host.admits(1500));
        assert!(!host.admits(1501));
        assert!(node.admits(1500) && node.admits(1501));
        assert!(!node.admits(1502));
        assert!(!node.admits(0));
    }

    fn program(name: &str, user: u32) -> Declaration {
        Declaration::parse(name, &format!(
            "description: reports the light\npath: /bin/{name}\nuser: {user}\ntype:\n  - garden.Light.v1.state\n"
        )).unwrap()
    }

    #[test]
    fn a_second_writer_never_leaves_an_unassigned_collection() {
        let first = program("meter", 1101);
        let node = assignments(std::slice::from_ref(&first)).unwrap();
        assert_eq!(
            node.writers
                .unwrap()
                .get(&("garden".into(), "garden.Light.v1.state".into())),
            Some(&1101)
        );
        let second = program("spare", 1102);
        assert!(assignments(&[first, second]).is_err());
    }
}
