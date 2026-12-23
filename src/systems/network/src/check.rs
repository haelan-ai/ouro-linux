// SPDX-License-Identifier: MPL-2.0

//! The network's live checks: whether the node can resolve a name, reach
//! a host's port, which way it would send to an address, whether a
//! neighbor answers, and what a fetch of a URL finds, now, asked without
//! changing anything (`checks`). `network.Resolve.v1.check` names a host, and is
//! answered with its addresses and which of the node's name servers gave
//! them, each asked in turn as `resolv.conf` lists them, or what each said;
//! `network.Connect.v1.check` names a host and a port, and is answered with
//! whether a TCP connection from the node took, from which address and
//! link, to which, or why not; `network.Path.v1.check` names an address, and is
//! answered with the route that holds it and the config behind it;
//! `network.Solicit.v1.check` names an address, and is answered with whether
//! the neighbor the node would hand it to, the router or the host itself,
//! answers ARP now; `network.Fetch.v1.check` names a URL, and is answered with
//! each GET a fetch of it makes, as a model's would, reading no body.
//!
//! ```yaml
//! api:
//!   namespace: network
//!   kind: Connect
//!   version: v1
//!   facet: check
//! spec:
//!   host: example.com
//!   port: 443
//! ```

use std::{
    fs,
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs, UdpSocket},
    path::Path,
    time::{Duration, Instant},
};

use checks::Check;
use network::dns::{self, Said};
use network::live;
use platform::syscall::netlink::Netlink;
use store::{Key, client::Client};

const NAMESPACE: &str = "network";
/// How long a connection has to take, to each address.
const CONNECT: Duration = Duration::from_secs(5);
/// How long a name server has to answer, and how many times it's asked.
const WAIT: Duration = Duration::from_secs(2);
const TRIES: usize = 2;

static CHECKS: [Check; 5] = [
    Check {
        about: &live::RESOLVE,
        answer: |field, _| resolve(&field("host").ok_or("a resolve names its host")?),
    },
    Check {
        about: &live::CONNECT,
        answer: |field, _| {
            let host = field("host").ok_or("a connect names its host")?;
            let port = field("port")
                .and_then(|port| port.parse().ok())
                .ok_or("a connect names its port")?;
            connect(&host, port)
        },
    },
    Check {
        about: &live::PATH,
        answer: |field, store| {
            let address = field("address")
                .ok_or("a path names its address")?
                .parse()
                .map_err(|_| "a path's address is an IPv4 address".to_owned())?;
            path(address, store)
        },
    },
    Check {
        about: &live::SOLICIT,
        answer: |field, _| {
            let address = field("address")
                .ok_or("a neighbor check names its address")?
                .parse()
                .map_err(|_| "a neighbor check's address is an IPv4 address".to_owned())?;
            neighbor(address)
        },
    },
    Check {
        about: &live::FETCH,
        answer: |field, _| fetch(&field("url").ok_or("a fetch names its URL")?),
    },
];

/// Takes every live check's intents, each on a thread of its own, forever.
pub fn run(socket: &'static Path) {
    checks::run(socket, NAMESPACE, &CHECKS);
}

/// `host`'s addresses, from the first of the node's name servers that
/// answers, which, and how long it took; or what each said.
fn resolve(host: &str) -> Result<Vec<(config::schema::Name, String)>, String> {
    let servers = nameservers()?;
    let started = Instant::now();
    let mut heard = Vec::new();
    for (n, server) in servers.iter().enumerate() {
        let said = ask(*server, host, n as u16 + 1)?;
        let took = format!("{:.3}", started.elapsed().as_secs_f64());
        let seconds = format!("seconds={took}");
        match said {
            Some(Said::Addresses(addresses)) => {
                // One text, an address a line, as its description says.
                let mut lines = vec![(
                    config::field!(live::RESOLVE.answers, "address"),
                    live::lines(addresses.iter().map(|address| address.to_string())),
                )];
                lines.push((
                    config::field!(live::RESOLVE.answers, "nameserver"),
                    format!("{server}"),
                ));
                lines.push((config::field!(live::RESOLVE.answers, "seconds"), took));
                return Ok(lines);
            }
            Some(Said::NoSuchName) => {
                return Err(format!("{server} says there is no {host}, in {seconds}"));
            }
            Some(Said::NoAddress) => {
                return Err(format!(
                    "{server} says {host} has no IPv4 address, in {seconds}"
                ));
            }
            Some(Said::Failed(why)) => heard.push(format!("{server} answered {why}")),
            None => heard.push(format!("{server} didn't answer")),
        }
    }
    Err(format!(
        "no name server answered for {host} in {:.3} seconds: {}",
        started.elapsed().as_secs_f64(),
        heard.join("; ")
    ))
}

