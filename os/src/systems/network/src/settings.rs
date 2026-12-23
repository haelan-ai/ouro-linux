// SPDX-License-Identifier: MPL-2.0

//! The network's config documents: their schemas, and reading the
//! settings out of the applied ones. All are in the `network`
//! namespace, version v1:
//!
//! ```yaml
//! api:
//!   namespace: network
//!   kind: Link
//!   version: v1
//!   facet: configuration
//! spec:
//!   name: eth0            # the link
//!   up: true
//!   mtu: 1500             # optional: 68 or more; without it, the link keeps its own
//!   dhcp: true            # optional
//! ---
//! api:
//!   namespace: network
//!   kind: Address
//!   version: v1
//!   facet: configuration
//! spec:
//!   name: eth0-lan        # any name
//!   link: eth0            # may name a link that isn't there yet
//!   address: 10.0.2.99/24
//! ---
//! api:
//!   namespace: network
//!   kind: Route
//!   version: v1
//!   facet: configuration
//! spec:
//!   name: gateway         # any name
//!   to: default           # or <address>/<prefix>
//!   via: 10.0.2.2         # optional: without it, the destination is on the link
//!   link: eth0            # optional: without it, the kernel picks the link for via
//! //! ---
//! api:
//!   namespace: network
//!   kind: Hostname
//!   version: v1
//!   facet: configuration
//! spec:
//!   hostname: node1       # a DNS label: letters, digits and hyphens
//! ---
//! api:
//!   namespace: network
//!   kind: Resolver
//!   version: v1
//!   facet: configuration
//! spec:
//!   nameservers:          # optional: without them, the DHCP leases'
//!     - 10.0.2.3
//!   search:               # optional: domains to try a short name in; without
//!     - lan.test          # them, the DHCP leases' domain
//! ```
//!
//! A node has one hostname and one resolver, so those documents have no
//! `name`. An address or a route names its link; a link doesn't list them, so
//! each can change on its own. A route needs `via`, `link` or both.
//!
//! Each document is the plugin's record, one to one:
//! `network.Link.v1.configuration/eth0` holds the eth0 document's spec. The rest of the
//! plugin reads the settings out of them.

use std::net::Ipv4Addr;

use config::{
    Document,
    owner::{Observed, Rule},
    schema::{self, Check, DOMAIN, Field, IPV4, Shape, ipv4},
    yaml::Value,
};

use crate::{ADDRESS, HOSTNAME, LINK, LINK_STATE, RESOLVER, ROUTE, SERVICE};

/// Every kind the plugin owns, with its schema.
pub const KINDS: [schema::Kind; 6] = [
    schema::Kind::new(
        LINK,
        "a network link the node brings up: its MTU, and whether it takes an address by DHCP",
        &LINK_SPEC,
    ),
    // A link is named by the id its state has whether or not a document
    // configures it.
    schema::Kind::new(ADDRESS, "a static IPv4 address on a link", &ADDRESS_SPEC)
        .linked(&[("link", "network.Link.v1.state")]),
    schema::Kind::new(
        ROUTE,
        "a route in the main table: where packets for a destination go, through a router or out of a link",
        &ROUTE_SPEC,
    )
    .linked(&[("link", "network.Link.v1.state")]),
    schema::Kind::new(
        HOSTNAME,
        "the node's name, and whether it says it to DHCP servers and answers for it over multicast DNS",
        &HOSTNAME_SPEC,
    ),
    schema::Kind::new(
        RESOLVER,
        "the name servers and search domains the node's resolver passes lookups to",
        &RESOLVER_SPEC,
    ),
    schema::Kind::new(
        SERVICE,
        "a service the node announces over DNS-SD, under its name, type and port",
        &SERVICE_SPEC,
    ),
];

const LINK_SPEC: Shape = Shape::Map(&[
    Field {
        name: "name",
        shape: Shape::Text,
        required: true,
        description: "the link's name in the kernel, such as eth0",
    },
    Field {
        name: "up",
        shape: Shape::Bool,
        required: true,
        description: "whether the link is up",
    },
    Field {
        name: "mtu",
        // IPv4 needs at least 68; the most is the kernel's own range, an
        // unsigned 32-bit number: the kernel refuses what a device can't
        // take, and that comes back as a condition.
        shape: Shape::Integer {
            min: 68,
            max: u32::MAX as i64,
        },
        required: false,
        description: "the largest packet the link sends, in bytes; without it, the link keeps its own",
    },
    Field {
        name: "dhcp",
        shape: Shape::Bool,
        required: false,
        description: "whether to lease an address, a default route, name servers and a hostname over DHCP",
    },
]);

