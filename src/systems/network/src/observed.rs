// SPDX-License-Identifier: MPL-2.0

//! What the network's observed state says, field by field, each a fact or
//! a measurement, as the store publishes after each state type's class.

mod link;
use config::schema::{About, Described, IPV4, Mark, Nature, Observed, Shape};
pub(crate) use link::{COUNTERS, Source};
pub use link::{LINK, LINK_MARKS};

const FACT: Nature = Nature::Fact;
const MEASUREMENT: Nature = Nature::Measurement;

/// `network.Address.v1.state`.
pub const ADDRESS: &[Observed] = &[
    field("link", Shape::Text, FACT, "the link it is on"),
    field(
        "address",
        Shape::Text,
        FACT,
        "the address and its prefix length, such as 10.0.2.15/24",
    ),
];

/// `network.Route.v1.state`.
pub const ROUTE: &[Observed] = &[
    field(
        "to",
        Shape::Text,
        FACT,
        "where it goes: default, or a network and prefix length",
    ),
    field(
        "via",
        Shape::Check(&IPV4),
        FACT,
        "the router it goes through, if any",
    ),
    field("link", Shape::Text, FACT, "the link it leaves by"),
];

/// `network.Lease.v1.state`.
pub const LEASE: &[Observed] = &[
    field(
        "address",
        Shape::Text,
        FACT,
        "the leased address and its prefix length",
    ),
    field(
        "server",
        Shape::Check(&IPV4),
        FACT,
        "the DHCP server that leased it",
    ),
    field(
        "router",
        Shape::Check(&IPV4),
        FACT,
        "the router the lease gave",
    ),
    field(
        "nameserver",
        Shape::List(&Shape::Check(&IPV4)),
        FACT,
        "a name server the lease gave, one line each",
    ),
    field(
        "timeserver",
        Shape::List(&Shape::Check(&IPV4)),
        FACT,
        "a time server the lease gave, one line each",
    ),
    field(
        "hostname",
        Shape::Text,
        FACT,
        "the host name the lease gave",
    ),
    field("domain", Shape::Text, FACT, "the domain the lease gave"),
    field(
        "seconds",
        Shape::Integer {
            min: 0,
            max: u32::MAX as i64,
        },
        MEASUREMENT,
        "how long the lease lasts",
    ),
];

/// `network.Resolver.v1.state`.
pub const RESOLVER: &[Observed] = &[
    field(
        "nameservers",
        Shape::List(&Shape::Check(&IPV4)),
        FACT,
        "a name server the node's resolver passes lookups to, one line each",
    ),
    field(
        "search",
        Shape::List(&Shape::Text),
        FACT,
        "a search domain, one line each",
    ),
];

/// `network.Service.v1.state`: each service the node announces, and each
/// of those types it hears announced on the network.
pub const SERVICE: &[Observed] = &[
    field("name", Shape::Text, FACT, "the instance's name"),
    field(
        "type",
        Shape::Text,
        FACT,
        "its DNS-SD type, such as _node._tcp",
    ),
    field(
        "port",
        Shape::Integer { min: 1, max: 65535 },
        FACT,
        "the port it's served on",
    ),
    field(
        "text",
        Shape::List(&Shape::Text),
        FACT,
        "a key=value text announced with it, one line each; a hint, never trusted",
    ),
    field(
        "announced",
        Shape::Bool,
        FACT,
        "whether it is the node's own, which it announces",
    ),
    field(
        "host",
        Shape::Text,
        FACT,
        "the host it names, heard on the network",
    ),
    field(
        "address",
        Shape::List(&Shape::Check(&IPV4)),
        FACT,
        "the host's address, one line each, heard on the network",
    ),
    field(
        "heard",
        Shape::Text,
        MEASUREMENT,
        "when it was last heard, in UTC",
    ),
];

/// `network.Hostname.v1.state`.
pub const HOSTNAME: &[Observed] = &[
    field("hostname", Shape::Text, FACT, "the node's host name"),
    field(
        "announce",
        Shape::Bool,
        FACT,
        "whether the node tells the network its name, in DHCP and as <hostname>.local",
    ),
];

/// What each type's fields may carry out of the node in an anonymized
/// export (`shareable`, the agent's `anonymize`): `yes`, a closed value as
/// it is; `stand-in <kind>`, one that names something, replaced by a stand-in
/// of its kind. Fields not named here never leave.
pub type Marks = &'static [(&'static str, Mark, &'static str)];

const YES: &str = "yes";
const SHAREABLE: Mark = Mark::Shareable;
const SHOWN: Mark = Mark::Shown;

pub const ADDRESS_MARKS: Marks = &[
    ("link", SHAREABLE, "stand-in link"),
    ("address", SHAREABLE, "stand-in address"),
];

pub const ROUTE_MARKS: Marks = &[
    ("to", SHAREABLE, "stand-in address"),
    ("via", SHAREABLE, "stand-in address"),
    ("link", SHAREABLE, "stand-in link"),
    ("via", SHOWN, YES),
    ("link", SHOWN, YES),
];