/// The name servers the node uses, in order.
fn nameservers() -> Result<Vec<Ipv4Addr>, String> {
    // The servers the node's resolver passes lookups to, which
    // `resolv.conf` no longer names itself.
    let servers = network::resolve::servers();
    if servers.is_empty() {
        return Err("the node has no name servers".to_owned());
    }
    Ok(servers)
}

/// What `server` says of `host`, or nothing if it didn't answer; an error
/// only when `host` can't be asked for.
fn ask(server: Ipv4Addr, host: &str, id: u16) -> Result<Option<Said>, String> {
    let query = dns::query_for(host, id)?;
    let Ok(socket) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else {
        return Ok(None);
    };
    if socket.set_read_timeout(Some(WAIT)).is_err() || socket.connect((server, 53)).is_err() {
        return Ok(None);
    }
    let mut reply = [0; 1232];
    for _ in 0..TRIES {
        if socket.send(&query).is_err() {
            continue;
        }
        while let Ok(len) = socket.recv(&mut reply) {
            if let Some(said) = dns::said(&reply[..len], id) {
                return Ok(Some(said));
            }
        }
    }
    Ok(None)
}

/// Whether a TCP connection from the node to `host`'s `port` takes, trying
/// each of its addresses in turn: the first that does, from which address
/// and in how long, or why each didn't.
fn connect(host: &str, port: u16) -> Result<Vec<(config::schema::Name, String)>, String> {
    let started = Instant::now();
    let mut refused = Vec::new();
    for address in addresses(host, port)? {
        let tried = Instant::now();
        match TcpStream::connect_timeout(&address, CONNECT) {
            Ok(stream) => {
                let seconds = tried.elapsed().as_secs_f64();
                let mut lines = vec![
                    (
                        config::field!(live::CONNECT.answers, "connected"),
                        "true".to_owned(),
                    ),
                    (
                        config::field!(live::CONNECT.answers, "address"),
                        format!("{address}"),
                    ),
                ];
                if let Ok(local) = stream.local_addr() {
                    lines.push((
                        config::field!(live::CONNECT.answers, "from"),
                        format!("{}", local.ip()),
                    ));
                    lines.extend(link_of(local.ip()).map(|link| {
                        (
                            config::field!(live::CONNECT.answers, "link"),
                            link.to_string(),
                        )
                    }));
                }
                lines.push((
                    config::field!(live::CONNECT.answers, "seconds"),
                    format!("{seconds:.3}"),
                ));
                return Ok(lines);
            }
            Err(err) => refused.push(format!("{address}: {err}")),
        }
    }
    Err(format!(
        "no address took a connection in {:.3} seconds: {}",
        started.elapsed().as_secs_f64(),
        refused.join("; ")
    ))
}

/// `host`'s addresses with `port`, an address as it is or a name resolved.
fn addresses(host: &str, port: u16) -> Result<Vec<SocketAddr>, String> {
    if host.is_empty() || host.contains(char::is_whitespace) {
        return Err(format!("{host:?} isn't a host"));
    }
    let found: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|err| format!("resolving {host}: {err}"))?
        .collect();
    if found.is_empty() {
        return Err(format!("{host} has no address"));
    }
    Ok(found)
}

