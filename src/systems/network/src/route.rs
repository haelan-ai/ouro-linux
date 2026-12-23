// SPDX-License-Identifier: MPL-2.0

//! IPv4 routes in the kernel's main table: listing, adding and removing
//! them.

use std::{io, net::Ipv4Addr};

use platform::syscall::netlink::Netlink;

use crate::rtnetlink::{
    self, Message, NLM_F_ACK, NLM_F_CREATE, NLM_F_DUMP, NLM_F_REPLACE, NLM_F_REQUEST,
};

const RTM_NEWROUTE: u16 = 24;
const RTM_DELROUTE: u16 = 25;
const RTM_GETROUTE: u16 = 26;

const RTA_DST: u16 = 1;
const RTA_OIF: u16 = 4;
const RTA_GATEWAY: u16 = 5;
const RTA_TABLE: u16 = 15;

const AF_INET: u8 = 2;
/// The table ordinary routes live in. The kernel keeps its own routes for
/// local and broadcast addresses in another, which this leaves alone.
const RT_TABLE_MAIN: u8 = 254;
/// Who added a route, in the kernel's own terms: an administrator, here
/// the network's config, or a DHCP client.
pub const RTPROT_STATIC: u8 = 4;
pub const RTPROT_DHCP: u8 = 16;
const RT_SCOPE_UNIVERSE: u8 = 0;
/// Destinations reached directly on the link, with no gateway.
const RT_SCOPE_LINK: u8 = 253;
/// A route to real hosts, as opposed to, say, a blackhole.
const RTN_UNICAST: u8 = 1;

/// The fixed part of a route message, `struct rtmsg`.
const RTMSG: usize = 12;

/// An IPv4 route: where it goes, and how.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    /// The destination network; `0.0.0.0/0` for the default route.
    pub destination: Ipv4Addr,
    pub prefix: u8,
    /// The router to send through, or none for a destination on the link.
    pub gateway: Option<Ipv4Addr>,
    /// The link's index. 0 in a route to add means the kernel picks it from
    /// the gateway.
    pub link: u32,
    /// Who added it: `RTPROT_STATIC` for config, `RTPROT_DHCP` for a lease.
    pub protocol: u8,
}

impl Route {
    /// Whether this route, as the kernel lists it, is `wanted`. A wanted
    /// route with a gateway leaves the link to the kernel.
    pub fn is(&self, wanted: &Route) -> bool {
        self.destination == wanted.destination
            && self.prefix == wanted.prefix
            && self.gateway == wanted.gateway
            && (wanted.link == 0 || self.link == wanted.link)
    }
}

/// Every unicast route in the main table.
pub fn list(socket: &Netlink) -> io::Result<Vec<Route>> {
    let request = Message::new(RTM_GETROUTE, NLM_F_REQUEST | NLM_F_DUMP, &rtmsg(0, 0, 0, 0));
    let mut routes = Vec::new();
    for payload in rtnetlink::dump(socket, request, RTM_NEWROUTE)? {
        if let Some(route) = route(&payload)? {
            routes.push(route);
        }
    }
    Ok(routes)
}

/// Adds `route` to the main table. Adding one that is there already is
/// fine.
pub fn add(socket: &Netlink, route: &Route) -> io::Result<()> {
    let scope = if route.gateway.is_some() {
        RT_SCOPE_UNIVERSE
    } else {
        RT_SCOPE_LINK
    };
    let request = Message::new(
        RTM_NEWROUTE,
        NLM_F_REQUEST | NLM_F_ACK | NLM_F_CREATE | NLM_F_REPLACE,
        &rtmsg(route.prefix, route.protocol, scope, RTN_UNICAST),
    );
    rtnetlink::call(socket, attributes(request, route))
}

/// Takes `route` out of the main table.
pub fn remove(socket: &Netlink, route: &Route) -> io::Result<()> {
    let request = Message::new(
        RTM_DELROUTE,
        NLM_F_REQUEST | NLM_F_ACK,
        &rtmsg(route.prefix, 0, 0, RTN_UNICAST),
    );
    rtnetlink::call(socket, attributes(request, route))
}

fn attributes(mut request: Message, route: &Route) -> Message {
    if route.prefix > 0 {
        request = request.attribute(RTA_DST, &route.destination.octets());
    }
    if let Some(gateway) = route.gateway {
        request = request.attribute(RTA_GATEWAY, &gateway.octets());
    }
    if route.link != 0 {
        request = request.attribute(RTA_OIF, &route.link.to_ne_bytes());
    }
    request
}

/// A `struct rtmsg` for IPv4 in the main table.
fn rtmsg(prefix: u8, protocol: u8, scope: u8, kind: u8) -> Vec<u8> {
    // family, destination and source lengths, TOS, table, protocol, scope,
    // type, then 4 bytes of flags.
    let mut out = vec![AF_INET, prefix, 0, 0, RT_TABLE_MAIN, protocol, scope, kind];
    out.extend_from_slice(&0u32.to_ne_bytes());
    out
}

/// The route in an `RTM_NEWROUTE` payload, if it is a unicast route in the
/// main table.
fn route(payload: &[u8]) -> io::Result<Option<Route>> {
    if payload.len() < RTMSG {
        return Err(rtnetlink::invalid("short route message"));
    }
    let (prefix, mut table, protocol, kind) =
        (payload[1], u32::from(payload[4]), payload[5], payload[7]);

    let mut route = Route {
        destination: Ipv4Addr::UNSPECIFIED,
        prefix,
        gateway: None,
        link: 0,
        protocol,
    };
    for (attr, data) in rtnetlink::attributes(payload, RTMSG)? {
        let ip = <[u8; 4]>::try_from(data).ok().map(Ipv4Addr::from);
        match attr {
            RTA_DST => route.destination = ip.unwrap_or(Ipv4Addr::UNSPECIFIED),
            RTA_GATEWAY => route.gateway = ip,
            RTA_OIF => route.link = rtnetlink::u32_at(data, 0)?,
            // Tables past 255 only fit here.
            RTA_TABLE => table = rtnetlink::u32_at(data, 0)?,
            _ => {}
        }
    }

    let main = table == u32::from(RT_TABLE_MAIN);
    Ok((main && kind == RTN_UNICAST).then_some(route))
}
