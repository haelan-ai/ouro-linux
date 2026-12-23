// SPDX-License-Identifier: MPL-2.0

//! IPv4 neighbors in the kernel's table, ARP's: what the node knows of a
//! host on one of its links, and asking the kernel to find out again.
//!
//! The kernel keeps each neighbor in a state: `reachable` when it answered
//! lately, `stale` when it did once and hasn't been asked since,
//! `incomplete` while it's being asked for the first time, `failed` when
//! it didn't answer. Asking again goes through the kernel, which sends
//! ARP's own requests and nothing else: a known neighbor is set to
//! `probe`, so the kernel asks it directly at once; an unknown or failed
//! one is marked used, so the kernel resolves it as it would for traffic.

use std::{
    io,
    net::Ipv4Addr,
    thread,
    time::{Duration, Instant},
};

use platform::syscall::netlink::Netlink;

use crate::rtnetlink::{
    self, Message, NLM_F_ACK, NLM_F_CREATE, NLM_F_DUMP, NLM_F_REPLACE, NLM_F_REQUEST,
};

const RTM_NEWNEIGH: u16 = 28;
const RTM_GETNEIGH: u16 = 30;

const NDA_DST: u16 = 1;
const NDA_LLADDR: u16 = 2;

const AF_INET: u8 = 2;
/// The fixed part of a neighbor message, `struct ndmsg`.
const NDMSG: usize = 12;

// Neighbor states, `NUD_*`.
const INCOMPLETE: u16 = 0x01;
const REACHABLE: u16 = 0x02;
const STALE: u16 = 0x04;
const DELAY: u16 = 0x08;
const PROBE: u16 = 0x10;
const FAILED: u16 = 0x20;
const NOARP: u16 = 0x40;
const PERMANENT: u16 = 0x80;
/// The states with a hardware address the kernel holds as good.
const VALID: u16 = PERMANENT | NOARP | REACHABLE | PROBE | STALE | DELAY;
/// Marks a neighbor as used by traffic: the kernel resolves it.
const NTF_USE: u8 = 0x01;

/// How long a neighbor has to answer: ARP's three requests a second apart,
/// and a little more.
const ANSWER: Duration = Duration::from_millis(3_500);
const POLL: Duration = Duration::from_millis(100);

/// One entry in the table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Neighbor {
    pub ip: Ipv4Addr,
    pub link: u32,
    pub state: u16,
    /// Its hardware address, as the kernel last heard it.
    pub lladdr: Option<Vec<u8>>,
}

impl Neighbor {
    /// Its state in the kernel's word, as `ip neigh` prints it.
    pub fn state_name(&self) -> &'static str {
        state_name(self.state)
    }

    /// Its hardware address, as `aa:bb:cc:dd:ee:ff`.
    pub fn lladdr_text(&self) -> Option<String> {
        self.lladdr.as_ref().map(|bytes| {
            bytes
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<Vec<_>>()
                .join(":")
        })
    }
}

/// A state's name, as `ip neigh` prints it.
pub fn state_name(state: u16) -> &'static str {
    match state {
        0 => "none",
        INCOMPLETE => "incomplete",
        REACHABLE => "reachable",
        STALE => "stale",
        DELAY => "delay",
        PROBE => "probe",
        FAILED => "failed",
        NOARP => "noarp",
        PERMANENT => "permanent",
        _ => "unknown",
    }
}

/// What the kernel holds of `ip` on link `link`, if anything; sends
/// nothing.
pub fn find(socket: &Netlink, ip: Ipv4Addr, link: u32) -> io::Result<Option<Neighbor>> {
    let request = Message::new(RTM_GETNEIGH, NLM_F_REQUEST | NLM_F_DUMP, &ndmsg(0, 0, 0));
    for payload in rtnetlink::dump(socket, request, RTM_NEWNEIGH)? {
        if let Some(neighbor) = neighbor(&payload)?
            && neighbor.ip == ip
            && neighbor.link == link
        {
            return Ok(Some(neighbor));
        }
    }
    Ok(None)
}

