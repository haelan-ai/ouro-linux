// SPDX-License-Identifier: MPL-2.0

//! Can Linux still use the same rules as a system with no kernel at all?
//!
//! Start at [check]. [portable] verifies the single import of Ouro. [graph]
//! reads every workspace package and dependency as Cargo sees it. [role]
//! maps the physical layout to the responsibilities a dependency can cross.
//! The rest of the check looks for alternate ways to change the store and
//! for indirect access from record libraries to the machine.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
};

use crate::{Result, root};

mod graph;
mod portable;
mod role;

pub(crate) use portable::packages;
use role::{
    CONTROLLERS_FOLDER, Decision, PAST_THE_GATEWAY, PLATFORM_FOLDER, PROTOCOL_FOLDER, Role,
};

/// Names used at the three gateways from records to control.
const PROTOCOL: &str = "protocol";
const PLATFORM: &str = "platform";
const CONTROLLERS: &str = "controllers";

/// These libraries interpret records or the authority behind them.
/// They must work without a device, even through an indirect dependency.
const PROTOCOL_LIBRARIES: [&str; 6] =
    ["store", "controller", "config", "envelope", "pki", "plugin"];

/// Libraries with access to the machine, its evidence or device state.
const MACHINE: [&str; 8] = [
    "tpm", "attest", "luks", "syscall", "drivers", "disk", "pstore", "cuda",
];

pub fn check() -> Result {
    let read = |name: &str| fs::read_to_string(root().join(name).join("Cargo.toml"));
    let mut broken = broken(
        &read(PROTOCOL_FOLDER)?,
        &read(PLATFORM_FOLDER)?,
        &read(CONTROLLERS_FOLDER)?,
    );
    let graph = graph::read()?;
    let report = inspect(&graph.edges);
    broken.extend(report.direction);
    broken.extend(report.gateway);
    for note in report.notes {
        println!("xtask: {note}");
    }

    let (door, raw) = writes()?;
    broken.extend(door);
    if raw > 0 {
        broken.push(format!(
            "{raw} raw store writes outside the store and tools"
        ));
    }

    // A missing package must never make a reachability test pass vacuously.
    for name in PROTOCOL_LIBRARIES.into_iter().chain(MACHINE) {
        if !graph.build.contains_key(name) {
            broken.push(format!(
                "the machine access check cannot find package {name}"
            ));
        }
    }
    for (library, machine) in machine_reached(&graph.build) {
        broken.push(format!(
            "{library} reaches {}, which talk to the machine",
            machine.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }
    if !broken.is_empty() {
        return Err(broken.join("; ").into());
    }
    println!(
        "xtask: {} packages and {} local dependencies follow the role and gateway rules",
        graph.packages,
        graph.edges.len(),
    );
    println!(
        "xtask: direct access through exceptions is limited to {}",
        PAST_THE_GATEWAY.join(", ")
    );
    println!(
        "xtask: record libraries are isolated from machine access and no raw store writes escaped"
    );
    Ok(())
}

/// Scan production Rust for direct calls to the store's write interface.
/// Configuration hands the store a described value. The store itself
/// accepts bytes at its transport boundary, and fixtures send malformed
/// input deliberately to exercise refusals.
fn writes() -> Result<(Vec<String>, usize)> {
    let mut door = Vec::new();
    let mut raw = 0;
    let mut stack = vec![root().to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default();
            if path.is_dir() {
                if !matches!(name, "target" | ".git" | "_references") {
                    stack.push(path);
                }
                continue;
            }
            let relative = path.strip_prefix(root())?;
            // The top-level tests directory also contains programs run on
            // the node. Scan those just as we scan the production programs.
            if !name.ends_with(".rs")
                || name.starts_with("tests")
                || relative
                    .components()
                    .skip(1)
                    .any(|c| c.as_os_str() == "tests")
            {
                continue;
            }
            let text = fs::read_to_string(&path)?;
            let text = text.split("#[cfg(test)]").next().unwrap_or_default();
            let config =
                relative.starts_with("src/state/config") || relative.starts_with("src/state/store");
            let sends =
                relative.starts_with("src/state/store") || Role::of(relative) == Some(Role::Tools);
            if !config && text.contains("store::door::") {
                door.push(format!(
                    "{} calls store::door, which only config's Described may",
                    relative.display()
                ));
            }
            if !sends {
                raw += text.matches("Written::sent(").count();
            }
        }
    }
    Ok((door, raw))
}

/// What breaks the order, given each layer's `Cargo.toml`: nothing, when
/// it holds.
fn broken(protocol: &str, platform: &str, controllers: &str) -> Vec<String> {
    let mut broken = Vec::new();
    for dependency in dependencies(protocol) {
        // The real workspace also has to pass Cargo's resolved manifest
        // checks in portable. A name alone cannot identify the library.
        if dependency.name != "systems"
            || dependency.path.as_deref() != Some("../../../ouro")
            || dependency.dev
            || dependency.optional
        {
            broken.push(format!("{PROTOCOL} depends on {}", dependency.name));
        }
    }
    let local = |manifest: &str| -> Vec<String> {
        dependencies(manifest)
            .into_iter()
            .filter(|dependency| dependency.path.is_some())
            .map(|dependency| dependency.name)
            .collect()
    };
    if local(platform).iter().any(|name| name == CONTROLLERS) {
        broken.push(format!("{PLATFORM} depends on {CONTROLLERS}"));
    }
    if !local(controllers).iter().any(|name| name == PLATFORM) {
        broken.push(format!("{CONTROLLERS} doesn't depend on {PLATFORM}"));
    }
    broken
}

/// A dependency a `Cargo.toml` lists: its name as written, the path it's
/// at, for one of this workspace, and whether only its tests use it.
#[derive(Debug, PartialEq)]
struct Dependency {
    name: String,
    path: Option<String>,
    dev: bool,
    /// Built only when a crate that depends on its holder asks for it by
    /// a feature of the same name, as a gateway's doors are.
    optional: bool,
}

/// Every dependency a `Cargo.toml` lists, in any of its dependency tables,
/// a target's included: `name = …` lines, and `[dependencies.name]` tables.
fn dependencies(manifest: &str) -> Vec<Dependency> {
    let mut found: Vec<Dependency> = Vec::new();
    // The table a line is in: a dependency table, whether it's dev, and the
    // crate it names when it's a `[dependencies.name]` table.
    let mut table: Option<(bool, Option<String>)> = None;
    for line in manifest.lines().map(str::trim) {
        if let Some(header) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            // `dependencies`, `dev-dependencies` or `build-dependencies`,
            // a target's too, and perhaps `.name` after it.
            table = header.rfind("dependencies").and_then(|at| {
                let dev = header[..at].ends_with("dev-");
                let after = &header[at + "dependencies".len()..];
                match after.strip_prefix('.') {
                    None if after.is_empty() => Some((dev, None)),
                    Some(name) => {
                        let name = name.trim_matches('"').to_owned();
                        found.push(Dependency {
                            name: name.clone(),
                            path: None,
                            dev,
                            optional: false,
                        });
                        Some((dev, Some(name)))
                    }
                    None => None,
                }
            });
            continue;
        }
        let Some((dev, named)) = &table else {
            continue;
        };
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().trim_matches('"');
        match named {
            Some(_) if key == "path" => {
                if let Some(last) = found.last_mut() {
                    last.path = quoted(value);
                }
            }
            Some(_) => {}
            None => found.push(Dependency {
                name: key.split('.').next().unwrap_or(key).to_owned(),
                path: value
                    .split_once("path")
                    .and_then(|(_, rest)| quoted(rest.trim_start().strip_prefix('=')?)),
                dev: *dev,
                optional: value.replace(' ', "").contains("optional=true"),
            }),
        }
    }
    found
}

