// SPDX-License-Identifier: MPL-2.0

//! The boundary between the open core and its products, each a folder
//! outside this tree, named to it (`cargo xtask boundary <folder>…`,
//! `make boundary PRODUCTS=…`), checked on every change (`make check`):
//! - no file names another distribution by name (`FORBIDDEN`);
//! - for each product named, no file names a path inside its folder, and
//!   no file holds its own words, the instructions of its Agent document
//!   (`<folder>/<name>.yaml`, the name its declaration gives it:
//!   `agent`).
//!
//! The core never depends on a product: it builds without any, as cargo
//! proves every time it builds this workspace.

use std::{fs, process::Command};

use crate::{Result, root};

/// Names no file may hold, in any case.
const FORBIDDEN: [&str; 2] = ["talos", "sidero"];

pub fn check(folders: &[std::path::PathBuf]) -> Result {
    let tracked = String::from_utf8(
        Command::new("git")
            .current_dir(root())
            .args(["ls-files", "--cached", "--others", "--exclude-standard"])
            .output()?
            .stdout,
    )?;
    // Each product: its folder's name, and its instructions, a line long
    // enough to be its own.
    let products: Vec<(String, Option<String>)> = folders
        .iter()
        .filter_map(|folder| {
            let folder_name = folder.file_name()?.to_string_lossy().into_owned();
            let line = agent(folder)
                .ok()
                .and_then(|document| fs::read_to_string(document).ok())
                .and_then(|text| {
                    let line = text
                        .lines()
                        .skip_while(|line| !line.trim_start().starts_with("instructions:"))
                        .nth(1)?
                        .trim()
                        .to_owned();
                    (line.len() > 40).then_some(line)
                });
            Some((folder_name, line))
        })
        .collect();
    let mut broken = Vec::new();
    for file in tracked.lines() {
        let Ok(text) = fs::read_to_string(root().join(file)) else {
            continue; // Not text, or gone.
        };
        // This file names them only to refuse them.
        let lower = text.to_lowercase();
        for name in FORBIDDEN
            .iter()
            .filter(|_| file != "tools/xtask/src/boundary.rs")
        {
            if lower.contains(name) {
                broken.push(format!("{file} names {name}"));
            }
        }
        for (folder, instructions) in &products {
            if text.contains(&format!("{folder}/")) {
                broken.push(format!("{file} names a path inside {folder}"));
            }
            if let Some(line) = instructions
                && text.contains(line.as_str())
            {
                broken.push(format!("{file} holds {folder}'s own instructions"));
            }
        }
    }
    if broken.is_empty() {
        eprintln!("xtask: the boundary holds");
        return Ok(());
    }
    Err(format!("the boundary doesn't hold:\n{}", broken.join("\n")).into())
}

/// The name a plugin gives itself: its program's, as the declaration at
/// its folder's top names its path, whatever the folder is called.
fn declared(folder: &std::path::Path) -> Option<String> {
    let text = fs::read_to_string(folder.join(plugin::FILE)).ok()?;
    let path = text.lines().find_map(|line| line.strip_prefix("path: "))?;
    Some(crate::image::name(path.trim()).to_owned()).filter(|name| !name.is_empty())
}

/// A plugin's Agent document: `<name>.yaml` beside its declaration, the
/// name its declaration gives it; or, with no usable name, the one YAML
/// file at its top whose document is an Agent.
fn agent(folder: &std::path::Path) -> std::result::Result<std::path::PathBuf, String> {
    if let Some(name) = declared(folder) {
        let document = folder.join(format!("{name}.yaml"));
        if document.is_file() {
            return Ok(document);
        }
    }
    let mut agents: Vec<std::path::PathBuf> = fs::read_dir(folder)
        .map_err(|err| format!("{}: {err}", folder.display()))?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|e| e == "yaml"))
        .filter(|path| {
            fs::read_to_string(path)
                .ok()
                .and_then(|text| config::parse(&text).ok())
                .is_some_and(|documents| documents.iter().any(|d| d.kind == "Agent"))
        })
        .collect();
    agents.sort();
    match agents.as_slice() {
        [one] => Ok(one.clone()),
        [] => Err(format!(
            "{} names no Agent document: no declaration names it, and no YAML file at its top is one",
            folder.display()
        )),
        _ => Err(format!(
            "{} holds more than one Agent document and no declaration names one: {}",
            folder.display(),
            agents
                .iter()
                .map(|path| path.display().to_string())
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

#[cfg(test)]
mod tests {
    /// A plugin's Agent document is found by the name its own declaration
    /// gives it, whatever its folder is called; with none, by the one
    /// Agent document at its top, and refused when that isn't one.
    #[test]
    fn the_agent_is_found_by_the_plugins_own_name() {
        let top = std::env::temp_dir().join(format!("xtask-agent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&top);
        let agent = "api:\n  namespace: lab\n  kind: Agent\n  version: v1\nspec:\n  name: helper\n";
        let other =
            "api:\n  namespace: helper\n  kind: Consult\n  version: v1\nspec:\n  name: other\n";

        let folder = top.join("someone-else-helper-plugin");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join(plugin::FILE), "path: /bin/plugins/helper\n").unwrap();
        std::fs::write(folder.join("helper.yaml"), agent).unwrap();
        std::fs::write(folder.join("plugin.yaml"), other).unwrap();
        assert_eq!(super::declared(&folder).as_deref(), Some("helper"));
        assert_eq!(super::agent(&folder), Ok(folder.join("helper.yaml")));

        // No declaration: the one Agent document at its top.
        let bare = top.join("bare");
        std::fs::create_dir_all(&bare).unwrap();
        std::fs::write(bare.join("other.yaml"), other).unwrap();
        assert!(
            super::agent(&bare)
                .unwrap_err()
                .contains("names no Agent document")
        );
        std::fs::write(bare.join("mine.yaml"), agent).unwrap();
        assert_eq!(super::agent(&bare), Ok(bare.join("mine.yaml")));
        std::fs::write(bare.join("second.yaml"), agent).unwrap();
        assert!(
            super::agent(&bare)
                .unwrap_err()
                .contains("more than one Agent document")
        );
        let _ = std::fs::remove_dir_all(&top);
    }
}
