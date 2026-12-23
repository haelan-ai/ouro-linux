// SPDX-License-Identifier: MPL-2.0

//! The node's multicast DNS responder: the one program on the node that
//! holds mDNS's port, 5353. It answers for the node's hostname as
//! `<hostname>.local` when the Hostname document asks to announce it, and
//! for each service a Service document names; it announces them when they
//! or the node's addresses change, as RFC 6762 has a host do; and it asks
//! for the other services of each type it announces, and keeps what it
//! hears until its time to live runs out, for the controller to publish.
//! What it answers and hears is `network::announce`'s; this thread only
//! sends and receives.

use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    net::{Ipv4Addr, SocketAddr, UdpSocket},
    sync::{Arc, Mutex, MutexGuard},
    thread,
    time::{Duration, Instant, SystemTime},
};

use controller::Trigger;
use mdns::{Found, GROUP, PORT};
use network::announce::{self, Own, Send};

/// How long a receive waits, so changes are picked up between queries.
const TICK: Duration = Duration::from_secs(1);
/// An announcement is made twice, a second apart, as RFC 6762 asks.
const AGAIN: Duration = Duration::from_secs(1);
/// How often to ask for others' services, once the first answers are in.
const BROWSE: Duration = Duration::from_secs(60);
/// How long to wait before trying the port again when it can't be bound.
const RETRY: Duration = Duration::from_secs(10);

/// A service heard on the network: what it is, and when, in UTC, it was
/// last heard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Heard {
    pub found: Found,
    pub at: String,
}

/// What the controller and the responder's thread share.
#[derive(Default)]
struct Shared {
    own: Own,
    /// What was heard, by `<instance>.<type>`, each with when it expires.
    heard: BTreeMap<String, (Heard, Instant)>,
    trigger: Option<Trigger>,
}

/// What the controller hands the responder, and the thread it runs on.
#[derive(Default)]
pub struct Responder {
    shared: Arc<Mutex<Shared>>,
    running: bool,
}

impl Responder {
    /// Where the responder wakes the controller when what it heard changes.
    pub fn set_trigger(&mut self, trigger: Trigger) {
        lock(&self.shared).trigger = Some(trigger);
    }

    /// Answers for `own` from now on. The thread starts the first time
    /// there's a name to announce, and runs from then on, so a name turned
    /// off is announced gone.
    pub fn set(&mut self, own: Own) {
        let named = own.hostname.is_some();
        lock(&self.shared).own = own;
        if named && !self.running {
            self.running = true;
            let shared = Arc::clone(&self.shared);
            thread::spawn(move || run(&shared));
        }
    }

    /// The services heard and not yet expired, by `<instance>.<type>`.
    pub fn heard(&self) -> BTreeMap<String, Heard> {
        let now = Instant::now();
        lock(&self.shared)
            .heard
            .iter()
            .filter(|(_, (_, until))| *until > now)
            .map(|(id, (heard, _))| (id.clone(), heard.clone()))
            .collect()
    }
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(|p| p.into_inner())
}

fn run(shared: &Mutex<Shared>) {
    loop {
        if let Err(err) = respond(shared) {
            println!("network: answering multicast DNS failed: {err}");
        }
        thread::sleep(RETRY);
    }
}

fn respond(shared: &Mutex<Shared>) -> io::Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT))?;
    socket.set_multicast_ttl_v4(255)?;
    socket.set_multicast_loop_v4(false)?;
    socket.set_read_timeout(Some(TICK))?;
    let mut joined = BTreeSet::new();
    let mut announced = Own::default();
    let mut again = None;
    let mut browse = Instant::now();
    let mut buf = [0; 9000];
    loop {
        let now = lock(shared).own.clone();

        // Listen on each link with an address, and no longer on one that
        // lost it.
        let addresses: BTreeSet<Ipv4Addr> =
            now.addresses.iter().map(|(address, _)| *address).collect();
        for address in addresses.difference(&joined.clone()) {
            if socket.join_multicast_v4(&GROUP, address).is_ok() {
                joined.insert(*address);
            }
        }
        for address in joined.difference(&addresses).copied().collect::<Vec<_>>() {
            let _ = socket.leave_multicast_v4(&GROUP, &address);
            joined.remove(&address);
        }

        if now != announced {
            if announced.hostname.is_some() && announced.hostname != now.hostname {
                send_all(&socket, &announce::announcements(&announced, true));
            }
            send_all(&socket, &announce::announcements(&now, false));
            again = Some(Instant::now() + AGAIN);
            // New types to look for: ask at once.
            if announced.types() != now.types() {
                browse = Instant::now();
            }
            announced = now.clone();
        }
        if again.is_some_and(|at| Instant::now() >= at) {
            send_all(&socket, &announce::announcements(&announced, false));
            again = None;
        }
        if Instant::now() >= browse {
            let types = now.types();
            for (address, _) in &now.addresses {
                if let Some(query) = announce::browse(&types, *address) {
                    send(&socket, &query);
                }
            }
            browse = Instant::now() + BROWSE;
        }
        expire(shared);

        match socket.recv_from(&mut buf) {
            Ok((len, SocketAddr::V4(from))) => {
                if let Some(reply) = announce::reply(&buf[..len], from, &now) {
                    send(&socket, &reply);
                }
                hear(shared, announce::heard(&buf[..len], from, &now.types()));
            }
            Ok(_) => {}
            Err(err)
                if matches!(
                    err.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(err) => return Err(err),
        }
    }
}

/// Keeps what was heard, each until its time to live runs out; one heard
/// with a time to live of zero says it's gone. Wakes the controller when
/// that changes what's known.
fn hear(shared: &Mutex<Shared>, heard: Vec<Found>) {
    if heard.is_empty() {
        return;
    }
    let mut shared = lock(shared);
    let mut changed = false;
    let at = store::utc(SystemTime::now());
    for found in heard {
        let id = format!(
            "{}.{}",
            mdns::escape(&found.service.instance),
            found.service.r#type
        );
        if found.ttl == 0 {
            changed |= shared.heard.remove(&id).is_some();
            continue;
        }
        let until = Instant::now() + Duration::from_secs(u64::from(found.ttl));
        let known = shared.heard.get(&id).map(|(heard, _)| heard.found.clone());
        changed |= known.as_ref() != Some(&found);
        shared.heard.insert(
            id,
            (
                Heard {
                    found,
                    at: at.clone(),
                },
                until,
            ),
        );
    }
    if changed && let Some(trigger) = &shared.trigger {
        trigger.pull();
    }
}

/// Forgets what has expired, waking the controller if anything did.
fn expire(shared: &Mutex<Shared>) {
    let mut shared = lock(shared);
    let now = Instant::now();
    let before = shared.heard.len();
    shared.heard.retain(|_, (_, until)| *until > now);
    if shared.heard.len() != before
        && let Some(trigger) = &shared.trigger
    {
        trigger.pull();
    }
}

fn send_all(socket: &UdpSocket, sends: &[Send]) {
    for message in sends {
        send(socket, message);
    }
}

/// Sends `message` out of the link with its `via` address: a reply to the
/// group goes out of the querier's link, not the default route's.
fn send(socket: &UdpSocket, message: &Send) {
    if platform::syscall::socket::multicast_interface(socket, message.via).is_ok() {
        let _ = socket.send_to(&message.bytes, message.to);
    }
}
