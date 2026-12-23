// SPDX-License-Identifier: MPL-2.0

//! An image's declarations against what they want (`make wants`): every
//! declaration in the tree, found where it is, is held to
//! `plugin::satisfied` (every
//! read and wait has a producer, nothing is produced twice, no waits
//! loop). Nothing here names a program or a want.

use std::{collections::BTreeMap, fs, path::PathBuf, sync::OnceLock};

use crate::{Result, root};
use host::json::Json;

/// These directories can contribute programs to a release. A test image
/// explicitly adds its fixtures. Host applications stay on the host.
pub(crate) const DECLARED: &[&str] = &[
    "src/boot",
    "src/contract",
    "src/inference",
    "src/machine",
    "src/node",
    "src/state",
    "src/systems",
];

pub(crate) fn folders() -> Vec<PathBuf> {
    DECLARED.iter().map(|top| root().join(top)).collect()
}

/// A base image installs each program under its declared name.
/// Additional roles share that executable. An extension can instead
/// launch its program through the dynamic loader it ships.
pub(crate) fn read(program: &str, file: &std::path::Path) -> Result<plugin::Declaration> {
    let text = fs::read_to_string(file)?;
    let declaration = plugin::Declaration::parse(program, &text)
        .map_err(|why| format!("{program}'s declaration doesn't hold: {why}"))?;
    if file.file_name().is_some_and(|name| name == plugin::FILE)
        && declaration.extension.is_none()
        && crate::image::name(&declaration.path) != program
    {
        return Err(format!(
            "{} belongs to {program} but declares {}",
            file.display(),
            declaration.path
        )
        .into());
    }
    Ok(declaration)
}

/// Fails naming each program whose wants the declarations don't satisfy.
pub fn check() -> Result {
    let mut declared = Vec::new();
    for (program, file) in found(&folders())? {
        let declaration = read(&program, &file)?;
        if file.file_name().is_some_and(|name| name == plugin::FILE)
            && declaration.extension.is_none()
        {
            workspace()?.owner(&program)?;
        }
        declared.push(declaration);
    }
    let failures = unsatisfied(&declared);
    if !failures.is_empty() {
        return Err(failures.join("; ").into());
    }
    // Exercise the same declaration and vocabulary intake as the state
    // process. A broken binding should be visible before building an image.
    let language = config::foundation::bootstrap()?;
    let declarations = declared.iter().flat_map(|program| {
        program
            .types
            .iter()
            .map(|(ns, ty)| store::Collection::new(ns, ty))
    });
    store::Store::from_vocabulary([], declarations, language)?;
    let (_, generic) = plugin::satisfied::programs(&declared);
    println!(
        "xtask: {} declarations, every read and wait has its producer, nothing is produced twice and no waits loop; reading every type, so no want stands for it: {}",
        declared.len(),
        generic.join(", ")
    );
    Ok(())
}

/// What `declared` leaves unsatisfied, each said in words.
fn unsatisfied(declared: &[plugin::Declaration]) -> Vec<String> {
    let (programs, _) = plugin::satisfied::programs(declared);
    plugin::satisfied::satisfied(&programs)
        .iter()
        .map(ToString::to_string)
        // Each reach against every program the tree builds, the
        // extensions' included.
        .chain(
            plugin::satisfied::unreached(declared)
                .iter()
                .map(plugin::satisfied::unreached_said),
        )
        // `wait=` keeps its own check, in a crate that doesn't reach the
        // store; here, where both are reached, every wait must read as a
        // condition by the store's one address reader.
        .chain(declared.iter().flat_map(|declaration| {
            declaration
                .waits
                .iter()
                .filter(|wait| store::links::condition(wait).is_none())
                .map(|wait| {
                    format!(
                        "{} waits on {wait}, which the store's address reader doesn't read as a condition",
                        declaration.name
                    )
                })
        }))
        .collect()
}

/// Cargo names the package. The declaration names its installed path.
/// A directory like `service` tells the reader where to look but cannot
/// identify a program. Two services may have the same directory name.
type Packages = BTreeMap<PathBuf, String>;

