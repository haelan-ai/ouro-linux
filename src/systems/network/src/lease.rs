// SPDX-License-Identifier: MPL-2.0

//! DHCP clients: one thread per link that asks for DHCP, which gets a lease
//! and keeps it renewed. The controller reads the leases on each run and
//! applies them like any other address, route and name servers.

use std::{
    collections::BTreeMap,
    io,
    net::{Ipv4Addr, UdpSocket},
    process,
    sync::{
        Arc, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use controller::Trigger;
use dhcp::{Lease, Reply};

/// How long to wait for each reply, and how many times to ask.
const REPLY_TIMEOUT: Duration = Duration::from_secs(2);
const ATTEMPTS: u32 = 3;

/// The wait before asking again after a failure; it doubles up to the max.
const RETRY_DELAY: Duration = Duration::from_secs(1);
const RETRY_DELAY_MAX: Duration = Duration::from_secs(60);

/// The shortest wait before renewing, whatever the lease says.
const RENEW_MIN: Duration = Duration::from_secs(10);

/// The leases held, by link name, each with the number of the client that
/// holds it.
type Held = Arc<Mutex<BTreeMap<String, (u64, Lease)>>>;

/// The DHCP clients, and the leases they hold, by link name.
#[derive(Default)]
pub struct Leases {
    leases: Held,
    /// The links that have a client running, each with the flag that stops
    /// it. A client stopped, then wanted again, is a new client: the old
    /// one finishes on its own, and never touches the new one's lease.
    running: BTreeMap<String, Arc<AtomicBool>>,
    trigger: Option<Trigger>,
    /// The hostname every client says to its server, when the Hostname
    /// document asks to announce it.
    hostname: Arc<Mutex<Option<String>>>,
}

/// Numbers each client, so one only ever drops its own lease.
static CLIENTS: AtomicU64 = AtomicU64::new(0);

/// One client sends and receives at a time: every client binds the DHCP
/// client port, and two sockets can't both hold it.
static PORT: Mutex<()> = Mutex::new(());

impl Leases {
    /// Where clients wake the controller when a lease changes.
    pub fn set_trigger(&mut self, trigger: Trigger) {
        self.trigger = Some(trigger);
    }

    /// The hostname each client says from its next message on, or none.
    pub fn announce(&mut self, hostname: Option<String>) {
        *lock(&self.hostname) = hostname;
    }

    /// Runs a client on each of `links`, by name and hardware address, and
    /// stops the clients on any other link, dropping their leases.
    pub fn want(&mut self, links: &[(String, [u8; 6])]) {
        self.running.retain(|name, stop| {
            let wanted = links.iter().any(|(link, _)| link == name);
            if !wanted {
                stop.store(true, Ordering::Relaxed);
            }
            wanted
        });

        for (name, mac) in links {
            if self.running.contains_key(name) {
                continue;
            }
            let stop = Arc::new(AtomicBool::new(false));
            self.running.insert(name.clone(), Arc::clone(&stop));
            let client = Client {
                number: CLIENTS.fetch_add(1, Ordering::Relaxed),
                link: name.clone(),
                mac: *mac,
                leases: Arc::clone(&self.leases),
                stop,
                trigger: self.trigger.clone(),
                hostname: Arc::clone(&self.hostname),
            };
            thread::spawn(move || client.run());
        }
    }

    /// The leases held now, by link name.
    pub fn current(&self) -> BTreeMap<String, Lease> {
        lock(&self.leases)
            .iter()
            .map(|(link, (_, lease))| (link.clone(), lease.clone()))
            .collect()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The client for one link.
struct Client {
    number: u64,
    link: String,
    mac: [u8; 6],
    leases: Held,
    stop: Arc<AtomicBool>,
    trigger: Option<Trigger>,
    hostname: Arc<Mutex<Option<String>>>,
}

impl Client {
    /// Gets a lease, then renews it at half its time, until the link no
    /// longer wants DHCP.
    fn run(self) {
        let mut delay = RETRY_DELAY;
        // When the lease held runs out, unless it is renewed first.
        let mut expires = None;
        while self.is_wanted() {
            let held = lock(&self.leases)
                .get(&self.link)
                .map(|(_, lease)| lease.clone());
            let wait = match self.acquire(held.as_ref()) {
                Ok(lease) => {
                    if held.as_ref() != Some(&lease) {
                        println!(
                            "network: {} leased {}/{} from {}",
                            self.link, lease.address, lease.prefix, lease.server
                        );
                    }
                    let renew = Duration::from_secs(u64::from(lease.seconds / 2)).max(RENEW_MIN);
                    expires = Some(Instant::now() + Duration::from_secs(u64::from(lease.seconds)));
                    lock(&self.leases).insert(self.link.clone(), (self.number, lease));
                    self.wake();
                    delay = RETRY_DELAY;
                    renew
                }
                Err(err) => {
                    println!(
                        "network: DHCP on {} failed: {err}; trying again in {} s",
                        self.link,
                        delay.as_secs()
                    );
                    let wait = delay;
                    delay = (delay * 2).min(RETRY_DELAY_MAX);
                    wait
                }
            };
            // A lease that runs out before it is renewed ends: the
            // controller takes its address and route back out.
            if let Some(end) = expires {
                let now = Instant::now();
                if now >= end {
                    self.end("ran out");
                    expires = None;
                } else {
                    self.sleep(wait.min(end - now));
                    continue;
                }
            }
            self.sleep(wait);
        }

        self.end("is no longer wanted");
    }

    /// Drops the lease held, if any, saying why.
    fn end(&self, why: &str) {
        let mut leases = lock(&self.leases);
        let mine = leases
            .get(&self.link)
            .is_some_and(|(number, _)| *number == self.number);
        if mine {
            leases.remove(&self.link);
            drop(leases);
            println!("network: {}'s lease {why}", self.link);
            self.wake();
        }
    }

    fn is_wanted(&self) -> bool {
        !self.stop.load(Ordering::Relaxed)
    }

    fn wake(&self) {
        if let Some(trigger) = &self.trigger {
            trigger.pull();
        }
    }

    /// Sleeps up to `wait`, a second at a time, so a client no longer
    /// wanted stops soon.
    fn sleep(&self, wait: Duration) {
        let until = Instant::now() + wait;
        while self.is_wanted() && Instant::now() < until {
            thread::sleep(Duration::from_secs(1).min(until - Instant::now()));
        }
    }

    /// Renews `held` if there is one; otherwise, or if the server refuses,
    /// gets a new lease.
    fn acquire(&self, held: Option<&Lease>) -> io::Result<Lease> {
        let _port = lock(&PORT);
        let socket = self.socket()?;

        if let Some(held) = held {
            match self.ask(&socket, held.address, held.server)? {
                Some(lease) => return Ok(lease),
                // The address is no longer the node's to use.
                None => self.end("was refused renewal by its server"),
            }
        }

        let xid = xid();
        let offer = (0..ATTEMPTS)
            .find_map(|_| {
                let hostname = lock(&self.hostname).clone();
                send(&socket, &dhcp::discover(xid, self.mac, hostname.as_deref())).ok()?;
                match self.receive(&socket, xid) {
                    Ok(Some(Reply::Offer(offer))) => Some(offer),
                    _ => None,
                }
            })
            .ok_or_else(|| {
                io::Error::new(io::ErrorKind::TimedOut, "no server offered an address")
            })?;

        self.ask(&socket, offer.address, offer.server)?
            .ok_or_else(|| io::Error::other("the server refused its own offer"))
    }

    /// Requests `address` from `server`. `None` if the server refuses.
    fn ask(
        &self,
        socket: &UdpSocket,
        address: Ipv4Addr,
        server: Ipv4Addr,
    ) -> io::Result<Option<Lease>> {
        let xid = xid();
        for _ in 0..ATTEMPTS {
            let hostname = lock(&self.hostname).clone();
            let request = dhcp::request(xid, self.mac, address, server, hostname.as_deref());
            send(socket, &request)?;
            match self.receive(socket, xid)? {
                Some(Reply::Ack(lease)) => return Ok(Some(lease)),
                Some(Reply::Nak) => return Ok(None),
                Some(Reply::Offer(_)) | None => {}
            }
        }
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "no server answered the request",
        ))
    }

    /// The next reply for `xid` within the timeout, or `None`.
    fn receive(&self, socket: &UdpSocket, xid: u32) -> io::Result<Option<Reply>> {
        receive(socket, xid, self.mac)
    }

    /// A socket on the client port, bound to this link, that may broadcast:
    /// before it has an address, the link has no route to anywhere else.
    fn socket(&self) -> io::Result<UdpSocket> {
        socket(&self.link)
    }
}

/// What a DHCP server on `link` would offer the node, whose address there
/// is `mac`, without taking it: a discover and its offer, and no request,
/// so nothing about the node changes. `None` if no server offers.
pub fn offer(link: &str, mac: [u8; 6]) -> io::Result<Option<Lease>> {
    let _port = lock(&PORT);
    let socket = socket(link)?;
    let xid = xid();
    for _ in 0..ATTEMPTS {
        // A probe says no name: it takes nothing from the server.
        send(&socket, &dhcp::discover(xid, mac, None))?;
        if let Some(Reply::Offer(offer)) = receive(&socket, xid, mac)? {
            return Ok(Some(offer));
        }
    }
    Ok(None)
}

/// The next reply for `xid` and `mac` within the timeout, or `None`.
fn receive(socket: &UdpSocket, xid: u32, mac: [u8; 6]) -> io::Result<Option<Reply>> {
    let deadline = Instant::now() + REPLY_TIMEOUT;
    let mut buf = [0; 1500];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        socket.set_read_timeout(Some(left))?;
        match socket.recv(&mut buf) {
            Ok(len) => {
                if let Some(reply) = dhcp::reply(&buf[..len], xid, mac) {
                    return Ok(Some(reply));
                }
            }
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Ok(None);
            }
            Err(err) => return Err(err),
        }
    }
}

/// A socket on the client port, bound to `link`, that may broadcast:
/// before it has an address, the link has no route to anywhere else.
fn socket(link: &str) -> io::Result<UdpSocket> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, dhcp::CLIENT_PORT))?;
    socket.set_broadcast(true)?;
    platform::syscall::socket::bind_to_device(&socket, link)?;
    Ok(socket)
}

fn send(socket: &UdpSocket, message: &[u8]) -> io::Result<()> {
    socket
        .send_to(message, (Ipv4Addr::BROADCAST, dhcp::SERVER_PORT))
        .map(drop)
}

/// A transaction ID: only has to differ from the last few, so the time and
/// the process ID will do.
fn xid() -> u32 {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.subsec_nanos());
    nanos ^ process::id().rotate_left(16)
}
