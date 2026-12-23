// SPDX-License-Identifier: MPL-2.0

use std::{
    collections::BTreeMap,
    io::{BufRead, BufReader, Write},
    os::{
        fd::{AsFd, AsRawFd},
        unix::net::{UnixListener, UnixStream},
    },
    sync::{Arc, Mutex},
    thread,
};

use aya::{
    Ebpf,
    maps::{MapData, MapInfo, RingBuf},
    programs::TracePoint,
};

/// Where it serves.
const SOCKET: &str = "/run/node/run/loader/loader.sock";
/// The kernel's map types whose values are each CPU's.
const PER_CPU: [u32; 3] = [5, 6, 10];

/// A plugin's loaded object, and where its probes may attach.
struct Loaded {
    ebpf: Ebpf,
    probes: Vec<(String, String, String)>,
    /// Its ring buffers, by name, taken out of the object so a wait on one
    /// holds nothing else of the plugin's.
    rings: BTreeMap<String, Arc<Mutex<RingBuf<MapData>>>>,
    /// Each of its declaration's probe entries (`reading`), by its place:
    /// on, or off and why.
    readings: Vec<Result<(), String>>,
}

pub fn main() {
    let mut loaded: BTreeMap<u32, (String, Mutex<Loaded>)> = BTreeMap::new();
    let inventory = plugin::Inventory::load().unwrap_or_else(|why| {
        eprintln!("loader: refusing the program inventory: {why}");
        std::process::exit(1)
    });
    for declaration in inventory.programs() {
        let Some(path) = &declaration.probes else {
            continue;
        };
        // The ring of rare events sized as its declaration says, if it
        // says: a page-sized power of two, as the kernel takes one.
        let mut loader = aya::EbpfLoader::new();
        if let Some(bytes) = declaration.ring {
            let size = u32::try_from(bytes.next_power_of_two().max(4096)).unwrap_or(u32::MAX);
            loader.map_max_entries("EVENTS", size);
        }
        match loader.load_file(path) {
            Ok(mut ebpf) => {
                let named: Vec<String> = ebpf
                    .maps()
                    .filter(|(_, map)| matches!(map, aya::maps::Map::RingBuf(_)))
                    .map(|(name, _)| name.to_owned())
                    .collect();
                // Its probe entries, each a job the loader alone writes,
                // from the signed declaration, before it attaches them.
                let readings = if declaration.readings.is_empty() {
                    Vec::new()
                } else {
                    readings(&mut ebpf, declaration)
                };
                for (place, result) in readings.iter().enumerate() {
                    if let Err(why) = result {
                        eprintln!("loader: {}'s reading {place}: {why}", declaration.name);
                    }
                }
                let mut rings = BTreeMap::new();
                for name in named {
                    let ring = ebpf
                        .take_map(&name)
                        .ok_or_else(|| format!("no map {name}"))
                        .and_then(|map| RingBuf::try_from(map).map_err(|err| err.to_string()));
                    match ring {
                        Ok(ring) => {
                            rings.insert(name, Arc::new(Mutex::new(ring)));
                        }
                        Err(err) => {
                            eprintln!("loader: {}'s ring buffer {name}: {err}", declaration.name)
                        }
                    }
                }
                println!(
                    "loader: loaded {}'s probes from {path}, {} to attach where declared",
                    declaration.name,
                    declaration.probe.len()
                );
                loaded.insert(
                    declaration.user,
                    (
                        declaration.name.clone(),
                        Mutex::new(Loaded {
                            ebpf,
                            probes: declaration.probe.clone(),
                            rings,
                            readings,
                        }),
                    ),
                );
            }
            Err(err) => eprintln!(
                "loader: loading {}'s probes from {path}: {err}",
                declaration.name
            ),
        }
    }
    let loaded = Arc::new(loaded);
    let _ = std::fs::remove_file(SOCKET);
    let listener = match UnixListener::bind(SOCKET) {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("loader: serving {SOCKET}: {err}");
            std::process::exit(1);
        }
    };
    // Every program may connect; each is answered only for its own probes.
    let _ = std::fs::set_permissions(SOCKET, std::os::unix::fs::PermissionsExt::from_mode(0o666));
    println!("loader: serving {SOCKET}");
    for stream in listener.incoming().flatten() {
        let loaded = Arc::clone(&loaded);
        thread::spawn(move || {
            if let Err(err) = serve(stream, &loaded) {
                eprintln!("loader: a connection failed: {err}");
            }
        });
    }
}