/// Which way the node would send to `to`: the route its main table would
/// choose (the longest prefix that holds it), that route's record and the
/// config behind it, the router and link, and the address it goes from.
fn path(to: Ipv4Addr, store: &mut Client) -> Result<Vec<(config::schema::Name, String)>, String> {
    let socket = Netlink::route().map_err(|err| format!("reading the routes: {err}"))?;
    let routes = crate::route::list(&socket).map_err(|err| format!("reading the routes: {err}"))?;
    let Some(route) = longest(&routes, to) else {
        return Err(format!(
            "no route reaches {to}: the node would say it's unreachable"
        ));
    };
    let link = name_of(route.link).unwrap_or_else(|| format!("link {}", route.link));
    let id = crate::route_id(route, &link);
    let mut lines = vec![
        (
            config::field!(live::PATH.answers, "address"),
            format!("{to}"),
        ),
        (config::field!(live::PATH.answers, "route"), id.to_string()),
        (config::field!(live::PATH.answers, "link"), link.to_string()),
    ];
    lines.extend(route.gateway.map(|gateway| {
        (
            config::field!(live::PATH.answers, "via"),
            format!("{gateway}"),
        )
    }));
    // The address it goes from: the link's own, on the router's subnet if
    // there is one, else its first.
    let toward = route.gateway.unwrap_or(to);
    let addresses: Vec<crate::address::Address> = crate::address::list(&socket)
        .unwrap_or_default()
        .into_iter()
        .filter(|address| address.link == route.link)
        .collect();
    let from = addresses
        .iter()
        .find(|address| holds(address.ip, address.prefix, toward))
        .or(addresses.first());
    lines.extend(from.map(|address| {
        (
            config::field!(live::PATH.answers, "from"),
            format!("{}", address.ip),
        )
    }));
    // What the route's record says caused it: a config document, a lease,
    // or the kernel.
    let record = store
        .get(&Key::new(NAMESPACE, "network.Route.v1.state", &id))
        .ok()
        .flatten();
    let cause = record.and_then(|record| store::Read::of(&record.spec).source().map(str::to_owned));
    lines.extend(cause.map(|cause| {
        (
            config::field!(live::PATH.answers, "route-source"),
            cause.to_string(),
        )
    }));
    // What the kernel last knew of the neighbor it hands it to, asking
    // nothing.
    let next = crate::neighbor::find(&socket, toward, route.link)
        .map_err(|err| format!("reading the neighbors: {err}"))?;
    lines.push((
        config::field!(live::PATH.answers, "neighbor-state"),
        next.as_ref()
            .map_or("none", crate::neighbor::Neighbor::state_name)
            .to_owned(),
    ));
    Ok(lines)
}

/// Whether the neighbor the node would hand `to` to answers now: the
/// router its route goes through, or `to` itself on a link.
fn neighbor(to: Ipv4Addr) -> Result<Vec<(config::schema::Name, String)>, String> {
    let socket = Netlink::route().map_err(|err| format!("reading the routes: {err}"))?;
    let routes = crate::route::list(&socket).map_err(|err| format!("reading the routes: {err}"))?;
    let Some(route) = longest(&routes, to) else {
        return Err(format!(
            "no route reaches {to}, so the node has no neighbor to hand it to"
        ));
    };
    let next = route.gateway.unwrap_or(to);
    let link = name_of(route.link).unwrap_or_else(|| format!("link {}", route.link));
    let (before, after, took) = crate::neighbor::probe(&socket, next, route.link)
        .map_err(|err| format!("asking the kernel about {next} on {link}: {err}"))?;
    let name = |held: &Option<crate::neighbor::Neighbor>| {
        held.as_ref()
            .map_or("none", crate::neighbor::Neighbor::state_name)
    };
    let mut lines = vec![
        (
            config::field!(live::SOLICIT.answers, "address"),
            format!("{to}"),
        ),
        (
            config::field!(live::SOLICIT.answers, "neighbor"),
            format!("{next}"),
        ),
        (
            config::field!(live::SOLICIT.answers, "link"),
            link.to_string(),
        ),
        (
            config::field!(live::SOLICIT.answers, "was"),
            name(&before).to_string(),
        ),
        (
            config::field!(live::SOLICIT.answers, "state"),
            name(&after).to_string(),
        ),
    ];
    lines.extend(
        after
            .as_ref()
            .filter(|held| held.state_name() == "reachable" || held.state_name() == "permanent")
            .and_then(crate::neighbor::Neighbor::lladdr_text)
            .map(|lladdr| {
                (
                    config::field!(live::SOLICIT.answers, "lladdr"),
                    lladdr.to_string(),
                )
            }),
    );
    lines.push((
        config::field!(live::SOLICIT.answers, "seconds"),
        format!("{:.3}", took.as_secs_f64()),
    ));
    Ok(lines)
}

