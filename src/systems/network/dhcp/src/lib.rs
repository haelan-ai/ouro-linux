// SPDX-License-Identifier: MPL-2.0

//! DHCP for IPv4 (RFC 2131): building the client's messages and reading the
//! server's replies. No sockets here, so it's tested on the host.
//!
//! A client gets a lease in four messages: it broadcasts a discover, a
//! server offers an address, the client requests it, and the server
//! acknowledges. To renew, the client requests its address again.
//!
//! Every message is a fixed 236-byte header, a 4-byte magic cookie, then
//! options: each a 1-byte code, a 1-byte length and the data, ended by
//! code 255. Numbers are big-endian.

use std::net::Ipv4Addr;

/// The client's port, and the server's.
pub const CLIENT_PORT: u16 = 68;
pub const SERVER_PORT: u16 = 67;

const BOOTREQUEST: u8 = 1;
const BOOTREPLY: u8 = 2;
/// Ethernet, with 6-byte hardware addresses.
const HTYPE_ETHERNET: u8 = 1;
/// Asks the server to broadcast its reply, since the client can't receive
/// one sent to an address it doesn't have yet.
const FLAG_BROADCAST: u16 = 0x8000;
const MAGIC: [u8; 4] = [99, 130, 83, 99];
const HEADER: usize = 236;
/// The smallest message some servers accept, from BOOTP.
const MIN_LEN: usize = 300;

// Options.
const PAD: u8 = 0;
const SUBNET_MASK: u8 = 1;
const ROUTER: u8 = 3;
const DNS: u8 = 6;
const HOST_NAME: u8 = 12;
const DOMAIN_NAME: u8 = 15;
const NTP_SERVERS: u8 = 42;
const REQUESTED_ADDRESS: u8 = 50;
const LEASE_TIME: u8 = 51;
const MESSAGE_TYPE: u8 = 53;
const SERVER_ID: u8 = 54;
const PARAMETERS: u8 = 55;
const END: u8 = 255;

// Message types.
const DISCOVER: u8 = 1;
const OFFER: u8 = 2;
const REQUEST: u8 = 3;
const ACK: u8 = 5;
const NAK: u8 = 6;

/// What a server gave: an address, and what to use with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lease {
    pub address: Ipv4Addr,
    /// The subnet's prefix length, from its mask.
    pub prefix: u8,
    /// The server that gave it.
    pub server: Ipv4Addr,
    /// The first router, for the default route.
    pub router: Option<Ipv4Addr>,
    pub nameservers: Vec<Ipv4Addr>,
    /// The time servers to ask.
    pub time_servers: Vec<Ipv4Addr>,
    /// The name the server gives the client, if any.
    pub hostname: Option<String>,
    /// The DNS domain the client is in, if the server says.
    pub domain: Option<String>,
    /// How long the lease lasts.
    pub seconds: u32,
}

/// A server's reply to the client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reply {
    Offer(Lease),
    Ack(Lease),
    /// The server refuses: start over with a discover.
    Nak,
}

/// A discover, which asks every server on the link for an address. With a
/// `hostname`, the client says its name (option 12), which servers that
/// keep DNS for their leases, as most routers do, then resolve.
pub fn discover(xid: u32, mac: [u8; 6], hostname: Option<&str>) -> Vec<u8> {
    message(xid, mac, DISCOVER, &named(Vec::new(), hostname))
}

/// A request for `address` from `server`, which takes an offer or renews a
/// lease, saying `hostname` as a discover does.
pub fn request(
    xid: u32,
    mac: [u8; 6],
    address: Ipv4Addr,
    server: Ipv4Addr,
    hostname: Option<&str>,
) -> Vec<u8> {
    let options = vec![
        (REQUESTED_ADDRESS, address.octets().to_vec()),
        (SERVER_ID, server.octets().to_vec()),
    ];
    message(xid, mac, REQUEST, &named(options, hostname))
}

