// SPDX-License-Identifier: MPL-2.0

//! The network plugin.
//!
//! It owns the `network` config namespace: it judges proposed documents,
//! and on commit writes them as its records, `network.Link.v1.configuration`,
//! `network.Address.v1.configuration`, `network.Route.v1.configuration`, `network.Hostname.v1.configuration` and
//! `network.Resolver.v1.configuration`, one per document. See `settings` for the
//! documents. Each run makes the kernel match them, over rtnetlink:
//!
//! - each link up or down, with its MTU;
//! - each address on the link it names, and each route; an address or a
//!   route whose link isn't there yet waits for it. The plugin tags what it adds as
//!   config's, so when an address or route leaves config it takes back only
//!   that one, never one the kernel or DHCP added;
//! - a DHCP client on each link that asks for one, which keeps a lease
//!   renewed; the lease's address and default route are tagged as DHCP's,
//!   and the lease is published as `network.Lease.v1.state`;
//! - the name servers and search domains, configured or else leased:
//!   `/run/node/etc/resolv.conf`, which `/etc/resolv.conf` links to, names
//!   the node's own resolver (`forward`, on `127.0.0.53`), which passes each
//!   lookup on to those servers and sees what they said, published as
//!   `network.Lookup.v1.telemetry/<name>`;
//! - the hostname, configured or else leased, and `/run/node/etc/hosts`,
//!   which `/etc/hosts` links to, so the node resolves its own name.
//!
//! What the kernel has is published as `.state` records:
//! `network.Link.v1.state/<link>`, `network.Address.v1.state/<link>:<address>/<prefix>`,
//! `network.Route.v1.state/<destination>:<next hop>` (such as
//! `default:10.0.2.2` or `10.0.2.0/24:eth0`),
//! `network.Hostname.v1.state/default` and
//! `network.Resolver.v1.state/default`. Their specs are `key=value` lines,
//! the way the kernel's own uevents are written. What config can set goes
//! under the schema's own field name, in a document's syntax, a list one
//! line an item, so a client can turn what the node has into a document;
//! the rest under names of its own. A link's:
//!
//! ```text
//! carrier=1
//! index=2
//! mac=52:54:00:12:34:56
//! mtu=1500
//! name=eth0
//! up=true
//! ```
//!
//! It sets two conditions on the `network` namespace: `online`, a link
//! up with a signal, an address and a default route, and `resolvable`, a
//! name server that answers, and no name the node looked up in the last
//! hour left unanswered (`resolve`).
//!
//! It looks again whenever config commits and whenever the kernel says a
//! link, an address or a route changed, such as a cable losing its signal.
//!
//! While no config is applied, as `config.Saved.v1.state/default`'s
//! `why=` says, and no document names a link, it brings loopback up and
//! every link with a hardware address up with DHCP, built in and never
//! saved (`settings::unconfigured`), so a node in install mode can be
//! reached; what that causes says `source=config/config.Saved.v1.state/default`.

mod address;
mod check;
mod counters;
mod forward;
mod lease;
mod link;
mod neighbor;
mod offer;
mod reset;
mod responder;
mod route;
mod rtnetlink;

use std::{collections::BTreeMap, error::Error, fs, io, net::Ipv4Addr, path::Path, thread};

use address::{Address, Origin};
use controller::{Controller, Trigger};
use lease::Leases;
use link::Link;
use network::{
    ADDRESS, HOSTNAME, LINK, LINK_STATE, NAMESPACE, RESOLVER, ROUTE, SERVICE, observed, owner,
    settings::{self, LinkSettings, Settings},
};
use platform::syscall::netlink::{IPV4_ADDRESS_EVENTS, IPV4_ROUTE_EVENTS, LINK_EVENTS, Netlink};
use route::{RTPROT_DHCP, RTPROT_STATIC, Route};
use store::{Collection, Key, SOCKET, client::Client};

const HOSTNAME_STATE: &str = "network.Hostname.v1.state";
const ADDRESS_STATE: &str = "network.Address.v1.state";
const SERVICE_STATE: &str = "network.Service.v1.state";
const ROUTE_STATE: &str = "network.Route.v1.state";
const RESOLVER_STATE: &str = "network.Resolver.v1.state";
const LEASE_STATE: &str = "network.Lease.v1.state";
const LOOKUP_STATE: &str = "network.Lookup.v1.telemetry";

/// Where the resolver's settings go. `/run/node` mirrors the root's layout
/// for what the node writes, since the root itself is read-only: this is
/// `/etc/resolv.conf`, where the C library reads it, and that links here.
const RESOLV_CONF: &str = "/run/node/etc/resolv.conf";