/// What a fetch of `url` finds, as a model's would: each GET's address,
/// TLS and status, the last on lines of their own and each redirect on a
/// `redirect=` line; or the step that failed, after the ones that didn't.
fn fetch(url: &str) -> Result<Vec<(config::schema::Name, String)>, String> {
    let started = Instant::now();
    let redirects = |hops: &[::fetch::Hop]| -> Vec<String> {
        hops.iter()
            .filter(|hop| hop.location.is_some())
            .map(|hop| {
                format!(
                    "{} {} -> {}",
                    hop.status,
                    hop.url,
                    hop.location.as_deref().unwrap_or_default()
                )
            })
            .collect()
    };
    match ::fetch::probe(url) {
        Ok(hops) => {
            let last = hops.last().ok_or("a fetch made no GET")?;
            let mut lines = vec![
                (config::field!(live::FETCH.answers, "url"), url.to_string()),
                (
                    config::field!(live::FETCH.answers, "status"),
                    format!("{}", last.status),
                ),
            ];
            lines.extend(last.length.map(|length| {
                (
                    config::field!(live::FETCH.answers, "length"),
                    format!("{length}"),
                )
            }));
            lines.push((
                config::field!(live::FETCH.answers, "address"),
                format!("{}", last.address),
            ));
            if let Some(tls) = &last.tls {
                lines.push((
                    config::field!(live::FETCH.answers, "tls"),
                    tls.version.to_string(),
                ));
                lines.push((
                    config::field!(live::FETCH.answers, "cipher"),
                    tls.cipher.to_string(),
                ));
            }
            // One text, a redirect a line, as its description says.
            let redirected = redirects(&hops[..hops.len() - 1]);
            if !redirected.is_empty() {
                lines.push((
                    config::field!(live::FETCH.answers, "redirect"),
                    live::lines(redirected),
                ));
            }
            lines.push((
                config::field!(live::FETCH.answers, "seconds"),
                format!("{:.3}", started.elapsed().as_secs_f64()),
            ));
            Ok(lines)
        }
        Err((hops, why)) => {
            let before = redirects(&hops);
            Err(if before.is_empty() {
                why
            } else {
                format!("{why}, after {}", before.join(", "))
            })
        }
    }
}

/// The route that holds `to` with the longest prefix: the one the main
/// table chooses.
fn longest(routes: &[crate::route::Route], to: Ipv4Addr) -> Option<&crate::route::Route> {
    routes
        .iter()
        .filter(|route| holds(route.destination, route.prefix, to))
        .max_by_key(|route| route.prefix)
}

/// Whether the network `network/prefix` holds `ip`.
fn holds(network: Ipv4Addr, prefix: u8, ip: Ipv4Addr) -> bool {
    let mask = if prefix == 0 {
        0
    } else {
        u32::MAX << (32 - u32::from(prefix.min(32)))
    };
    u32::from(network) & mask == u32::from(ip) & mask
}

/// A link's name, from its index.
fn name_of(index: u32) -> Option<String> {
    fs::read_dir("/sys/class/net")
        .ok()?
        .flatten()
        .find_map(|entry| {
            let held = fs::read_to_string(entry.path().join("ifindex")).ok()?;
            (held.trim().parse::<u32>().ok()? == index)
                .then(|| entry.file_name().to_string_lossy().into_owned())
        })
}

/// The link that holds `ip`, by its name.
fn link_of(ip: IpAddr) -> Option<String> {
    let IpAddr::V4(ip) = ip else {
        return None;
    };
    let socket = Netlink::route().ok()?;
    let index = crate::address::list(&socket)
        .ok()?
        .into_iter()
        .find(|address| address.ip == ip)?
        .link;
    fs::read_dir("/sys/class/net")
        .ok()?
        .flatten()
        .find_map(|entry| {
            let held = fs::read_to_string(entry.path().join("ifindex")).ok()?;
            (held.trim().parse::<u32>().ok()? == index)
                .then(|| entry.file_name().to_string_lossy().into_owned())
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route::Route;

    #[test]
    fn the_longest_prefix_that_holds_an_address_is_its_route() {
        let route = |destination: [u8; 4], prefix, gateway: [u8; 4]| Route {
            destination: Ipv4Addr::from(destination),
            prefix,
            gateway: Some(Ipv4Addr::from(gateway)),
            link: 2,
            protocol: 4,
        };
        let routes = [
            route([0, 0, 0, 0], 0, [192, 168, 1, 1]),
            route([1, 0, 0, 0], 8, [192, 168, 1, 254]),
            route([172, 16, 0, 0], 12, [192, 168, 1, 254]),
        ];
        let via = |to: [u8; 4]| longest(&routes, Ipv4Addr::from(to)).map(|r| r.prefix);
        assert_eq!(via([1, 1, 1, 1]), Some(8));
        assert_eq!(via([9, 9, 9, 9]), Some(0));
        assert_eq!(via([172, 20, 0, 1]), Some(12));
        assert_eq!(via([172, 32, 0, 1]), Some(0));
    }
}
