// SPDX-License-Identifier: MPL-2.0

//! The time plugin's config: the one kind it owns, `Sync`, its schema,
//! the servers read out of it, and poll results. None of it touches the clock, so it
//! builds and is tested on any host; the plugin itself, in `main.rs`,
//! keeps the clock in step.

use config::foundation::{Comparison, standard};
use config::{
    Document,
    owner::Owner,
    schema::{self, Check, Field, Shape},
    yaml::Value,
};

pub mod poll;

pub const NAMESPACE: &str = "time";
config::foundation::kind! { "time.Sync.v1" { configuration => pub SYNC } }
config::foundation::kind! { "time.Query.v1" { check => QUERY_CHECK, result => QUERY_RESULT } }

pub const SYNC_SPEC: Shape = Shape::Map(&[Field {
    name: "servers",
    shape: Shape::List(&Shape::Check(&SERVER)),
    required: true,
    description: "the time servers to ask, by name or IPv4 address; without this document, the DHCP leases', or else time.cloudflare.com",
}]);

/// A time server: an IPv4 address, or a name to look up.
const SERVER: Check = Check {
    format: "ipv4-or-domain",
    check: |text| {
        schema::ipv4(text)
            .or_else(|_| schema::domain(text))
            .map_err(|_| format!("{text} is neither an IPv4 address nor a domain"))
    },
    prefix: schema::begins::ipv4_or_domain,
};

/// The time's live check, `time.Query.v1.check`: one server asked once, now,
/// over SNTP, with the clock left as it is, so an agent can tell a wrong
/// server from a wrong clock. The plugin answers it (`checks`).
pub const QUERY: checks::About = checks::About {
    kind: QUERY_CHECK,
    shape: &QUERY_SHAPE,
    description: "asks one time server once, now, over SNTP, how far the node's clock is from its own, and sets nothing; its offset, the round trip and its stratum, or why it didn't answer, are in time.Query.v1.result",
    answers: checks::answers![
        QUERY_RESULT,
        "what one time server said when asked: the clock's offset, the round trip and its stratum, or why it didn't answer",
        ("server", Shape::Text, Fact, "the server asked, as named"),
        (
            "address",
            Shape::Text,
            Defined(standard::ADDRESS, Comparison::Sample),
            "the address that answered"
        ),
        (
            "offset",
            Shape::Text,
            Measurement,
            "how far the server's clock was ahead of the node's, in seconds"
        ),
        (
            "delay",
            Shape::Text,
            Measurement,
            "the round trip to the server, in seconds"
        ),
        (
            "stratum",
            Shape::Integer { min: 0, max: 16 },
            Fact,
            "how many steps the server is from a reference clock"
        ),
    ],
};

static QUERY_SHAPE: Shape = Shape::Map(&[Field {
    name: "server",
    shape: Shape::Text,
    required: true,
    description: "the time server to ask, by name or IPv4 address, such as time.cloudflare.com",
}]);

/// The owner of the `time` namespace.
pub fn owner() -> Owner {
    Owner::new(
        &NAMESPACE_DESCRIBED,
        &[const {
            config::schema::Kind::new(
                SYNC,
                "the time servers the node sets its clock from",
                &SYNC_SPEC,
            )
        }],
    )
}

/// The servers the `Sync` document names, if there is one.
pub fn configured(documents: &[Document]) -> Option<Vec<String>> {
    let document = documents.iter().find(|d| d.kind == "Sync")?;
    let Some(Value::List(servers)) = document.spec.get("servers") else {
        return Some(Vec::new());
    };
    Some(
        servers
            .iter()
            .filter_map(|s| Some(s.as_str()?.to_owned()))
            .collect(),
    )
}

/// The time namespace, described.
pub const NAMESPACE_DESCRIBED: config::schema::Namespace = config::schema::Namespace::new(
    NAMESPACE,
    "the node's clock, kept in step with time servers over SNTP",
);

/// Whether a time server confirmed the clock.
pub const SYNCHRONIZED: config::schema::Condition = config::schema::Condition::new(
    "synchronized",
    "a time server confirmed the node's clock, so the kernel keeps it written back to the real-time clock",
);

#[cfg(test)]
mod tests;