/// The node's own names, for `/etc/hosts`, which links here.
const HOSTS: &str = "/run/node/etc/hosts";

/// Where the kernel keeps the node's hostname. Writing it sets it, the
/// same as the `sethostname` syscall.
const KERNEL_HOSTNAME: &str = "/proc/sys/kernel/hostname";

/// The `source` of what nothing configured.
const KERNEL: &str = "kernel";

/// The kernel's word for no hostname.
const NONE: &str = "(none)";

#[derive(Default)]
struct Network {
    leases: Leases,
    counters: counters::Generator,
    responder: responder::Responder,
    resolving: std::sync::Arc<network::resolve::Resolving>,
    /// Whether the links' settings are the built-in ones of install mode.
    unconfigured: bool,
}

impl Controller for Network {
    fn name(&self) -> &str {
        "network"
    }

    /// Config proposals and commits: desired settings come only from
    /// config.
    fn inputs(&self) -> Vec<Collection> {
        let mut inputs = owner().inputs();
        inputs.push(Collection::new(config::NAMESPACE, config::SAVED));
        inputs
    }

    fn intents(&self) -> Vec<(Collection, String)> {
        owner().intents()
    }

    /// The lookups, which come and go with what programs ask.
    fn unmarked(&self) -> Vec<Collection> {
        vec![Collection::new(NAMESPACE, LOOKUP_STATE)]
    }

