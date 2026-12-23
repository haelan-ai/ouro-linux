// SPDX-License-Identifier: MPL-2.0

use std::{
    fs,
    os::unix::net::UnixListener,
    path::PathBuf,
    process,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Instant,
};

use store::{Collection, Key, Store, server};

use super::*;

/// What the tests' output describes itself as.
const OUTPUT_SCHEMA: &str =
    "description: what a test controller writes from its input\ntype: map\nfields:\n";

const NAMESPACE: &str = "test";
const INPUT: &str = "test.Input.v1";
const OUTPUT: &str = "test.Output.v1";

/// Copies each input to an output of the same ID, upper-cased. It counts
/// its runs, can be made slow, and can be made to fail its first runs.
struct Upper {
    runs: Arc<AtomicUsize>,
    pause: Duration,
    failures: usize,
}

impl Controller for Upper {
    fn name(&self) -> &str {
        "upper"
    }

    fn inputs(&self) -> Vec<Collection> {
        vec![Collection::of(INPUT)]
    }

    fn described(&self) -> Vec<(Collection, String)> {
        vec![(Collection::of(OUTPUT), OUTPUT_SCHEMA.to_owned())]
    }

    fn reconcile(&mut self, store: &mut Client) -> Result<(), Box<dyn Error>> {
        let run = self.runs.fetch_add(1, Ordering::SeqCst);
        thread::sleep(self.pause);
        if run < self.failures {
            return Err("failing on purpose".into());
        }

        for input in store.list(&Collection::of(INPUT))? {
            let key = Key::of(OUTPUT, &input.key.id);
            let spec = input.spec.to_ascii_uppercase();
            match store.get(&key)? {
                None => drop(store.create(key, store::Written::sent(spec))?),
                Some(output) if output.spec != spec => {
                    drop(store.update(&key, output.version, store::Written::sent(spec))?);
                }
                Some(_) => {}
            }
        }
        Ok(())
    }
}

/// Serves a fresh store, starts `controller` against it, and returns the
/// socket's path.
fn start(name: &str, controller: Upper) -> PathBuf {
    let path = std::env::temp_dir().join(format!("controller-{}-{name}.sock", process::id()));
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    thread::spawn(move || server::serve(Arc::new(Store::new()), listener));

    let socket = path.clone();
    thread::spawn(move || run(controller, &socket));
    path
}

fn upper(runs: &Arc<AtomicUsize>) -> Upper {
    Upper {
        runs: Arc::clone(runs),
        pause: Duration::ZERO,
        failures: 0,
    }
}

/// Waits up to 5 seconds for output `id` to hold `spec`.
fn wait_for_output(store: &mut Client, id: &str, spec: &[u8]) {
    let key = Key::of(OUTPUT, id);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if store.get(&key).unwrap().is_some_and(|r| r.spec == spec) {
            return;
        }
        thread::sleep(Duration::from_millis(5));
    }
    panic!(
        "output {id} never became {:?}",
        String::from_utf8_lossy(spec)
    );
}

fn input(id: &str) -> Key {
    Key::of(INPUT, id)
}

/// A client that writes the inputs, as the test's stand-in for whatever
/// owns them.
fn input_writer(path: &std::path::Path) -> Client {
    let mut store = Client::connect(path).unwrap();
    store
        .claim_described(
            &[Collection::of(INPUT)],
            "description: a type for the test\n",
        )
        .unwrap();
    store
}

#[test]
fn output_follows_input() {
    let runs = Arc::new(AtomicUsize::new(0));
    let path = start("follows", upper(&runs));
    let mut store = input_writer(&path);

    let hello = store
        .create(input("greeting"), store::Written::sent(b"hello".to_vec()))
        .unwrap();
    wait_for_output(&mut store, "greeting", b"HELLO");

    store
        .update(
            &input("greeting"),
            hello.version,
            store::Written::sent(b"goodbye".to_vec()),
        )
        .unwrap();
    wait_for_output(&mut store, "greeting", b"GOODBYE");
    fs::remove_file(path).unwrap();
}

