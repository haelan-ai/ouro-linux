// SPDX-License-Identifier: MPL-2.0

//! Links: listing them, and bringing one up or down.

use std::io;

use platform::syscall::netlink::Netlink;

use crate::rtnetlink::{self, Message, NLM_F_ACK, NLM_F_DUMP, NLM_F_REQUEST};

const RTM_NEWLINK: u16 = 16;
const RTM_GETLINK: u16 = 18;
const RTM_SETLINK: u16 = 19;

const IFLA_ADDRESS: u16 = 1;
const IFLA_IFNAME: u16 = 3;
const IFLA_MTU: u16 = 4;
const IFLA_CARRIER: u16 = 33;
const IFLA_STATS64: u16 = 23;

const IFF_UP: u32 = 0x1;

/// The fixed part of a link message, `struct ifinfomsg`.
const IFINFOMSG: usize = 16;

/// One link, as the kernel reports it.
#[derive(Debug, PartialEq, Eq)]
pub struct Link {
    pub index: u32,
    pub name: String,
    /// The hardware address, empty for links without one.
    pub mac: Vec<u8>,
    pub mtu: u32,
    /// Whether the link is administratively up.
    pub up: bool,
    /// Whether there is a signal on the line.
    pub carrier: bool,
    /// The kernel's rtnl_link_stats64, from the same RTM_GETLINK reply.
    pub statistics: Vec<u8>,
}

/// Every link the kernel has.
pub fn list(socket: &Netlink) -> io::Result<Vec<Link>> {
    let request = Message::new(RTM_GETLINK, NLM_F_REQUEST | NLM_F_DUMP, &ifinfomsg(0, 0, 0));
    rtnetlink::dump(socket, request, RTM_NEWLINK)?
        .iter()
        .map(|payload| link(payload))
        .collect()
}

/// Brings the link with `index` up or down.
pub fn set_up(socket: &Netlink, index: u32, up: bool) -> io::Result<()> {
    let flags = if up { IFF_UP } else { 0 };
    let request = Message::new(
        RTM_SETLINK,
        NLM_F_REQUEST | NLM_F_ACK,
        &ifinfomsg(index, flags, IFF_UP),
    );
    rtnetlink::call(socket, request)
}

/// Sets the MTU, the largest packet the link sends, of the link with
/// `index`.
pub fn set_mtu(socket: &Netlink, index: u32, mtu: u32) -> io::Result<()> {
    let request = Message::new(
        RTM_SETLINK,
        NLM_F_REQUEST | NLM_F_ACK,
        &ifinfomsg(index, 0, 0),
    )
    .attribute(IFLA_MTU, &mtu.to_ne_bytes());
    rtnetlink::call(socket, request)
}

/// A `struct ifinfomsg`: the link `index` (0 for all), and `flags`, of
/// which only the bits in `change` are applied.
fn ifinfomsg(index: u32, flags: u32, change: u32) -> Vec<u8> {
    let mut out = vec![0, 0, 0, 0]; // family, padding, device type
    out.extend_from_slice(&index.to_ne_bytes());
    out.extend_from_slice(&flags.to_ne_bytes());
    out.extend_from_slice(&change.to_ne_bytes());
    out
}

fn link(payload: &[u8]) -> io::Result<Link> {
    let flags = rtnetlink::u32_at(payload, 8)?;
    let mut link = Link {
        index: rtnetlink::u32_at(payload, 4)?,
        name: String::new(),
        mac: Vec::new(),
        mtu: 0,
        up: flags & IFF_UP != 0,
        carrier: false,
        statistics: Vec::new(),
    };

    for (kind, data) in rtnetlink::attributes(payload, IFINFOMSG)? {
        match kind {
            IFLA_IFNAME => {
                let name = data.split(|&b| b == 0).next().unwrap_or_default();
                link.name = String::from_utf8_lossy(name).into_owned();
            }
            IFLA_ADDRESS => link.mac = data.to_vec(),
            IFLA_STATS64 => link.statistics = data.to_vec(),
            IFLA_MTU => link.mtu = rtnetlink::u32_at(data, 0)?,
            IFLA_CARRIER => link.carrier = data.first().is_some_and(|&b| b != 0),
            _ => {}
        }
    }

    Ok(link)
}