const ADDRESS_SPEC: Shape = Shape::Map(&[
    Field {
        name: "name",
        shape: Shape::Text,
        required: true,
        description: "any name for the address",
    },
    Field {
        name: "link",
        shape: Shape::Text,
        required: true,
        description: "the link it goes on; it may not be there yet",
    },
    Field {
        name: "address",
        shape: Shape::Check(&CIDR),
        required: true,
        description: "the address and its prefix, such as 10.0.2.99/24",
    },
]);

const ROUTE_SPEC: Shape = Shape::Map(&[
    Field {
        name: "name",
        shape: Shape::Text,
        required: true,
        description: "any name for the route",
    },
    Field {
        name: "to",
        shape: Shape::Check(&DESTINATION),
        required: true,
        description: "where it goes: default, or an address and prefix",
    },
    Field {
        name: "via",
        shape: Shape::Check(&IPV4),
        required: false,
        description: "the router to send through; without it, the destination is on the link",
    },
    Field {
        name: "link",
        shape: Shape::Text,
        required: false,
        description: "the link to send on; without it, the kernel picks the one that reaches via",
    },
]);

const HOSTNAME_SPEC: Shape = Shape::Map(&[
    Field {
        name: "hostname",
        shape: Shape::Check(&schema::HOSTNAME),
        required: true,
        description: "the node's hostname; without this document, the DHCP lease's",
    },
    Field {
        name: "announce",
        shape: Shape::Bool,
        required: false,
        description: "whether to tell the network the hostname: in DHCP requests, for servers that keep DNS for their leases, and over multicast DNS as <hostname>.local; off unless set",
    },
]);

const SERVICE_SPEC: Shape = Shape::Map(&[
    Field {
        name: "name",
        shape: Shape::Check(&schema::HOSTNAME),
        required: true,
        description: "the instance's name, unique on the network, such as node-1",
    },
    Field {
        name: "type",
        shape: Shape::Check(&SERVICE_TYPE),
        required: true,
        description: "the service's type as DNS-SD names it: an underscore and a name, then _tcp or _udp, such as _node._tcp",
    },
    Field {
        name: "port",
        shape: Shape::Integer { min: 1, max: 65535 },
        required: true,
        description: "the port it's served on",
    },
    Field {
        name: "text",
        shape: Shape::List(&Shape::Check(&SERVICE_TEXT)),
        required: false,
        description: "short key=value texts announced with it, each at most 255 bytes; a hint, never trusted",
    },
]);

/// A DNS-SD service type: `_<name>._tcp` or `_<name>._udp`, its name a
/// label of 1 to 15 letters, digits and hyphens (RFC 6335).
const SERVICE_TYPE: Check = Check {
    format: "service-type",
    check: |text| {
        let invalid = || format!("{text} is no service type: write _<name>._tcp or _<name>._udp");
        let (name, protocol) = text.rsplit_once('.').ok_or_else(invalid)?;
        let name = name.strip_prefix('_').ok_or_else(invalid)?;
        let fits = (1..=15).contains(&name.len())
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            && !name.starts_with('-')
            && !name.ends_with('-');
        if fits && matches!(protocol, "_tcp" | "_udp") {
            Ok(())
        } else {
            Err(invalid())
        }
    },
    prefix: |text| {
        let Some(rest) = text.strip_prefix('_') else {
            return text.is_empty();
        };
        match rest.split_once('.') {
            None => {
                rest.len() <= 15 && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            }
            Some((name, protocol)) => {
                !name.is_empty()
                    && name.len() <= 15
                    && (["_tcp", "_udp"].iter().any(|p| p.starts_with(protocol)))
            }
        }
    },
};

/// A DNS-SD text: printable, at most 255 bytes, `key=value` or a key.
const SERVICE_TEXT: Check = Check {
    format: "service-text",
    check: |text| {
        if text.is_empty() || text.len() > 255 || text.starts_with('=') {
            Err(format!(
                "{text:?} is no announced text: key=value, 1 to 255 bytes"
            ))
        } else {
            Ok(())
        }
    },
    prefix: |text| text.len() <= 255 && !text.starts_with('='),
};

const RESOLVER_SPEC: Shape = Shape::Map(&[
    Field {
        name: "nameservers",
        shape: Shape::List(&Shape::Check(&IPV4)),
        required: false,
        description: "the name servers to ask; without them, the DHCP leases'",
    },
    Field {
        name: "search",
        shape: Shape::List(&Shape::Check(&DOMAIN)),
        required: false,
        description: "the domains to try a short name in; without them, the DHCP leases' domain",
    },
]);

const CIDR: Check = Check {
    format: "ipv4-prefix",
    check: address,
    prefix: schema::begins::ipv4_prefix,
};
const DESTINATION: Check = Check {
    format: "default-or-ipv4-prefix",
    check: destination,
    prefix: schema::begins::default_or_ipv4_prefix,
};

