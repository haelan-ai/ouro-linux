// SPDX-License-Identifier: MPL-2.0

//! The time plugin: keeps the system clock in step with time servers.
//!
//! It owns the `time` config namespace and its one kind, `Sync`, which
//! names the servers to ask:
//!
//! ```yaml
//! api:
//!   namespace: time
//!   kind: Sync
//!   version: v1
//!   facet: configuration
//! spec:
//!   servers:
//!     - time.example.test   # a name or an IPv4 address
//! ```
//!
//! Without that document, it asks the time servers the DHCP leases gave,
//! the `timeserver=` lines of `network.Lease.v1.state`, and without those,
//! `time.cloudflare.com`. It asks a server given by name only once the
//! network's `resolvable` condition is true, and runs again the moment it
//! turns so (a condition its controller follows), and publishes its own
//! condition on the `time` namespace, `synchronized`. The kernel sets the
//! clock from the board's real-time clock at boot, so it starts close.
//!
//! Each poll asks the servers in turn over SNTP until one answers. An
//! offset over 128 ms is stepped at once, as a clock far off at boot needs;
//! a smaller one is slewed, so time never jumps or runs backward while
//! programs run. Once within 128 ms, the clock is marked synchronized, and
//! the kernel writes it back to the real-time clock every 11 minutes. It
//! polls every 64 s, sooner after a step or a failure, and publishes what
//! it found as `time.Sync.v1.state/default`:
//!
//! ```text
//! synced=1
//! server=time.cloudflare.com
//! address=162.159.200.123
//! offset=-0.000231
//! delay=0.000812
//! stratum=2
//! servers=time.cloudflare.com
//! ```
//!
//! `servers` are those it asks, one line each, as a `Sync` document names
//! them; `server` is the one that answered, as config or the lease named
//! it, and `address` its address. `offset` and `delay` are in seconds: how far the server's clock was
//! ahead of this one, and the round trip.
//!
//! It also answers `time.Query.v1.check`, a live check (`time::QUERY`): one server
//! asked once, now, with the clock left as it is, so an agent can tell a
//! wrong server from a wrong clock.

use std::{
    error::Error,
    io,
    net::{IpAddr, SocketAddr, ToSocketAddrs, UdpSocket},
    path::Path,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    thread,
    time::{Duration, SystemTime},
};

use config::schema::Name;
use controller::{Controller, Trigger};
use ntp::{Sample, Timestamp};
use store::{Collection, Key, SOCKET, client::Client};
use time::{NAMESPACE, SYNC, configured, owner};

const SYNC_STATE: &str = "time.Sync.v1.state";
const LEASE_STATE: (&str, &str) = ("network", "network.Lease.v1.state");

/// The servers to ask when neither config nor DHCP names any.
const DEFAULT_SERVERS: [&str; 1] = ["time.cloudflare.com"];

/// An offset larger than this is stepped; a smaller one is slewed. Within
/// it, the clock counts as synchronized. It is what NTP itself uses.
const STEP: i64 = 128_000_000;

/// How long to wait for a server's reply.
const REPLY_TIMEOUT: Duration = Duration::from_secs(1);

/// How often to poll: in step, after a step to check it, and after a
/// failure.
const POLL: Duration = Duration::from_secs(64);
const POLL_AFTER_STEP: Duration = Duration::from_secs(2);
const POLL_AFTER_FAILURE: Duration = Duration::from_secs(8);

/// What the controller and the poller share.
#[derive(Default)]
struct Shared {
    /// The servers to ask, which the controller sets from config or the
    /// leases, and whether they changed since the poller last looked.
    servers: Mutex<(Vec<String>, bool)>,
    changed: Condvar,
    /// What the last poll found, as a spec.
    state: Mutex<Vec<(Name, String)>>,
}

/// The clock's state, described.
const SYNCED: config::schema::Described = config::schema::Described::new(
    SYNC_STATE,
    "the node's clock as SNTP keeps it: the server asked, its offset, and whether it's synchronized",
    SYNC_FIELDS,
);

/// The state of a clock no server has confirmed.
fn unsynced() -> Vec<(Name, String)> {
    vec![(config::field!(SYNCED, "synced"), "0".to_owned())]
}

#[derive(Default)]
struct Time {
    shared: Arc<Shared>,
}

impl Controller for Time {
    fn name(&self) -> &str {
        "time"
    }

