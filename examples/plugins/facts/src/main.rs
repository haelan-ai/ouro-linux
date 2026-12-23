// SPDX-License-Identifier: MPL-2.0

//! The facts plugin: facts about machines, from outside systems.
//!
//! It owns the `facts` namespace and its one config kind, `Source`, which
//! says where records are:
//!
//! ```yaml
//! api:
//!   namespace: facts
//!   kind: Source
//!   version: v1
//! spec:
//!   name: inventory
//!   from: file:///extensions/facts/share/devices.yaml
//! ```
//!
//! It reads each source every minute, on a thread of its own so a slow
//! server never holds up config, and publishes each device as
//! `facts.Device.v1.state/<name>`, and what it found at each source as
//! `facts.Source.v1.state/<name>`: `devices=` how many, or `error=` why
//! none. A device no source describes any more is removed.

use std::{
    collections::BTreeMap,
    error::Error,
    io::{Read, Write},
    net::{TcpStream, ToSocketAddrs},
    path::Path,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    thread,
    time::Duration,
};

use controller::{Controller, Trigger};
use facts::{DEVICE_STATE, Location, NAMESPACE, SOURCE_STATE, devices, owner, sources};
use store::{Collection, Key, SOCKET, client::Client};

/// How often each source is read again.
const POLL: Duration = Duration::from_secs(60);

/// How long to wait for an HTTP server, and the most a source may send.
const TIMEOUT: Duration = Duration::from_secs(10);
const LIMIT: u64 = 4 << 20;

/// What a source gave on its last read: its devices, or why none.
type Found = Result<Vec<(String, String)>, String>;

/// What the controller and the reader share.
#[derive(Default)]
struct Shared {
    /// The sources config names, and whether they changed since the reader
    /// last looked.
    sources: Mutex<(Vec<(String, Location)>, bool)>,
    changed: Condvar,
    /// What each source gave, by its name.
    found: Mutex<BTreeMap<String, Found>>,
}

#[derive(Default)]
struct Facts {
    shared: Arc<Shared>,
}

impl Controller for Facts {
    fn name(&self) -> &str {
        "facts"
    }

    fn inputs(&self) -> Vec<Collection> {
        owner().inputs()
    }

    fn intents(&self) -> Vec<(Collection, String)> {
        owner().intents()
    }

    /// Its owner's types, and its two states: a source's, and a device's,
    /// whose fields are whatever its source says of it.
    fn described(&self) -> Vec<(Collection, String)> {
        let mut described = owner().described();
        described.push((
            Collection::new(NAMESPACE, SOURCE_STATE),
            SOURCED.published(&[], &[]),
        ));
        described.push((
            Collection::new(NAMESPACE, DEVICE_STATE),
            DEVICED.published(&[], &[]),
        ));
        described
    }

    /// Reads the sources on a thread of its own, and runs the controller
    /// again after each round to publish what it found.
    fn start(&mut self, trigger: Trigger) {
        let shared = Arc::clone(&self.shared);
        thread::spawn(move || {
            loop {
                let sources = {
                    let mut sources = lock(&shared.sources);
                    sources.1 = false;
                    sources.0.clone()
                };
                let found: BTreeMap<String, Found> = sources
                    .iter()
                    .map(|(name, from)| {
                        (
                            name.clone(),
                            read(from).and_then(|text| devices(&text, name)),
                        )
                    })
                    .collect();
                *lock(&shared.found) = found;
                if !trigger.pull() {
                    return;
                }
                let sources = lock(&shared.sources);
                let _ = shared
                    .changed
                    .wait_timeout_while(sources, POLL, |sources| !sources.1);
            }
        });
    }