/// While a slow run is going, many changes arrive. They cause a few more
/// runs, not one each, and the last one sees the final input.
#[test]
fn changes_that_arrive_together_cause_one_run() {
    const CHANGES: usize = 50;

    let runs = Arc::new(AtomicUsize::new(0));
    let path = start(
        "together",
        Upper {
            pause: Duration::from_millis(100),
            ..upper(&runs)
        },
    );
    let mut store = input_writer(&path);

    let mut record = store
        .create(input("count"), store::Written::sent(b"0".to_vec()))
        .unwrap();
    for n in 1..=CHANGES {
        let spec = n.to_string().into_bytes();
        record = store
            .update(&input("count"), record.version, store::Written::sent(spec))
            .unwrap();
    }
    wait_for_output(&mut store, "count", CHANGES.to_string().as_bytes());

    let runs = runs.load(Ordering::SeqCst);
    assert!(
        runs < 10,
        "{runs} runs for {CHANGES} changes: they were not combined"
    );
    fs::remove_file(path).unwrap();
}

/// A run that fails is tried again, with no new change to wake it.
#[test]
fn failed_run_is_retried() {
    let runs = Arc::new(AtomicUsize::new(0));
    let path = start(
        "retried",
        Upper {
            failures: 2,
            ..upper(&runs)
        },
    );
    let mut store = input_writer(&path);

    store
        .create(input("greeting"), store::Written::sent(b"hello".to_vec()))
        .unwrap();
    wait_for_output(&mut store, "greeting", b"HELLO");

    assert!(runs.load(Ordering::SeqCst) >= 3);
    fs::remove_file(path).unwrap();
}

/// The runtime claims the outputs, so nothing else can write them.
#[test]
fn outputs_are_the_controllers_alone() {
    let runs = Arc::new(AtomicUsize::new(0));
    let path = start("alone", upper(&runs));
    let mut store = input_writer(&path);
    store
        .create(input("greeting"), store::Written::sent(b"hello".to_vec()))
        .unwrap();
    wait_for_output(&mut store, "greeting", b"HELLO");

    let output = Key::of(OUTPUT, "greeting");
    assert!(matches!(
        store.create(output, store::Written::sent(b"forged".to_vec())),
        Err(store::client::Error::Store(store::Error::Unclaimed(_)))
    ));
    assert!(matches!(
        store.claim_described(
            &[Collection::of(OUTPUT)],
            "description: a type for the test\n"
        ),
        Err(store::client::Error::Store(store::Error::Claimed(_)))
    ));
    fs::remove_file(path).unwrap();
}

/// An idle writer has no new data to report. Its old data still has
/// to return, even if the first reconciliation never writes a record.
#[test]
fn idle_writer_recovers_on_connection_in_either_startup_order() {
    const TYPE: &str = "test.Removal.v1.state";
    const SCHEMA: &str = "description: An entry previously removed\ntype: map\nfields:\n  - name: label\n    type: text\n    description: Entry label\n";
    struct Idle;
    impl Controller for Idle {
        fn name(&self) -> &str {
            "idle"
        }
        fn inputs(&self) -> Vec<Collection> {
            Vec::new()
        }
        fn persisted(&self) -> Vec<(Collection, String)> {
            vec![(Collection::of(TYPE), SCHEMA.to_owned())]
        }
        fn unmarked(&self) -> Vec<Collection> {
            vec![Collection::of(TYPE)]
        }
        fn reconcile(&mut self, _: &mut Client) -> Result<(), Box<dyn Error>> {
            Ok(())
        }
    }

    let key = Key::of(TYPE, "previous");
    let description = Key::new(NAMESPACE, &format!("{TYPE}.schema"), "default");
    let types = [key.collection()];
    let first = Store::new();
    let writer = first.writer();
    first
        .claim_unmarked_described(writer, &types, SCHEMA)
        .unwrap();
    first.persist(writer, &types).unwrap();
    let saved = vec![
        (description.clone(), first.get(&description).unwrap().spec),
        (key.clone(), b"label: retired\n".to_vec()),
    ];
    assert_eq!(outputs(&Idle), types);
    for snapshot_first in [false, true] {
        let db = Arc::new(Store::new());
        let path =
            std::env::temp_dir().join(format!("idle-{}-{snapshot_first}.sock", process::id()));
        let listener = UnixListener::bind(&path).unwrap();
        let server = db.clone();
        thread::spawn(move || server::serve(server, listener));
        if snapshot_first {
            db.restore(saved.clone());
            assert!(db.get(&key).is_none());
        }
        let mut socket = None;
        let client = connected(&mut socket, &path, &Idle).unwrap();
        if !snapshot_first {
            db.restore(saved.clone());
        }
        assert!(db.persists(&types[0]));
        for (address, contents) in &saved {
            assert_eq!(&client.get(address).unwrap().unwrap().spec, contents);
        }
        fs::remove_file(path).unwrap();
    }
}

