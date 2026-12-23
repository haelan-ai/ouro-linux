// SPDX-License-Identifier: MPL-2.0

//! `cli organization rotate KEY`'s walk over the organization's nodes: what
//! each holds now and will get, shown first; then each node given the
//! change and checked that it took, one at a time, each outcome kept in
//! the organization's `rotations/<key>/progress` as it lands, so a rerun
//! touches only the nodes not yet done, and a node out of reach is
//! reported, not lost. What a key's rotation gives a node is a [`Step`]:
//! the replacement is made once, kept in `rotations/<key>/`, and the same
//! one given to every node, however many runs that takes. Once every node
//! has it, the caller finishes (the new credentials take the old ones'
//! place, say), and the folder is kept as history, `rotations/<key>.<when>`.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use crate::fleet::Node;

/// The folder in an organization's that holds rotations under way.
pub const ROTATIONS: &str = "rotations";

/// What a key's rotation gives a node.
pub trait Step {
    /// What `node` holds now and what it will get, in a line.
    fn plan(&self, node: &Node) -> String;
    /// Gives `node` the change and checks it took; why not, if it didn't.
    fn deliver(&self, node: &Node) -> Result<(), String>;
}

/// Where a rotation of `key` is kept while it's under way: the
/// replacement, and each node's outcome.
pub fn folder(organization: &Path, key: &str) -> PathBuf {
    organization.join(ROTATIONS).join(key)
}

/// How a walk went.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Nodes given the change on this run.
    pub done: Vec<String>,
    /// Nodes an earlier run gave it to.
    pub before: Vec<String>,
    /// Nodes that didn't take it, and why.
    pub failed: Vec<(String, String)>,
}

impl Report {
    /// Whether every node has the change.
    pub fn complete(&self) -> bool {
        self.failed.is_empty()
    }
}

/// Gives each of `nodes` `step`'s change, but those an earlier run of
/// this rotation did, saying each outcome to `say` as it lands and
/// keeping it in the rotation's folder.
pub fn walk(
    organization: &Path,
    key: &str,
    nodes: &[Node],
    step: &dyn Step,
    say: &mut dyn FnMut(&str),
) -> Result<Report, String> {
    let file = folder(organization, key).join("progress");
    let mut outcomes = read(&file);
    let mut report = Report::default();
    for node in nodes {
        if outcomes
            .get(&node.serial)
            .is_some_and(|outcome| outcome.starts_with("done"))
        {
            report.before.push(node.serial.clone());
            continue;
        }
        let outcome = match step.deliver(node) {
            Ok(()) => {
                say(&format!("✓ {}", name(node)));
                report.done.push(node.serial.clone());
                format!("done {}", now())
            }
            Err(why) => {
                say(&format!("✗ {}: {why}", name(node)));
                report.failed.push((node.serial.clone(), why.clone()));
                format!("failed {} {}", now(), why.replace('\n', " "))
            }
        };
        outcomes.insert(node.serial.clone(), outcome);
        write(&file, &outcomes)?;
    }
    Ok(report)
}

/// Keeps a finished rotation's folder as history, so the next rotation of
/// the key starts afresh.
pub fn finished(organization: &Path, key: &str) -> Result<PathBuf, String> {
    let from = folder(organization, key);
    let to = organization
        .join(ROTATIONS)
        .join(format!("{key}.{}", now()));
    crate::organization::rename(&from, &to).map_err(|err| format!("{}: {err}", from.display()))?;
    Ok(to)
}

/// A node as a person knows it: where it was last reached, and its serial.
pub fn name(node: &Node) -> String {
    match node.get("address") {
        Some(address) => format!("{address} ({})", short(&node.serial)),
        None => format!("node {}", short(&node.serial)),
    }
}

fn short(serial: &str) -> &str {
    &serial[..serial.len().min(12)]
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs())
        .unwrap_or_default()
}

/// Each node's outcome: `<serial> done <when>` or `<serial> failed <when>
/// <why>`, a line each.
fn read(file: &Path) -> BTreeMap<String, String> {
    crate::organization::read_to_string(file)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| line.split_once(' '))
        .map(|(serial, outcome)| (serial.to_owned(), outcome.to_owned()))
        .collect()
}

fn write(file: &Path, outcomes: &BTreeMap<String, String>) -> Result<(), String> {
    let text: String = outcomes
        .iter()
        .map(|(serial, outcome)| format!("{serial} {outcome}\n"))
        .collect();
    crate::organization::write(file, text.as_bytes(), false)
        .map_err(|err| format!("{}: {err}", file.display()))
}

#[cfg(test)]
mod tests {
    use std::{cell::RefCell, fs};

    use super::*;

    /// Takes the change on the nodes it's told can be reached.
    struct Fake {
        reachable: RefCell<Vec<&'static str>>,
        given: RefCell<Vec<String>>,
    }

    impl Step for Fake {
        fn plan(&self, node: &Node) -> String {
            format!("{} gets the new key", node.serial)
        }

        fn deliver(&self, node: &Node) -> Result<(), String> {
            if !self.reachable.borrow().contains(&node.serial.as_str()) {
                return Err("no node answered".to_owned());
            }
            self.given.borrow_mut().push(node.serial.clone());
            Ok(())
        }
    }

    fn node(serial: &str) -> Node {
        Node {
            serial: serial.to_owned(),
            ..Node::default()
        }
    }

    #[test]
    fn a_rerun_gives_the_change_only_to_the_nodes_it_missed() {
        let organization = std::env::temp_dir().join(format!("rotate-{}", std::process::id()));
        let nodes = [node("aa"), node("bb"), node("cc")];
        let step = Fake {
            reachable: RefCell::new(vec!["aa", "cc"]),
            given: RefCell::new(Vec::new()),
        };
        let mut said = Vec::new();
        let first = walk(&organization, "admin", &nodes, &step, &mut |line| {
            said.push(line.to_owned())
        })
        .unwrap();
        assert_eq!(first.done, ["aa", "cc"]);
        assert_eq!(
            first.failed,
            [("bb".to_owned(), "no node answered".to_owned())]
        );
        assert!(!first.complete());
        assert_eq!(
            said,
            ["✓ node aa", "✗ node bb: no node answered", "✓ node cc"]
        );

        // bb comes back: only it is given the change.
        step.reachable.borrow_mut().push("bb");
        let second = walk(&organization, "admin", &nodes, &step, &mut |_| {}).unwrap();
        assert_eq!(second.done, ["bb"]);
        assert_eq!(second.before, ["aa", "cc"]);
        assert!(second.complete());
        assert_eq!(*step.given.borrow(), ["aa", "cc", "bb"]);

        // Kept as history; the next rotation starts afresh.
        let kept = finished(&organization, "admin").unwrap();
        assert!(kept.join("progress").exists());
        assert!(!folder(&organization, "admin").exists());
        fs::remove_dir_all(&organization).unwrap();
    }
}