/// What the network's config must keep, whatever the documents: the node
/// is reached only over the network, so config that leaves it with no
/// address or no way out would cut it off for good.
pub const RULES: [Rule; 2] = [
    Rule {
        name: "reachable",
        description: "a link the node has, up and not lo, with DHCP, or an Address and a Route to default through it",
        kinds: &[LINK, ADDRESS, ROUTE],
        holds: reachable,
    },
    Rule {
        name: "announced",
        description: "a Hostname announced, for any Service: a service names its host, <hostname>.local",
        kinds: &[HOSTNAME, SERVICE],
        holds: announced,
    },
];

/// Whether every Service has a host to name: the Hostname document asks to
/// announce the node's name.
fn announced(documents: &[Document], _: &mut Observed) -> bool {
    let settings = settings(documents);
    settings.services.is_empty() || (settings.announce && settings.hostname.is_some())
}

/// Whether some link the node has now, up and not lo, has an address and
/// a default route out of it: DHCP gives both; otherwise an Address on it
/// and a Route to default that names it or goes through a router on one
/// of its addresses' subnets. A link config names that the node hasn't got
/// doesn't count, nor does a route the kernel would refuse.
fn reachable(documents: &[Document], observed: &mut Observed) -> bool {
    let settings = settings(documents);
    settings
        .links
        .iter()
        .filter(|link| link.up && link.name != "lo")
        .filter(|link| observed(LINK_STATE, &link.name).is_some())
        .any(|link| {
            if link.dhcp {
                return true;
            }
            let subnets: Vec<(Ipv4Addr, u8)> = settings
                .addresses
                .iter()
                .filter(|address| address.link == link.name)
                .map(|address| address.address)
                .collect();
            let on_link =
                |via: Ipv4Addr| subnets.iter().any(|&(ip, prefix)| within(via, ip, prefix));
            !subnets.is_empty()
                && settings.routes.iter().any(|route| {
                    route.to.1 == 0
                        && route.link.as_ref().is_none_or(|name| *name == link.name)
                        && route.via.is_none_or(on_link)
                        && (route.link.is_some() || route.via.is_some())
                })
        })
}

/// Whether `ip` is on the subnet of `address`/`prefix`.
pub fn within(ip: Ipv4Addr, address: Ipv4Addr, prefix: u8) -> bool {
    let mask = u32::MAX.checked_shl(32 - u32::from(prefix)).unwrap_or(0);
    u32::from(ip) & mask == u32::from(address) & mask
}

/// What the schemas can't say about a network document: that a route
/// needs `via`, `link` or both. The owner checks the schema first.
pub fn validate(document: &Document) -> Result<(), String> {
    let has = |field: &str| document.spec.get(field).is_some();
    if document.kind == "Route" && !has("via") && !has("link") {
        return Err("spec: a route needs via, link or both".to_owned());
    }
    Ok(())
}

/// The links' settings while no config is applied, the node's install
/// mode: loopback up, and every link with a hardware address up with DHCP,
/// so the node can be reached to be installed. Built in, never config, and
/// never saved: config that names a link replaces it. `links` gives each
/// link's name and hardware address.
pub fn unconfigured<'a>(links: impl IntoIterator<Item = (&'a str, &'a [u8])>) -> Vec<LinkSettings> {
    links
        .into_iter()
        .filter_map(|(name, mac)| {
            let loopback = name == "lo";
            let hardware = mac.len() == 6 && mac.iter().any(|&byte| byte != 0);
            (loopback || hardware).then(|| LinkSettings {
                name: name.to_owned(),
                up: true,
                mtu: None,
                dhcp: !loopback,
            })
        })
        .collect()
}

/// One link's settings, from its document.
pub struct LinkSettings {
    pub name: String,
    pub up: bool,
    pub mtu: Option<u32>,
    pub dhcp: bool,
}

/// One address, with its prefix, on the link named `link`.
pub struct AddressSettings {
    /// The document's name.
    pub name: String,
    pub link: String,
    pub address: (Ipv4Addr, u8),
}

/// One route: to a destination, with its prefix, through a router, on a
/// link, or both.
pub struct RouteSettings {
    /// The document's name.
    pub name: String,
    pub to: (Ipv4Addr, u8),
    pub via: Option<Ipv4Addr>,
    pub link: Option<String>,
}

/// A service to announce, from its document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceSettings {
    pub name: String,
    pub r#type: String,
    pub port: u16,
    pub text: Vec<String>,
}

