// SPDX-License-Identifier: MPL-2.0

//! The kernel plugin: publishes what the kernel holds, starting with each
//! process on the node, as `kernel.Process.v1.state/<pid>`, read from `/proc`:
//!
//! ```text
//! command=/bin/plugins/network
//! arguments=--verbose
//! parent=1
//! user=0
//! started=2026-12-12T04:30:33Z
//! ```
//!
//! Only what a process is, never how busy: a process appears when it
//! starts and goes away when it ends, and nothing in between changes, so
//! watchers aren't flooded. CPU and memory are for reading on demand.
//! Kernel threads, which have no command line, are left out.
//!
//! It reads `/proc` at start, and again when the kernel's process events
//! (the proc connector) report a fork, an exec or an exit, at most once a
//! second, so a process that lives less than that may never appear.
//!
//! It also publishes each loaded kernel module, as
//! `kernel.Module.v1.state/<name>`, from `/proc/modules` and
//! `/sys/module/<name>/taint`, on the same reads:
//!
//! ```text
//! state=live
//! size=8155136
//! references=0
//! users=nvgpu
//! source=kernel
//! ```
//!
//! `users` is a line for each module using it, and `taint` appears only
//! when the module taints the kernel. A node loads only modules its kernel
//! build signed, so every one published passed that check.
//!
//! And what the image asks of the kernel, held against the kernel that
//! runs (`requirements`): `kernel.Option.v1.state/<CONFIG_NAME>`,
//! `kernel.Parameter.v1.state/<option>` and the condition
//! `kernel/hardened`.
//!
//! And why the boot before died, when the kernel did: each dump pstore
//! kept, as `kernel.Crash.v1.telemetry/<when>`, persisted (`crashes`).
//!
//! And a driver's faults, each line of the kernel's own log, live or in
//! the boot before's dump, that fits a fault line the image's driver set
//! declares, as `kernel.Fault.v1.telemetry/<driver>.<device>.<code>`
//! (`faults`).

mod crashes;
mod faults;
mod requirements;

use std::{
    collections::BTreeMap,
    error::Error,
    fs,
    path::Path,
    thread,
    time::{Duration, SystemTime},
};

use controller::{Controller, Trigger};
use platform::syscall::netlink::Netlink;
use store::{Collection, Key, SOCKET, client::Client};

const NAMESPACE: &str = "kernel";
const PROCESS_STATE: &str = "kernel.Process.v1.state";
const MODULE_STATE: &str = "kernel.Module.v1.state";

/// The connector index of process events, and the listen request's code.
const CN_IDX_PROC: u32 = 1;
const PROC_CN_MCAST_LISTEN: u32 = 1;
/// The netlink message type of a message that is complete in itself.
const NLMSG_DONE: u16 = 3;

/// The kernel's clock ticks per second in `/proc/<pid>/stat`, fixed by the
/// ABI on arm64.
const TICKS: u64 = 100;

/// The shortest time between two reads of `/proc`.
const SETTLE: Duration = Duration::from_secs(1);

#[derive(Default)]
struct Kernel {
    /// What the image asks of the kernel, held against it, worked out
    /// once: neither changes while the kernel runs.
    held: Option<platform::plugin::kernel::Held>,
    /// When each process started, by PID and the kernel's start ticks,
    /// worked out once: the wall clock may be stepped later, and a
    /// process's start shouldn't seem to move with it.
    started: BTreeMap<(u32, u64), String>,
}

impl Controller for Kernel {
    fn name(&self) -> &str {
        "kernel"
    }

    /// The programs init keeps running, to say which process is whose.
    fn inputs(&self) -> Vec<Collection> {
        vec![Collection::new("node", "node.Program.v1.state")]
    }

    /// Its observed state's fields, each a fact or a measurement.
    fn described(&self) -> Vec<(Collection, String)> {
        vec![
            (
                Collection::new(NAMESPACE, PROCESS_STATE),
                PROCESSES.published(&[], PROCESS_MARKS),
            ),
            (
                Collection::new(NAMESPACE, MODULE_STATE),
                MODULES.published(
                    &[],
                    &[
                        ("size", config::schema::Mark::Shareable, "yes"),
                        ("references", config::schema::Mark::Shareable, "yes"),
                    ],
                ),
            ),
            (
                Collection::new(NAMESPACE, requirements::OPTION_STATE),
                OPTIONS.published(&[], &[]),
            ),
            (
                Collection::new(NAMESPACE, requirements::PARAMETER_STATE),
                PARAMETERS.published(&[], &[]),
            ),
        ]
    }