    /// Config, the DHCP leases for their time servers, and the resolver.
    fn inputs(&self) -> Vec<Collection> {
        let mut inputs = owner().inputs();
        inputs.push(Collection::new(LEASE_STATE.0, LEASE_STATE.1));
        inputs.push(Collection::new("network", "network.Resolver.v1.state"));
        inputs
    }

    fn intents(&self) -> Vec<(Collection, String)> {
        owner().intents()
    }

    /// The network's `resolvable`: a server given by name is asked the
    /// moment names can be looked up.
    fn conditions(&self) -> Vec<(String, String)> {
        vec![("network".to_owned(), "resolvable".to_owned())]
    }

    /// Its observed state's fields, each a fact or a measurement.
    fn described(&self) -> Vec<(Collection, String)> {
        let mut described = vec![(
            Collection::new(NAMESPACE, SYNC_STATE),
            SYNCED.published(&[(config::schema::About::Line, "Time")], SYNC_MARKS),
        )];
        described.extend(owner().described());
        described
    }

    /// Polls on a thread of its own, so a slow server or name lookup never
    /// holds up config, and runs the controller again after each poll to
    /// publish it.
    fn start(&mut self, trigger: Trigger) {
        let shared = Arc::clone(&self.shared);
        *lock(&shared.state) = unsynced();
        thread::spawn(move || {
            loop {
                let servers = {
                    let mut servers = lock(&shared.servers);
                    servers.1 = false;
                    servers.0.clone()
                };
                let (state, next) = match poll(&servers) {
                    Some((server, address, sample)) => match correct(&sample) {
                        Ok(stepped) => {
                            // A step isn't synchronized until the next poll
                            // finds the clock close.
                            let synced = !stepped
                                && platform::syscall::clock::is_synchronized().unwrap_or(false);
                            let next = if stepped { POLL_AFTER_STEP } else { POLL };
                            (state(&server, address, &sample, synced), next)
                        }
                        Err(err) => {
                            println!("time: setting the clock failed: {err}");
                            (unsynced(), POLL_AFTER_FAILURE)
                        }
                    },
                    None if servers.is_empty() => (unsynced(), POLL),
                    None => (unsynced(), POLL_AFTER_FAILURE),
                };
                *lock(&shared.state) = state;
                if !trigger.pull() {
                    return;
                }

                // Wait for the next poll, or for new servers.
                let servers = lock(&shared.servers);
                let _ = shared
                    .changed
                    .wait_timeout_while(servers, next, |servers| !servers.1);
            }
        });
    }

    fn reconcile(&mut self, store: &mut Client) -> Result<(), Box<dyn Error>> {
        let owner = owner();
        owner.run(store, |_| Ok(()))?;
        // The servers, and their cause for the state's `source`: the Sync
        // document, the first lease that gave any, or the built-in default.
        let (mut servers, source) = match configured(&owner.documents(store, |_| Ok(()))?) {
            Some(servers) => (servers, format!("{NAMESPACE}/{SYNC}/{}", config::ONLY)),
            None => leased(store)?,
        };
        if servers.is_empty() {
            servers = DEFAULT_SERVERS.map(str::to_owned).to_vec();
        }
        // The servers it asks, under the schema's own field name, one line
        // each, so the state reads back as a Sync document would.
        let asking: Vec<(Name, String)> = servers
            .iter()
            .map(|s| (config::field!(SYNCED, "servers"), s.clone()))
            .collect();
        // A name can't be looked up until the network has name servers, so
        // until then, ask only the servers given as addresses.
        if !can_resolve(store)? {
            servers.retain(|server| server.parse::<IpAddr>().is_ok());
        }
        {
            let mut shared = lock(&self.shared.servers);
            if shared.0 != servers {
                *shared = (servers, true);
                self.shared.changed.notify_one();
            }
        }

        let key = Key::new(NAMESPACE, SYNC_STATE, config::ONLY);
        let mut lines = lock(&self.shared.state).clone();
        lines.extend(asking);
        let state = SYNCED.write(&lines, &source);
        match store.get(&key)? {
            None => drop(store.create(key, state)?),
            Some(published) if published.spec != state.to_bytes() => {
                drop(store.update(&key, published.version, state)?);
            }
            Some(_) => {}
        }
        let synced = lock(&self.shared.state)
            .iter()
            .any(|(field, value)| SYNCED.name(*field) == "synced" && value == "1");
        let why = if synced {
            ""
        } else {
            "no time server has confirmed the clock"
        };
        time::NAMESPACE_DESCRIBED.describe(store, &[time::SYNCHRONIZED])?;
        // Decided by the one field of its state.
        let decides = [format!("{NAMESPACE}/{SYNC_STATE}/{}#synced", config::ONLY)];
        store.set_condition_from(NAMESPACE, time::SYNCHRONIZED.name(), synced, why, &decides)?;
        Ok(())
    }
}