fn serve(
    stream: UnixStream,
    loaded: &BTreeMap<u32, (String, Mutex<Loaded>)>,
) -> std::io::Result<()> {
    let (_, uid, _) = syscall::socket::peer(&stream)?;
    let mut out = stream.try_clone()?;
    let Some((name, plugin)) = loaded.get(&uid) else {
        writeln!(out, "error user {uid} declares no probes\nend")?;
        return Ok(());
    };
    for line in BufReader::new(stream).lines() {
        let line = line?;
        // A wait on one of its own ring buffers: what's there, or the next
        // records as they come, holding nothing else of the plugin's.
        if let Some(map) = line.strip_prefix("wait ") {
            let ring = {
                let plugin = plugin.lock().unwrap_or_else(|p| p.into_inner());
                crate::ring::its(&plugin.rings, map).ok().cloned()
            };
            let answer = match ring {
                Some(ring) => match wait(&ring, out.as_raw_fd()) {
                    Some(lines) => lines,
                    // Its client went, or spoke: the wait ends with it.
                    None => continue,
                },
                None => vec![format!("error {}", crate::ring::refused(map))],
            };
            for line in answer {
                writeln!(out, "{line}")?;
            }
            writeln!(out, "end")?;
            continue;
        }
        let answer = {
            let mut plugin = plugin.lock().unwrap_or_else(|p| p.into_inner());
            answer(&mut plugin, &line).unwrap_or_else(|why| vec![format!("error {why}")])
        };
        for line in answer {
            writeln!(out, "{line}")?;
        }
        writeln!(out, "end")?;
        if line.starts_with("attach ") {
            println!("loader: {name} asked: {line}");
        }
    }
    Ok(())
}

/// The records in `ring`, each in hex, a line each: those there now, or,
/// with none, the next that come.
/// None once `client`, the connection the wait is for, closes or speaks.
fn wait(ring: &Mutex<RingBuf<MapData>>, client: i32) -> Option<Vec<String>> {
    let mut ring = ring.lock().unwrap_or_else(|p| p.into_inner());
    loop {
        let mut lines = Vec::new();
        while let Some(item) = ring.next() {
            lines.push(hex(&item));
        }
        if !lines.is_empty() {
            return Some(lines);
        }
        match syscall::bpf::readable(ring.as_raw_fd(), client) {
            Ok(true) => {}
            Ok(false) => return None,
            Err(err) => return Some(vec![format!("error waiting: {err}")]),
        }
    }
}

/// The answer to one request, its lines.
fn answer(plugin: &mut Loaded, line: &str) -> Result<Vec<String>, String> {
    let words: Vec<&str> = line.split_whitespace().collect();
    match words.as_slice() {
        // Each probe entry's fate, by its place: `<place> on`, or
        // `<place> off <why>`.
        ["readings"] => Ok(plugin
            .readings
            .iter()
            .enumerate()
            .map(|(place, result)| match result {
                Ok(()) => format!("{place} on"),
                Err(why) => format!("{place} off {}", why.replace('\n', " ")),
            })
            .collect()),
        ["maps"] => Ok(plugin
            .ebpf
            .maps()
            .map(|(name, _)| name.to_owned())
            .collect()),
        ["read", map] => {
            let (fd, info) = map_of(plugin, map)?;
            let value_size = value_size(&info)?;
            let mut lines = Vec::new();
            let mut key: Option<Vec<u8>> = None;
            while let Some(next) = syscall::bpf::next_key(
                fd.as_fd().as_raw_fd(),
                key.as_deref(),
                info.key_size() as usize,
            )
            .map_err(|err| err.to_string())?
            {
                if let Some(value) = syscall::bpf::lookup(fd.as_fd().as_raw_fd(), &next, value_size)
                    .map_err(|err| err.to_string())?
                {
                    lines.push(format!("{} {}", hex(&next), hex(&value)));
                }
                key = Some(next);
            }
            Ok(lines)
        }
        ["write", map, key, value] => {
            let (fd, _) = map_of(plugin, map)?;
            let (key, value) = (unhex(key)?, unhex(value)?);
            syscall::bpf::update(fd.as_fd().as_raw_fd(), &key, &value)
                .map_err(|err| err.to_string())?;
            Ok(vec!["ok".to_owned()])
        }
        ["attach", program] => {
            let at: Vec<(String, String)> = plugin
                .probes
                .iter()
                .filter(|(p, _, _)| p == program)
                .map(|(_, category, name)| (category.clone(), name.clone()))
                .collect();
            if at.is_empty() {
                return Err(format!("{program} isn't a probe its declaration names"));
            }
            let tracepoint: &mut TracePoint = plugin
                .ebpf
                .program_mut(program)
                .ok_or(format!("no program {program}"))?
                .try_into()
                .map_err(|err| format!("{err}"))?;
            tracepoint.load().map_err(|err| format!("loading: {err}"))?;
            for (category, name) in &at {
                tracepoint
                    .attach(category, name)
                    .map_err(|err| format!("{category}/{name}: {err}"))?;
            }
            Ok(vec!["ok".to_owned()])
        }
        _ => Err(format!("{line:?} is no request")),
    }
}

/// The trace format files, where each tracepoint's fields are named.
const TRACEFS: &str = "/sys/kernel/tracing/events";

/// The job map the probes read their entries from.
const CONFIG: &str = "CONFIG";