/// A declaration can live beside a library whose executable is built
/// by a different package. Resolve both identities from the same Cargo
/// inventory before looking in the output directory.
#[derive(Default)]
struct Workspace {
    packages: Packages,
    binaries: BTreeMap<String, Vec<String>>,
}

impl Workspace {
    fn add_targets(&mut self, package: &str, targets: &[Json]) -> Result {
        for target in targets {
            let Some(Json::List(kinds)) = target.get("kind") else {
                return Err(format!("missing target kind in {package}").into());
            };
            if !kinds.iter().any(|kind| kind.as_str() == Some("bin")) {
                continue;
            }
            let name = target
                .get("name")
                .and_then(Json::as_str)
                .ok_or("missing binary target name")?;
            self.binaries
                .entry(name.into())
                .or_default()
                .push(package.into());
        }
        Ok(())
    }

    /// Resolve every requested target before the builder starts Cargo.
    /// The order and the unique owner for each name correspond to
    /// Architecture.exactPlan. A missing or ambiguous owner stops the build.
    fn plan<'a>(
        &'a self,
        targets: impl IntoIterator<Item = &'a str>,
    ) -> Result<Vec<(&'a str, &'a str)>> {
        targets
            .into_iter()
            .map(|name| Ok((name, self.owner(name)?)))
            .collect()
    }

    fn owner(&self, executable: &str) -> Result<&str> {
        let Some(owners) = self.binaries.get(executable) else {
            return Err(format!("no workspace package builds the executable {executable}").into());
        };
        let [owner] = owners.as_slice() else {
            return Err(format!(
                "multiple packages build {executable}: {}",
                owners.join(", ")
            )
            .into());
        };
        Ok(owner)
    }
}

fn inventory() -> Result<Workspace> {
    let mut workspace = Workspace::default();
    for package in crate::layers::packages(root())? {
        let name = package
            .get("name")
            .and_then(|value| value.as_str())
            .ok_or("missing package name")?;
        let manifest = package
            .get("manifest_path")
            .and_then(|value| value.as_str())
            .ok_or("missing manifest path")?;
        let path = PathBuf::from(manifest).canonicalize()?;
        if workspace.packages.insert(path, name.to_owned()).is_some() {
            return Err(format!("duplicate package manifest {manifest}").into());
        }
        let Some(Json::List(targets)) = package.get("targets") else {
            return Err(format!("missing targets for {name}").into());
        };
        workspace.add_targets(name, targets)?;
    }
    Ok(workspace)
}

/// Each build may prepare several images. Use one workspace inventory
/// throughout, and always read the declarations for the requested image.
fn workspace() -> Result<&'static Workspace> {
    static WORKSPACE: OnceLock<std::result::Result<Workspace, String>> = OnceLock::new();
    Ok(WORKSPACE
        .get_or_init(|| inventory().map_err(|err| err.to_string()))
        .as_ref()
        .map_err(String::as_str)?)
}

/// Select the package that actually produces this executable. A package
/// with the same name might build only a library, leaving a stale binary
/// in the target directory from an earlier build.
pub(super) fn plan<'a>(
    targets: impl IntoIterator<Item = &'a str>,
) -> Result<Vec<(&'a str, &'a str)>> {
    workspace()?.plan(targets)
}

pub(crate) fn found(folders: &[PathBuf]) -> Result<Vec<(String, PathBuf)>> {
    declarations(folders, &workspace()?.packages)
}