/// Observes the outside world rather than the store: no inputs.
struct Census {
    runs: Arc<AtomicUsize>,
}

impl Controller for Census {
    fn name(&self) -> &str {
        "census"
    }

    fn inputs(&self) -> Vec<Collection> {
        Vec::new()
    }

    fn described(&self) -> Vec<(Collection, String)> {
        vec![(Collection::of(OUTPUT), OUTPUT_SCHEMA.to_owned())]
    }

    fn reconcile(&mut self, store: &mut Client) -> Result<(), Box<dyn Error>> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        store.create(
            Key::of(OUTPUT, "seen"),
            store::Written::sent(b"SEEN".to_vec()),
        )?;
        Ok(())
    }
}

/// A controller with no inputs still runs once, at start.
#[test]
fn controller_without_inputs_runs_once() {
    let path = std::env::temp_dir().join(format!("controller-{}-census.sock", process::id()));
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    thread::spawn(move || server::serve(Arc::new(Store::new()), listener));

    let runs = Arc::new(AtomicUsize::new(0));
    let controller = Census {
        runs: Arc::clone(&runs),
    };
    let socket = path.clone();
    thread::spawn(move || run(controller, &socket));

    let mut store = Client::connect(&path).unwrap();
    wait_for_output(&mut store, "seen", b"SEEN");
    thread::sleep(Duration::from_millis(100));
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    fs::remove_file(path).unwrap();
}

/// Reports a counter kept outside the store, and is told of changes to it
/// through its trigger.
struct Outside {
    value: Arc<AtomicUsize>,
    trigger: Arc<std::sync::Mutex<Option<Trigger>>>,
}

impl Controller for Outside {
    fn name(&self) -> &str {
        "outside"
    }

    fn inputs(&self) -> Vec<Collection> {
        Vec::new()
    }

    fn described(&self) -> Vec<(Collection, String)> {
        vec![(Collection::of(OUTPUT), OUTPUT_SCHEMA.to_owned())]
    }

    fn start(&mut self, trigger: Trigger) {
        *self.trigger.lock().unwrap() = Some(trigger);
    }

    fn reconcile(&mut self, store: &mut Client) -> Result<(), Box<dyn Error>> {
        let key = Key::of(OUTPUT, "value");
        let spec = self.value.load(Ordering::SeqCst).to_string().into_bytes();
        match store.get(&key)? {
            None => drop(store.create(key, store::Written::sent(spec))?),
            Some(r) if r.spec != spec => {
                drop(store.update(&key, r.version, store::Written::sent(spec))?)
            }
            Some(_) => {}
        }
        Ok(())
    }
}

/// A change outside the store, made known by pulling the trigger, causes a
/// run.
#[test]
fn trigger_runs_the_controller() {
    let path = std::env::temp_dir().join(format!("controller-{}-outside.sock", process::id()));
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    thread::spawn(move || server::serve(Arc::new(Store::new()), listener));

    let value = Arc::new(AtomicUsize::new(1));
    let trigger = Arc::new(std::sync::Mutex::new(None));
    let controller = Outside {
        value: Arc::clone(&value),
        trigger: Arc::clone(&trigger),
    };
    let socket = path.clone();
    thread::spawn(move || run(controller, &socket));

    let mut store = Client::connect(&path).unwrap();
    wait_for_output(&mut store, "value", b"1");

    value.store(2, Ordering::SeqCst);
    let trigger = trigger.lock().unwrap().clone().expect("start was called");
    assert!(trigger.pull());
    wait_for_output(&mut store, "value", b"2");
    fs::remove_file(path).unwrap();
}

