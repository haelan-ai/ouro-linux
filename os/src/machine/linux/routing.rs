// SPDX-License-Identifier: MPL-2.0

//! A conditional IPv4 main-table lookup. Assume one new entry is installed
//! alongside the reported winner and every other route remains unchanged.
//! No access to netlink, configuration, the store or a probe is required.

pub use protocol::foundation::investigation::projection::Prediction;
use protocol::foundation::investigation::projection::{Addition, project};
use std::net::Ipv4Addr;

/// A neighbor is identified on a link. Equal addresses on different
/// links need independent observations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hop<'a> {
    pub address: Ipv4Addr,
    pub link: &'a str,
}

/// An explicit main-table route. Without a gateway the destination itself
/// is the neighbor on this link.
#[derive(Clone, Copy)]
pub struct Route<'a> {
    pub to: &'a str,
    pub via: Option<Ipv4Addr>,
    pub link: &'a str,
}

/// Require a canonical network prefix. A malformed entry is unknown,
/// distinct from a well-formed prefix that excludes the destination.
fn prefix(to: &str) -> Option<(Ipv4Addr, u8)> {
    if to == "default" {
        return Some((Ipv4Addr::UNSPECIFIED, 0));
    }
    let (ip, width) = to.split_once('/')?;
    let ip = ip.parse::<Ipv4Addr>().ok()?;
    let width = width.parse::<u8>().ok().filter(|n| *n <= 32)?;
    (u32::from(ip).trailing_zeros() >= u32::from(32 - width)).then_some((ip, width))
}

fn unicast(address: Ipv4Addr) -> bool {
    !address.is_unspecified() && !address.is_multicast() && !address.is_broadcast()
}

impl<'a> Route<'a> {
    fn candidate(self, destination: Ipv4Addr) -> Addition<Hop<'a>> {
        let Some((network, width)) = prefix(self.to) else {
            return Addition::Unknown;
        };
        let address = self.via.unwrap_or(destination);
        if !unicast(destination)
            || !unicast(address)
            || self.link.is_empty()
            || self.link.len() >= 16
            || matches!(self.link, "." | "..")
            || self.link.contains(['/', ':'])
            || self
                .link
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
        {
            return Addition::Unknown;
        }
        if (u32::from(destination) ^ u32::from(network)).leading_zeros() < u32::from(width) {
            return Addition::Outside;
        }
        Addition::Ranked(
            width,
            Hop {
                address,
                link: self.link,
            },
        )
    }
}

/// Compare with the route reported by Path for this exact destination.
/// The winner summarizes the old maximum. This cannot simulate replacing
/// or deleting it, resolve equal prefixes or establish that a hop replies.
pub fn adding<'a>(
    destination: Ipv4Addr,
    selected: Option<Route<'a>>,
    added: Route<'a>,
) -> Prediction<Hop<'a>> {
    let current = selected.and_then(|route| match route.candidate(destination) {
        Addition::Ranked(width, hop) => Some((width, hop)),
        _ => None,
    });
    match project(&current, &added.candidate(destination)) {
        Prediction::Unknown => Prediction::Unknown,
        Prediction::Tie => Prediction::Tie,
        Prediction::Added(hop) => Prediction::Added(*hop),
        Prediction::Retained(hop) => Prediction::Retained(*hop),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_strictly_more_specific_match_changes_the_winner() {
        let destination = Ipv4Addr::new(203, 0, 113, 7);
        let gateway = Ipv4Addr::new(192, 0, 2, 1);
        let route = Route {
            to: "203.0.113.0/24",
            via: Some(gateway),
            link: "eth0",
        };
        let predict = |to| adding(destination, Some(route), Route { to, ..route });
        let old = Hop {
            address: gateway,
            link: "eth0",
        };
        for to in ["default", "0.0.0.0/0", "203.0.0.0/16", "203.0.113.8/32"] {
            assert_eq!(predict(to), Prediction::Retained(old));
        }
        assert_eq!(predict(route.to), Prediction::Tie);
        assert_eq!(predict("203.0.113.7/32"), Prediction::Added(old));
        for to in ["", "bad", "203.0.113.7/33", "203.0.113.7/24"] {
            assert_eq!(predict(to), Prediction::Unknown);
        }
        assert_eq!(adding(destination, None, route), Prediction::Unknown);
        let host = Route {
            to: "203.0.113.7/32",
            via: None,
            link: "eth1",
        };
        assert_eq!(
            adding(destination, Some(route), host),
            Prediction::Added(Hop {
                address: destination,
                link: "eth1"
            })
        );
        for to in ["bad", "192.0.2.0/24"] {
            assert_eq!(
                adding(destination, Some(Route { to, ..route }), host),
                Prediction::Unknown
            );
        }
    }
}
