// SPDX-License-Identifier: MPL-2.0

//! A node in the test process: the store served on a socket with the real
//! intake, and each owner running on its own thread as its plugin would,
//! so applies take the whole path a client's do, and owners can be made
//! to stall or crash in the middle of one. Tests drive it only through
//! the client's `apply` and `config`, and read the store's records
//! directly for their versions.

use std::{
    collections::BTreeSet,
    fs,
    os::unix::net::UnixListener,
    path::Path,
    process,
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

use config::{
    Document,
    intake::{TIMEOUT, intake_within},
    owner::Owner,
    verdict_type,
};
use store::{Collection, Key, Store, client::Client, server};

use crate::world::World;

/// A running node.
pub struct Node {
    /// A client of it, as `ouro` would be.
    pub client: Client,
    /// Its socket, for more clients.
    pub socket: std::path::PathBuf,
    /// The store itself, to read what a client can't see at once.
    pub store: Arc<Store>,
}

/// What goes wrong with an owner, once, right after it next gives a
/// verdict: between judging an apply and writing it, where a plugin that
/// stalls or crashes leaves the apply half done if anything does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Fault {
    None,
    /// It stops answering for a while, as a plugin stuck on the kernel.
    Stall(Duration),
    /// It goes, dropping its connection and so its claims, and comes back
    /// after a while, as init restarts a plugin that crashed.
    Crash(Duration),
}

/// A plugin that owns a namespace: its owner, and the `validate` it runs
/// the owner with.
pub struct Plugin {
    pub owner: Owner,
    pub validate: fn(&Document) -> Result<(), String>,
}

/// A node named `name` (its socket's name) whose namespace `owner` gives,
/// judged with `validate`, with `world` as its observed state.
pub fn start(
    name: &str,
    owner: Owner,
    validate: fn(&Document) -> Result<(), String>,
    world: &World,
) -> Node {
    start_plugins(name, vec![Plugin { owner, validate }], world, TIMEOUT).0
}

/// A node with several plugins, whose intake gives owners `timeout` to
/// answer, and a fault for each plugin to suffer, set before an apply.
pub fn start_plugins(
    name: &str,
    plugins: Vec<Plugin>,
    world: &World,
    timeout: Duration,
) -> (Node, Vec<Arc<Mutex<Fault>>>) {
    let path = std::env::temp_dir().join(format!("harness-{}-{name}.sock", process::id()));
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path).expect("binding the node's socket");
    let store = Arc::new(Store::new());
    let intake = intake_within(Arc::clone(&store), timeout).expect("starting the intake");
    let served = Arc::clone(&store);
    thread::spawn(move || server::serve_with_intake(served, listener, Some(intake)));

    // The world, written as the plugins that observe it would.
    let writer = store.writer();
    let types: BTreeSet<&String> = world.records.keys().map(|(t, _)| t).collect();
    let claims: Vec<Collection> = types
        .iter()
        .map(|t| Collection::new(store::names::namespace(t), t))
        .collect();
    store
        .claim_described(writer, &claims, &WORLD.published(&[], &[]))
        .expect("claiming the world's types");
    for (r#type, id) in world.records.keys() {
        let namespace = store::names::namespace(r#type);
        let spec = world.spec(r#type, id).unwrap_or_default();
        // The world's records are text, as its type, with no fields, holds.
        let spec = WORLD
            .write_text(String::from_utf8_lossy(&spec).into_owned())
            .expect("a type with no fields holds any text");
        store
            .create(writer, Key::new(namespace, r#type, id), spec)
            .expect("writing the world");
    }

    let mut faults = Vec::new();
    for plugin in plugins {
        let fault = Arc::new(Mutex::new(Fault::None));
        faults.push(Arc::clone(&fault));
        let namespace = plugin.owner.namespace().to_owned();
        let (socket, seen) = (path.clone(), Arc::clone(&store));
        thread::spawn(move || run(&socket, &seen, &plugin, &fault));
        // The owner owns the namespace once it has claimed its verdicts.
        while !store.is_claimed(&Collection::new(&namespace, &verdict_type(&namespace))) {
            thread::sleep(Duration::from_millis(1));
        }
    }
    let node = Node {
        client: Client::connect(&path).expect("connecting the client"),
        socket: path,
        store,
    };
    (node, faults)
}

/// What a type of the world is, as the harness writes it for the
/// plugins that would observe it.
const WORLD: config::schema::Described = config::schema::Described::new(
    "<namespace>.<kind>.v1.state",
    "what the harness's model of the node holds of it, as the plugin that observes it would write",
    &[],
);

/// Runs `plugin`'s owner as its plugin would, again and again, suffering
/// `fault` when it comes.
fn run(socket: &Path, store: &Store, plugin: &Plugin, fault: &Mutex<Fault>) {
    let verdicts = Collection::new(
        plugin.owner.namespace(),
        &verdict_type(plugin.owner.namespace()),
    );
    loop {
        let mut client = Client::connect(socket).expect("connecting the owner");
        // A crashed plugin's claims go when the store sees it gone.
        while plugin.owner.claim(&mut client).is_err() {
            thread::sleep(Duration::from_millis(1));
        }
        loop {
            let judged = store.list(&verdicts).len();
            if plugin.owner.run(&mut client, plugin.validate).is_err() {
                break;
            }
            let now = *fault.lock().unwrap_or_else(|p| p.into_inner());
            if now != Fault::None && store.list(&verdicts).len() > judged {
                *fault.lock().unwrap_or_else(|p| p.into_inner()) = Fault::None;
                match now {
                    Fault::Stall(time) => thread::sleep(time),
                    Fault::Crash(time) => {
                        drop(client);
                        thread::sleep(time);
                        break;
                    }
                    Fault::None => {}
                }
            }
            thread::sleep(Duration::from_millis(2));
        }
    }
}

impl Node {
    /// The namespace's config records: each document's ID, its spec as
    /// written, and its version.
    pub fn records(&self, owner: &Owner) -> Vec<(String, String, u64)> {
        let mut found = Vec::new();
        for (r#type, _) in owner.kinds() {
            for record in self.store.list(&Collection::new(owner.namespace(), r#type)) {
                let document = Document::from_record(owner.namespace(), r#type, &record.spec);
                let id = document
                    .as_ref()
                    .map_or_else(|| record.key.to_string(), Document::id);
                let spec = String::from_utf8_lossy(&record.spec).into_owned();
                found.push((id, spec, record.version));
            }
        }
        found.sort();
        found
    }
}