fn declarations(folders: &[PathBuf], names: &Packages) -> Result<Vec<(String, PathBuf)>> {
    let mut found = Vec::new();
    let mut stack: Vec<PathBuf> = folders.to_vec();
    while let Some(dir) = stack.pop() {
        // An unreadable directory must never silently shrink a release.
        let entries = fs::read_dir(&dir).map_err(|why| format!("{}: {why}", dir.display()))?;
        for entry in entries {
            let entry = entry?;
            let path = entry.path();
            let file = entry
                .file_name()
                .into_string()
                .map_err(|_| format!("invalid file name in {}", dir.display()))?;
            if entry.metadata()?.is_dir() {
                if file != "target" && !file.starts_with('.') {
                    stack.push(path);
                }
                continue;
            }
            let role = file.strip_suffix(plugin::ROLE);
            if file != plugin::FILE && role.is_none() {
                continue;
            }
            let manifest = dir.join("Cargo.toml").canonicalize().map_err(|why| {
                format!("{} has no readable package manifest: {why}", path.display())
            })?;
            let package = names
                .get(&manifest)
                .ok_or_else(|| format!("{} has no package in the workspace", path.display()))?;
            let program = match role {
                Some(role) => format!("{package}-{role}"),
                None => package.clone(),
            };
            found.push((program, path));
        }
    }
    found.sort();
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::unsatisfied;

    #[test]
    fn executable_ownership_requires_exactly_one_binary_target() {
        let mut workspace = super::Workspace::default();
        let targets = [
            r#"{"name":"meter","kind":["lib"]}"#,
            r#"{"name":"meter","kind":["example"]}"#,
            r#"{"name":"meter","kind":["test"]}"#,
        ]
        .map(|target| host::json::parse(target).unwrap());
        workspace.add_targets("meter", &targets).unwrap();
        let missing = workspace.owner("meter").unwrap_err().to_string();
        assert!(missing.contains("meter"), "{missing}");

        let executable = [host::json::parse(r#"{"name":"meter","kind":["bin"]}"#).unwrap()];
        workspace.add_targets("light", &executable).unwrap();
        assert_eq!(workspace.owner("meter").unwrap(), "light");
        workspace.add_targets("water", &executable).unwrap();
        let ambiguous = workspace.owner("meter").unwrap_err().to_string();
        for name in ["meter", "light", "water"] {
            assert!(ambiguous.contains(name), "{ambiguous}");
        }
    }

    /// Compare the complete mapping with Architecture.plan before Cargo
    /// combines requests to build multiple targets in the same package.
    #[test]
    fn producer_cases() {
        use std::fmt::Write;

        let choices: [&[&str]; 4] = [&[], &["a"], &["b"], &["a", "b"]];
        let mut table = String::from("first\tsecond\tplan\n");
        for first in choices {
            for second in choices {
                let mut workspace = super::Workspace::default();
                for (target, packages) in [("first", first), ("second", second)] {
                    for package in packages {
                        let entry = format!(r#"{{"name":"{target}","kind":["bin"]}}"#);
                        workspace
                            .add_targets(package, &[host::json::parse(&entry).unwrap()])
                            .unwrap();
                    }
                }
                let plan = match workspace.plan(["first", "second"]) {
                    Ok(entries) => entries
                        .iter()
                        .map(|(name, owner)| format!("{name}={owner}"))
                        .collect::<Vec<_>>()
                        .join(","),
                    Err(_) => "refused".to_string(),
                };
                assert_eq!(plan != "refused", first.len() == 1 && second.len() == 1);
                writeln!(table, "{}\t{}\t{plan}", first.join(","), second.join(",")).unwrap();
            }
        }
        if let Some(file) = std::env::var_os("PRODUCERS_OUT") {
            std::fs::write(file, table).unwrap();
        }
    }

    #[test]
    fn config_is_declared_by_its_library_and_built_by_state() {
        let folder = crate::root().join("src/state/config");
        let declarations = super::found(&[folder]).unwrap();
        let (program, file) = declarations
            .iter()
            .find(|(_, file)| file.file_name().is_some_and(|name| name == plugin::FILE))
            .unwrap();
        assert_eq!(program, "config");
        let declaration = super::read(program, file).unwrap();
        assert_eq!(
            super::workspace()
                .unwrap()
                .owner(crate::image::name(&declaration.path))
                .unwrap(),
            "state"
        );
    }

    #[test]
    fn service_outputs_must_match_the_running_program() {
        let file = crate::root().join("src/state/service/declaration.yaml");
        let mut state = super::read("state", &file).unwrap();
        assert!(super::read("service", &file).is_err());
        assert!(store::server::direct_outputs(&state.serves));
        assert!(!store::server::direct_outputs(&[]));
        state.serves.reverse();
        assert!(store::server::direct_outputs(&state.serves));
        state.serves.push("garden.Light.v1.state".into());
        assert!(!store::server::direct_outputs(&state.serves));
        state.serves.pop();
        state.serves.pop();
        assert!(!store::server::direct_outputs(&state.serves));
        state.serves.push(state.serves[0].clone());
        assert!(!store::server::direct_outputs(&state.serves));
    }

    fn parsed(name: &str, lines: &str) -> plugin::Declaration {
        plugin::Declaration::parse(
            name,
            &format!("description: a program for the test\npath: /bin/{name}\nuser: 1500\n{lines}"),
        )
        .unwrap()
    }

    #[test]
    fn virtual_conditions_need_a_writer_in_the_exact_namespace() {
        let reader = parsed(
            "a",
            "permission:\n  - r:net.x.Condition\nwait:\n  - net.x/ready\n",
        );
        let mut set = [reader, parsed("b", "type:\n  - net.State.v1.state\n")];
        assert_eq!(
            unsatisfied(&set),
            [
                "a wants net.x.Condition, which nothing produces",
                "a wants net.x/ready, which nothing produces",
            ]
        );
        set[1] = parsed("b", "type:\n  - net.x.State.v1.state\n");
        assert!(unsatisfied(&set).is_empty());
        set[0] = parsed("a", "permission:\n  - r:net.x.Conditions\n");
        assert_eq!(
            unsatisfied(&set),
            ["a wants net.x.Conditions, which nothing produces"]
        );
    }

    /// A made-up image whose reads, types and waits don't hold is refused
    /// in words naming the program, the want and the reason.
    #[test]
    fn a_set_that_doesnt_satisfy_itself_is_refused_in_words() {
        let set = [
            parsed(
                "a",
                "type:\n  - a.Thing.v1.state\npermission:\n  - r:b.Missing\nwait:\n  - c/up\n",
            ),
            parsed("b", "type:\n  - b.State.v1.state\nwait:\n  - c/up\n"),
            parsed("c", "type:\n  - c.State.v1.state\nwait:\n  - b/up\n"),
            parsed("d", "type:\n  - a.Thing.v1.state\npermission:\n  - r\n"),
        ];
        assert_eq!(
            unsatisfied(&set),
            [
                "a produces a.Thing.v1.state, which a, d all produce",
                "a wants b.Missing, which nothing produces",
                "b waits on c.State.v1.state, in a loop of waits: b, c",
                "c waits on b.State.v1.state, in a loop of waits: b, c",
                "d produces a.Thing.v1.state, which a, d all produce",
            ]
        );
    }

    /// Every wait reads as a condition by the store's address reader, which
    /// is stricter than `wait=`'s own check.
    #[test]
    fn a_wait_the_stores_reader_doesnt_read_is_refused() {
        let set = [
            parsed(
                "a",
                "type:\n  - net.State.v1.state\nwait:\n  - net..x/ready\n",
            ),
            parsed("b", "type:\n  - b.State.v1.state\n"),
        ];
        assert!(
            unsatisfied(&set).contains(
                &"a waits on net..x/ready, which the store's address reader doesn't read as a condition"
                    .to_owned()
            ),
            "{:?}",
            unsatisfied(&set)
        );
    }

    #[test]
    fn a_wait_on_a_child_needs_the_childs_own_producer() {
        let mut set = [
            parsed(
                "a",
                "type:\n  - net.State.v1.state\nwait:\n  - net.x/ready\n",
            ),
            parsed("b", "type:\n  - b.State.v1.state\n"),
        ];
        assert_eq!(
            unsatisfied(&set),
            ["a wants net.x/ready, which nothing produces"]
        );
        set[1] = parsed("b", "type:\n  - net.x.State.v1.state\n");
        assert!(unsatisfied(&set).is_empty(), "{:?}", unsatisfied(&set));
    }

    /// Reads are matched as the store matches them: a namespace's reach
    /// reads each of its types, a kind's its state, and a bare r no want.
    #[test]
    fn reads_are_matched_as_the_store_matches_them() {
        let set = [
            parsed(
                "network",
                "type:\n  - network.Link.v1.state\n  - network.Link.v1.configuration\n",
            ),
            parsed(
                "time",
                "type:\n  - time.Sync.v1.state\npermission:\n  - r:network\nwait:\n  - network/resolvable\n",
            ),
            parsed("agent", "permission:\n  - r\n  - r:time.Sync\n"),
        ];
        assert!(unsatisfied(&set).is_empty());
        let (_, generic) = plugin::satisfied::programs(&set);
        assert_eq!(generic, ["agent"]);
    }

    /// The platform's want of storage is held by the declarations alone:
    /// boot, api and config wait on storage/opened, a condition of the
    /// storage namespace, which the programs writing storage's types
    /// produce (devices and volumes); without them the tree's own set is
    /// refused, naming each program that waits on it.
    #[test]
    fn the_tree_without_a_storage_producer_is_refused_naming_it() {
        let folders: Vec<std::path::PathBuf> = super::DECLARED
            .iter()
            .map(|top| crate::root().join(top))
            .collect();
        let set: Vec<plugin::Declaration> = super::found(&folders)
            .unwrap()
            .into_iter()
            .map(|(program, file)| {
                plugin::Declaration::parse(&program, &std::fs::read_to_string(file).unwrap())
                    .unwrap()
            })
            .collect();
        assert!(unsatisfied(&set).is_empty());
        let without: Vec<plugin::Declaration> = set
            .into_iter()
            .filter(|d| !d.types.iter().any(|(namespace, _)| namespace == "storage"))
            .collect();
        let failures = unsatisfied(&without);
        for program in ["api", "boot", "config"] {
            assert!(
                failures.contains(&format!(
                    "{program} wants storage/opened, which nothing produces"
                )),
                "{failures:?}"
            );
        }
    }

    /// Declarations are found where they are: beside a program's code, and
    /// a role's beside it.
    #[test]
    fn declarations_are_found_where_they_are() {
        let dir = std::env::temp_dir().join(format!("wants-found-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("layer/net/src")).unwrap();
        std::fs::create_dir_all(dir.join("layer/net/target/x")).unwrap();
        std::fs::write(dir.join("layer/net/declaration.yaml"), "").unwrap();
        std::fs::write(dir.join("layer/net/fetch.declaration.yaml"), "").unwrap();
        std::fs::write(dir.join("layer/net/target/x/declaration.yaml"), "").unwrap();
        let roots = std::slice::from_ref(&dir);
        let manifest = dir.join("layer/net/Cargo.toml");
        std::fs::write(&manifest, "[package]\nname = \"net\"\n").unwrap();
        let mut packages =
            super::Packages::from([(manifest.canonicalize().unwrap(), "net".into())]);
        let programs = |packages: &super::Packages| {
            super::declarations(roots, packages)
                .unwrap()
                .into_iter()
                .map(|(program, _)| program)
                .collect::<Vec<_>>()
        };
        assert_eq!(programs(&packages), ["net", "net-fetch"]);
        assert!(super::declarations(&[dir.clone(), dir.join("missing")], &packages).is_err());
        assert!(super::found(roots).is_err(), "unregistered package");

        // Move the source without changing either identity. A second
        // service in a different directory must stay distinct.
        let moved = dir.join("layer/service");
        std::fs::rename(dir.join("layer/net"), &moved).unwrap();
        assert!(super::declarations(roots, &packages).is_err());
        packages.clear();
        packages.insert(
            moved.join("Cargo.toml").canonicalize().unwrap(),
            "net".into(),
        );
        assert_eq!(programs(&packages), ["net", "net-fetch"]);
        let other = dir.join("other/service");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("declaration.yaml"), "").unwrap();
        std::fs::write(other.join("Cargo.toml"), "[package]\nname = \"time\"\n").unwrap();
        packages.insert(
            other.join("Cargo.toml").canonicalize().unwrap(),
            "time".into(),
        );
        assert_eq!(programs(&packages), ["net", "net-fetch", "time"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
