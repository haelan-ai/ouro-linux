// SPDX-License-Identifier: MPL-2.0

//! The network's live checks, as each describes itself: its kind, its
//! spec's fields, what it does, and its answer's fields (`checks`). The
//! plugin answers them; this, which builds on any host, is what a
//! harness or a client reads their schemas from.

use checks::{About, Shape, answers};
use config::foundation::{Comparison, standard};
use config::schema::Field;

/// Every one, in the order an agent is told of them.
pub static ALL: [&About; 5] = [&RESOLVE, &CONNECT, &PATH, &SOLICIT, &FETCH];

config::foundation::kind! { "network.Resolve.v1" { check => RESOLVE_CHECK, result => RESOLVE_RESULT } }
pub const RESOLVE: About = About {
    kind: RESOLVE_CHECK,
    shape: &RESOLVE_SHAPE,
    description: "asks the node's name servers for a name's addresses now, each in turn, changing nothing; the addresses and the server that gave them, or what each said, are in network.Resolve.v1.result",
    answers: answers![
        RESOLVE_RESULT,
        "what the node's name servers said when asked for a name's addresses",
        (
            "address",
            Shape::Text,
            Defined(standard::ADDRESS, Comparison::Sample),
            "one of the name's IPv4 addresses, a line each"
        ),
        (
            "nameserver",
            Shape::Text,
            Fact,
            "the name server that gave them"
        ),
        (
            "seconds",
            Shape::Text,
            Measurement,
            "how long the asking took"
        ),
    ],
};

config::foundation::kind! { "network.Connect.v1" { check => CONNECT_CHECK, result => CONNECT_RESULT } }
pub const CONNECT: About = About {
    kind: CONNECT_CHECK,
    shape: &CONNECT_SHAPE,
    description: "tries a TCP connection from the node to a host's port now, and closes it, changing nothing; whether it took, from and to which address, or why not, is in network.Connect.v1.result",
    answers: answers![
        CONNECT_RESULT,
        "whether the node could open a connection to a host and port when asked",
        (
            "connected",
            Shape::Text,
            Fact,
            "true when a connection took"
        ),
        (
            "address",
            Shape::Text,
            Defined(standard::ADDRESS, Comparison::Sample),
            "the address and port it took to"
        ),
        ("from", Shape::Text, Fact, "the node's address it went from"),
        ("link", Shape::Text, Fact, "the link that address is on"),
        (
            "seconds",
            Shape::Text,
            Measurement,
            "how long the connection took"
        ),
    ],
};

config::foundation::kind! { "network.Path.v1" { check => PATH_CHECK, result => PATH_RESULT } }
pub const PATH: About = About {
    kind: PATH_CHECK,
    shape: &PATH_SHAPE,
    description: "says which way the node would send to an address now, as its routes choose, sending nothing: the route that matched and the config behind it, the router and link it goes through, the address it goes from, and what the kernel last knew of the neighbor it hands it to, are in network.Path.v1.result",
    answers: answers![
        PATH_RESULT,
        "which way the node would send to an address when asked: the route, the router, the link and the neighbor",
        ("address", Shape::Text, Fact, "the address asked about"),
        (
            "route",
            Shape::Text,
            Fact,
            "the route that holds it, by its record's ID"
        ),
        ("link", Shape::Text, Fact, "the link it goes out of"),
        (
            "via",
            Shape::Text,
            Fact,
            "the router it goes through, if it isn't on the link"
        ),
        ("from", Shape::Text, Fact, "the node's address it goes from"),
        (
            "route-source",
            Shape::Text,
            Fact,
            "what caused the route: a config document, a lease, or the kernel"
        ),
        (
            "neighbor-state",
            Shape::Text,
            Defined(standard::STATUS, Comparison::Sample),
            "what the kernel last knew of the router, or of the address on a link, without asking: reachable, stale, failed, none and so on; network.Solicit.v1.check asks now"
        ),
    ],
};

