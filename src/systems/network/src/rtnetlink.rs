// SPDX-License-Identifier: MPL-2.0

//! rtnetlink, the route family of netlink: the messages shared by links and
//! addresses.
//!
//! Every message is a 16-byte header (length, type, flags, sequence number,
//! sender), then its payload: a fixed struct for the kind of object, then
//! attributes, each a 2-byte length and a 2-byte type, then its data, padded
//! to 4 bytes. Every number is in the machine's own byte order.

use std::io;

use platform::syscall::netlink::Netlink;

// Message types.
const NLMSG_ERROR: u16 = 2;
const NLMSG_DONE: u16 = 3;

// Header flags.
pub const NLM_F_REQUEST: u16 = 0x1;
pub const NLM_F_ACK: u16 = 0x4;
/// Every object of the kind asked for, not one.
pub const NLM_F_DUMP: u16 = 0x300;
/// Create the object, or replace it if it exists.
pub const NLM_F_CREATE: u16 = 0x400;
pub const NLM_F_REPLACE: u16 = 0x100;

const HEADER: usize = 16;

/// A message being built: a header, a fixed payload, then attributes.
pub struct Message(Vec<u8>);

impl Message {
    pub fn new(kind: u16, flags: u16, fixed: &[u8]) -> Self {
        let mut out = Vec::with_capacity(HEADER + fixed.len());
        out.extend_from_slice(&0u32.to_ne_bytes()); // length, set at the end
        out.extend_from_slice(&kind.to_ne_bytes());
        out.extend_from_slice(&flags.to_ne_bytes());
        out.extend_from_slice(&1u32.to_ne_bytes()); // sequence number
        out.extend_from_slice(&0u32.to_ne_bytes()); // sender: the kernel fills it in
        out.extend_from_slice(fixed);
        Self(out)
    }

    pub fn attribute(mut self, kind: u16, data: &[u8]) -> Self {
        self.0
            .extend_from_slice(&((4 + data.len()) as u16).to_ne_bytes());
        self.0.extend_from_slice(&kind.to_ne_bytes());
        self.0.extend_from_slice(data);
        self.0.resize(align(self.0.len()), 0);
        self
    }

    fn finish(mut self) -> Vec<u8> {
        let len = self.0.len() as u32;
        self.0[0..4].copy_from_slice(&len.to_ne_bytes());
        self.0
    }
}

/// Sends a dump request and returns the payload of every message of type
/// `kind` in the answer.
pub fn dump(socket: &Netlink, request: Message, kind: u16) -> io::Result<Vec<Vec<u8>>> {
    socket.send(&request.finish())?;

    let mut found = Vec::new();
    let mut buf = vec![0; 32 << 10];
    loop {
        let len = socket.receive(&mut buf)?;
        for (got, payload) in messages(&buf[..len])? {
            match got {
                NLMSG_DONE => return Ok(found),
                NLMSG_ERROR => error(payload)?,
                got if got == kind => found.push(payload.to_vec()),
                _ => {}
            }
        }
    }
}

/// Sends a request that asks for an acknowledgment, and waits for it.
pub fn call(socket: &Netlink, request: Message) -> io::Result<()> {
    socket.send(&request.finish())?;

    let mut buf = vec![0; 4 << 10];
    let len = socket.receive(&mut buf)?;
    for (kind, payload) in messages(&buf[..len])? {
        if kind == NLMSG_ERROR {
            return error(payload);
        }
    }
    Err(invalid("no acknowledgment"))
}

/// The attributes after a payload's fixed part of `fixed` bytes: each one's
/// type and data.
pub fn attributes(payload: &[u8], fixed: usize) -> io::Result<Vec<(u16, &[u8])>> {
    let mut attrs = payload
        .get(fixed..)
        .ok_or_else(|| invalid("short message"))?;
    let mut out = Vec::new();
    while attrs.len() >= 4 {
        let len = u16::from_ne_bytes([attrs[0], attrs[1]]) as usize;
        if len < 4 || len > attrs.len() {
            return Err(invalid("bad attribute length"));
        }
        // The top bits of the type are flags, not part of it.
        let kind = u16::from_ne_bytes([attrs[2], attrs[3]]) & 0x3fff;
        out.push((kind, &attrs[4..len]));
        attrs = &attrs[align(len).min(attrs.len())..];
    }
    Ok(out)
}

/// Splits what one receive returned into messages: each one's type and
/// payload.
fn messages(mut buf: &[u8]) -> io::Result<Vec<(u16, &[u8])>> {
    let mut out = Vec::new();
    while buf.len() >= HEADER {
        let len = u32::from_ne_bytes(buf[0..4].try_into().expect("4 bytes")) as usize;
        if len < HEADER || len > buf.len() {
            return Err(invalid("bad message length"));
        }
        let kind = u16::from_ne_bytes([buf[4], buf[5]]);
        out.push((kind, &buf[HEADER..len]));
        buf = &buf[align(len).min(buf.len())..];
    }
    Ok(out)
}

/// An error message's payload: a negative errno, or 0 for an
/// acknowledgment.
fn error(payload: &[u8]) -> io::Result<()> {
    let code = payload
        .get(0..4)
        .map(|b| i32::from_ne_bytes(b.try_into().expect("4 bytes")))
        .ok_or_else(|| invalid("short error message"))?;
    match code {
        0 => Ok(()),
        code => Err(io::Error::from_raw_os_error(-code)),
    }
}

/// Netlink pads messages and attributes to 4 bytes.
fn align(len: usize) -> usize {
    (len + 3) & !3
}

pub fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what)
}

/// A native-endian number from the start of `data`.
pub fn u32_at(data: &[u8], at: usize) -> io::Result<u32> {
    data.get(at..at + 4)
        .map(|b| u32::from_ne_bytes(b.try_into().expect("4 bytes")))
        .ok_or_else(|| invalid("short field"))
}
