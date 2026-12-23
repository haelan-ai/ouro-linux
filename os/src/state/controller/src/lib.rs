// SPDX-License-Identifier: MPL-2.0

//! The controller runtime.
//!
//! Controllers are the only things that change state. Each one says which
//! records it reads and which it writes, and has one step, `reconcile`,
//! that reads its inputs and makes its outputs match them. The runtime
//! watches the inputs through the store's socket and runs `reconcile`
//! whenever any of them changes.
//!
//! A run always reads the current state, so it never needs to know what
//! changed. That makes the runtime simple: changes that arrive together
//! cause one run, and a failed run is just tried again later.

use std::{
    error::Error,
    path::Path,
    sync::mpsc::{self, Sender},
    thread,
    time::Duration,
};

use store::{Collection, client::Client};

/// A controller: what it reads, what it writes, and how it converges.
pub trait Controller {
    /// Names the controller in what the runtime prints.
    fn name(&self) -> &str;

    /// The records it reads. Any change to them runs `reconcile`, as does
    /// the start of the runtime, so a controller with none runs once.
    fn inputs(&self) -> Vec<Collection>;

    /// What it claims beside the types it describes, which aren't records
    /// of a type: its namespace alone, to set conditions there. The
    /// records it writes are the types in [`described`](Self::described)
    /// and [`persisted`](Self::persisted).
    fn claims(&self) -> Vec<Collection> {
        Vec::new()
    }

    /// The config types it owns, each with its schema: intents, which the
    /// intake writes and the controller reads. The runtime claims them as
    /// intents with their schemas, which the store checks and publishes,
    /// beside the outputs.
    fn intents(&self) -> Vec<(Collection, String)> {
        Vec::new()
    }

    /// Those of its outputs known-good marks leave out, because they
    /// change all the time, such as processes. The runtime claims them as
    /// such.
    fn unmarked(&self) -> Vec<Collection> {
        Vec::new()
    }

    /// The records it writes, each type with its schema, as
    /// `config::schema::Described` publishes it, which the store publishes
    /// after its class. The runtime claims them before the first run, so
    /// the controller is their only writer, and the store refuses any write
    /// outside them.
    fn described(&self) -> Vec<(Collection, String)> {
        Vec::new()
    }

    /// Outputs that history must bring back, each with its schema.
    /// Claim them on every connection before reading any inputs. A
    /// controller with nothing new to write can still own saved rows.
    /// List each output here or in `described`, never in both.
    fn persisted(&self) -> Vec<(Collection, String)> {
        Vec::new()
    }

    /// The conditions it reads, each a namespace's and its name, such as
    /// `("network", "resolvable")`: each time one is set, changes or is
    /// cleared, it runs again, as for a change to an input record.
    fn conditions(&self) -> Vec<(String, String)> {
        Vec::new()
    }

    /// Reads the inputs and makes the outputs match. It must be safe to
    /// run any number of times.
    fn reconcile(&mut self, store: &mut Client) -> Result<(), Box<dyn Error>>;

    /// Called once, before the first run, with a trigger for changes the
    /// store doesn't see, such as the kernel's. A controller that reports
    /// on the outside world listens for them here, on a thread of its own,
    /// and pulls the trigger on each. Most controllers need nothing.
    fn start(&mut self, trigger: Trigger) {
        let _ = trigger;
    }
}

/// Wakes a controller for another run, from any thread.
#[derive(Clone)]
pub struct Trigger(Sender<()>);

impl Trigger {
    /// Asks for another run. Several pulls before the run starts make one
    /// run. Returns false once the runtime is gone.
    pub fn pull(&self) -> bool {
        self.0.send(()).is_ok()
    }
}

/// The wait before running again after a failure, or before watching again
/// after a watch ends. It doubles with each failure in a row, up to
/// `RETRY_DELAY_MAX`.
const RETRY_DELAY: Duration = Duration::from_millis(100);
const RETRY_DELAY_MAX: Duration = Duration::from_secs(5);