pub const LEASE_MARKS: Marks = &[
    ("address", SHAREABLE, "stand-in address"),
    ("server", SHAREABLE, "stand-in address"),
    ("router", SHAREABLE, "stand-in address"),
    ("nameserver", SHAREABLE, "stand-in address"),
    ("timeserver", SHAREABLE, "stand-in address"),
    ("hostname", SHAREABLE, "stand-in hostname"),
    ("domain", SHAREABLE, "stand-in hostname"),
    ("seconds", SHAREABLE, YES),
];

/// `network.Lookup.v1.telemetry/<name>`: a name a program on the node looked
/// up through the node's resolver, and what the name servers said, so
/// whether names resolve is judged from the lookups the node really makes.
pub const LOOKUP: &[Observed] = &[
    field(
        "said",
        Shape::Text,
        FACT,
        "what the name servers said, the last time it was asked: answered, no such name, failed, or no answer",
    ),
    field(
        "why",
        Shape::Text,
        FACT,
        "when it failed, what the name servers answered, such as a server failure",
    ),
    field(
        "server",
        Shape::Check(&IPV4),
        FACT,
        "the name server that answered, when one did",
    ),
    field(
        "since",
        Shape::Text,
        MEASUREMENT,
        "when it began saying that, in seconds since 1970",
    ),
    field(
        "asked",
        Shape::Text,
        MEASUREMENT,
        "when a program on the node last looked it up, in seconds since 1970",
    ),
];

pub const LOOKUP_MARKS: Marks = &[
    ("said", SHAREABLE, YES),
    ("server", SHAREABLE, "stand-in address"),
    ("said", SHOWN, YES),
    ("said", Mark::Good, "answered,no such name"),
    ("said", Mark::Bad, "failed,no answer"),
    ("since", Mark::Unit, config::schema::UNIX_SECONDS),
    ("asked", Mark::Unit, config::schema::UNIX_SECONDS),
];

pub const RESOLVER_MARKS: Marks = &[
    ("nameservers", SHAREABLE, "stand-in address"),
    ("search", SHAREABLE, "stand-in hostname"),
    ("nameservers", SHOWN, YES),
    ("search", SHOWN, YES),
];

/// How a console shows each type's records, said on the type: a line on
/// the node's page under a label, or a row of a table on a tab.
pub fn about(r#type: &str) -> &'static [(About, &'static str)] {
    match r#type {
        "network.Link.v1.state" => &[(About::Tab, "Hardware")],
        "network.Address.v1.state" => &[(About::Line, "Addresses")],
        "network.Route.v1.state" => &[(About::Line, "Routes")],
        "network.Resolver.v1.state" => &[(About::Line, "Resolver")],
        _ => &[],
    }
}

pub const SERVICE_MARKS: Marks = &[
    ("name", SHAREABLE, "stand-in hostname"),
    ("port", SHAREABLE, YES),
    ("announced", SHAREABLE, YES),
    ("host", SHAREABLE, "stand-in hostname"),
    ("address", SHAREABLE, "stand-in address"),
];

pub const HOSTNAME_MARKS: Marks = &[
    ("hostname", SHAREABLE, "stand-in hostname"),
    ("announce", SHAREABLE, YES),
];

const fn field(
    name: &'static str,
    shape: Shape,
    nature: Nature,
    description: &'static str,
) -> Observed {
    Observed {
        name,
        shape,
        nature,
        description,
    }
}

/// Each of the network's observed types, described: what it is, and its
/// fields above.
pub const LINK_STATE: Described = Described::new(
    crate::LINK_STATE,
    "a network link the kernel has, its state and its counters",
    LINK,
);
pub const ADDRESS_STATE: Described = Described::new(
    "network.Address.v1.state",
    "an IPv4 address on one of the node's links",
    ADDRESS,
);
pub const ROUTE_STATE: Described = Described::new(
    "network.Route.v1.state",
    "a route in the kernel's main routing table",
    ROUTE,
);
pub const LEASE_STATE: Described = Described::new(
    "network.Lease.v1.state",
    "a DHCP lease a link holds: the address, router and name servers it gave",
    LEASE,
);
pub const RESOLVER_STATE: Described = Described::new(
    "network.Resolver.v1.state",
    "the name servers and search domains the node resolves names with",
    RESOLVER,
);
pub const HOSTNAME_STATE: Described = Described::new(
    "network.Hostname.v1.state",
    "the node's name, and whether it's announced",
    HOSTNAME,
);
pub const SERVICE_STATE: Described = Described::new(
    "network.Service.v1.state",
    "a DNS-SD service, the node's own announced or another's heard on the network",
    SERVICE,
);
pub const LOOKUP_STATE: Described = Described::new(
    "network.Lookup.v1.telemetry",
    "a name a program on the node looked up, and what the name servers said",
    LOOKUP,
);
