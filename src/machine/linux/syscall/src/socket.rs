// SPDX-License-Identifier: MPL-2.0

//! Socket options `std` doesn't offer.

use std::os::fd::AsRawFd;

use crate::{Errno, Result, raw};

const SOL_SOCKET: usize = 1;
const SO_BINDTODEVICE: usize = 25;

/// Binds `socket` to the link named `link`, such as `eth0`: it sends and
/// receives only there. With this, a socket can broadcast on a link that
/// has no address yet, as a DHCP client must.
pub fn bind_to_device(socket: &impl AsRawFd, link: &str) -> Result {
    // A link's name is at most 15 bytes; the kernel takes it without a NUL.
    if link.len() > 15 {
        return Err(Errno::INVAL);
    }

    // SAFETY: setsockopt reads `link.len()` bytes of `link`, which outlives
    // the call.
    let ret = unsafe {
        raw::syscall(
            raw::SETSOCKOPT,
            [
                socket.as_raw_fd() as usize,
                SOL_SOCKET,
                SO_BINDTODEVICE,
                link.as_ptr() as usize,
                link.len(),
                0,
            ],
        )
    };
    raw::check(ret).map(drop)
}

const SO_PEERCRED: usize = 17;
const GETSOCKOPT: usize = 209;

/// Who is at the other end of a Unix socket, as the kernel recorded when
/// it connected (`SO_PEERCRED`): their process, user and group IDs. A
/// server checks its caller with it.
pub fn peer(socket: &impl AsRawFd) -> Result<(u32, u32, u32)> {
    // struct ucred: pid, uid, gid.
    let mut credentials = [0u32; 3];
    let mut len: u32 = 12;
    // SAFETY: getsockopt writes at most `len` bytes into `credentials`,
    // which is that long, and the length into `len`.
    let ret = unsafe {
        raw::syscall(
            GETSOCKOPT,
            [
                socket.as_raw_fd() as usize,
                SOL_SOCKET,
                SO_PEERCRED,
                credentials.as_mut_ptr() as usize,
                &mut len as *mut u32 as usize,
                0,
            ],
        )
    };
    raw::check(ret)?;
    Ok((credentials[0], credentials[1], credentials[2]))
}

const IPPROTO_IP: usize = 0;
const IP_MULTICAST_IF: usize = 32;

/// Sends `socket`'s multicast out of the link that has `address`
/// (`IP_MULTICAST_IF`), rather than the default route's: a node on several
/// links answers each on its own.
pub fn multicast_interface(socket: &impl AsRawFd, address: std::net::Ipv4Addr) -> Result {
    // struct in_addr: the address in network order, as its octets are.
    let address = address.octets();
    // SAFETY: setsockopt reads the 4 bytes of `address`, which outlives the
    // call.
    let ret = unsafe {
        raw::syscall(
            raw::SETSOCKOPT,
            [
                socket.as_raw_fd() as usize,
                IPPROTO_IP,
                IP_MULTICAST_IF,
                address.as_ptr() as usize,
                address.len(),
                0,
            ],
        )
    };
    raw::check(ret).map(drop)
}