/// Whether a published state says the clock is synchronized.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Whether the network says names can be looked up: its `resolvable`
/// condition.
fn can_resolve(store: &mut Client) -> Result<bool, Box<dyn Error>> {
    Ok(store
        .conditions(Some("network"))?
        .iter()
        .any(|condition| condition.name == "resolvable" && condition.status))
}

/// The time servers every DHCP lease gave, and the first such lease's key.
fn leased(store: &mut Client) -> Result<(Vec<String>, String), Box<dyn Error>> {
    let mut servers = Vec::new();
    let mut source = "kernel".to_owned();
    for lease in store.list(&Collection::new(LEASE_STATE.0, LEASE_STATE.1))? {
        let given: Vec<String> = store::Read::of(&lease.spec)
            .all("timeserver")
            .map(str::to_owned)
            .collect();
        if servers.is_empty() && !given.is_empty() {
            source = lease.key.to_string();
        }
        servers.extend(given);
    }
    Ok((servers, source))
}

/// Asks each server in turn until one answers, and returns which, as
/// named and by address, and what it said.
fn poll(servers: &[String]) -> Option<(String, SocketAddr, Sample)> {
    for server in servers {
        let addresses = match (server.as_str(), ntp::PORT).to_socket_addrs() {
            Ok(addresses) => addresses.filter(SocketAddr::is_ipv4).collect::<Vec<_>>(),
            Err(err) => {
                println!("time: looking up {server} failed: {err}");
                continue;
            }
        };
        for address in addresses {
            match ask(address) {
                Ok(sample) => return Some((server.clone(), address, sample)),
                Err(err) => println!("time: asking {server} at {address} failed: {err}"),
            }
        }
    }
    None
}

/// One exchange with the server at `address`.
fn ask(address: SocketAddr) -> io::Result<Sample> {
    let socket = UdpSocket::bind("0.0.0.0:0")?;
    socket.set_read_timeout(Some(REPLY_TIMEOUT))?;
    socket.connect(address)?;

    let sent = Timestamp::from_system(SystemTime::now());
    socket.send(&ntp::request(sent))?;
    let mut buf = [0; 512];
    loop {
        let len = socket.recv(&mut buf)?;
        let received = Timestamp::from_system(SystemTime::now());
        match ntp::reply(&buf[..len], sent, received) {
            Ok(sample) => return Ok(sample),
            // Something else, such as a late reply to an earlier request:
            // keep waiting for this one's.
            Err(ntp::Refusal::NotAReply) => {}
            Err(refusal) => return Err(io::Error::other(format!("{refusal:?}"))),
        }
    }
}

/// Moves the clock by the sample's offset: at once if it is large,
/// gradually if not, and marks the clock synchronized once it is close.
/// Returns whether it stepped.
fn correct(sample: &Sample) -> Result<bool, Box<dyn Error>> {
    if sample.offset.abs() > STEP {
        platform::syscall::clock::step(sample.offset)?;
        println!("time: stepped the clock by {} s", seconds(sample.offset));
        return Ok(true);
    }
    platform::syscall::clock::slew(sample.offset / 1_000)?;
    let error = (sample.offset.abs() + sample.delay.abs() / 2) / 1_000;
    platform::syscall::clock::synchronized(error)?;
    Ok(false)
}

/// What a poll found, as a spec.
fn state(server: &str, address: SocketAddr, sample: &Sample, synced: bool) -> Vec<(Name, String)> {
    vec![
        (
            config::field!(SYNCED, "synced"),
            u8::from(synced).to_string(),
        ),
        (config::field!(SYNCED, "server"), server.to_owned()),
        (config::field!(SYNCED, "address"), address.ip().to_string()),
        (config::field!(SYNCED, "offset"), seconds(sample.offset)),
        (config::field!(SYNCED, "delay"), seconds(sample.delay)),
        (
            config::field!(SYNCED, "stratum"),
            sample.stratum.to_string(),
        ),
    ]
}