/// All of the network's settings, from its documents applied.
#[derive(Default)]
pub struct Settings {
    pub links: Vec<LinkSettings>,
    pub addresses: Vec<AddressSettings>,
    pub routes: Vec<RouteSettings>,
    /// The hostname, if a hostname document sets it.
    pub hostname: Option<String>,
    /// Whether the hostname document asks to announce it.
    pub announce: bool,
    /// The services to announce over multicast DNS.
    pub services: Vec<ServiceSettings>,
    /// The name servers, if a resolver document sets them.
    pub nameservers: Option<Vec<Ipv4Addr>>,
    /// The search domains, if a resolver document sets them.
    pub search: Option<Vec<String>>,
}

/// Reads the settings out of the applied documents. Every one passed its
/// schema when applied; anything that doesn't read anyway is left out.
pub fn settings(documents: &[Document]) -> Settings {
    let mut settings = Settings::default();
    for document in documents.iter().filter(|d| {
        let ty = d.r#type();
        KINDS.iter().any(|kind| kind.r#type() == ty)
    }) {
        let text = |key: &str| document.spec.get(key).and_then(Value::as_str);
        let list = |key: &str| match document.spec.get(key) {
            Some(Value::List(items)) => items.clone(),
            _ => Vec::new(),
        };

        match document.kind.as_str() {
            "Link" => settings.links.push(LinkSettings {
                name: document.name.clone().unwrap_or_default(),
                up: text("up") == Some("true"),
                mtu: text("mtu").and_then(|mtu| mtu.parse().ok()),
                dhcp: text("dhcp") == Some("true"),
            }),
            "Address" => {
                if let (Some(link), Some(address)) =
                    (text("link"), text("address").and_then(parse_cidr))
                {
                    settings.addresses.push(AddressSettings {
                        name: document.name.clone().unwrap_or_default(),
                        link: link.to_owned(),
                        address,
                    });
                }
            }
            "Route" => {
                let to = match text("to") {
                    Some("default") => Some((Ipv4Addr::UNSPECIFIED, 0)),
                    Some(cidr) => parse_cidr(cidr),
                    None => None,
                };
                if let Some(to) = to {
                    settings.routes.push(RouteSettings {
                        name: document.name.clone().unwrap_or_default(),
                        to,
                        via: text("via").and_then(|v| v.parse().ok()),
                        link: text("link").map(str::to_owned),
                    });
                }
            }
            "Hostname" => {
                settings.hostname = text("hostname").map(str::to_owned);
                settings.announce = text("announce") == Some("true");
            }
            "Service" => {
                let service = (|| {
                    Some(ServiceSettings {
                        name: text("name")?.to_owned(),
                        r#type: text("type")?.to_owned(),
                        port: text("port")?.parse().ok()?,
                        text: list("text")
                            .iter()
                            .filter_map(|item| Some(item.as_str()?.to_owned()))
                            .collect(),
                    })
                })();
                settings.services.extend(service);
            }
            "Resolver" => {
                if document.spec.get("nameservers").is_some() {
                    let servers = list("nameservers")
                        .iter()
                        .filter_map(|s| s.as_str()?.parse().ok())
                        .collect();
                    settings.nameservers = Some(servers);
                }
                if document.spec.get("search").is_some() {
                    let domains = list("search")
                        .iter()
                        .filter_map(|d| Some(d.as_str()?.to_owned()))
                        .collect();
                    settings.search = Some(domains);
                }
            }
            _ => {}
        }
    }
    settings
}

fn parse_cidr(text: &str) -> Option<(Ipv4Addr, u8)> {
    let (ip, prefix) = text.split_once('/')?;
    Some((ip.parse().ok()?, prefix.parse().ok().filter(|&p| p <= 32)?))
}

fn cidr(text: &str) -> Result<(), String> {
    let (ip, prefix) = text
        .split_once('/')
        .ok_or_else(|| format!("{text} is not <address>/<prefix>"))?;
    ipv4(ip)?;
    match prefix.parse::<u8>() {
        Ok(0..=32) => Ok(()),
        _ => Err(format!("{text}: the prefix is 0 to 32")),
    }
}

/// An address a link can hold, with its prefix: not 0.0.0.0, the
/// broadcast address or a multicast one, and a prefix of at least 1.
fn address(text: &str) -> Result<(), String> {
    cidr(text)?;
    let (ip, prefix) =
        parse_cidr(text).ok_or_else(|| format!("{text} is not <address>/<prefix>"))?;
    if ip.is_unspecified() || ip.is_broadcast() || ip.is_multicast() {
        return Err(format!("{ip} is not an address a link can hold"));
    }
    if prefix == 0 {
        return Err(format!("{text}: an address's prefix is 1 to 32"));
    }
    Ok(())
}

fn destination(text: &str) -> Result<(), String> {
    if text == "default" {
        Ok(())
    } else {
        cidr(text)
    }
}
