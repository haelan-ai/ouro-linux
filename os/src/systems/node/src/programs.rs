// SPDX-License-Identifier: MPL-2.0

//! The node's programs: each one init keeps running, published as
//! `node.Program.v1.state/<name>`, such as `network`, from the status
//! files init writes under `/run/node/run/init/`:
//!
//! ```text
//! program: /bin/plugins/network
//! state: running
//! pid: 42
//! restarts: 2
//! exit: signal SIGKILL
//! ```
//!
//! `state` is `running` or `restarting`; `pid` is there while it runs,
//! and `exit` once it has ended. A program links to its process by `pid`.
//!
//! It also sets the condition `node/running`: true while every program
//! runs, and naming the ones that don't.
//!
//! It reads the files at start, and again whenever inotify says one
//! changed.

use std::{error::Error, fs, thread};

use config::foundation::{Comparison, RESTARTS, standard};
use config::schema::{Described, Nature, Nature::Fact, Observed, Shape};
use controller::{Controller, Trigger};
use platform::syscall::inotify::{self, Watch};
use store::{Collection, Key, client::Client};

const NAMESPACE: &str = "node";
config::foundation::kind! { "node.Program.v1" { state => PROGRAM_STATE } }
config::foundation::kind! { "node.System.v1" { state => SYSTEM_STATE } }

/// A program init runs, described.
const PROGRAM: Described = Described::new(
    PROGRAM_STATE,
    "a program init runs, and how it stands",
    &[
        field("program", Shape::Text, Fact, "the program init runs"),
        field(
            "state",
            Shape::Text,
            Fact,
            "running or restarting, or for init stopping",
        ),
        field(
            "pid",
            Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            Nature::Defined(standard::IDENTIFIER, Comparison::Sample),
            "its process's ID, while it runs",
        ),
        Observed::counter(
            "restarts",
            RESTARTS,
            "how often init has started it again this boot",
        )
        .compared(Comparison::Change),
        field("exit", Shape::Text, Fact, "how it last ended"),
        field(
            "plugin",
            Shape::Bool,
            Fact,
            "whether it is a plugin, a program that speaks to the store: its declaration names a type it writes or a permission",
        ),
        field(
            "cgroup",
            Shape::Text,
            Fact,
            "the cgroup init runs it in, by its path",
        ),
        field(
            "memory-max",
            Shape::Text,
            Fact,
            "the memory the kernel holds its cgroup to, as memory.max says it: bytes, or max",
        ),
        field(
            "cpu-max",
            Shape::Text,
            Fact,
            "the CPU time the kernel holds its cgroup to, as cpu.max says it: a quota and its period in microseconds, or max",
        ),
        field(
            "phase",
            Shape::Text,
            Fact,
            "for init, shutting-down or rebooting, as the node goes down",
        ),
        field(
            "extension",
            Shape::Text,
            Fact,
            "the extension it comes from, if one",
        ),
        field(
            "description",
            Shape::Text,
            Fact,
            "what the program is, as its signed declaration says it",
        ),
    ],
);

/// A system, the programs of one namespace, described.
const SYSTEM: Described = Described::new(
    SYSTEM_STATE,
    "a system on the node: its layer, and the programs that make it",
    &[
        field(
            "layer",
            Shape::Text,
            Fact,
            "the layer it sits in, from the bottom up",
        ),
        field(
            "programs",
            Shape::List(&Shape::Text),
            Fact,
            "the programs that belong to this system, as init names them",
        ),
    ],
)
.linked(&[("programs", PROGRAM_STATE)]);

const fn field(
    name: &'static str,
    shape: Shape,
    nature: Nature,
    description: &'static str,
) -> Observed {
    Observed {
        name,
        shape,
        nature,
        description,
    }
}

