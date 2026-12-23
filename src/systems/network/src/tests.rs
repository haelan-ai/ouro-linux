// SPDX-License-Identifier: MPL-2.0

//! The network's config, judged against a model of what the plugin and
//! the kernel do with it. The property: an apply the owner accepts leaves
//! the node reachable, after any edits before it. The harness draws the
//! documents from the network's own schemas, so this file holds only the
//! model.
//!
//! The model's node has `lo` and `eth0`, with a signal, on a segment whose
//! DHCP server leases `10.0.2.15/24` with the router `10.0.2.2`, as QEMU's
//! does; `eth1` is a link config may name that the node doesn't have.
//! "Reachable" is what the node itself can know: a link that exists, is up
//! and has a signal, an address on it, and a default route out of it. A
//! router that config names but that isn't really there is beyond what an
//! owner can judge, so the model doesn't ask.

use std::{cell::RefCell, collections::BTreeMap, net::Ipv4Addr};

use config::Document;
use harness::{
    Case, cases,
    judge::{Judge, Memory, saved},
    node, property, property_with,
    rng::Rng,
    sample::{self, Documents, Pool},
    world::{Change, World},
};

use crate::{
    NAMESPACE, owner,
    settings::{self, KINDS, Settings},
};

/// The links the node has: the ones with a signal.
const LINKS: [(&str, bool); 2] = [("lo", true), ("eth0", true)];

/// What QEMU's DHCP server leases on eth0's segment.
const LEASE: ((Ipv4Addr, u8), Ipv4Addr) = (
    (Ipv4Addr::new(10, 0, 2, 15), 24),
    Ipv4Addr::new(10, 0, 2, 2),
);

#[derive(Clone, Debug, Default, PartialEq)]
struct Link {
    up: bool,
    /// Addresses, each config's or DHCP's.
    addresses: Vec<((Ipv4Addr, u8), Origin)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Origin {
    Config,
    Dhcp,
}

/// A route in the kernel: where to, through which router, on which link.
#[derive(Clone, Debug, PartialEq)]
struct Route {
    to: (Ipv4Addr, u8),
    via: Option<Ipv4Addr>,
    link: String,
    origin: Origin,
}

/// The kernel, as the plugin leaves it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Kernel {
    links: BTreeMap<String, Link>,
    routes: Vec<Route>,
}

impl Kernel {
    /// The node at boot, before any config: every link down.
    fn boot() -> Self {
        let links = LINKS
            .iter()
            .map(|(name, _)| ((*name).to_owned(), Link::default()))
            .collect();
        Self {
            links,
            routes: Vec::new(),
        }
    }

    fn carrier(name: &str) -> bool {
        LINKS.iter().any(|(link, signal)| *link == name && *signal)
    }

    /// What the plugin does with `settings`, in its order: links, leases,
    /// addresses, then routes.
    fn act(&mut self, settings: &Settings) {
        for wanted in &settings.links {
            if let Some(link) = self.links.get_mut(&wanted.name) {
                link.up = wanted.up;
            }
        }

        // A lease on each link with DHCP that is up with a signal.
        for (name, link) in &mut self.links {
            let leased = link.up
                && Self::carrier(name)
                && name == "eth0"
                && settings.links.iter().any(|w| w.name == *name && w.dhcp);
            link.addresses.retain(|(_, origin)| *origin != Origin::Dhcp);
            if leased {
                link.addresses.push((LEASE.0, Origin::Dhcp));
            }
        }
        self.routes.retain(|route| route.origin != Origin::Dhcp);
        for (name, link) in &self.links {
            if link
                .addresses
                .iter()
                .any(|(_, origin)| *origin == Origin::Dhcp)
            {
                self.routes.push(Route {
                    to: (Ipv4Addr::UNSPECIFIED, 0),
                    via: Some(LEASE.1),
                    link: name.clone(),
                    origin: Origin::Dhcp,
                });
            }
        }

        for link in self.links.values_mut() {
            link.addresses
                .retain(|(_, origin)| *origin != Origin::Config);
        }
        for wanted in &settings.addresses {
            if let Some(link) = self.links.get_mut(&wanted.link)
                && !link.addresses.iter().any(|(a, _)| *a == wanted.address)
            {
                link.addresses.push((wanted.address, Origin::Config));
            }
        }

        // Each route the kernel takes; one it refuses doesn't stop the rest.
        self.routes.retain(|route| route.origin != Origin::Config);
        for route in &settings.routes {
            if let Some(added) = self.route(route.to, route.via, route.link.as_deref()) {
                self.routes.push(added);
            }
        }
    }