/// `options`, with the host name option after them when there's a name
/// that fits one (1 to 255 bytes).
fn named(mut options: Vec<(u8, Vec<u8>)>, hostname: Option<&str>) -> Vec<(u8, Vec<u8>)> {
    if let Some(name) = hostname.filter(|name| (1..=255).contains(&name.len())) {
        options.push((HOST_NAME, name.as_bytes().to_vec()));
    }
    options
}

fn message(xid: u32, mac: [u8; 6], kind: u8, options: &[(u8, Vec<u8>)]) -> Vec<u8> {
    let mut out = vec![0; HEADER];
    out[0] = BOOTREQUEST;
    out[1] = HTYPE_ETHERNET;
    out[2] = 6; // hardware address length
    out[4..8].copy_from_slice(&xid.to_be_bytes());
    out[10..12].copy_from_slice(&FLAG_BROADCAST.to_be_bytes());
    out[28..34].copy_from_slice(&mac);
    out.extend_from_slice(&MAGIC);

    out.extend_from_slice(&[MESSAGE_TYPE, 1, kind]);
    for (code, data) in options {
        out.push(*code);
        out.push(data.len() as u8);
        out.extend_from_slice(data);
    }
    out.extend_from_slice(&[
        PARAMETERS,
        7,
        SUBNET_MASK,
        ROUTER,
        DNS,
        HOST_NAME,
        DOMAIN_NAME,
        NTP_SERVERS,
        LEASE_TIME,
    ]);
    out.push(END);
    out.resize(out.len().max(MIN_LEN), PAD);
    out
}

/// Reads a server's reply to the client with `xid` and `mac`. `None` for
/// anything else: another client's reply, a request, or a malformed
/// message.
pub fn reply(bytes: &[u8], xid: u32, mac: [u8; 6]) -> Option<Reply> {
    if bytes.len() < HEADER + MAGIC.len()
        || bytes[0] != BOOTREPLY
        || bytes[4..8] != xid.to_be_bytes()
        || bytes[28..34] != mac
        || bytes[HEADER..HEADER + 4] != MAGIC
    {
        return None;
    }
    let address = Ipv4Addr::from(<[u8; 4]>::try_from(&bytes[16..20]).ok()?);

    let mut kind = None;
    let mut lease = Lease {
        address,
        prefix: 32,
        server: Ipv4Addr::UNSPECIFIED,
        router: None,
        nameservers: Vec::new(),
        time_servers: Vec::new(),
        hostname: None,
        domain: None,
        seconds: 0,
    };

    let mut options = &bytes[HEADER + 4..];
    while let Some((&code, rest)) = options.split_first() {
        match code {
            PAD => {
                options = rest;
                continue;
            }
            END => break,
            _ => {}
        }
        let (&len, rest) = rest.split_first()?;
        let data = rest.get(..len as usize)?;
        options = &rest[len as usize..];

        let addresses = || {
            data.chunks_exact(4)
                .map(|ip| Ipv4Addr::new(ip[0], ip[1], ip[2], ip[3]))
        };
        match code {
            MESSAGE_TYPE => kind = data.first().copied(),
            SUBNET_MASK => {
                lease.prefix = addresses()
                    .next()
                    .map(|mask| u32::from(mask).count_ones() as u8)?;
            }
            ROUTER => lease.router = addresses().next(),
            DNS => lease.nameservers = addresses().collect(),
            NTP_SERVERS => lease.time_servers = addresses().collect(),
            HOST_NAME => lease.hostname = name(data),
            DOMAIN_NAME => lease.domain = name(data),
            SERVER_ID => lease.server = addresses().next()?,
            LEASE_TIME => lease.seconds = u32::from_be_bytes(data.try_into().ok()?),
            _ => {}
        }
    }

    match kind? {
        OFFER => Some(Reply::Offer(lease)),
        ACK => Some(Reply::Ack(lease)),
        NAK => Some(Reply::Nak),
        _ => None,
    }
}

/// A name in an option, such as the hostname: text, which some servers
/// end with a NUL that isn't part of it.
fn name(data: &[u8]) -> Option<String> {
    let name = std::str::from_utf8(data).ok()?.trim_end_matches('\0');
    (!name.is_empty()).then(|| name.to_owned())
}

#[cfg(test)]
mod tests;
