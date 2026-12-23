// SPDX-License-Identifier: MPL-2.0

//! The network plugin's config: the kinds it owns, their schemas, the
//! rules the namespace keeps, and the settings read out of the documents.
//! None of it touches the kernel, so it builds and is tested on any host;
//! the plugin itself, in `main.rs`, makes the kernel match it. `resolve`,
//! whether names resolve, asks the name servers through `std`'s sockets
//! alone, so it is here too, and tested on the host.

pub mod announce;
pub mod dns;
pub mod live;
pub mod observed;
pub mod reset_schema;
pub mod resolve;
pub mod settings;
pub mod statistics;

use config::owner::Owner;

pub const NAMESPACE: &str = "network";
config::foundation::kind! { "network.Link.v1" { configuration => pub LINK, state => pub LINK_STATE } }
pub const ADDRESS: &str = "network.Address.v1.configuration";
pub const ROUTE: &str = "network.Route.v1.configuration";
pub const RESOLVER: &str = "network.Resolver.v1.configuration";
pub const HOSTNAME: &str = "network.Hostname.v1.configuration";
/// A service the node announces over multicast DNS, and, as its state,
/// each instance of a type it announces that it heard on the network.
pub const SERVICE: &str = "network.Service.v1.configuration";

/// The owner of the `network` namespace: its kinds and its rules.
pub fn owner() -> Owner {
    Owner::new(&NAMESPACE_DESCRIBED, &settings::KINDS).with_rules(&settings::RULES)
}

/// The same observations and field relationships for a running node
/// and for readers constructing a network snapshot off the node.
pub fn observations() -> Vec<(store::Collection, String)> {
    [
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
            store::Collection::new(NAMESPACE, described.r#type()),
            described.published(observed::about(described.r#type()), marks),
        )
    })
    .collect()
}

/// The interrupts of the lines named for link `name` in `table`, the text
/// of /proc/interrupts, summed over every CPU: a driver names its line for
/// the link (`eth0`), or for the link and a queue (`eth0-rx-0`). `None`
/// when no line is.
pub fn interrupts(table: &str, name: &str) -> Option<u64> {
    let mut lines = table.lines();
    let cpus = lines.next()?.split_whitespace().count();
    let mut total = None;
    for line in lines {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let named = fields
            .last()
            .is_some_and(|last| *last == name || last.starts_with(&format!("{name}-")));
        if !named || fields.len() < 1 + cpus {
            continue;
        }
        let counts: Option<u64> = fields[1..=cpus]
            .iter()
            .map(|count| count.parse::<u64>().ok())
            .sum();
        if let Some(counts) = counts {
            *total.get_or_insert(0) += counts;
        }
    }
    total
}

#[cfg(test)]
mod counting_tests {
    use super::interrupts;

    #[test]
    fn a_links_interrupts_are_its_lines_on_every_cpu() {
        let table = "           CPU0       CPU1\n\
          11:      12345       6789     GICv3  30 Level     arch_timer\n\
         140:        100        250   ITS-MSI 524288 Edge      eth0\n\
         141:          5          7   ITS-MSI 524289 Edge      eth0-rx-0\n\
         142:          9          9   ITS-MSI 524290 Edge      eth10\n\
         IPI0:        40         41       Rescheduling interrupts\n";
        assert_eq!(interrupts(table, "eth0"), Some(362));
        assert_eq!(interrupts(table, "eth10"), Some(18));
        assert_eq!(interrupts(table, "eth1"), None);
    }
}

/// The network namespace, described.
pub const NAMESPACE_DESCRIBED: config::schema::Namespace = config::schema::Namespace::new(
    NAMESPACE,
    "the node's links, addresses, routes, names, name servers and services, as config asks and the kernel has them",
);

/// Whether a link has a signal and an address off loopback.
pub const ONLINE: config::schema::Condition = config::schema::Condition::new(
    "online",
    "a link has a signal and an address off loopback, so the node can be reached",
);

/// Whether the node can resolve names.
pub const RESOLVABLE: config::schema::Condition = config::schema::Condition::new(
    "resolvable",
    "one of the resolver's name servers answers, and no name a program looked up in the last hour went unanswered",
);

#[cfg(test)]
mod tests;