    /// The route the kernel would add, or `None` if it refuses it: its
    /// link must be up, and its router on a subnet of an up link.
    fn route(
        &self,
        to: (Ipv4Addr, u8),
        via: Option<Ipv4Addr>,
        link: Option<&str>,
    ) -> Option<Route> {
        let up = |name: &str| self.links.get(name).is_some_and(|l| l.up);
        let reaches = |name: &str, via: Ipv4Addr| {
            self.links[name]
                .addresses
                .iter()
                .any(|((ip, prefix), _)| within(via, *ip, *prefix))
        };
        let link = match (link, via) {
            (Some(name), Some(via)) => (up(name) && reaches(name, via)).then(|| name.to_owned()),
            (Some(name), None) => up(name).then(|| name.to_owned()),
            (None, Some(via)) => self
                .links
                .keys()
                .find(|name| up(name) && reaches(name, via))
                .cloned(),
            (None, None) => None,
        }?;
        Some(Route {
            to,
            via,
            link,
            origin: Origin::Config,
        })
    }

    /// Whether the node can be reached, and if not, why not.
    fn reachable(&self) -> Result<(), String> {
        let live: Vec<&String> = self
            .links
            .iter()
            .filter(|(name, link)| *name != "lo" && link.up && Self::carrier(name))
            .map(|(name, _)| name)
            .collect();
        if live.is_empty() {
            return Err("no link is up with a signal".to_owned());
        }
        let addressed: Vec<&&String> = live
            .iter()
            .filter(|name| !self.links[name.as_str()].addresses.is_empty())
            .collect();
        if addressed.is_empty() {
            return Err("no live link has an address".to_owned());
        }
        let out = self
            .routes
            .iter()
            .any(|route| route.to.1 == 0 && addressed.iter().any(|name| route.link == ***name));
        if !out {
            return Err("no default route leaves through a live, addressed link".to_owned());
        }
        Ok(())
    }
}

/// Whether `ip` is in `network`/`prefix`.
fn within(ip: Ipv4Addr, network: Ipv4Addr, prefix: u8) -> bool {
    let mask = if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - prefix)
    };
    u32::from(ip) & mask == u32::from(network) & mask
}