/// Runs `controller` against the store served on `socket`, forever.
pub fn run(mut controller: impl Controller, socket: &Path) -> ! {
    let name = controller.name().to_owned();
    println!(
        "{name}: reads {}, writes {}",
        list(&controller.inputs()),
        list(&outputs(&controller))
    );

    let (wake, woken) = mpsc::channel();
    for input in controller.inputs() {
        let socket = socket.to_owned();
        let wake = wake.clone();
        thread::spawn(move || watch(&socket, input, &wake));
    }

    let conditions = controller.conditions();
    if !conditions.is_empty() {
        let socket = socket.to_owned();
        let wake = wake.clone();
        thread::spawn(move || follow(&socket, &conditions, &wake));
    }

    controller.start(Trigger(wake.clone()));

    // A first run at start, so the controller converges at once, and one
    // with no inputs, which only reports what it observes, runs at all.
    let _ = wake.send(());

    // One connection, held across runs, holds the claim on the outputs.
    let mut store = None;
    let mut delay = RETRY_DELAY;
    loop {
        // Wait for a change, then take every other change that has arrived
        // since: one run covers them all. `wake` is held here, so this
        // never fails.
        let _ = woken.recv();
        while woken.try_recv().is_ok() {}

        let result = connected(&mut store, socket, &controller)
            .and_then(|client| controller.reconcile(client));

        match result {
            Ok(()) => delay = RETRY_DELAY,
            Err(err) => {
                // Start again on a fresh connection, in case this one broke.
                store = None;
                println!(
                    "{name}: reconcile failed: {err}; retrying in {} ms",
                    delay.as_millis()
                );
                thread::sleep(delay);
                delay = (delay * 2).min(RETRY_DELAY_MAX);
                let _ = wake.send(());
            }
        }
    }
}

/// The connection to the store, connecting and claiming its intents,
/// described outputs and namespace claims first if there is none.
fn connected<'a>(
    store: &'a mut Option<Client>,
    socket: &Path,
    controller: &impl Controller,
) -> Result<&'a mut Client, Box<dyn Error>> {
    if store.is_none() {
        let mut client = Client::connect(socket)?;
        let unmarked = controller.unmarked();
        // Intents first: claiming the outputs, verdicts among them, is
        // what makes a config owner its namespace's owner. Each carries
        // its schema for the store to check and publish.
        for (intent, schema) in &controller.intents() {
            client.claim_intent(std::slice::from_ref(intent), schema)?;
        }
        // Every output describes itself (rule 1): the outputs are the types
        // it describes. A namespace's claim alone is the only plain claim.
        for (output, schema) in &controller.described() {
            if unmarked.contains(output) {
                client.claim_unmarked_described(std::slice::from_ref(output), schema)?;
            } else {
                client.claim_described(std::slice::from_ref(output), schema)?;
            }
        }
        for (output, schema) in &controller.persisted() {
            client.claim_persisted_described(
                std::slice::from_ref(output),
                unmarked.contains(output),
                schema,
            )?;
        }
        let claims = controller.claims();
        if !claims.is_empty() {
            client.claim(&claims)?;
        }
        *store = Some(client);
    }
    Ok(store.as_mut().expect("just set"))
}

/// What `controller` writes: each type it describes, and what it claims
/// beside them.
fn outputs(controller: &impl Controller) -> Vec<Collection> {
    let mut outputs: Vec<Collection> = controller
        .described()
        .into_iter()
        .chain(controller.persisted())
        .map(|(collection, _)| collection)
        .collect();
    outputs.extend(controller.claims());
    outputs
}

/// Watches `input` and wakes the controller on every event, including the
/// first snapshot. If the watch ends, such as when the store drops it for
/// falling behind, it watches again: the new snapshot wakes the controller,
/// so nothing is missed.
fn watch(socket: &Path, input: Collection, wake: &Sender<()>) {
    let mut delay = RETRY_DELAY;
    loop {
        if let Ok(mut watch) = Client::connect(socket).and_then(|client| client.watch(&input)) {
            while watch.next_event().is_ok() {
                delay = RETRY_DELAY;
                if wake.send(()).is_err() {
                    return;
                }
            }
        }

        thread::sleep(delay);
        delay = (delay * 2).min(RETRY_DELAY_MAX);
    }
}

/// Follows `conditions` on a watch of the whole store, the only one that
/// sees conditions, waking the controller each time one of them is set,
/// changes or is cleared, and once for the watch's first snapshot. If the
/// watch ends, it watches again.
fn follow(socket: &Path, conditions: &[(String, String)], wake: &Sender<()>) {
    let named = |condition: &store::Condition| {
        conditions
            .iter()
            .any(|(namespace, name)| *namespace == condition.namespace && *name == condition.name)
    };
    let mut delay = RETRY_DELAY;
    loop {
        if let Ok(mut watch) = Client::connect(socket).and_then(Client::watch_all) {
            while let Ok(event) = watch.next_event() {
                delay = RETRY_DELAY;
                let ours = match &event {
                    store::Event::Snapshot(_) => true,
                    store::Event::Condition(condition) | store::Event::Cleared(condition) => {
                        named(condition)
                    }
                    _ => false,
                };
                if ours && wake.send(()).is_err() {
                    return;
                }
            }
        }

        thread::sleep(delay);
        delay = (delay * 2).min(RETRY_DELAY_MAX);
    }
}

fn list(collections: &[Collection]) -> String {
    let names: Vec<String> = collections.iter().map(ToString::to_string).collect();
    if names.is_empty() {
        "nothing".to_owned()
    } else {
        names.join(", ")
    }
}

#[cfg(test)]
mod tests;