/// Each system's layer, from the bottom up: the one table the console and
/// ouro group the node by. A trial: a line here is all a layer change
/// takes, until the layers settle and the folders follow them.
const LAYERS: [(&str, &str); 17] = [
    ("trust", "security"),
    ("tee", "security"),
    ("cluster", "security"),
    ("init", "machine"),
    ("node", "machine"),
    ("state", "machine"),
    ("storage", "machine"),
    ("network", "machine"),
    ("time", "machine"),
    ("boot", "machine"),
    ("kernel", "machine"),
    ("install", "machine"),
    ("config", "control"),
    ("inference", "service"),
    ("gpu", "service"),
    ("api", "access"),
    ("console", "access"),
];

/// The system a program belongs to, from where init runs it:
/// `/bin/plugins/storage/devices` is storage's, `/bin/state` state's;
/// anything else, such as a test program, is its own.
fn system(program: &str) -> &str {
    let path = program
        .strip_prefix("/bin/plugins/")
        .or_else(|| program.strip_prefix("/bin/"))
        .or_else(|| program.strip_prefix('/'));
    let path = path.unwrap_or(program);
    path.split('/').next().unwrap_or(path)
}

/// A system's layer, or `test` for one the table doesn't name.
fn layer(system: &str) -> &'static str {
    LAYERS
        .iter()
        .find(|(name, _)| *name == system)
        .map_or("test", |(_, layer)| layer)
}

/// Where init writes its status files.
const STATUS: &str = platform::plugin::status::DIR;
const STATUS_PATH: &std::ffi::CStr = c"/run/node/run/init";

pub struct Programs(pub(crate) platform::plugin::Inventory);

impl Controller for Programs {
    fn name(&self) -> &str {
        "node"
    }

    fn inputs(&self) -> Vec<Collection> {
        Vec::new()
    }

    /// The PID identifies a process during this run. Restarts are counted
    /// across runs and a change to that count matters to comparisons.
    fn described(&self) -> Vec<(Collection, String)> {
        vec![
            (Collection::of(PROGRAM_STATE), PROGRAM.published(&[], &[])),
            (
                Collection::of(SYSTEM_STATE),
                SYSTEM.published(
                    &[],
                    &[("programs", config::schema::Mark::Relation, "member")],
                ),
            ),
        ]
    }

    /// Runs again whenever a status file changes.
    fn start(&mut self, trigger: Trigger) {
        thread::spawn(move || {
            let events = inotify::CLOSE_WRITE | inotify::MOVED_TO | inotify::DELETE;
            let mut watch = match fs::create_dir_all(STATUS)
                .map_err(|err| err.to_string())
                .and_then(|()| Watch::new(STATUS_PATH, events).map_err(|err| err.to_string()))
            {
                Ok(watch) => watch,
                Err(err) => {
                    println!("node: watching {STATUS} failed: {err}");
                    return;
                }
            };
            while watch.wait().is_ok() && trigger.pull() {}
        });
    }

    fn reconcile(&mut self, store: &mut Client) -> Result<(), Box<dyn Error>> {
        let programs = programs(&self.0)?;

        for (name, spec) in &programs {
            let key = Key::of(PROGRAM_STATE, name);
            match store.get(&key)? {
                None => drop(store.create(key, spec.clone())?),
                Some(published) if published.spec != spec.to_bytes() => {
                    drop(store.update(&key, published.version, spec.clone())?);
                }
                Some(_) => {}
            }
        }
        for published in store.list(&Collection::of(PROGRAM_STATE))? {
            if !programs.iter().any(|(name, _)| *name == published.key.id) {
                store.delete(&published.key, published.version)?;
            }
        }

        // Each system: its layer and its programs, as init names them.
        let mut systems: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        for (name, spec) in &programs {
            let read = store::Read::of(&spec.to_bytes());
            let path = read.get("program").unwrap_or(name);
            systems
                .entry(system(path).to_owned())
                .or_default()
                .push(name.clone());
        }
        for (system, members) in &systems {
            let key = Key::of(SYSTEM_STATE, system);
            let mut fields = vec![(config::field!(SYSTEM, "layer"), layer(system).to_owned())];
            fields.extend(
                members
                    .iter()
                    .map(|name| (config::field!(SYSTEM, "programs"), name.clone())),
            );
            let spec = SYSTEM.write(&fields, "kernel");
            match store.get(&key)? {
                None => drop(store.create(key, spec)?),
                Some(published) if published.spec != spec.to_bytes() => {
                    drop(store.update(&key, published.version, spec)?);
                }
                Some(_) => {}
            }
        }
        for published in store.list(&Collection::of(SYSTEM_STATE))? {
            if !systems.contains_key(&published.key.id) {
                store.delete(&published.key, published.version)?;
            }
        }

        let stopped: Vec<&str> = programs
            .iter()
            .filter(|(_, spec)| store::Read::of(&spec.to_bytes()).get("state") != Some("running"))
            .map(|(name, _)| name.as_str())
            .collect();
        let reason = match stopped.as_slice() {
            [] if programs.is_empty() => "init has started nothing yet".to_owned(),
            [] => String::new(),
            stopped => format!("{} not running", stopped.join(", ")),
        };
        let running = !programs.is_empty() && stopped.is_empty();
        crate::NODE.describe(store, &[crate::READY, crate::RUNNING])?;
        // Each program's state decides it.
        let decides: Vec<String> = programs
            .iter()
            .map(|(name, _)| Key::of(PROGRAM_STATE, name).field("state"))
            .collect();
        store.set_condition_from(NAMESPACE, crate::RUNNING.name(), running, &reason, &decides)?;
        Ok(())
    }
}