/// Nanoseconds as signed seconds, to the microsecond.
fn seconds(nanoseconds: i64) -> String {
    let sign = if nanoseconds < 0 { "-" } else { "" };
    let micros = nanoseconds.unsigned_abs() / 1_000;
    format!("{sign}{}.{:06}", micros / 1_000_000, micros % 1_000_000)
}

fn main() {
    checks::run(Path::new(SOCKET), NAMESPACE, &CHECKS);
    controller::run(Time::default(), Path::new(SOCKET))
}

/// The time's live checks (`checks`), as `time::QUERY` describes it.
static CHECKS: [checks::Check; 1] = [checks::Check {
    about: &time::QUERY,
    answer: |field, _| query(&field("server").ok_or("a query names its server")?),
}];

/// What `server` says of the node's clock: each of its IPv4 addresses
/// asked in turn, once, until one answers.
fn query(server: &str) -> Result<Vec<(Name, String)>, String> {
    if server.is_empty() || server.contains(char::is_whitespace) {
        return Err(format!("{server:?} isn't a server"));
    }
    let addresses: Vec<SocketAddr> = (server, ntp::PORT)
        .to_socket_addrs()
        .map_err(|err| format!("looking up {server}: {err}"))?
        .filter(SocketAddr::is_ipv4)
        .collect();
    if addresses.is_empty() {
        return Err(format!("{server} has no IPv4 address"));
    }
    let mut heard = Vec::new();
    for address in addresses {
        match ask(address) {
            Ok(sample) => {
                return Ok(vec![
                    (
                        config::field!(time::QUERY.answers, "server"),
                        server.to_owned(),
                    ),
                    (
                        config::field!(time::QUERY.answers, "address"),
                        address.ip().to_string(),
                    ),
                    (
                        config::field!(time::QUERY.answers, "offset"),
                        seconds(sample.offset),
                    ),
                    (
                        config::field!(time::QUERY.answers, "delay"),
                        seconds(sample.delay),
                    ),
                    (
                        config::field!(time::QUERY.answers, "stratum"),
                        sample.stratum.to_string(),
                    ),
                ]);
            }
            Err(err) => heard.push(format!("{}: {err}", address.ip())),
        }
    }
    Err(format!("{server} didn't answer: {}", heard.join("; ")))
}

/// `time.Sync.v1.state`'s fields.
/// What of the clock's sync an anonymized export may carry.
const SYNC_MARKS: &[(&str, config::schema::Mark, &str)] = {
    use config::schema::Mark;
    &[
        ("synced", Mark::Shareable, "yes"),
        ("stratum", Mark::Shareable, "yes"),
        ("server", Mark::Shareable, "stand-in hostname"),
        ("address", Mark::Shareable, "stand-in address"),
        // How a console shows it, on its line.
        ("synced", Mark::Shown, "yes"),
        ("synced", Mark::Good, "1"),
        ("synced", Mark::Bad, "0"),
        ("server", Mark::Shown, "yes"),
        ("offset", Mark::Shown, "yes"),
        ("offset", Mark::Unit, "s"),
    ]
};

const SYNC_FIELDS: &[config::schema::Observed] = {
    use config::schema::{
        Nature::{Fact, Measurement},
        Observed, Shape,
    };
    const fn field(
        name: &'static str,
        shape: Shape,
        nature: config::schema::Nature,
        description: &'static str,
    ) -> Observed {
        Observed {
            name,
            shape,
            nature,
            description,
        }
    }
    &[
        field(
            "synced",
            Shape::Integer { min: 0, max: 1 },
            Fact,
            "1 once the clock is within 128 ms of a server's",
        ),
        field(
            "server",
            Shape::Text,
            Fact,
            "the server that answered, as config or the lease named it",
        ),
        field(
            "address",
            Shape::Text,
            config::schema::Nature::Defined(
                config::foundation::standard::ADDRESS,
                config::foundation::Comparison::Sample,
            ),
            "that server's address, which moves on its own when its name has several",
        ),
        field(
            "offset",
            Shape::Text,
            Measurement,
            "how far the server's clock was ahead of this one, in seconds",
        ),
        field(
            "delay",
            Shape::Text,
            Measurement,
            "the round trip to the server, in seconds",
        ),
        field(
            "stratum",
            Shape::Integer { min: 0, max: 16 },
            Fact,
            "how many steps the server is from a reference clock",
        ),
        field(
            "servers",
            Shape::List(&Shape::Text),
            Fact,
            "a server it asks, one line each",
        ),
    ]
};
