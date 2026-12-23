// SPDX-License-Identifier: MPL-2.0

//! IPv4 addresses on links: listing, adding and removing them.

use std::{io, net::Ipv4Addr};

use platform::syscall::netlink::Netlink;

use crate::rtnetlink::{
    self, Message, NLM_F_ACK, NLM_F_CREATE, NLM_F_DUMP, NLM_F_REPLACE, NLM_F_REQUEST,
};

const RTM_NEWADDR: u16 = 20;
const RTM_DELADDR: u16 = 21;
const RTM_GETADDR: u16 = 22;

/// The peer's address, which for an ordinary link is its own.
const IFA_ADDRESS: u16 = 1;
/// The address on this link.
const IFA_LOCAL: u16 = 2;
/// Who put the address there: a tag the kernel keeps but doesn't read.
const IFA_PROTO: u16 = 11;

/// Who put an address on its link. The kernel's own tags are 0 to 3; the
/// plugin tags its own above them, so it only ever takes back what it put
/// there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// The kernel, or anyone else.
    Other(u8),
    /// The network's config.
    Config,
    /// A DHCP lease.
    Dhcp,
}

impl Origin {
    fn tag(self) -> u8 {
        match self {
            Self::Other(tag) => tag,
            Self::Config => 0x40,
            Self::Dhcp => 0x41,
        }
    }

    fn from_tag(tag: u8) -> Self {
        match tag {
            0x40 => Self::Config,
            0x41 => Self::Dhcp,
            tag => Self::Other(tag),
        }
    }
}

const AF_INET: u8 = 2;

/// The fixed part of an address message, `struct ifaddrmsg`.
const IFADDRMSG: usize = 8;

/// An IPv4 address with its prefix length, on one link.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    pub link: u32,
    pub ip: Ipv4Addr,
    pub prefix: u8,
    pub origin: Origin,
}

impl Address {
    /// Whether this is `other`, wherever each came from.
    pub fn is(&self, other: &Address) -> bool {
        (self.link, self.ip, self.prefix) == (other.link, other.ip, other.prefix)
    }
}

/// Every IPv4 address on every link.
pub fn list(socket: &Netlink) -> io::Result<Vec<Address>> {
    let request = Message::new(RTM_GETADDR, NLM_F_REQUEST | NLM_F_DUMP, &ifaddrmsg(0, 0));
    rtnetlink::dump(socket, request, RTM_NEWADDR)?
        .iter()
        .map(|payload| address(payload))
        .collect()
}

/// Puts `address` on its link. Adding one that is there already is fine.
pub fn add(socket: &Netlink, address: &Address) -> io::Result<()> {
    let ip = address.ip.octets();
    let request = Message::new(
        RTM_NEWADDR,
        NLM_F_REQUEST | NLM_F_ACK | NLM_F_CREATE | NLM_F_REPLACE,
        &ifaddrmsg(address.link, address.prefix),
    )
    .attribute(IFA_LOCAL, &ip)
    .attribute(IFA_ADDRESS, &ip)
    .attribute(IFA_PROTO, &[address.origin.tag()]);
    rtnetlink::call(socket, request)
}

/// Takes `address` off its link.
pub fn remove(socket: &Netlink, address: &Address) -> io::Result<()> {
    let ip = address.ip.octets();
    let request = Message::new(
        RTM_DELADDR,
        NLM_F_REQUEST | NLM_F_ACK,
        &ifaddrmsg(address.link, address.prefix),
    )
    .attribute(IFA_LOCAL, &ip);
    rtnetlink::call(socket, request)
}

/// A `struct ifaddrmsg` for IPv4: prefix length, flags, scope, link index.
fn ifaddrmsg(link: u32, prefix: u8) -> Vec<u8> {
    let mut out = vec![AF_INET, prefix, 0, 0];
    out.extend_from_slice(&link.to_ne_bytes());
    out
}

fn address(payload: &[u8]) -> io::Result<Address> {
    let prefix = *payload
        .get(1)
        .ok_or_else(|| rtnetlink::invalid("short address"))?;
    let link = rtnetlink::u32_at(payload, 4)?;

    let mut ip = None;
    let mut origin = Origin::Other(0);
    for (kind, data) in rtnetlink::attributes(payload, IFADDRMSG)? {
        if kind == IFA_PROTO
            && let Some(&tag) = data.first()
        {
            origin = Origin::from_tag(tag);
        }
        // The local address is the link's own; prefer it to the peer's.
        if let Ok(octets) = <[u8; 4]>::try_from(data) {
            match kind {
                IFA_LOCAL => ip = Some(Ipv4Addr::from(octets)),
                IFA_ADDRESS if ip.is_none() => ip = Some(Ipv4Addr::from(octets)),
                _ => {}
            }
        }
    }

    Ok(Address {
        link,
        ip: ip.ok_or_else(|| rtnetlink::invalid("address message without an address"))?,
        prefix,
        origin,
    })
}