/// Join init's changing status to the declarations it admitted. A file
/// on an extension's own mount cannot describe a program for the node.
fn programs(
    inventory: &platform::plugin::Inventory,
) -> Result<Vec<(String, store::Written)>, Box<dyn Error>> {
    let mut programs = Vec::new();
    for entry in fs::read_dir(STATUS)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // Init's files being written start with a dot.
        if name.starts_with('.') {
            continue;
        }
        let Ok(status) = fs::read_to_string(entry.path()) else {
            continue;
        };
        // init's status file, as this type names its fields, and whether
        // the program is a plugin, from its declaration.
        let mut lines = PROGRAM.fields_of_file(&status)?;
        if let Some(declared) = inventory
            .programs()
            .iter()
            .find(|program| program.name == name)
        {
            let plugin = !declared.types.is_empty() || !declared.permissions.is_empty();
            lines.push((config::field!(PROGRAM, "plugin"), plugin.to_string()));
            lines.push((
                config::field!(PROGRAM, "description"),
                declared.description.clone(),
            ));
        }
        // init's own list says to run it: nothing configured it.
        programs.push((name, PROGRAM.write(&lines, "kernel")));
    }
    // init itself, PID 1, which keeps no status file while it runs, and
    // writes one, `phase=` shutting-down or rebooting, as the node goes down.
    if !programs.iter().any(|(name, _)| name == "init") {
        programs.push((
            "init".to_owned(),
            PROGRAM.write(
                &[
                    (config::field!(PROGRAM, "program"), "/init".to_owned()),
                    (config::field!(PROGRAM, "state"), "running".to_owned()),
                    (config::field!(PROGRAM, "pid"), "1".to_owned()),
                    (config::field!(PROGRAM, "restarts"), "0".to_owned()),
                ],
                "kernel",
            ),
        ));
    }
    programs.sort();
    Ok(programs)
}

#[test]
fn process_identity_is_a_sample_but_restarts_are_comparable_counts() {
    let schema = PROGRAM.published(&[], &[]);
    store::described::check(&schema, store::described::Kind::State).unwrap();
    let shape = store::described::shape(&schema).unwrap();
    assert_eq!(
        store::described::samples(&shape)
            .into_iter()
            .collect::<Vec<_>>(),
        ["pid"]
    );
    let series = store::described::series(&shape);
    assert_eq!(series.len(), 1);
    assert_eq!(series[0].get("name").unwrap().as_str(), Some("restarts"));
    assert_eq!(
        series[0].get("unit-definition").unwrap().as_str(),
        Some(RESTARTS.key.address().as_str())
    );
    assert!(schema.contains(&standard::IDENTIFIER.key.address()));
}