/// Counts its runs, and reads a condition another writer sets.
struct Follower {
    runs: Arc<AtomicUsize>,
}

impl Controller for Follower {
    fn name(&self) -> &str {
        "follower"
    }

    fn inputs(&self) -> Vec<Collection> {
        Vec::new()
    }

    fn conditions(&self) -> Vec<(String, String)> {
        vec![("network".to_owned(), "resolvable".to_owned())]
    }

    fn reconcile(&mut self, _: &mut Client) -> Result<(), Box<dyn Error>> {
        self.runs.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

/// A controller that names a condition runs again when another writer sets
/// it, and not when an unnamed condition changes.
#[test]
fn a_condition_it_names_runs_it_again() {
    let runs = Arc::new(AtomicUsize::new(0));
    let path = std::env::temp_dir().join(format!("controller-{}-conditions.sock", process::id()));
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    thread::spawn(move || server::serve(Arc::new(Store::new()), listener));
    let socket = path.clone();
    let follower = Follower {
        runs: Arc::clone(&runs),
    };
    thread::spawn(move || run(follower, &socket));

    let settled = |runs: &Arc<AtomicUsize>| {
        let mut last = runs.load(Ordering::SeqCst);
        loop {
            thread::sleep(Duration::from_millis(200));
            let now = runs.load(Ordering::SeqCst);
            if now == last && now > 0 {
                return now;
            }
            last = now;
        }
    };
    let before = settled(&runs);

    let mut network = Client::connect(&path).unwrap();
    network
        .claim(&[Collection::in_namespace("network")])
        .unwrap();
    network
        .describe(
            "network",
            "the node's network",
            &[("online", "a link is up"), ("resolvable", "names resolve")],
        )
        .unwrap();
    network
        .set_condition("network", "online", true, "")
        .unwrap();
    assert_eq!(settled(&runs), before, "an unnamed condition ran it");
    network
        .set_condition("network", "resolvable", true, "")
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while runs.load(Ordering::SeqCst) == before {
        assert!(
            Instant::now() < deadline,
            "the named condition never ran it"
        );
        thread::sleep(Duration::from_millis(10));
    }
    let _ = fs::remove_file(path);
}

/// A controller with config intents publishes each kind's schema at claim
/// time, before `reconcile` runs.
struct ConfigOwner;

impl Controller for ConfigOwner {
    fn name(&self) -> &str {
        "config-owner"
    }

    fn inputs(&self) -> Vec<Collection> {
        Vec::new()
    }

    fn intents(&self) -> Vec<(Collection, String)> {
        vec![(
            Collection::new(NAMESPACE, "test.Setting.v1"),
            "description: a test setting\ntype: map\nfields:\n  - name: name\n    type: text\n    description: its name\n"
                .to_owned(),
        )]
    }

    fn reconcile(&mut self, _: &mut Client) -> Result<(), Box<dyn Error>> {
        Ok(())
    }
}

#[test]
fn controller_claims_config_intents_with_their_schemas() {
    let path = std::env::temp_dir().join(format!("controller-{}-intents.sock", process::id()));
    let _ = fs::remove_file(&path);
    let listener = UnixListener::bind(&path).unwrap();
    thread::spawn(move || server::serve(Arc::new(Store::new()), listener));

    let socket = path.clone();
    thread::spawn(move || run(ConfigOwner, &socket));

    let mut store = Client::connect(&path).unwrap();
    let key = Key::new(NAMESPACE, "test.Setting.v1.schema", "default");
    let deadline = Instant::now() + Duration::from_secs(5);
    let schema = loop {
        if let Some(record) = store.get(&key).unwrap() {
            break String::from_utf8(record.spec).unwrap();
        }
        assert!(
            Instant::now() < deadline,
            "config kind schema never appeared"
        );
        thread::sleep(Duration::from_millis(5));
    };
    assert!(schema.starts_with("class: intent\ndescription: a test setting\n"));
    let _ = fs::remove_file(path);
}