/// The first string in quotes in `text`.
fn quoted(text: &str) -> Option<String> {
    let start = text.find('"')? + 1;
    let length = text[start..].find('"')?;
    Some(text[start..start + length].to_owned())
}

/// Both paths have been resolved against the Linux workspace by Cargo.
#[derive(Debug)]
struct Edge {
    from: PathBuf,
    to: PathBuf,
    dev: bool,
}

#[derive(Default)]
struct Report {
    direction: Vec<String>,
    gateway: Vec<String>,
    notes: Vec<String>,
}

/// Give each dependency one decision, then explain a refusal using the
/// actual package paths so the person can find the relevant manifests.
fn inspect(edges: &[Edge]) -> Report {
    let mut report = Report::default();
    let mut shared = 0;

    for edge in edges {
        let describe = || {
            format!(
                "{} depends on {}{}",
                edge.from.display(),
                edge.to.display(),
                if edge.dev { " (for its tests)" } else { "" }
            )
        };
        let from = Role::of(&edge.from);
        let to = Role::of(&edge.to);
        let (Some(from), Some(to)) = (from, to) else {
            // Collect diagnostics for a proposed tree even if a package
            // has no home. The workspace reader also checks isolated ones.
            let why = format!("{} without a declared role", describe());
            report.direction.push(why.clone());
            if from.is_some_and(|r| r.gateway().is_some() && r != Role::Clients) {
                report.notes.push(format!("note: {why}"));
            }
            continue;
        };
        if from.gateway().is_some() && from != Role::Clients && to == Role::Records {
            shared += 1;
        }
        match from.decide(to, to.access(&edge.to)) {
            Decision::Allowed => {}
            Decision::WrongDirection => {
                report.direction.push(format!(
                    "{}, which is forbidden from {from:?} to {to:?}",
                    describe(),
                ));
            }
            Decision::NeedsGateway => {
                let gateway = to
                    .gateway()
                    .expect("only a layered target can require a gateway");
                report
                    .gateway
                    .push(format!("{}, past {gateway}/'s gateway", describe(),));
            }
        }
    }
    report.notes.push(format!(
        "note: {shared} dependencies from node packages to shared record libraries"
    ));
    report
}

/// Each protocol library that reaches a machine crate, however far down, and
/// which ones.
fn machine_reached(
    graph: &BTreeMap<String, BTreeSet<String>>,
) -> BTreeMap<String, BTreeSet<String>> {
    let mut reached = BTreeMap::new();
    for library in PROTOCOL_LIBRARIES {
        let mut seen = BTreeSet::new();
        // Check every declared feature of each protected library. Once
        // across a dependency, follow only the features it activates.
        let prefix = format!("{library}/");
        let mut next: Vec<&str> = vec![library];
        next.extend(
            graph
                .keys()
                .filter(|key| key.starts_with(&prefix))
                .map(String::as_str),
        );
        while let Some(name) = next.pop() {
            for needed in graph.get(name).into_iter().flatten() {
                if seen.insert(needed.clone()) {
                    next.push(needed);
                }
            }
        }
        let machine: BTreeSet<String> = seen
            .into_iter()
            .filter(|name| MACHINE.contains(&name.as_str()))
            .collect();
        if !machine.is_empty() {
            reached.insert(library.to_owned(), machine);
        }
    }
    reached
}

#[cfg(test)]
mod tests;