config::foundation::kind! { "network.Solicit.v1" { check => SOLICIT_CHECK, result => SOLICIT_RESULT } }
pub const SOLICIT: About = About {
    kind: SOLICIT_CHECK,
    shape: &SOLICIT_SHAPE,
    description: "asks the neighbor the node would hand an address to, the router its route goes through or the address itself on a link, whether it answers now, with ARP's own requests and nothing else; what the kernel held before, and whether it answered and by which hardware address, are in network.Solicit.v1.result",
    answers: answers![
        SOLICIT_RESULT,
        "whether the neighbor the node would hand an address to answered ARP when asked, and by which hardware address",
        ("address", Shape::Text, Fact, "the address asked about"),
        (
            "neighbor",
            Shape::Text,
            Fact,
            "the neighbor asked: the router, or the address itself on a link"
        ),
        ("link", Shape::Text, Fact, "the link it is on"),
        (
            "was",
            Shape::Text,
            Defined(standard::STATUS, Comparison::Sample),
            "what the kernel held of it before asking: reachable, stale, failed, none and so on"
        ),
        (
            "state",
            Shape::Text,
            Defined(standard::STATUS, Comparison::Sample),
            "what the kernel holds after asking: reachable when it answered, failed when it didn't"
        ),
        (
            "lladdr",
            Shape::Text,
            Fact,
            "its hardware address, when it answered"
        ),
        (
            "seconds",
            Shape::Text,
            Measurement,
            "how long it took to answer, or to give up"
        ),
    ],
};

config::foundation::kind! { "network.Fetch.v1" { check => FETCH_CHECK, result => FETCH_RESULT } }
pub const FETCH: About = About {
    kind: FETCH_CHECK,
    shape: &FETCH_SHAPE,
    description: "fetches a URL from the node now, as a model's fetch would, following redirects, and reads none of its body, changing nothing: each GET's address, the TLS it agreed and its status, or the step that failed and why, such as a certificate the clock says isn't valid, are in network.Fetch.v1.result",
    answers: answers![
        FETCH_RESULT,
        "what fetching a URL from the node gave when asked: each GET, the TLS agreed and the status, or the step that failed",
        ("url", Shape::Text, Fact, "the URL asked about"),
        (
            "status",
            Shape::Integer { min: 100, max: 999 },
            Fact,
            "the HTTP status of the last GET, the one that didn't redirect"
        ),
        (
            "length",
            Shape::Text,
            Fact,
            "the length the last GET's server gave, in bytes"
        ),
        (
            "address",
            Shape::Text,
            Defined(standard::ADDRESS, Comparison::Sample),
            "the address and port the last GET reached"
        ),
        (
            "tls",
            Shape::Text,
            Fact,
            "the TLS version the last GET agreed, if it was https"
        ),
        (
            "cipher",
            Shape::Text,
            Fact,
            "the cipher suite the last GET agreed"
        ),
        (
            "redirect",
            Shape::Text,
            Fact,
            "a GET that redirected, a line each, in order: its status, its URL and where it led"
        ),
        (
            "seconds",
            Shape::Text,
            Measurement,
            "how long all the GETs took"
        ),
    ],
};

static RESOLVE_SHAPE: Shape = Shape::Map(&[Field {
    name: "host",
    shape: Shape::Text,
    required: true,
    description: "the name to resolve, such as example.com",
}]);

static PATH_SHAPE: Shape = Shape::Map(&[Field {
    name: "address",
    shape: Shape::Text,
    required: true,
    description: "the IPv4 address to find the way to, such as 1.1.1.1",
}]);

static SOLICIT_SHAPE: Shape = Shape::Map(&[Field {
    name: "address",
    shape: Shape::Text,
    required: true,
    description: "the IPv4 address whose neighbor to ask: the router its route goes through, or the address itself on a link, such as 192.168.1.1",
}]);

static FETCH_SHAPE: Shape = Shape::Map(&[Field {
    name: "url",
    shape: Shape::Text,
    required: true,
    description: "the https:// or http:// URL to fetch, such as https://huggingface.co/",
}]);

static CONNECT_SHAPE: Shape = Shape::Map(&[
    Field {
        name: "host",
        shape: Shape::Text,
        required: true,
        description: "the host to reach, by name or address, such as example.com",
    },
    Field {
        name: "port",
        shape: Shape::Integer { min: 1, max: 65535 },
        required: true,
        description: "the TCP port to connect to, such as 443",
    },
]);

/// `values` as one text, a value a line: how an answer's field that its
/// description calls "a line each" holds several.
pub fn lines(values: impl IntoIterator<Item = String>) -> String {
    values.into_iter().collect::<Vec<_>>().join("\n")
}