    /// Processes come and go all the time: marks leave them out.
    fn unmarked(&self) -> Vec<Collection> {
        vec![Collection::new(NAMESPACE, PROCESS_STATE)]
    }

    /// Runs again after the kernel's process events, at most once a second.
    fn start(&mut self, trigger: Trigger) {
        thread::spawn(move || {
            let socket = match listen() {
                Ok(socket) => socket,
                Err(err) => {
                    println!("kernel: listening for process events failed: {err}");
                    return;
                }
            };
            let mut buf = vec![0; 16 << 10];
            loop {
                // A full socket buffer is an error too, and as good a
                // reason to look again.
                let _ = socket.receive(&mut buf);
                if !trigger.pull() {
                    return;
                }
                thread::sleep(SETTLE);
            }
        });
    }

    fn reconcile(&mut self, store: &mut Client) -> Result<(), Box<dyn Error>> {
        // The programs init keeps running, by PID, to name each one's
        // process's cause.
        let mut programs = BTreeMap::new();
        for program in store.list(&Collection::new("node", "node.Program.v1.state"))? {
            if let Some(pid) = platform::plugin::status::field(&program.spec, "pid")
                .and_then(|pid| pid.parse::<u32>().ok())
            {
                programs.insert(pid, program.key.id.clone());
            }
        }
        let processes = self.processes(&programs)?;

        for (pid, spec) in &processes {
            let key = Key::new(NAMESPACE, PROCESS_STATE, pid);
            match store.get(&key)? {
                None => drop(store.create(key, spec.clone())?),
                Some(published) if published.spec != spec.to_bytes() => {
                    drop(store.update(&key, published.version, spec.clone())?);
                }
                Some(_) => {}
            }
        }
        for published in store.list(&Collection::new(NAMESPACE, PROCESS_STATE))? {
            if !processes.contains_key(&published.key.id) {
                store.delete(&published.key, published.version)?;
            }
        }

        let modules = modules()?;
        for (name, spec) in &modules {
            let key = Key::new(NAMESPACE, MODULE_STATE, name);
            match store.get(&key)? {
                None => drop(store.create(key, spec.clone())?),
                Some(published) if published.spec != spec.to_bytes() => {
                    drop(store.update(&key, published.version, spec.clone())?);
                }
                Some(_) => {}
            }
        }
        for published in store.list(&Collection::new(NAMESPACE, MODULE_STATE))? {
            if !modules.contains_key(&published.key.id) {
                store.delete(&published.key, published.version)?;
            }
        }

        // What the image asks of the kernel. An image without the list,
        // as an older one, publishes none.
        if self.held.is_none() {
            let asked = match fs::read_to_string(platform::plugin::kernel::PATH) {
                Ok(text) => platform::plugin::kernel::decode(&text)?,
                Err(_) => Vec::new(),
            };
            let cmdline = fs::read_to_string("/proc/cmdline")?;
            self.held = Some(platform::plugin::kernel::hold(&asked, &cmdline));
        }
        let held = self.held.as_ref().expect("held above");
        let mut wrote = false;
        for (described, records) in [(&OPTIONS, &held.options), (&PARAMETERS, &held.parameters)] {
            let r#type = described.r#type();
            let published: BTreeMap<String, (u64, Vec<u8>)> = store
                .list(&Collection::new(NAMESPACE, r#type))?
                .into_iter()
                .map(|record| (record.key.id, (record.version, record.spec)))
                .collect();
            for (id, spec) in records {
                // What the platform's library worked out, as this type
                // names its fields: one it doesn't describe is refused.
                let spec = described.write(&described.fields_of(spec)?, "kernel");
                let key = Key::new(NAMESPACE, r#type, id);
                match published.get(id) {
                    None => drop(store.create(key, spec)?),
                    Some((version, have)) if *have != spec.to_bytes() => {
                        drop(store.update(&key, *version, spec)?);
                    }
                    Some(_) => continue,
                }
                wrote = true;
            }
            for (id, (version, _)) in &published {
                if !records.contains_key(id) {
                    store.delete(&Key::new(NAMESPACE, r#type, id), *version)?;
                }
            }
        }
        // Set again whenever the records were, as after the store came
        // back without them.
        if wrote {
            KERNEL_DESCRIBED.describe(store, &[HARDENED])?;
            // Judged from every option and parameter, as published.
            let judged = [OPTIONS.r#type(), PARAMETERS.r#type()]
                .map(|r#type| format!("{NAMESPACE}/{type}/*"));
            store.set_condition_from(
                NAMESPACE,
                HARDENED.name(),
                held.status,
                &held.reason,
                &judged,
            )?;
        }
        Ok(())
    }
}

impl Kernel {
    /// Every process but kernel threads, by PID, with its spec.
    fn processes(
        &mut self,
        programs: &BTreeMap<u32, String>,
    ) -> Result<BTreeMap<String, store::Written>, Box<dyn Error>> {
        let boot = boot_time()?;
        let mut processes = BTreeMap::new();
        let mut seen = Vec::new();
        for entry in fs::read_dir("/proc")? {
            let entry = entry?;
            let Some(pid) = entry
                .file_name()
                .to_str()
                .and_then(|n| n.parse::<u32>().ok())
            else {
                continue;
            };
            // A process can end while it is read: leave it out.
            let Some((parent, ticks, arguments, user)) = read(pid) else {
                continue;
            };
            let Some((command, arguments)) = arguments.split_first() else {
                // No command line: a kernel thread.
                continue;
            };
            let started = self
                .started
                .entry((pid, ticks))
                .or_insert_with(|| {
                    let at = boot + Duration::from_millis(ticks * 1000 / TICKS);
                    store::utc(at)
                })
                .clone();
            seen.push((pid, ticks));

            let mut spec = vec![(config::field!(PROCESSES, "command"), command.clone())];
            if !arguments.is_empty() {
                spec.push((config::field!(PROCESSES, "arguments"), arguments.join(" ")));
            }
            spec.push((config::field!(PROCESSES, "parent"), parent.to_string()));
            spec.push((config::field!(PROCESSES, "user"), user.to_string()));
            spec.push((config::field!(PROCESSES, "started"), started));
            // A program init keeps running was caused by that; anything
            // else, by nothing configured.
            let source = programs.get(&pid).map_or_else(
                || "kernel".to_owned(),
                |name| format!("node/node.Program.v1.state/{name}"),
            );
            processes.insert(pid.to_string(), PROCESSES.write(&spec, &source));
        }
        self.started.retain(|key, _| seen.contains(key));
        Ok(processes)
    }
}

/// A process, described.
const PROCESSES: config::schema::Described = config::schema::Described::new(
    PROCESS_STATE,
    "a process the kernel runs, but its own threads: what it runs, its parent and its user",
    PROCESS,
);

/// A module, described.
const MODULES: config::schema::Described = config::schema::Described::new(
    MODULE_STATE,
    "a kernel module loaded, or one that failed to load, and why",
    MODULE,
);

/// Options, described.
const OPTIONS: config::schema::Described = config::schema::Described::new(
    requirements::OPTION_STATE,
    "a kernel option the node needs, and whether the running kernel has it",
    requirements::OPTION,
);

/// Parameters, described.
const PARAMETERS: config::schema::Described = config::schema::Described::new(
    requirements::PARAMETER_STATE,
    "a kernel parameter the node needs, and whether the running kernel has it set so",
    requirements::PARAMETER,
);

/// A process's parent, start in ticks since boot, command line and user,
/// from `/proc/<pid>`.
fn read(pid: u32) -> Option<(u32, u64, Vec<String>, u32)> {
    let dir = Path::new("/proc").join(pid.to_string());
    let stat = fs::read_to_string(dir.join("stat")).ok()?;
    // `pid (comm) state ppid ...`: the name can hold spaces and brackets,
    // so the fields start after its last `)`.
    let fields: Vec<&str> = stat[stat.rfind(')')? + 2..].split(' ').collect();
    let parent = fields.get(1)?.parse().ok()?;
    let ticks = fields.get(19)?.parse().ok()?;

    let cmdline = fs::read(dir.join("cmdline")).ok()?;
    let arguments = cmdline
        .split(|&b| b == 0)
        .filter(|part| !part.is_empty())
        .map(|part| String::from_utf8_lossy(part).into_owned())
        .collect();

    let status = fs::read_to_string(dir.join("status")).ok()?;
    let user = status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()?;
    Some((parent, ticks, arguments, user))
}

/// A line of `/proc/modules`, `name size references users, state
/// address`, as its module's name and fields: `references` left out where
/// the kernel keeps no count and gives `-`, since a value the kernel
/// doesn't give is unset; `users` each name but `-`.
fn module(line: &str) -> Option<(&str, Vec<(config::schema::Name, String)>)> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    let [name, size, references, users, state, ..] = fields[..] else {
        return None;
    };
    let mut spec = vec![
        (config::field!(MODULES, "state"), state.to_lowercase()),
        (config::field!(MODULES, "size"), size.to_owned()),
    ];
    if references != "-" {
        spec.push((config::field!(MODULES, "references"), references.to_owned()));
    }
    for user in users
        .split(',')
        .filter(|user| !user.is_empty() && *user != "-")
    {
        spec.push((config::field!(MODULES, "users"), user.to_owned()));
    }
    Some((name, spec))
}

/// Every loaded module, by name, with its spec, from `/proc/modules`:
/// `name size references users, state address`, where `users` is `-` or
/// a list of names each followed by a comma.
fn modules() -> Result<BTreeMap<String, store::Written>, Box<dyn Error>> {
    let mut modules = BTreeMap::new();
    for line in fs::read_to_string("/proc/modules")?.lines() {
        let Some((name, mut spec)) = module(line) else {
            continue;
        };
        let taint = fs::read_to_string(format!("/sys/module/{name}/taint")).unwrap_or_default();
        if !taint.trim().is_empty() {
            spec.push((config::field!(MODULES, "taint"), taint.trim().to_owned()));
        }
        // Loaded by init from the image's list, not by config.
        modules.insert(name.to_owned(), MODULES.write(&spec, "kernel"));
    }
    // And each init couldn't load, as its loader said: `state=failed` and
    // why, so a driver that crashed as it loaded shows on the node.
    let text = fs::read_to_string(MODULE_STATUS).unwrap_or_default();
    let said = platform::plugin::status::decode_modules(&text).unwrap_or_else(|why| {
        println!("kernel: {MODULE_STATUS} isn't what init writes: {why}");
        Vec::new()
    });
    for module in said.iter().filter(|module| !module.loaded) {
        let (path, why) = (module.file.as_str(), Some(module.reason.as_str()));
        let name = Path::new(path)
            .file_stem()
            .map(|stem| stem.to_string_lossy().replace('-', "_"))
            .unwrap_or_default();
        if name.is_empty() || modules.contains_key(&name) {
            continue;
        }
        modules.insert(
            name,
            MODULES.write(
                &[
                    (config::field!(MODULES, "state"), "failed".to_owned()),
                    (
                        config::field!(MODULES, "reason"),
                        why.unwrap_or_default().to_owned(),
                    ),
                    (config::field!(MODULES, "file"), path.to_owned()),
                ],
                "kernel",
            ),
        );
    }
    Ok(modules)
}

/// Where init says how loading each module went (`init`'s `MODULE_STATUS`).
const MODULE_STATUS: &str = platform::plugin::status::MODULES;

/// When the node booted, by the wall clock now, from `/proc/stat`.
fn boot_time() -> Result<SystemTime, Box<dyn Error>> {
    let stat = fs::read_to_string("/proc/stat")?;
    let seconds: u64 = stat
        .lines()
        .find_map(|line| line.strip_prefix("btime "))
        .ok_or("/proc/stat has no btime")?
        .trim()
        .parse()?;
    Ok(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
}

/// A socket that receives the kernel's process events: subscribed to the
/// process connector, with a listen request sent.
fn listen() -> platform::syscall::Result<Netlink> {
    let socket = Netlink::connector(CN_IDX_PROC)?;
    // A netlink header, then a connector message: its ID (index and value),
    // sequence, acknowledgment, data length and flags, then the data, the
    // listen request.
    let mut message = Vec::with_capacity(40);
    message.extend_from_slice(&40u32.to_ne_bytes());
    message.extend_from_slice(&NLMSG_DONE.to_ne_bytes());
    message.extend_from_slice(&0u16.to_ne_bytes());
    message.extend_from_slice(&0u32.to_ne_bytes());
    message.extend_from_slice(&std::process::id().to_ne_bytes());
    message.extend_from_slice(&CN_IDX_PROC.to_ne_bytes());
    message.extend_from_slice(&1u32.to_ne_bytes());
    message.extend_from_slice(&0u32.to_ne_bytes());
    message.extend_from_slice(&0u32.to_ne_bytes());
    message.extend_from_slice(&4u16.to_ne_bytes());
    message.extend_from_slice(&0u16.to_ne_bytes());
    message.extend_from_slice(&PROC_CN_MCAST_LISTEN.to_ne_bytes());
    socket.send(&message)?;
    Ok(socket)
}

fn main() {
    crashes::keep(faults::keep());
    controller::run(Kernel::default(), Path::new(SOCKET))
}

/// `kernel.Process.v1.state`'s fields: what a process is, facts, since
/// nothing that changes while it runs is published.
/// What of a process an anonymized export may carry: who its parent is
/// and which user it runs as, as stand-ins; not its command or arguments.
const PROCESS_MARKS: &[(&str, config::schema::Mark, &str)] = &[
    ("parent", config::schema::Mark::Shareable, "stand-in id"),
    ("user", config::schema::Mark::Shareable, "stand-in user"),
];

const PROCESS: &[config::schema::Observed] = {
    use config::schema::{Nature::Fact, Observed, Shape};
    const fn field(name: &'static str, shape: Shape, description: &'static str) -> Observed {
        Observed {
            name,
            shape,
            nature: Fact,
            description,
        }
    }
    &[
        field("command", Shape::Text, "the program it runs"),
        field("arguments", Shape::Text, "its arguments"),
        field(
            "parent",
            Shape::Integer {
                min: 0,
                max: i32::MAX as i64,
            },
            "its parent's process ID",
        ),
        field(
            "user",
            Shape::Integer {
                min: 0,
                max: u32::MAX as i64,
            },
            "the user it runs as",
        ),
        field("started", Shape::Text, "when it started, in UTC"),
    ]
};

/// `kernel.Module.v1.state`'s fields.
const MODULE: &[config::schema::Observed] = {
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
        field("state", Shape::Text, Fact, "live, or loading or unloading"),
        field(
            "size",
            Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            Fact,
            "its size in memory, in bytes",
        ),
        field(
            "references",
            Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            Measurement,
            "how many hold it",
        ),
        field(
            "users",
            Shape::List(&Shape::Text),
            Fact,
            "a module using it, one line each",
        ),
        field(
            "taint",
            Shape::Text,
            Fact,
            "how it taints the kernel, if it does",
        ),
        field(
            "reason",
            Shape::Text,
            Fact,
            "why init couldn't load it, as its loader said, when its state is failed",
        ),
        field(
            "file",
            Shape::Text,
            Fact,
            "the module's file init tried to load, when its state is failed",
        ),
    ]
};

/// The kernel namespace, described.
const KERNEL_DESCRIBED: config::schema::Namespace = config::schema::Namespace::new(
    NAMESPACE,
    "what the kernel holds: its processes, modules, options and parameters, and why the boot before died",
);

/// Whether the running kernel has what the node needs of it.
const HARDENED: config::schema::Condition = config::schema::Condition::new(
    requirements::HARDENED,
    "the running kernel has every option and parameter the node's parts need, as far as it can be read",
);

#[cfg(test)]
mod tests {
    use super::*;

    /// A module the kernel keeps no count for, as the Jetson's nvgpu: its
    /// line gives `-`, so its record leaves references out, and the
    /// module's description takes it; a count it gives is kept.
    #[test]
    fn a_module_with_no_count_leaves_references_out() {
        let schema = config::yaml::parse(&MODULES.published(&[], &[]))
            .unwrap()
            .remove(0)
            .1;
        let (name, spec) = module("nvgpu 6148096 - - Live 0x0000000000000000 (O)").unwrap();
        assert_eq!(name, "nvgpu");
        let written = MODULES.write(&spec, "kernel");
        let read = store::Read::of(&written.to_bytes());
        assert_eq!(read.get("references"), None);
        let values = config::yaml::Value::Map(
            read.values
                .into_iter()
                .filter(|(name, _)| name != "source")
                .collect(),
        );
        config::yaml::shape::check_published(&values, &schema, MODULE_STATE, &[]).unwrap();
        let (_, spec) = module("loop 36864 2 - Live 0xffff800008a20000").unwrap();
        let written = MODULES.write(&spec, "kernel");
        assert_eq!(
            store::Read::of(&written.to_bytes()).get("references"),
            Some("2")
        );
    }
}
