// SPDX-License-Identifier: MPL-2.0

//! The node plugin: the node as a whole, init's voice in the store, since
//! init, PID 1, never uses it. It publishes init's programs and whether
//! they run (`programs`), takes reboot and shutdown intents and asks init
//! (`power`), owns the practice mark, `node.Practice.v1.configuration` (`practice`),
//! and rolls every condition on the node up into `node/ready`,
//! true when every other one is. Its reason names each one that isn't,
//! with that one's reason, such as `time/synchronized: no time server has
//! confirmed the clock`.
//!
//! It follows conditions by watching the whole store, so a plugin that
//! sets conditions is counted without the node plugin knowing it.

mod conditions;
mod power;
mod practice;
mod programs;

use std::{
    error::Error,
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
    thread,
    time::Duration,
};

use conditions::Reports;
use controller::{Controller, Trigger};
use store::{Collection, SOCKET, client::Client};

const NAMESPACE: &str = "node";

/// Only a complete opening can supply the evidence for node readiness.
type Conditions = Arc<Mutex<Reports>>;

#[derive(Default)]
struct Node {
    conditions: Conditions,
}

impl Controller for Node {
    fn name(&self) -> &str {
        "node"
    }

    /// None the runtime watches: only a watch of the whole store sees
    /// conditions, so the plugin keeps one itself.
    fn inputs(&self) -> Vec<Collection> {
        Vec::new()
    }

    /// Its namespace alone, to set conditions there.
    fn claims(&self) -> Vec<Collection> {
        vec![Collection::in_namespace(NAMESPACE)]
    }

    /// Follows every condition on the node, and runs again when one
    /// changes.
    fn start(&mut self, trigger: Trigger) {
        let conditions = Arc::clone(&self.conditions);
        thread::spawn(move || {
            loop {
                if let Err(err) = follow(&conditions, &trigger) {
                    let changed = lock(&conditions).disconnect();
                    if changed && !trigger.pull() {
                        return;
                    }
                    println!("node: watching the store failed: {err}; watching again");
                }
                thread::sleep(Duration::from_secs(1));
            }
        });
    }

    fn reconcile(&mut self, store: &mut Client) -> Result<(), Box<dyn Error>> {
        let (ready, reason, rolled) = lock(&self.conditions).summarize();
        NODE.describe(store, &[READY, RUNNING])?;
        store.set_condition_from(NAMESPACE, READY.name(), ready, &reason, &rolled)?;
        Ok(())
    }
}

/// Watches the whole store, keeping `conditions` up to date and pulling
/// `trigger` on each change to one, until the watch ends.
fn follow(conditions: &Conditions, trigger: &Trigger) -> Result<(), Box<dyn Error>> {
    let mut watch = Client::connect(SOCKET)?.watch_all()?;
    loop {
        let event = watch.next_event()?;
        let changed = lock(conditions).observe(event, watch.opening_complete());
        if changed && !trigger.pull() {
            return Ok(());
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn main() {
    let inventory = platform::plugin::Inventory::load().unwrap_or_else(|why| {
        println!("node: refusing the program inventory: {why}");
        std::process::exit(1)
    });
    thread::spawn(move || controller::run(programs::Programs(inventory), Path::new(SOCKET)));
    thread::spawn(|| power::run(Path::new(SOCKET)));
    thread::spawn(|| controller::run(practice::Practice, Path::new(SOCKET)));
    controller::run(Node::default(), Path::new(SOCKET))
}

/// The node namespace, described: every program of the node plugin names
/// it.
pub(crate) const NODE: config::schema::Namespace = config::schema::Namespace::new(
    NAMESPACE,
    "the node as a whole: its programs, its power, whether it is for practice, and whether it is ready",
);

/// Whether every condition holds.
pub(crate) const READY: config::schema::Condition = config::schema::Condition::new(
    "ready",
    "every condition on the node holds, and every one the platform wants is set; the reason names those that don't",
);

/// Whether init runs every program it should.
pub(crate) const RUNNING: config::schema::Condition = config::schema::Condition::new(
    "running",
    "every program init starts is running, none restarting",
);