/// Asks the kernel to find `ip` on link `link` again, now, and waits for
/// its answer: what it held before, and what it holds after, `reachable`
/// or `failed`, or whatever it holds when the wait ends. A neighbor the
/// kernel never asks, `permanent` or `noarp`, is left as it is.
pub fn probe(
    socket: &Netlink,
    ip: Ipv4Addr,
    link: u32,
) -> io::Result<(Option<Neighbor>, Option<Neighbor>, Duration)> {
    let before = find(socket, ip, link)?;
    let started = Instant::now();
    let held = before.as_ref().map_or(0, |neighbor| neighbor.state);
    if held & (PERMANENT | NOARP) != 0 {
        return Ok((before.clone(), before, started.elapsed()));
    }
    let request = if held & VALID != 0 {
        // Known: the kernel asks it directly, by the address it holds.
        Message::new(
            RTM_NEWNEIGH,
            NLM_F_REQUEST | NLM_F_ACK | NLM_F_REPLACE,
            &ndmsg(link, PROBE, 0),
        )
    } else {
        // Unknown, being asked, or failed: resolved as for traffic.
        Message::new(
            RTM_NEWNEIGH,
            NLM_F_REQUEST | NLM_F_ACK | NLM_F_CREATE | NLM_F_REPLACE,
            &ndmsg(link, 0, NTF_USE),
        )
    }
    .attribute(NDA_DST, &ip.octets());
    rtnetlink::call(socket, request)?;
    loop {
        thread::sleep(POLL);
        let now = find(socket, ip, link)?;
        let settled = now
            .as_ref()
            .is_some_and(|neighbor| neighbor.state & (REACHABLE | FAILED) != 0);
        if settled || started.elapsed() >= ANSWER {
            return Ok((before, now, started.elapsed()));
        }
    }
}

/// A `struct ndmsg` for IPv4: family, padding, the link, the state, flags,
/// and the type, which the kernel ignores here.
fn ndmsg(link: u32, state: u16, flags: u8) -> Vec<u8> {
    let mut out = vec![AF_INET, 0, 0, 0];
    out.extend_from_slice(&link.to_ne_bytes());
    out.extend_from_slice(&state.to_ne_bytes());
    out.push(flags);
    out.push(0);
    out
}

/// The neighbor in an `RTM_NEWNEIGH` payload, if it is an IPv4 one.
fn neighbor(payload: &[u8]) -> io::Result<Option<Neighbor>> {
    if payload.len() < NDMSG {
        return Err(rtnetlink::invalid("short neighbor message"));
    }
    if payload[0] != AF_INET {
        return Ok(None);
    }
    let link = rtnetlink::u32_at(payload, 4)?;
    let state = u16::from_ne_bytes([payload[8], payload[9]]);
    let mut ip = None;
    let mut lladdr = None;
    for (attr, data) in rtnetlink::attributes(payload, NDMSG)? {
        match attr {
            NDA_DST => ip = <[u8; 4]>::try_from(data).ok().map(Ipv4Addr::from),
            NDA_LLADDR if !data.is_empty() => lladdr = Some(data.to_vec()),
            _ => {}
        }
    }
    Ok(ip.map(|ip| Neighbor {
        ip,
        link,
        state,
        lladdr,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_neighbor_message_is_read_as_the_kernel_sends_it() {
        let mut payload = ndmsg(3, STALE, 0);
        payload.extend_from_slice(&8u16.to_ne_bytes());
        payload.extend_from_slice(&NDA_DST.to_ne_bytes());
        payload.extend_from_slice(&[192, 168, 1, 1]);
        payload.extend_from_slice(&10u16.to_ne_bytes());
        payload.extend_from_slice(&NDA_LLADDR.to_ne_bytes());
        payload.extend_from_slice(&[0x52, 0x54, 0, 0x12, 0x34, 0x56, 0, 0]);
        let found = neighbor(&payload).unwrap().unwrap();
        assert_eq!(found.ip, Ipv4Addr::new(192, 168, 1, 1));
        assert_eq!(found.link, 3);
        assert_eq!(found.state_name(), "stale");
        assert_eq!(found.lladdr_text().as_deref(), Some("52:54:00:12:34:56"));
    }
}