    /// Its observed state's fields, each a fact or a measurement, its
    /// prerequisites', and its owner's own types.
    fn described(&self) -> Vec<(Collection, String)> {
        use network::observed;
        let mut described: Vec<(Collection, String)> = [
            (observed::LINK_STATE, observed::LINK_MARKS),
            (observed::ADDRESS_STATE, observed::ADDRESS_MARKS),
            (observed::ROUTE_STATE, observed::ROUTE_MARKS),
            (observed::LEASE_STATE, observed::LEASE_MARKS),
            (observed::RESOLVER_STATE, observed::RESOLVER_MARKS),
            (observed::HOSTNAME_STATE, observed::HOSTNAME_MARKS),
            (observed::SERVICE_STATE, observed::SERVICE_MARKS),
            (observed::LOOKUP_STATE, observed::LOOKUP_MARKS),
        ]
        .into_iter()
        .map(|(described, marks)| {
            (
                Collection::new(NAMESPACE, described.r#type()),
                described.published(observed::about(described.r#type()), marks),
            )
        })
        .collect();
        described.push((
            Collection::new(NAMESPACE, &config::prerequisite::r#type(NAMESPACE)),
            config::prerequisite::DESCRIBED.published(&[], &[]),
        ));
        described.extend(owner().described());
        described
    }

    /// Runs again on each of the kernel's link, address and route
    /// notifications. The plugin's own changes notify too, and cause one
    /// more run that finds nothing to do.
    fn start(&mut self, trigger: Trigger) {
        self.leases.set_trigger(trigger.clone());
        self.responder.set_trigger(trigger.clone());
        self.counters.start(trigger.clone());
        let (resolving, asking) = (std::sync::Arc::clone(&self.resolving), trigger.clone());
        thread::spawn(move || resolving.run(&asking));
        let (resolving, heard) = (std::sync::Arc::clone(&self.resolving), trigger.clone());
        thread::spawn(move || forward::run(resolving, heard));
        thread::spawn(move || {
            let socket = match Netlink::route_events(
                LINK_EVENTS | IPV4_ADDRESS_EVENTS | IPV4_ROUTE_EVENTS,
            ) {
                Ok(socket) => socket,
                Err(err) => {
                    println!("network: listening for the kernel's changes failed: {err}");
                    return;
                }
            };
            let mut buf = vec![0; 32 << 10];
            while socket.receive(&mut buf).is_ok() && trigger.pull() {}
        });
    }

    fn reconcile(&mut self, store: &mut Client) -> Result<(), Box<dyn Error>> {
        // Config first: judge what's proposed and write what commits, then
        // read the applied settings.
        let owner = owner();
        owner.run(store, settings::validate)?;
        let documents = owner.documents(store, settings::validate)?;
        let mut settings = settings::settings(&documents);

        let socket = Netlink::route()?;
        let links = link::list(&socket)?;
        // No applied config and no link named: install mode's own.
        self.unconfigured = settings.links.is_empty() && no_config(store)?;
        if self.unconfigured {
            settings.links = settings::unconfigured(
                links
                    .iter()
                    .map(|link| (link.name.as_str(), link.mac.as_slice())),
            );
        }
        apply_links(&socket, &links, &settings)?;
        // A hostname the Hostname document asks to announce: in each DHCP
        // request, and over multicast DNS below, once the addresses are in.
        let announced = settings.hostname.clone().filter(|_| settings.announce);
        self.leases.announce(announced.clone());
        let leases = self.apply_leases(store, &socket, &links, &settings)?;
        apply_addresses(&socket, &links, &settings)?;
        // A route the kernel refuses doesn't hold up the rest: the other
        // routes, the resolver, the hostname and what's published. The run
        // still fails at the end, so it is tried again.
        let routed = apply_routes(&socket, &links, &settings);

        // Then publish everything as it now stands.
        // Each observed record says what caused it, as the store key of
        // its nearest cause: its config document, the lease that gave it,
        // or `kernel` when nothing configured it.
        let links = link::list(&socket)?;
        let observed: Vec<(String, store::Written)> = links
            .iter()
            .map(|link| {
                let source = match wanted(&settings, &link.name) {
                    Some(_) => self.link_source(&link.name),
                    None => KERNEL.to_owned(),
                };
                let sample = self.counters.latest(link);
                (link.name.clone(), link_state(link, &sample, &source))
            })
            .collect();
        publish(store, LINK_STATE, &observed)?;
        // The rules read which links there are: judge them again now that
        // the links as they stand are out.
        owner.judge_rules(store, &documents)?;

        let addresses = address::list(&socket)?;
        let loopback = links
            .iter()
            .filter(|link| link.name == "lo")
            .map(|link| link.index)
            .collect::<Vec<_>>();
        self.responder.set(network::announce::Own {
            hostname: announced,
            addresses: addresses
                .iter()
                .filter(|address| !loopback.contains(&address.link))
                .map(|address| (address.ip, address.prefix))
                .collect(),
            services: settings.services.clone(),
        });
        let observed: Vec<(String, store::Written)> = addresses
            .iter()
            .filter_map(|address| {
                let link = links.iter().find(|link| link.index == address.link)?;
                let id = format!("{}:{}/{}", link.name, address.ip, address.prefix);
                let source = match address.origin {
                    Origin::Config => settings
                        .addresses
                        .iter()
                        .find(|a| a.link == link.name && a.address == (address.ip, address.prefix))
                        .map_or_else(
                            || KERNEL.to_owned(),
                            |a| format!("{NAMESPACE}/{ADDRESS}/{}", a.name),
                        ),
                    Origin::Dhcp => format!("{NAMESPACE}/{LEASE_STATE}/{}", link.name),
                    Origin::Other(_) => KERNEL.to_owned(),
                };
                let spec = observed::ADDRESS_STATE.write(
                    &[
                        (
                            config::field!(observed::ADDRESS_STATE, "link"),
                            link.name.clone(),
                        ),
                        (
                            config::field!(observed::ADDRESS_STATE, "address"),
                            format!("{}/{}", address.ip, address.prefix),
                        ),
                    ],
                    &source,
                );
                Some((id, spec))
            })
            .collect();
        publish(store, ADDRESS_STATE, &observed)?;

        let name = |index: u32| {
            links
                .iter()
                .find(|link| link.index == index)
                .map(|l| l.name.as_str())
        };
        let observed: Vec<(String, store::Written)> = route::list(&socket)?
            .iter()
            .filter_map(|route| {
                let link = name(route.link)?;
                let to = if route.prefix == 0 {
                    "default".to_owned()
                } else {
                    format!("{}/{}", route.destination, route.prefix)
                };
                let mut lines = vec![(config::field!(observed::ROUTE_STATE, "to"), to)];
                if let Some(gateway) = route.gateway {
                    lines.push((
                        config::field!(observed::ROUTE_STATE, "via"),
                        gateway.to_string(),
                    ));
                }
                lines.push((
                    config::field!(observed::ROUTE_STATE, "link"),
                    link.to_owned(),
                ));
                let source = match route.protocol {
                    RTPROT_STATIC => settings
                        .routes
                        .iter()
                        .find(|r| {
                            r.to == (route.destination, route.prefix)
                                && r.via == route.gateway
                                && r.link.as_deref().is_none_or(|l| l == link)
                        })
                        .map_or_else(
                            || KERNEL.to_owned(),
                            |r| format!("{NAMESPACE}/{ROUTE}/{}", r.name),
                        ),
                    RTPROT_DHCP => format!("{NAMESPACE}/{LEASE_STATE}/{link}"),
                    _ => KERNEL.to_owned(),
                };
                let spec = observed::ROUTE_STATE.write(&lines, &source);
                Some((route_id(route, link), spec))
            })
            .collect();
        publish(store, ROUTE_STATE, &observed)?;

        // The condition before the state it sums up: a plugin that runs on
        // the resolver's state changing, as the time plugin does, then
        // finds the condition already true.
        let observed = apply_resolver(&settings, &leases)?;
        let servers: Vec<Ipv4Addr> = observed
            .iter()
            .flat_map(|(_, spec)| spec.fields())
            .filter(|(name, _)| name == "nameservers")
            .filter_map(|(_, server)| server.parse().ok())
            .collect();
        self.resolving.set(&servers);
        let (resolvable, why) = self.resolving.verdict();
        network::NAMESPACE_DESCRIBED.describe(store, &[network::ONLINE, network::RESOLVABLE])?;
        // Judged from DNS answers, which the lookups publish.
        let lookups = [format!("{NAMESPACE}/{LOOKUP_STATE}/*")];
        store.set_condition_from(
            NAMESPACE,
            network::RESOLVABLE.name(),
            resolvable,
            &why,
            &lookups,
        )?;
        publish(store, RESOLVER_STATE, &observed)?;
        publish(store, LOOKUP_STATE, &self.resolving.lookups())?;

        let leased = leases
            .iter()
            .find_map(|(link, lease)| Some((link.clone(), lease.hostname.clone()?)));
        let observed = apply_hostname(settings.hostname.as_deref(), leased, settings.announce)?;
        publish(store, HOSTNAME_STATE, &observed)?;
        publish(
            store,
            SERVICE_STATE,
            &services(&settings, &self.responder.heard()),
        )?;

        let search = settings
            .search
            .as_ref()
            .and_then(|domains| domains.first().cloned())
            .or_else(|| leases.values().find_map(|lease| lease.domain.clone()));
        apply_hosts(&socket, search.as_deref())?;

        let (online, why) = online(&socket, &links)?;
        network::NAMESPACE_DESCRIBED.describe(store, &[network::ONLINE, network::RESOLVABLE])?;
        // Judged from netlink: the links, addresses and routes, which their
        // states publish.
        let published =
            [LINK_STATE, ADDRESS_STATE, ROUTE_STATE].map(|r#type| format!("{NAMESPACE}/{type}/*"));
        store.set_condition_from(NAMESPACE, network::ONLINE.name(), online, why, &published)?;
        // What the network needs before an install (`config::prerequisite`):
        // a link with a signal and an address, to be reached by.
        let reached = links
            .iter()
            .filter(|link| link.name != "lo" && link.carrier)
            .find(|link| {
                address::list(&socket)
                    .map(|addresses| {
                        addresses
                            .iter()
                            .any(|a| a.link == link.index && !a.ip.is_loopback())
                    })
                    .unwrap_or(false)
            });
        let spec = config::prerequisite::spec(
            reached.is_some(),
            true,
            "a link with a signal and an address, which the node is reached by",
            match &reached {
                Some(_) => None,
                None => Some(
                    "no link has both a signal and an address: is a cable plugged in, and is there a DHCP server?",
                ),
            },
            "kernel",
        );
        publish(
            store,
            &config::prerequisite::r#type(NAMESPACE),
            &[("link".to_owned(), spec)],
        )?;

        routed
    }
}

impl Network {
    /// What caused a link's settings: its document, or, in install mode,
    /// the config program's word that no config is applied.
    fn link_source(&self, name: &str) -> String {
        if self.unconfigured {
            format!("{}/{}/{}", config::NAMESPACE, config::SAVED, config::ONLY)
        } else {
            format!("{NAMESPACE}/{LINK}/{name}")
        }
    }

    /// Runs a DHCP client on each link whose settings ask for one, puts
    /// each lease's address and default route in the kernel, tagged as
    /// DHCP's, takes out those of leases that ended, and publishes the
    /// leases. Returns them, for their name
    /// servers.
    fn apply_leases(
        &mut self,
        store: &mut Client,
        socket: &Netlink,
        links: &[Link],
        settings: &Settings,
    ) -> Result<BTreeMap<String, dhcp::Lease>, Box<dyn Error>> {
        let wanted: Vec<(String, [u8; 6])> = settings
            .links
            .iter()
            .filter(|wanted| wanted.dhcp)
            .filter_map(|wanted| {
                let link = links.iter().find(|link| link.name == wanted.name)?;
                Some((link.name.clone(), <[u8; 6]>::try_from(&link.mac[..]).ok()?))
            })
            .collect();
        self.leases.want(&wanted);

        // Each lease's address and default route, tagged as DHCP's. Those
        // of a lease that ended or moved are taken back out.
        let leases = self.leases.current();
        let mut addresses = Vec::new();
        let mut routes = Vec::new();
        let mut observed = Vec::new();
        for (name, lease) in &leases {
            let Some(link) = links.iter().find(|link| link.name == *name) else {
                continue;
            };
            addresses.push(Address {
                link: link.index,
                ip: lease.address,
                prefix: lease.prefix,
                origin: Origin::Dhcp,
            });
            if let Some(router) = lease.router {
                routes.push(Route {
                    destination: Ipv4Addr::UNSPECIFIED,
                    prefix: 0,
                    gateway: Some(router),
                    link: link.index,
                    protocol: RTPROT_DHCP,
                });
            }
            let source = self.link_source(name);
            observed.push((name.clone(), lease_state(lease, &source)));
        }

        for address in address::list(socket)? {
            if address.origin == Origin::Dhcp && !addresses.iter().any(|a| a.is(&address)) {
                address::remove(socket, &address)?;
            }
        }
        for route in route::list(socket)? {
            if route.protocol == RTPROT_DHCP && !routes.iter().any(|r| route.is(r)) {
                route::remove(socket, &route)?;
            }
        }
        // Only what's missing: re-adding what is there still makes the
        // kernel notify, which would run the plugin again, and again.
        let present = address::list(socket)?;
        for address in &addresses {
            if !present.iter().any(|p| p.is(address)) {
                address::add(socket, address)?;
            }
        }
        let present = route::list(socket)?;
        for route in &routes {
            if !present.iter().any(|p| p.is(route)) {
                route::add(socket, route)?;
            }
        }
        publish(store, LEASE_STATE, &observed)?;
        Ok(leases)
    }
}

/// A lease, as a spec, caused by `source`.
fn lease_state(lease: &dhcp::Lease, source: &str) -> store::Written {
    let mut lines = vec![
        (
            config::field!(observed::LEASE_STATE, "address"),
            format!("{}/{}", lease.address, lease.prefix),
        ),
        (
            config::field!(observed::LEASE_STATE, "server"),
            lease.server.to_string(),
        ),
    ];
    if let Some(router) = lease.router {
        lines.push((
            config::field!(observed::LEASE_STATE, "router"),
            router.to_string(),
        ));
    }
    for server in &lease.nameservers {
        lines.push((
            config::field!(observed::LEASE_STATE, "nameserver"),
            server.to_string(),
        ));
    }
    for server in &lease.time_servers {
        lines.push((
            config::field!(observed::LEASE_STATE, "timeserver"),
            server.to_string(),
        ));
    }
    if let Some(hostname) = &lease.hostname {
        lines.push((
            config::field!(observed::LEASE_STATE, "hostname"),
            hostname.clone(),
        ));
    }
    if let Some(domain) = &lease.domain {
        lines.push((
            config::field!(observed::LEASE_STATE, "domain"),
            domain.clone(),
        ));
    }
    lines.push((
        config::field!(observed::LEASE_STATE, "seconds"),
        lease.seconds.to_string(),
    ));
    observed::LEASE_STATE.write(&lines, source)
}

/// The settings for the link named `name`, if config has any.
/// Whether no config is applied: the config program has looked and says
/// why there is none, the gate of install mode.
fn no_config(store: &mut Client) -> Result<bool, Box<dyn Error>> {
    let saved = store.get(&Key::new(config::NAMESPACE, config::SAVED, config::ONLY))?;
    Ok(saved.is_some_and(|record| store::Read::of(&record.spec).get("why").is_some()))
}

fn wanted<'a>(settings: &'a Settings, name: &str) -> Option<&'a LinkSettings> {
    settings.links.iter().find(|wanted| wanted.name == name)
}

/// Brings each link that config names up or down, with its MTU. Without
/// an MTU in config, a link keeps the one it has.
fn apply_links(
    socket: &Netlink,
    links: &[Link],
    settings: &Settings,
) -> Result<(), Box<dyn Error>> {
    for link in links {
        let Some(wanted) = wanted(settings, &link.name) else {
            continue;
        };
        if link.up != wanted.up {
            link::set_up(socket, link.index, wanted.up)?;
        }
        if let Some(mtu) = wanted.mtu
            && link.mtu != mtu
        {
            link::set_mtu(socket, link.index, mtu)?;
        }
    }
    Ok(())
}

/// Puts each configured address on its link, tagged as config's, and
/// takes off every config-tagged address config no longer has.
fn apply_addresses(
    socket: &Netlink,
    links: &[Link],
    settings: &Settings,
) -> Result<(), Box<dyn Error>> {
    let configured: Vec<Address> = settings
        .addresses
        .iter()
        .filter_map(|wanted| {
            let link = links.iter().find(|link| link.name == wanted.link)?;
            Some(Address {
                link: link.index,
                ip: wanted.address.0,
                prefix: wanted.address.1,
                origin: Origin::Config,
            })
        })
        .collect();

    let present = address::list(socket)?;
    for address in &present {
        if address.origin == Origin::Config && !configured.iter().any(|c| c.is(address)) {
            address::remove(socket, address)?;
        }
    }
    for address in &configured {
        if !present.iter().any(|p| p.is(address)) {
            address::add(socket, address)?;
        }
    }
    Ok(())
}

/// Adds each configured route, as config's, and removes every config
/// route config no longer has. A route without a link leaves it to the
/// kernel, from its `via`.
fn apply_routes(
    socket: &Netlink,
    links: &[Link],
    settings: &Settings,
) -> Result<(), Box<dyn Error>> {
    let configured: Vec<Route> = settings
        .routes
        .iter()
        .filter_map(|wanted| {
            let link = match &wanted.link {
                Some(name) => links.iter().find(|link| &link.name == name)?.index,
                None => 0,
            };
            Some(Route {
                destination: wanted.to.0,
                prefix: wanted.to.1,
                gateway: wanted.via,
                link,
                protocol: RTPROT_STATIC,
            })
        })
        .collect();

    let present = route::list(socket)?;
    for route in &present {
        if route.protocol == RTPROT_STATIC && !configured.iter().any(|c| route.is(c)) {
            route::remove(socket, route)?;
        }
    }
    // Every route is tried, and the first refusal is given back.
    let mut refused = Ok(());
    for route in &configured {
        if !present.iter().any(|p| p.is(route))
            && let Err(err) = route::add(socket, route)
            && refused.is_ok()
        {
            refused = Err(err);
        }
    }
    Ok(refused?)
}

/// Whether the node is online: a link that is up, with a signal and an
/// address off loopback, and a default route. If not, why not.
fn online(socket: &Netlink, links: &[Link]) -> Result<(bool, &'static str), Box<dyn Error>> {
    let live: Vec<u32> = links
        .iter()
        .filter(|link| link.up && link.carrier && link.name != "lo")
        .map(|link| link.index)
        .collect();
    if live.is_empty() {
        return Ok((false, "no link is up with a signal"));
    }
    let addressed = address::list(socket)?
        .iter()
        .any(|address| live.contains(&address.link) && !address.ip.is_loopback());
    if !addressed {
        return Ok((false, "no link that is up has an address"));
    }
    let routed = route::list(socket)?
        .iter()
        .any(|route| route.prefix == 0 && live.contains(&route.link));
    if !routed {
        return Ok((false, "there is no default route"));
    }
    Ok((true, ""))
}

/// Sets the hostname config gives, or without one, the hostname a DHCP
/// lease gave, or else none, and returns what the kernel now holds, as the
/// hostname's observed state.
fn apply_hostname(
    configured: Option<&str>,
    leased: Option<(String, String)>,
    announce: bool,
) -> Result<Vec<(String, store::Written)>, Box<dyn Error>> {
    let (wanted, source) = match (configured, leased) {
        (Some(hostname), _) => (
            hostname.to_owned(),
            format!("{NAMESPACE}/{HOSTNAME}/{}", config::ONLY),
        ),
        (None, Some((link, hostname))) => (hostname, format!("{NAMESPACE}/{LEASE_STATE}/{link}")),
        (None, None) => (NONE.to_owned(), KERNEL.to_owned()),
    };
    if fs::read_to_string(KERNEL_HOSTNAME)?.trim_end() != wanted {
        // sethostname, not a write to the file, which procfs allows root
        // alone whatever its capabilities.
        platform::syscall::identity::set_hostname(&wanted)?;
    }
    let now = fs::read_to_string(KERNEL_HOSTNAME)?.trim_end().to_owned();
    if now == NONE {
        return Ok(Vec::new());
    }
    // Announced only when config sets the name and asks.
    let announce = announce && configured.is_some();
    Ok(vec![(
        "default".to_owned(),
        observed::HOSTNAME_STATE.write(
            &[
                (config::field!(observed::HOSTNAME_STATE, "hostname"), now),
                (
                    config::field!(observed::HOSTNAME_STATE, "announce"),
                    announce.to_string(),
                ),
            ],
            &source,
        ),
    )])
}

/// Writes the name servers and search domains config sets, or, for
/// either one config leaves out, those the DHCP leases gave, to
/// `RESOLV_CONF`, and returns what the file now says, as the resolver's
/// observed state. With no name servers, it removes the file.
fn apply_resolver(
    settings: &Settings,
    leases: &BTreeMap<String, dhcp::Lease>,
) -> Result<Vec<(String, store::Written)>, Box<dyn Error>> {
    let servers: Vec<Ipv4Addr> = match &settings.nameservers {
        Some(servers) => servers.clone(),
        None => leases
            .values()
            .flat_map(|lease| lease.nameservers.clone())
            .collect(),
    };
    let search: Vec<String> = match &settings.search {
        Some(domains) => domains.clone(),
        None => leases
            .values()
            .filter_map(|lease| lease.domain.clone())
            .collect(),
    };
    if servers.is_empty() {
        remove(RESOLV_CONF)?;
        return Ok(Vec::new());
    }

    // The node's own resolver, once it listens, which passes each lookup
    // on to the servers; until then, the servers themselves.
    let mut conf: String = if forward::listening() {
        format!("nameserver {}\n", forward::ADDRESS)
    } else {
        servers
            .iter()
            .map(|s| format!("nameserver {s}\n"))
            .collect()
    };
    if !search.is_empty() {
        conf.push_str(&format!("search {}\n", search.join(" ")));
    }
    write(RESOLV_CONF, &conf)?;

    let mut lines: Vec<_> = servers
        .iter()
        .map(|s| {
            (
                config::field!(observed::RESOLVER_STATE, "nameservers"),
                s.to_string(),
            )
        })
        .collect();
    lines.extend(search.iter().map(|d| {
        (
            config::field!(observed::RESOLVER_STATE, "search"),
            d.clone(),
        )
    }));
    // The servers' cause: the resolver document, or the first lease that
    // gave any.
    let source = match &settings.nameservers {
        Some(_) => format!("{NAMESPACE}/{RESOLVER}/{}", config::ONLY),
        None => leases
            .iter()
            .find(|(_, lease)| !lease.nameservers.is_empty())
            .map_or_else(
                || KERNEL.to_owned(),
                |(link, _)| format!("{NAMESPACE}/{LEASE_STATE}/{link}"),
            ),
    };
    Ok(vec![(
        "default".to_owned(),
        observed::RESOLVER_STATE.write(&lines, &source),
    )])
}

/// Writes `HOSTS`: `localhost`, and the hostname, with its full name in
/// the first search domain, at the node's first address off loopback, so
/// the node resolves its own name without asking a server. Without such an
/// address, the hostname goes on `127.0.1.1`, as Debian does.
fn apply_hosts(socket: &Netlink, search: Option<&str>) -> Result<(), Box<dyn Error>> {
    let mut hosts = String::from("127.0.0.1 localhost\n");
    let hostname = fs::read_to_string(KERNEL_HOSTNAME)?.trim_end().to_owned();
    if hostname != NONE {
        let address = address::list(socket)?
            .into_iter()
            .map(|address| address.ip)
            .find(|ip| !ip.is_loopback())
            .unwrap_or(Ipv4Addr::new(127, 0, 1, 1));
        match search {
            Some(domain) => hosts.push_str(&format!("{address} {hostname}.{domain} {hostname}\n")),
            None => hosts.push_str(&format!("{address} {hostname}\n")),
        }
    }
    write(HOSTS, &hosts)
}

/// Writes `text` to `path` if it says something else: beside it, then
/// renamed over it, so a reader never sees half a file.
fn write(path: &str, text: &str) -> Result<(), Box<dyn Error>> {
    if fs::read_to_string(path).ok().as_deref() == Some(text) {
        return Ok(());
    }
    let path = Path::new(path);
    let dir = path.parent().expect("in a directory");
    fs::create_dir_all(dir)?;
    let name = path.file_name().expect("a file").to_string_lossy();
    let partial = dir.join(format!(".{name}"));
    fs::write(&partial, text)?;
    fs::rename(&partial, path)?;
    Ok(())
}

/// Removes `path`, if it is there.
fn remove(path: &str) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

/// Makes the published `r#type` records exactly `observed`: each one's ID
/// and spec.
fn publish(
    store: &mut Client,
    r#type: &str,
    observed: &[(String, store::Written)],
) -> Result<(), Box<dyn Error>> {
    for (id, spec) in observed {
        let key = Key::new(NAMESPACE, r#type, id);
        match store.get(&key)? {
            None => drop(store.create(key, spec.clone())?),
            Some(published) if published.spec != spec.to_bytes() => {
                drop(store.update(&key, published.version, spec.clone())?);
            }
            Some(_) => {}
        }
    }
    for published in store.list(&Collection::new(NAMESPACE, r#type))? {
        if !observed.iter().any(|(id, _)| *id == published.key.id) {
            store.delete(&published.key, published.version)?;
        }
    }
    Ok(())
}

/// The services' observed state: each the node announces, then each of
/// those types it heard on the network, by `<instance>.<type>`. One heard
/// comes from the node's own Service of that type, which had it asked.
fn services(
    settings: &Settings,
    heard: &BTreeMap<String, responder::Heard>,
) -> Vec<(String, store::Written)> {
    let service = |name: &str, r#type: &str, port: u16, texts: &[String]| {
        let mut lines = vec![
            (
                config::field!(observed::SERVICE_STATE, "name"),
                name.to_owned(),
            ),
            (
                config::field!(observed::SERVICE_STATE, "type"),
                r#type.to_owned(),
            ),
            (
                config::field!(observed::SERVICE_STATE, "port"),
                port.to_string(),
            ),
        ];
        lines.extend(texts.iter().map(|text| {
            (
                config::field!(observed::SERVICE_STATE, "text"),
                text.clone(),
            )
        }));
        lines
    };
    let own = settings.services.iter().map(|own| {
        let mut lines = service(&own.name, &own.r#type, own.port, &own.text);
        lines.push((
            config::field!(observed::SERVICE_STATE, "announced"),
            "true".to_owned(),
        ));
        (
            format!("{}.{}", own.name, own.r#type),
            observed::SERVICE_STATE.write(&lines, &format!("{NAMESPACE}/{SERVICE}/{}", own.name)),
        )
    });
    let others = heard.iter().filter_map(|(id, heard)| {
        let found = &heard.found.service;
        let asking = settings
            .services
            .iter()
            .find(|own| own.r#type == found.r#type)?;
        let mut lines = service(&found.instance, &found.r#type, found.port, &found.text);
        lines.push((
            config::field!(observed::SERVICE_STATE, "announced"),
            "false".to_owned(),
        ));
        lines.push((
            config::field!(observed::SERVICE_STATE, "host"),
            found.host.clone(),
        ));
        lines.extend(heard.found.addresses.iter().map(|address| {
            (
                config::field!(observed::SERVICE_STATE, "address"),
                address.to_string(),
            )
        }));
        lines.push((
            config::field!(observed::SERVICE_STATE, "heard"),
            heard.at.to_string(),
        ));
        Some((
            id.clone(),
            observed::SERVICE_STATE
                .write(&lines, &format!("{NAMESPACE}/{SERVICE}/{}", asking.name)),
        ))
    });
    own.chain(others).collect()
}

/// A link's observed state, as a spec, caused by `source`.
fn link_state(link: &Link, sample: &network::statistics::Sample, source: &str) -> store::Written {
    let mac: Vec<String> = link.mac.iter().map(|b| format!("{b:02x}")).collect();
    let mut lines = vec![
        (
            config::field!(observed::LINK_STATE, "carrier"),
            u8::from(link.carrier).to_string(),
        ),
        (
            config::field!(observed::LINK_STATE, "index"),
            link.index.to_string(),
        ),
        (config::field!(observed::LINK_STATE, "mac"), mac.join(":")),
        (
            config::field!(observed::LINK_STATE, "mtu"),
            link.mtu.to_string(),
        ),
        (
            config::field!(observed::LINK_STATE, "name"),
            link.name.clone(),
        ),
        (
            config::field!(observed::LINK_STATE, "up"),
            link.up.to_string(),
        ),
    ];
    lines.extend(speed(&link.name).map(|mbps| {
        (
            config::field!(observed::LINK_STATE, "speed"),
            mbps.to_string(),
        )
    }));
    lines.extend(sample.fields());
    observed::LINK_STATE.write(&lines, source)
}

/// The speed link `name` runs at, in Mb/s, as its driver reports it: none
/// when the kernel doesn't know, as for a virtual link (-1) or one with no
/// signal (the file can't be read).
fn speed(name: &str) -> Option<u32> {
    let text =
        std::fs::read_to_string(Path::new("/sys/class/net").join(name).join("speed")).ok()?;
    text.trim().parse::<u32>().ok().filter(|mbps| *mbps > 0)
}

/// A route's ID, the way `parse_route` reads it.
fn route_id(route: &Route, link: &str) -> String {
    let destination = if route.prefix == 0 {
        "default".to_owned()
    } else {
        format!("{}/{}", route.destination, route.prefix)
    };
    match route.gateway {
        Some(gateway) => format!("{destination}:{gateway}"),
        None => format!("{destination}:{link}"),
    }
}

fn main() {
    thread::spawn(|| offer::run(Path::new(SOCKET)));
    thread::spawn(|| reset::run(Path::new(SOCKET)));
    check::run(Path::new(SOCKET));
    controller::run(Network::default(), Path::new(SOCKET))
}