/// What expressions can read on the model's node.
/// The plugin's config kinds, as the harness draws documents from them.
fn kinds() -> Vec<(&'static str, &'static config::schema::Shape)> {
    KINDS
        .iter()
        .map(|kind| (kind.r#type(), kind.shape()))
        .collect()
}

fn world() -> World {
    let mut world = World::default();
    for (link, _) in LINKS {
        world.set("network.Link.v1.state", link, "up", "true");
        world.set("network.Link.v1.state", link, "source", "kernel");
    }
    world.set("storage.Disk.v1.state", "vda", "serial", "test-disk");
    world.set("storage.Disk.v1.state", "vda", "size", "268435456");
    world.set("storage.Disk.v1.state", "vda", "source", "kernel");
    world.set("network.Lease.v1.state", "eth0", "address", "10.0.2.15/24");
    world.set("network.Lease.v1.state", "eth0", "router", "10.0.2.2");
    world.set("network.Lease.v1.state", "eth0", "hostname", "node0");
    let lease = "network/network.Link.v1.configuration/eth0";
    world.set("network.Lease.v1.state", "eth0", "source", lease);
    world.set("config.Saved.v1.state", "default", "loaded", "true");
    world.set("config.Saved.v1.state", "default", "source", "kernel");
    world
}

fn judge() -> Judge {
    Judge {
        owner: owner(),
        validate: settings::validate,
    }
}

fn pool() -> Pool {
    let world = world();
    Pool::default()
        .names(&["eth0", "eth1", "lo", "gateway", "a"])
        .with(&["10.0.2.2", "10.0.2.99/32", "10.0.2.99/8"])
        .references(world.references())
        .references(["${network.Lease.v1.state/eth1#address}".to_owned()])
}

/// The config `fixtures/source` applies on a new node: lo, and eth0 with
/// DHCP.
fn start() -> Documents {
    let text = "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\nspec:\n  name: lo\n  up: true\n---\napi:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\nspec:\n  name: eth0\n  up: true\n  dhcp: true\n";
    Documents(config::parse(text).unwrap())
}

/// Edits in order, each the namespace's whole config, as an apply
/// replaces it.
#[derive(Clone, Debug)]
struct Edits(Vec<Documents>);

impl Case for Edits {
    fn shrink(&self) -> Vec<Self> {
        let mut smaller = Vec::new();
        for at in 0..self.0.len() {
            let mut fewer = self.0.clone();
            fewer.remove(at);
            smaller.push(Edits(fewer));
        }
        for (at, edit) in self.0.iter().enumerate() {
            for simpler in edit.shrink() {
                let mut changed = self.0.clone();
                changed[at] = simpler;
                smaller.push(Edits(changed));
            }
        }
        smaller
    }

    fn show(&self) -> String {
        self.0
            .iter()
            .enumerate()
            .map(|(n, edit)| format!("# apply {}\n{}", n + 1, edit.show()))
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn edits(rng: &mut Rng) -> Edits {
    let pool = pool();
    let count = 1 + rng.below(3);
    Edits(
        (0..count)
            .map(|_| {
                let wrong = rng.one_in(4);
                sample::documents(rng, &kinds(), &pool, 6, wrong)
            })
            .collect(),
    )
}

/// Applies `edits` in order to a node that took the starting config, and
/// gives the first accepted one that leaves it unreachable.
fn apply_all(edits: &Edits) -> Result<(), String> {
    let (judge, world) = (judge(), world());
    let mut kernel = Kernel::boot();
    let started = judge
        .judge(&start().0, &world)
        .expect("the starting config passes");
    kernel.act(&settings::settings(&started));
    kernel
        .reachable()
        .expect("the starting config reaches the node");

    for (n, edit) in edits.0.iter().enumerate() {
        // An apply with none of the namespace's documents never reaches
        // its owner, and changes nothing here.
        if edit.0.is_empty() {
            continue;
        }
        let Ok(expanded) = judge.judge(&edit.0, &world) else {
            continue;
        };
        kernel.act(&settings::settings(&expanded));
        kernel
            .reachable()
            .map_err(|why| format!("apply {} was accepted, then {why}", n + 1))?;
    }
    Ok(())
}

#[test]
fn accepted_edits_keep_the_node_reachable() {
    property("accepted edits keep the node reachable", edits, apply_all);
}

/// Turning off the only DHCP lease without a replacement cuts off the node.
#[test]
fn turning_off_the_only_dhcp_is_refused() {
    let text = "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\nspec:\n  name: eth0\n  up: true\n  dhcp: false\n";
    let documents: Vec<Document> = config::parse(text).unwrap();
    let verdict = judge().judge(&documents, &world());
    assert!(verdict.is_err(), "{verdict:?}");
}

/// One accepted edit, then observed state changing under it.
#[derive(Clone, Debug)]
struct Drift {
    edit: Documents,
    changes: Vec<Change>,
}

impl Case for Drift {
    fn shrink(&self) -> Vec<Self> {
        let mut smaller = Vec::new();
        for at in 0..self.changes.len() {
            let mut fewer = self.changes.clone();
            fewer.remove(at);
            smaller.push(Drift {
                edit: self.edit.clone(),
                changes: fewer,
            });
        }
        for edit in self.edit.shrink() {
            smaller.push(Drift {
                edit,
                changes: self.changes.clone(),
            });
        }
        smaller
    }

    fn show(&self) -> String {
        let changes: Vec<String> = self
            .changes
            .iter()
            .map(|c| format!("# then {c:?}"))
            .collect();
        format!("{}\n{}", self.edit.show(), changes.join("\n"))
    }
}

fn drift(rng: &mut Rng) -> Drift {
    let pool = pool();
    let edit = sample::documents(rng, &kinds(), &pool, 6, false);
    let mut world = world();
    let changes = (0..1 + rng.below(4))
        .filter_map(|_| {
            let change = world.change(rng, &pool.scalars)?;
            // The model's links are fixed; their state follows them. What
            // caused a record doesn't change while it stands.
            let link = |t: &str| t == "network.Link.v1.state";
            match &change {
                Change::Set(t, ..) | Change::Remove(t, _) if link(t) => return None,
                Change::Set(_, _, field, _) if field == "source" => return None,
                _ => {}
            }
            world.apply(&change);
            Some(change)
        })
        .collect();
    Drift { edit, changes }
}

/// Values that read observed state follow it after the apply. The owner
/// judges them again as they change, and when they no longer pass, keeps
/// acting on what it last accepted. The node must stay reachable through
/// every change.
#[test]
fn live_values_keep_the_node_reachable() {
    property("live values keep the node reachable", drift, |case| {
        let (judge, mut world) = (judge(), world());
        let Ok(expanded) = judge.judge(&case.edit.0, &world) else {
            return Ok(());
        };
        let mut kernel = Kernel::boot();
        kernel.act(&settings::settings(&expanded));
        if kernel.reachable().is_err() {
            // Another property's finding.
            return Ok(());
        }
        let mut memory = Memory::default();
        judge.live(&case.edit.0, &world, &mut memory);
        for (n, change) in case.changes.iter().enumerate() {
            world.apply(change);
            let live = judge.live(&case.edit.0, &world, &mut memory);
            kernel.act(&settings::settings(&live.documents));
            kernel
                .reachable()
                .map_err(|why| format!("after change {}, {why}", n + 1))?;
        }
        Ok(())
    });
}

/// configd saves the config as written and applies it again at boot,
/// before anything config causes is there, such as a lease. What was
/// accepted must be accepted then too, and once what it reads comes, act
/// as it did.
#[test]
fn accepted_config_is_accepted_again_at_boot() {
    property(
        "accepted config is accepted again at boot",
        |rng| sample::documents(rng, &kinds(), &pool(), 6, false),
        |edit| {
            let (judge, world) = (judge(), world());
            let Ok(before) = judge.judge(&edit.0, &world) else {
                return Ok(());
            };
            let saved = config::parse(&saved(&edit.0))
                .map_err(|why| format!("the saved config doesn't parse: {why}"))?;
            judge.judge(&saved, &world.at_boot()).map_err(|why| {
                format!("refused at boot, so the node starts with no network config: {why}")
            })?;
            let after = judge.live(&saved, &world, &mut Memory::default());
            if after.documents != before {
                return Err(format!(
                    "once booted, the plugin acts on {:?}, not {before:?}",
                    after.documents
                ));
            }
            Ok(())
        },
    );
}

/// Edits through a node's real intake, with the owner on its own thread:
/// each apply commits exactly when the owner alone would accept it, with
/// the same reason when not. Committed, the namespace's config is the
/// documents parsed from the apply. Those it drops are gone, and only those
/// it changes have new versions. Refused, nothing changes.
#[test]
fn applies_through_the_intake_lead_to_the_expected_state() {
    let world = world();
    let node = RefCell::new(node::start(
        "network-applies",
        owner(),
        settings::validate,
        &world,
    ));
    let owner = owner();
    let judge = judge();
    let cases = (cases() / 25).max(40);
    property_with(
        "applies lead to the expected state",
        cases,
        edits,
        |edits| {
            let node = &mut *node.borrow_mut();
            let (committed, verdicts) =
                whole(&mut node.client, &start().text()).map_err(|e| e.to_string())?;
            if !committed {
                return Err(format!("the starting config was refused: {verdicts:?}"));
            }
            for (n, edit) in edits.0.iter().enumerate() {
                if edit.0.is_empty() {
                    continue;
                }
                let apply = format!("apply {}", n + 1);
                let before = node.records(&owner);
                let config = node
                    .client
                    .config(Some(NAMESPACE))
                    .map_err(|e| e.to_string())?;
                let text = edit.text();
                let (committed, verdicts) =
                    whole(&mut node.client, &text).map_err(|e| e.to_string())?;
                let after = node.records(&owner);
                // A generated document can contain a blank field. YAML treats
                // it as unset, so both checks must use the documents received.
                let Ok(sent) = config::parse(&text) else {
                    let now = node
                        .client
                        .config(Some(NAMESPACE))
                        .map_err(|e| e.to_string())?;
                    if committed || after != before || now != config {
                        return Err(format!("{apply} changed the node despite invalid input"));
                    }
                    continue;
                };
                match judge.judge(&sent, &world) {
                    Ok(_) if !committed => {
                        return Err(format!(
                            "{apply}: the owner alone accepts it, the intake refused it: {verdicts:?}"
                        ));
                    }
                    Err(why) if committed => {
                        return Err(format!(
                            "{apply}: the owner alone refuses it ({why}), the intake committed it"
                        ));
                    }
                    Err(why) => {
                        let named = verdicts
                            .iter()
                            .filter_map(|v| v.rejection.as_deref())
                            .any(|rejection| why.ends_with(rejection));
                        if !named {
                            return Err(format!(
                                "{apply}: refused for {verdicts:?}, not for {why}"
                            ));
                        }
                        let now = node
                            .client
                            .config(Some(NAMESPACE))
                            .map_err(|e| e.to_string())?;
                        if after != before || now != config {
                            return Err(format!(
                                "{apply} was refused, yet the config changed: {before:?} became {after:?}"
                            ));
                        }
                    }
                    Ok(_) => {
                        let mut expected: Vec<(String, String)> =
                            sent.iter().map(|d| (d.id(), d.spec_text())).collect();
                        expected.sort();
                        let written: Vec<(String, String)> = after
                            .iter()
                            .map(|(id, spec, _)| (id.clone(), spec.clone()))
                            .collect();
                        if written != expected {
                            return Err(format!(
                                "{apply} committed, but the config is {written:?}, not {expected:?}"
                            ));
                        }
                        for (id, spec, version) in &after {
                            let kept = before.iter().find(|(i, s, _)| i == id && s == spec);
                            if let Some((_, _, old)) = kept
                                && old != version
                            {
                                return Err(format!(
                                    "{apply} left {id} as it was, yet its version moved from {old} to {version}"
                                ));
                            }
                        }
                    }
                }
            }
            Ok(())
        },
    );
}

/// Applies `text` as the network's whole config: what it leaves out is
/// deleted, based on the config as read, as `ouro apply --replace`
/// sends it. Text that doesn't parse goes as it is, to be refused.
fn whole(
    client: &mut store::client::Client,
    text: &str,
) -> store::client::Result<(bool, Vec<store::Verdict>)> {
    let current = client.config(Some(NAMESPACE))?;
    match config::replacing(&current, text) {
        Ok(replaced) => client.apply_with_parent(&replaced, Some(NAMESPACE), &current),
        Err(_) => client.apply(text),
    }
}

/// A blank link lets the kernel choose the route's interface. Omitting
/// that same field on the next apply must leave the record version alone.
#[test]
fn a_blank_route_link_clears_the_choice_and_matches_an_omitted_link() {
    let mut node = node::start("route-link", owner(), settings::validate, &world());
    let route = format!(
        "{}---\napi:\n  namespace: network\n  kind: Route\n  version: v1\n  facet: configuration\nspec:\n  name: lan\n  to: 10.0.2.99/32\n  via: 10.0.2.2\n",
        start().text()
    );
    let mut apply = |link: &str| {
        let (committed, verdicts) = whole(&mut node.client, &format!("{route}{link}")).unwrap();
        assert!(committed, "{verdicts:?}");
        node.records(&owner())
            .into_iter()
            .find(|(id, _, _)| id == "network.Route.v1.configuration/lan")
            .expect("the accepted route must be present")
    };
    let specified = apply("  link: eth0\n");
    let blank = apply("  link:\n");
    let omitted = apply("");
    let expected = "name: lan\nto: 10.0.2.99/32\nvia: 10.0.2.2\n";
    assert_eq!(specified.1, format!("{expected}link: eth0\n"));
    assert_eq!(blank.1, expected);
    assert_ne!(specified.2, blank.2);
    assert_eq!(blank, omitted);
}

/// Clients applying at once, as people and tools on one node would:
/// generated config, some of it wrong, and fuzzed text. Every apply
/// returns, the store keeps answering, and the applied config at the end
/// is exactly one committed apply's documents, whole, which the owner
/// accepts: nothing torn between two applies, nothing it would refuse.
#[test]
fn applies_at_once_leave_one_whole_config() {
    use std::{sync::Mutex, thread};

    use harness::{mutate::mutate, rng::Rng as Random};

    let world = world();
    let node = node::start("network-stress", owner(), settings::validate, &world);
    let committed: Mutex<Vec<Vec<(String, String)>>> = Mutex::new(Vec::new());
    let seed: u64 = std::env::var("HARNESS_SEED")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(7);
    let rounds = (cases() / 250).max(10);
    thread::scope(|scope| {
        for client in 0..8u64 {
            let (committed, socket) = (&committed, &node.socket);
            scope.spawn(move || {
                let mut rng = Random::new(seed ^ (client + 1).wrapping_mul(0x9e37_79b9));
                let mut store = store::client::Client::connect(socket).unwrap();
                for _ in 0..rounds {
                    let text = match rng.below(4) {
                        0 => start().text(),
                        1 => mutate(&mut rng, &start().text()),
                        _ => {
                            let wrong = rng.one_in(3);
                            sample::documents(&mut rng, &kinds(), &pool(), 6, wrong).text()
                        }
                    };
                    let (done, _) = whole(&mut store, &text)
                        .unwrap_or_else(|err| panic!("an apply failed outright: {err}\n{text}"));
                    if done {
                        let mut documents: Vec<(String, String)> = config::parse(&text)
                            .unwrap()
                            .iter()
                            .map(|d| (d.id(), d.spec_text()))
                            .collect();
                        documents.sort();
                        committed.lock().unwrap().push(documents);
                    }
                }
            });
        }
    });

    let mut client = store::client::Client::connect(&node.socket).unwrap();
    let text = client
        .config(Some(NAMESPACE))
        .expect("the store stopped answering");
    let in_force = config::parse(&text).unwrap();
    let mut found: Vec<(String, String)> =
        in_force.iter().map(|d| (d.id(), d.spec_text())).collect();
    found.sort();
    let committed = committed.into_inner().unwrap();
    assert!(!committed.is_empty(), "no apply committed");
    assert!(
        committed.contains(&found),
        "the applied config is no one apply's, whole:\n{text}"
    );
    assert!(
        judge().judge(&in_force, &world).is_ok(),
        "the owner would refuse:\n{text}"
    );
}

/// A value an expression gives that the owner would refuse holds just
/// that document; the same value written as it stands is refused.
#[test]
fn a_bad_value_from_an_expression_holds_its_document() {
    use config::owner::Verdict;

    let mut world = world();
    world.set("storage.Disk.v1.state", "vda", "serial", "not a label!");
    let documents = |hostname: &str| {
        config::parse(&format!(
            "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\nspec:\n  name: eth0\n  up: true\n  dhcp: true\n\
             ---\napi:\n  namespace: network\n  kind: Hostname\n  version: v1\n  facet: configuration\nspec:\n  hostname: {hostname}\n"
        ))
        .unwrap()
    };
    let read = judge().verdicts(
        &documents("node-${storage.Disk.v1.state/vda#serial}"),
        &world,
    );
    assert!(matches!(read[0], Verdict::Accept(_)), "{read:?}");
    assert!(
        matches!(&read[1], Verdict::Hold(why) if why.contains("is not a host name")),
        "{read:?}"
    );
    let written = judge().verdicts(&documents("node-not a label!"), &world);
    assert!(matches!(written[1], Verdict::Reject(_)), "{written:?}");
}

/// Config accepted while its values were right still loads at boot after
/// what they read has changed, whatever it changed to: what reads a value
/// gone wrong waits, and the rest acts, unless what is left can't reach
/// the node at all.
#[test]
fn accepted_config_loads_at_boot_after_values_drift() {
    property(
        "accepted config loads at boot after values drift",
        drift,
        |case| {
            let (judge, mut world) = (judge(), world());
            // As its text reads back, where an empty value is unset.
            let Ok(written) = config::parse(&saved(&case.edit.0)) else {
                return Ok(());
            };
            if judge.judge(&written, &world).is_err() {
                return Ok(());
            }
            for change in &case.changes {
                world.apply(change);
            }
            let saved = config::parse(&saved(&case.edit.0))
                .map_err(|why| format!("the saved config doesn't parse: {why}"))?;
            // Refused only when what can act on its own can't reach the
            // node, so nothing the documents could do would: a link's own
            // `up` or `dhcp` read from a value gone wrong, say.
            match judge.judge(&saved, &world.at_boot()) {
                Ok(_) => Ok(()),
                Err(why) if why.contains("requires reachable") => Ok(()),
                Err(why) => Err(format!("refused at boot after the values changed: {why}")),
            }
        },
    );
}

#[test]
fn with_no_config_every_wired_link_asks_for_dhcp() {
    let mac = [0x48, 0x31, 0x06, 0x11, 0x24, 0x29];
    let links = [
        ("lo", &[0u8; 6][..]),
        ("eth0", &mac[..]),
        ("sit0", &[0u8; 4][..]),
        ("dummy0", &[0u8; 6][..]),
    ];
    let settings = crate::settings::unconfigured(links);
    let wanted: Vec<(&str, bool, bool)> = settings
        .iter()
        .map(|link| (link.name.as_str(), link.up, link.dhcp))
        .collect();
    assert_eq!(wanted, [("lo", true, false), ("eth0", true, true)]);
}

#[test]
fn a_hostname_is_announced_only_when_its_document_asks() {
    let hostname = |announce: &str| {
        let text = format!(
            "api:\n  namespace: network\n  kind: Hostname\n  version: v1\n  facet: configuration\nspec:\n  hostname: node-1\n{announce}"
        );
        let documents = config::parse(&text).unwrap();
        let shape = KINDS
            .iter()
            .find(|kind| kind.r#type() == crate::HOSTNAME)
            .map(|kind| kind.shape())
            .unwrap();
        config::schema::check(&documents[0].spec, shape, "spec")
            .map(|()| settings::settings(&documents).announce)
    };
    assert_eq!(hostname(""), Ok(false));
    assert_eq!(hostname("  announce: false\n"), Ok(false));
    assert_eq!(hostname("  announce: true\n"), Ok(true));
    assert!(hostname("  announce: loudly\n").is_err());
    // Install mode's built-in settings name no hostname, so announce none.
    assert!(!Settings::default().announce);
}

/// T1 (M2, the stress test's breaks): a link, then a resolver, then the
/// link again, each taken live; the applies kept for boot, as config
/// keeps them (`saved::supersede`), replayed in order on a fresh node, as
/// config puts them back at boot, leave the resolver there. Today the
/// third apply covers the first, so the resolver replays first into an
/// empty namespace, `reachable` refuses it, and it's gone: this fails
/// until boot replay is judged on its whole end state.
#[test]
fn a_resolver_set_between_two_link_applies_survives_a_reboot() {
    use config::saved::{Apply, supersede};
    const LINK: &str = "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\nspec:\n  name: eth0\n  up: true\n  dhcp: true\n";
    const RESOLVER: &str = "api:\n  namespace: network\n  kind: Resolver\n  version: v1\n  facet: configuration\nspec:\n  nameservers:\n  - 10.0.2.3\n";
    const LINK_AGAIN: &str = "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\nspec:\n  name: eth0\n  up: true\n  dhcp: true\n  mtu: 1400\n";
    let world = world();
    let mut live = node::start("network-m2-live", owner(), settings::validate, &world);
    let mut kept: Vec<Apply> = Vec::new();
    for documents in [LINK, RESOLVER, LINK_AGAIN] {
        let (taken, verdicts) = live.client.apply(documents).unwrap();
        assert!(taken, "{documents} was refused live: {verdicts:?}");
        let apply = Apply {
            documents: documents.to_owned(),
            namespace: None,
            parent: None,
            signature: None,
            certificate: None,
            envelope: None,
        };
        supersede(&mut kept, apply);
    }
    let before = live.client.config(Some(NAMESPACE)).unwrap();
    assert!(before.contains("kind: Resolver"), "{before}");

    let mut rebooted = node::start("network-m2-rebooted", owner(), settings::validate, &world);
    // Put back as config puts it back at boot, in one step.
    let kept: Vec<store::client::Kept> = kept
        .into_iter()
        .map(|apply| store::client::Kept {
            documents: apply.documents,
            ..Default::default()
        })
        .collect();
    let replayed = rebooted.client.restore_config(&kept);
    let after = rebooted.client.config(Some(NAMESPACE)).unwrap();
    assert!(
        after.contains("kind: Resolver"),
        "the resolver was gone after the reboot; the applies kept replayed as {replayed:?}, leaving:\n{after}"
    );
}

#[test]
fn every_shareable_mark_names_a_field_and_yes_only_a_closed_one() {
    use config::schema::Shape;

    use crate::observed::*;
    for (fields, marks) in [
        (LINK, LINK_MARKS),
        (ADDRESS, ADDRESS_MARKS),
        (ROUTE, ROUTE_MARKS),
        (LEASE, LEASE_MARKS),
        (RESOLVER, RESOLVER_MARKS),
        (SERVICE, SERVICE_MARKS),
        (HOSTNAME, HOSTNAME_MARKS),
    ] {
        for (name, key, value) in marks {
            let field = fields
                .iter()
                .find(|field| field.name == *name)
                .unwrap_or_else(|| panic!("{name} is marked but no field"));
            if *key == config::schema::Mark::Shareable && *value == "yes" {
                assert!(
                    matches!(
                        field.shape,
                        Shape::Bool | Shape::Integer { .. } | Shape::Choice(_)
                    ),
                    "{name} is open text marked yes"
                );
            }
        }
    }
}

/// Loopback's MTU is 65536, as a real node's kernel gives it: its link's
/// state holds it, and the link state's description takes it, up to the
/// kernel's own range; past that range it is refused.
#[test]
fn loopbacks_mtu_fits_its_description() {
    use crate::observed::LINK_STATE;
    let schema = config::yaml::parse(&LINK_STATE.published(&[], &[]))
        .unwrap()
        .remove(0)
        .1;
    let state = |mtu: &str| {
        let lines = [
            (config::field!(LINK_STATE, "mtu"), mtu.to_owned()),
            (config::field!(LINK_STATE, "name"), "lo".to_owned()),
            (config::field!(LINK_STATE, "up"), "true".to_owned()),
        ];
        let read = store::Read::of(&LINK_STATE.write(&lines, "kernel").to_bytes());
        config::yaml::Value::Map(
            read.values
                .into_iter()
                .filter(|(name, _)| name != "source")
                .collect(),
        )
    };
    let check = |mtu: &str| {
        config::yaml::shape::check_published(&state(mtu), &schema, "network.Link.v1.state", &[])
    };
    check("65536").unwrap();
    check(&u32::MAX.to_string()).unwrap();
    assert!(check(&(u64::from(u32::MAX) + 1).to_string()).is_err());
}

/// A Resolve answer with several addresses and a Fetch answer with several
/// redirects pass the store's gate under their own descriptions: each
/// field described as "a line each" holds one text, a value a line.
#[test]
fn several_addresses_and_redirects_hold_to_their_descriptions() {
    use crate::live::{FETCH, RESOLVE, lines};
    let gate = |answers: &config::schema::Described, written: store::Written| {
        let store = store::Store::new();
        let writer = store.writer();
        let r#type = answers.r#type();
        store
            .claim_described(
                writer,
                &[store::Collection::new("network", r#type)],
                &answers.published(&[], &[]),
            )
            .unwrap();
        store
            .create(writer, store::Key::new("network", r#type, "x"), written)
            .unwrap()
    };
    let addresses = lines(["104.16.132.229".to_owned(), "104.16.133.229".to_owned()]);
    let resolved = gate(
        &RESOLVE.answers,
        RESOLVE.answers.write_answer(
            "done",
            &[
                (
                    config::field!(RESOLVE.answers, "address"),
                    addresses.clone(),
                ),
                (
                    config::field!(RESOLVE.answers, "nameserver"),
                    "1.1.1.1".to_owned(),
                ),
                (
                    config::field!(RESOLVE.answers, "seconds"),
                    "0.012".to_owned(),
                ),
            ],
            "admin",
            "network/network.Resolve.v1.check/x",
        ),
    );
    assert_eq!(
        store::Read::of(&resolved.spec).get("address"),
        Some(addresses.as_str())
    );
    let redirected = lines([
        "301 http://a.test/ https://a.test/".to_owned(),
        "302 https://a.test/ https://cdn.a.test/".to_owned(),
    ]);
    let fetched = gate(
        &FETCH.answers,
        FETCH.answers.write_answer(
            "done",
            &[(
                config::field!(FETCH.answers, "redirect"),
                redirected.clone(),
            )],
            "admin",
            "network/network.Fetch.v1.check/x",
        ),
    );
    assert_eq!(
        store::Read::of(&fetched.spec).get("redirect"),
        Some(redirected.as_str())
    );
}

/// The network's config kind of `r#type`.
fn kind(r#type: &str) -> &'static config::schema::Kind {
    crate::settings::KINDS
        .iter()
        .find(|kind| kind.r#type() == r#type)
        .unwrap()
}

/// The mark leads from the field to the record it names.
#[test]
fn an_addresses_link_leads_to_the_links_state() {
    let published = format!("class: intent\n{}", kind(crate::ADDRESS).published());
    let shape = store::described::shape(&published).unwrap();
    let read = store::Read::of(b"name: lan\nlink: eth0\n");
    let links: Vec<(String, String)> = store::links::links(&shape, &read.values)
        .into_iter()
        .map(|(field, address)| (field, address.to_string()))
        .collect();
    assert_eq!(
        links,
        [(
            "link".to_owned(),
            "network/network.Link.v1.state/eth0".to_owned()
        )]
    );
}

/// The mark leads from the field to the record it names.
#[test]
fn a_routes_link_leads_to_the_links_state() {
    let published = format!("class: intent\n{}", kind(crate::ROUTE).published());
    let shape = store::described::shape(&published).unwrap();
    let read = store::Read::of(b"name: documentation\nlink: eth0\n");
    let links: Vec<(String, String)> = store::links::links(&shape, &read.values)
        .into_iter()
        .map(|(field, address)| (field, address.to_string()))
        .collect();
    assert_eq!(
        links,
        [(
            "link".to_owned(),
            "network/network.Link.v1.state/eth0".to_owned()
        )]
    );
}

/// Every network config kind claims with its checked schema and publishes it
/// right at the claim.
#[test]
fn every_network_kind_claims_with_its_schema() {
    let store = store::Store::new();
    let w = store.writer();
    let intents = owner().intents();
    assert_eq!(intents.len(), crate::settings::KINDS.len());
    for (collection, schema) in intents {
        store
            .claim_intent(w, std::slice::from_ref(&collection), None, &schema)
            .unwrap();
        let key = store::Key::new(
            &collection.namespace,
            &format!("{}.schema", collection.r#type),
            config::ONLY,
        );
        let published = String::from_utf8(
            store
                .get(&key)
                .expect("schema present right after claim")
                .spec,
        )
        .unwrap();
        assert_eq!(published, format!("class: intent\n{schema}"));
        store::described::published(&published).unwrap();
    }
}

#[test]
fn a_live_answer_can_change_without_becoming_a_measurement() {
    for check in crate::live::ALL {
        let schema = check.answers.published(&[], &[]);
        store::described::check(&schema, store::described::Kind::State).unwrap();
        let shape = store::described::shape(&schema).unwrap();
        let sampled = store::described::samples(&shape);
        let measurements = config::schema::measurements(&schema);
        assert!(sampled.contains("reason") && !measurements.contains("reason"));
        assert!(schema.contains(&config::foundation::standard::EXPLANATION.key.address()));
        assert!(!measurements.contains("address"));
        if check.kind == crate::live::RESOLVE.kind {
            assert!(sampled.contains("address"));
            assert!(measurements.contains("seconds"));
            assert!(schema.contains(&config::foundation::standard::ADDRESS.key.address()));
        }
    }
}

#[test]
fn a_link_counter_publishes_one_measurement_with_a_versioned_unit() {
    use crate::observed;
    let schema = observed::LINK_STATE.published(&[], observed::LINK_MARKS);
    let check = |s: &str| store::described::check(s, store::described::Kind::State);
    check(&schema).unwrap();
    let shape = store::described::shape(&schema).unwrap();
    let fields = store::described::measured(&shape);
    for (name, unit) in [("rx_packets", "packets"), ("interrupts", "interrupts")] {
        let matching = fields
            .iter()
            .filter(|field| field.get("name").and_then(config::yaml::Value::as_str) == Some(name))
            .collect::<Vec<_>>();
        assert_eq!(matching.len(), 1);
        let field = matching[0];
        let reference = format!("foundation.Definition.v1.definition/{unit}.v1");
        assert_eq!(field.get("unit").unwrap().as_str(), Some(unit));
        assert_eq!(
            field.get("unit-definition").unwrap().as_str(),
            Some(reference.as_str())
        );
        assert!(
            check(&schema.replace(&reference, "foundation.Definition.v1.definition/other.v1"))
                .is_err()
        );
        assert!(check(&schema.replace(&reference, "foundation.Definition.v1.definition")).is_err());
    }
}

#[test]
fn a_rate_has_one_visible_counter_and_matching_units() {
    use crate::observed;
    let schema = observed::LINK_STATE.published(&[], observed::LINK_MARKS);
    let check = |s: &str| store::described::check(s, store::described::Kind::State);
    let shape = store::described::shape(&schema).unwrap();
    let rate = store::described::series(&shape)
        .into_iter()
        .find(|item| {
            item.get("name").and_then(config::yaml::Value::as_str) == Some("rx_packets_per_second")
        })
        .unwrap();
    assert_eq!(rate.get("unit").unwrap().as_str(), Some("packets/s"));
    assert_eq!(rate.get("rate-of").unwrap().as_str(), Some("rx_packets"));
    for wrong in ["missing", "mtu", "interrupts", "tx_packets_per_second"] {
        assert!(
            check(&schema.replace("rate-of: rx_packets", &format!("rate-of: {wrong}"))).is_err()
        );
    }
    assert!(check(&schema.replace("unit: packets/s", "unit: liters/s")).is_err());
    assert!(
        check(&schema.replace(
            "name: rx_packets\n",
            "name: rx_packets\n    sensitive: true\n"
        ))
        .is_err()
    );
}