    fn reconcile(&mut self, store: &mut Client) -> Result<(), Box<dyn Error>> {
        let owner = owner();
        owner.run(store, |_| Ok(()))?;
        let configured = sources(&owner.documents(store, |_| Ok(()))?);
        {
            let mut shared = lock(&self.shared.sources);
            if shared.0 != configured {
                *shared = (configured.clone(), true);
                self.shared.changed.notify_one();
            }
        }

        // What to publish: each configured source's state, and every
        // device its last read gave, the first source to name one winning.
        let found = lock(&self.shared.found).clone();
        let mut source_states = BTreeMap::new();
        let mut device_states = BTreeMap::new();
        for (name, _) in &configured {
            let error = config::field!(SOURCED, "error");
            let state = match found.get(name) {
                None => (error, "not read yet".to_owned()),
                Some(Err(why)) => (error, why.replace('\n', " ")),
                Some(Ok(devices)) => {
                    for (device, spec) in devices {
                        device_states
                            .entry(device.clone())
                            // A type with no fields holds its text as
                            // it is: the source's own lines.
                            .or_insert_with(|| {
                                DEVICED.write_text(spec.clone()).unwrap_or_default()
                            });
                    }
                    (
                        config::field!(SOURCED, "devices"),
                        devices.len().to_string(),
                    )
                }
            };
            source_states.insert(
                name.clone(),
                SOURCED.write(&[state], &format!("{NAMESPACE}/{}/{name}", facts::SOURCE)),
            );
        }
        publish(store, SOURCE_STATE, &source_states)?;
        publish(store, DEVICE_STATE, &device_states)?;
        Ok(())
    }
}

/// Makes the store's records of `r#type` exactly `wanted`, by ID.
fn publish(
    store: &mut Client,
    r#type: &str,
    wanted: &BTreeMap<String, store::Written>,
) -> Result<(), Box<dyn Error>> {
    for (id, spec) in wanted {
        let key = Key::new(NAMESPACE, r#type, id);
        match store.get(&key)? {
            None => drop(store.create(key, spec.clone())?),
            Some(published) if published.spec != spec.to_bytes() => {
                drop(store.update(&key, published.version, spec.clone())?);
            }
            Some(_) => {}
        }
    }
    for published in store.list(&Collection::new(NAMESPACE, r#type))? {
        if !wanted.contains_key(&published.key.id) {
            store.delete(&published.key, published.version)?;
        }
    }
    Ok(())
}

/// A source's records, as text, from wherever it is.
fn read(from: &Location) -> Result<String, String> {
    match from {
        Location::File(path) => {
            std::fs::read_to_string(path).map_err(|err| format!("{path}: {err}"))
        }
        Location::Http { host, port, path } => get(host, *port, path),
    }
}

/// One plain HTTP/1.0 GET, the body of a 200 answer, or why not.
fn get(host: &str, port: u16, path: &str) -> Result<String, String> {
    let address = (host, port)
        .to_socket_addrs()
        .map_err(|err| format!("{host}: {err}"))?
        .next()
        .ok_or_else(|| format!("{host} has no address"))?;
    let mut stream = TcpStream::connect_timeout(&address, TIMEOUT)
        .map_err(|err| format!("{host}:{port}: {err}"))?;
    stream
        .set_read_timeout(Some(TIMEOUT))
        .map_err(|err| err.to_string())?;
    write!(stream, "GET {path} HTTP/1.0\r\nHost: {host}\r\n\r\n").map_err(|err| err.to_string())?;
    let mut answer = Vec::new();
    stream
        .take(LIMIT)
        .read_to_end(&mut answer)
        .map_err(|err| format!("{host}:{port}: {err}"))?;
    let answer = String::from_utf8(answer)
        .map_err(|_| format!("{host}:{port} answered with something other than text"))?;
    let (head, body) = answer
        .split_once("\r\n\r\n")
        .ok_or_else(|| format!("{host}:{port} answered with no HTTP header"))?;
    let status = head.lines().next().unwrap_or_default();
    match status.split_whitespace().nth(1) {
        Some("200") => Ok(body.to_owned()),
        _ => Err(format!("{host}:{port}{path}: {status}")),
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

use config::schema::{Nature, Observed, Shape};

const SOURCE_FIELDS: &[Observed] = &[
    Observed {
        name: "devices",
        shape: Shape::Integer {
            min: 0,
            max: i64::MAX,
        },
        nature: Nature::Fact,
        description: "how many devices its last read gave",
    },
    Observed {
        name: "error",
        shape: Shape::Text,
        nature: Nature::Fact,
        description: "why it couldn't be read",
    },
];

/// A source's state, described.
/// A device, described: its fields are the source's own, so it holds them
/// as text.
const DEVICED: config::schema::Described = config::schema::Described::new(
    DEVICE_STATE,
    "one device as a source describes it: its fields are the source's own, a line each",
    &[],
);

const SOURCED: config::schema::Described = config::schema::Described::new(
    SOURCE_STATE,
    "what the facts example found at one source: how many devices, or why not",
    SOURCE_FIELDS,
);

fn main() {
    controller::run(Facts::default(), Path::new(SOCKET))
}
