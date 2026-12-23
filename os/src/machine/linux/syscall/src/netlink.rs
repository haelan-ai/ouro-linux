// SPDX-License-Identifier: MPL-2.0

//! Netlink: the kernel's message interface for network setup.
//!
//! This module only opens the socket and moves bytes. Building and reading
//! the messages is safe code, and belongs to whoever speaks the protocol.

use std::{
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    ptr,
};

use crate::{Result, raw};

const AF_NETLINK: usize = 16;
const SOCK_RAW: usize = 3;
const SOCK_CLOEXEC: usize = 0o2_000_000;
/// The netlink family for links, addresses and routes.
const NETLINK_ROUTE: usize = 0;
/// The netlink family for the kernel's device events (uevents).
const NETLINK_KOBJECT_UEVENT: usize = 15;
/// The netlink family for kernel connectors, such as process events.
const NETLINK_CONNECTOR: usize = 11;

/// Route-family notification groups.
pub const LINK_EVENTS: u32 = 0x1;
pub const IPV4_ADDRESS_EVENTS: u32 = 0x10;
pub const IPV4_ROUTE_EVENTS: u32 = 0x40;

/// The kernel's `struct sockaddr_nl`. A PID of 0 means the kernel.
#[repr(C)]
struct Address {
    family: u16,
    pad: u16,
    pid: u32,
    groups: u32,
}

const KERNEL: Address = Address {
    family: AF_NETLINK as u16,
    pad: 0,
    pid: 0,
    groups: 0,
};

/// A netlink socket, closed when dropped.
pub struct Netlink(OwnedFd);

impl Netlink {
    /// Opens a route-family socket for requests.
    pub fn route() -> Result<Self> {
        Self::open(NETLINK_ROUTE, 0)
    }

    /// Opens a route-family socket that receives the kernel's
    /// notifications in `groups`, such as [`LINK_EVENTS`].
    pub fn route_events(groups: u32) -> Result<Self> {
        Self::open(NETLINK_ROUTE, groups)
    }

    /// Opens a socket that receives the kernel's device events, each a
    /// `<action>@<path>` line, then `KEY=VALUE` fields, all NUL-separated.
    pub fn uevents() -> Result<Self> {
        Self::open(NETLINK_KOBJECT_UEVENT, 1)
    }

    /// Opens a connector-family socket subscribed to the connector `index`,
    /// such as 1 for process events. Some connectors also need asking:
    /// process events start once a listen message is sent.
    pub fn connector(index: u32) -> Result<Self> {
        Self::open(NETLINK_CONNECTOR, index)
    }

    /// Opens a socket of netlink `family`, subscribed to `groups`. The
    /// kernel picks its address.
    fn open(family: usize, groups: u32) -> Result<Self> {
        // SAFETY: socket takes plain integers; no pointers.
        let ret = unsafe {
            raw::syscall(
                raw::SOCKET,
                [AF_NETLINK, SOCK_RAW | SOCK_CLOEXEC, family, 0, 0, 0],
            )
        };
        let fd = raw::check(ret)? as i32;
        // SAFETY: the kernel just returned this descriptor, and nothing else
        // owns it.
        let socket = Self(unsafe { OwnedFd::from_raw_fd(fd) });

        let local = Address { groups, ..KERNEL };
        // SAFETY: bind reads one sockaddr_nl of the size given, which
        // outlives the call.
        let ret = unsafe {
            raw::syscall(
                raw::BIND,
                [
                    socket.fd(),
                    ptr::from_ref(&local) as usize,
                    size_of::<Address>(),
                    0,
                    0,
                    0,
                ],
            )
        };
        raw::check(ret)?;
        Ok(socket)
    }

    /// Sends one message, or several packed together, to the kernel.
    pub fn send(&self, message: &[u8]) -> Result<()> {
        // SAFETY: sendto reads `message` and one sockaddr_nl, both of which
        // outlive the call.
        let ret = unsafe {
            raw::syscall(
                raw::SENDTO,
                [
                    self.fd(),
                    message.as_ptr() as usize,
                    message.len(),
                    0,
                    ptr::from_ref(&KERNEL) as usize,
                    size_of::<Address>(),
                ],
            )
        };
        raw::check(ret).map(drop)
    }

    /// Receives what the kernel sent next, which may hold several messages,
    /// and returns how many bytes of `buf` it filled.
    pub fn receive(&self, buf: &mut [u8]) -> Result<usize> {
        // SAFETY: recvfrom writes at most `buf.len()` bytes into `buf`, and
        // there is no address to fill in.
        let ret = unsafe {
            raw::syscall(
                raw::RECVFROM,
                [self.fd(), buf.as_mut_ptr() as usize, buf.len(), 0, 0, 0],
            )
        };
        raw::check(ret)
    }

    fn fd(&self) -> usize {
        self.0.as_raw_fd() as usize
    }
}