/// `declaration`'s probe entries as jobs in `ebpf`: each written into
/// `CONFIG` at its slot, the map frozen, then each job's program attached
/// to its tracepoint. Each entry's fate, by its place.
fn readings(ebpf: &mut Ebpf, declaration: &plugin::Declaration) -> Vec<Result<(), String>> {
    let entries = declaration.readings.len();
    let formats = |event: &str| std::fs::read_to_string(format!("{TRACEFS}/{event}/format")).ok();
    let jobs = match plugin::jobs::jobs(&declaration.readings, &formats) {
        Ok(jobs) => jobs,
        Err(why) => return vec![Err(why); entries],
    };
    let mut fates: Vec<Result<(), String>> = vec![Ok(()); entries];
    // The jobs, written, then frozen: nothing changes them after this.
    let written = (|| -> Result<(), String> {
        let map = ebpf
            .map(CONFIG)
            .ok_or(format!("the probes have no {CONFIG}"))?;
        let aya::maps::Map::Array(data) = map else {
            return Err(format!("{CONFIG} isn't an array"));
        };
        let fd = data.fd().as_fd().as_raw_fd();
        for job in &jobs {
            syscall::bpf::update(fd, &job.slot.to_ne_bytes(), &job.config)
                .map_err(|err| format!("writing slot {}: {err}", job.slot))?;
        }
        syscall::bpf::freeze(fd).map_err(|err| format!("freezing {CONFIG}: {err}"))
    })();
    if let Err(why) = written {
        return vec![Err(why); entries];
    }
    // Each program loaded once, then attached to each of its events.
    let mut loaded: Vec<String> = Vec::new();
    for job in &jobs {
        if fates[job.place].is_err() {
            continue;
        }
        let attached = (|| -> Result<(), String> {
            let program: &mut TracePoint = ebpf
                .program_mut(&job.program)
                .ok_or(format!("the probes hold no {}", job.program))?
                .try_into()
                .map_err(|err| format!("{err}"))?;
            if !loaded.contains(&job.program) {
                program
                    .load()
                    .map_err(|err| format!("loading {}: {err}", job.program))?;
                loaded.push(job.program.clone());
            }
            let (category, name) = job
                .event
                .split_once('/')
                .ok_or(format!("{} isn't <category>/<name>", job.event))?;
            program
                .attach(category, name)
                .map(drop)
                .map_err(|err| format!("{}: {err}", job.event))
        })();
        if let Err(why) = attached {
            fates[job.place] = Err(why);
        }
    }
    fates
}

/// The map `name` of the object: the descriptor the loader holds for it,
/// since it loaded it, and what it is. Never opened again by its ID: that
/// takes `CAP_SYS_ADMIN`, which the loader doesn't hold.
fn map_of<'a>(plugin: &'a Loaded, name: &str) -> Result<(&'a aya::maps::MapFd, MapInfo), String> {
    let map = plugin.ebpf.map(name).ok_or(format!("no map {name}"))?;
    let data = match map {
        aya::maps::Map::Array(data)
        | aya::maps::Map::HashMap(data)
        | aya::maps::Map::LruHashMap(data)
        | aya::maps::Map::PerCpuArray(data)
        | aya::maps::Map::PerCpuHashMap(data)
        | aya::maps::Map::PerCpuLruHashMap(data) => data,
        _ => return Err(format!("{name} isn't a map of entries")),
    };
    let info = data.info().map_err(|err| err.to_string())?;
    Ok((data.fd(), info))
}

/// How many bytes a lookup gives: a per-CPU map's every possible CPU's.
fn value_size(info: &MapInfo) -> Result<usize, String> {
    let size = info.value_size() as usize;
    let per_cpu = info
        .map_type()
        .map(|kind| PER_CPU.contains(&(kind as u32)))
        .unwrap_or(false);
    if !per_cpu {
        return Ok(size);
    }
    Ok(size.div_ceil(8) * 8 * possible_cpus()?)
}

/// How many CPUs the kernel may bring up: `/sys/devices/system/cpu/possible`.
fn possible_cpus() -> Result<usize, String> {
    let text =
        std::fs::read_to_string("/sys/devices/system/cpu/possible").map_err(|e| e.to_string())?;
    let mut count = 0;
    for range in text.trim().split(',') {
        let (first, last) = range.split_once('-').unwrap_or((range, range));
        let (first, last): (usize, usize) = (
            first.parse().map_err(|_| "a CPU range is a number")?,
            last.parse().map_err(|_| "a CPU range is a number")?,
        );
        count += last + 1 - first;
    }
    Ok(count)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Result<Vec<u8>, String> {
    if !text.len().is_multiple_of(2) {
        return Err(format!("{text} isn't hex"));
    }
    (0..text.len())
        .step_by(2)
        .map(|at| {
            u8::from_str_radix(&text[at..at + 2], 16).map_err(|_| format!("{text} isn't hex"))
        })
        .collect()
}
