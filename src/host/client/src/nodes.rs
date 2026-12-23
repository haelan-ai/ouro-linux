// SPDX-License-Identifier: MPL-2.0

//! Which node a command reaches, and as whom. A node is named once, by
//! `node add`, and known after that by its certificate's serial: its file,
//! `<organization>/nodes/<serial>` (`fleet`), holds its `name`, the
//! `address` it last answered at, its pin (`key`, `image`) and when its
//! checks last held (`verified`). Naming it picks its organization, and so
//! your credentials and signer there; before anything is sent, the machine
//! answering must show that serial, so an address handed to another
//! machine reaches nothing. A person at a terminal can keep one node in use
//! (`use`, the home's `use` file); a script names its node every time.

use std::{
    fs,
    io::IsTerminal,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use crate::{endpoint::Endpoint, fleet, home};

/// How long finding out who answers may take.
const ANSWER: Duration = Duration::from_secs(10);

/// Every node filed in every organization in the home, with its
/// organization's folder.
pub fn all() -> Vec<(PathBuf, fleet::Node)> {
    home::all_organizations()
        .into_iter()
        .flat_map(|organization| {
            fleet::all(&organization)
                .into_iter()
                .map(move |node| (organization.clone(), node))
        })
        .collect()
}

/// A node's full name: its organization's, then its own, such as
/// `haelan/rosey`; its serial's start where it has no name.
pub fn label(organization: &Path, node: &fleet::Node) -> String {
    let organization = organization
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = node
        .get("name")
        .map(str::to_owned)
        .unwrap_or_else(|| node.serial.chars().take(8).collect());
    format!("{organization}/{name}")
}

/// The node `name` names, `NAME` or `ORGANIZATION/NAME`, or its serial,
/// whole or its first eight digits or more: one, or why not.
pub fn find(name: &str) -> Result<(PathBuf, fleet::Node), String> {
    let (organization, node) = match name.split_once('/') {
        Some((organization, node)) => (Some(organization), node),
        None => (None, name),
    };
    let found: Vec<(PathBuf, fleet::Node)> = all()
        .into_iter()
        .filter(|(folder, _)| {
            organization.is_none_or(|wanted| folder.file_name().is_some_and(|f| f == wanted))
        })
        .filter(|(_, filed)| {
            filed.get("name") == Some(node)
                || filed.serial == node
                || (node.len() >= 8 && filed.serial.starts_with(node))
        })
        .collect();
    // A locked organization's nodes can't be seen, so a name found
    // elsewhere may not be the only one.
    if organization.is_none()
        && found.len() == 1
        && let Some(note) = home::locked_note()
    {
        eprintln!("{note}");
    }
    match found.len() {
        1 => Ok(found.into_iter().next().unwrap_or_default()),
        0 => Err(format!(
            "no node is named {name}: {cli} node list lists those filed, and {cli} node add ADDRESS files one{locked}",
            cli = crate::NAME,
            locked = home::locked_note().map_or_else(String::new, |note| format!("\n{note}"))
        )),
        _ => Err(format!(
            "{name} could be {}: name it as ORGANIZATION/NAME",
            found
                .iter()
                .map(|(organization, node)| label(organization, node))
                .collect::<Vec<_>>()
                .join(" or ")
        )),
    }
}

/// Where the node in use is kept: the home's `use`.
fn use_file() -> PathBuf {
    home::home().join("use")
}

/// The node in use, its full name, if one is.
pub fn in_use() -> Option<String> {
    fs::read_to_string(use_file())
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|name| !name.is_empty())
}

/// Puts `name`, a full name, in use, or none.
pub fn set_in_use(name: Option<&str>) -> Result<(), String> {
    let file = use_file();
    let result = match name {
        Some(name) => {
            fs::create_dir_all(home::home()).and_then(|()| fs::write(&file, format!("{name}\n")))
        }
        None => match fs::remove_file(&file) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        },
    };
    result.map_err(|err| format!("{}: {err}", file.display()))
}

/// The node a command reaches: the one `given` names (`--node`), or else
/// the variable's, or else, for a person at a terminal, the node in use,
/// or else the API on this computer, as `cargo xtask boot` forwards it.
/// A name picks the node's organization, and with it the credentials,
/// unless `credentials` names others, and the signer; an address
/// (`HOST:PORT`) or a socket's path (starting `/` or `.`) reaches a node
/// that isn't filed. A node in use is said first, on the terminal, so a
/// person always sees where a command went.
pub fn resolve(given: Option<&str>, credentials: Option<PathBuf>) -> Result<Endpoint, String> {
    let variable = std::env::var(crate::variable("NODE")).ok();
    let (target, implicit) = match given.map(str::to_owned).or(variable) {
        Some(target) => (Some(target), false),
        None => match (std::io::stdin().is_terminal(), in_use()) {
            (true, Some(in_use)) => (Some(in_use), true),
            // A node in use is a person's; a script names its own.
            (false, Some(_)) => {
                return Err(format!(
                    "which node? A node in use is for a person at a terminal.\n  name one with --node or {}",
                    crate::variable("NODE")
                ));
            }
            // With nodes filed, a command that names none is a question.
            (_, None) if !all().is_empty() => return Err(which()),
            (_, None) => (None, false),
        },
    };
    let address = |address: &str| {
        Endpoint::address(
            address.to_owned(),
            credentials.clone().unwrap_or_else(home::credentials),
        )
    };
    let Some(target) = target else {
        return Ok(address(&format!("127.0.0.1:{}", store::API_PORT)));
    };
    if target.starts_with('/') || target.starts_with('.') {
        return Ok(Endpoint::Socket(PathBuf::from(target)));
    }
    if target.contains(':') {
        return Ok(address(&target));
    }
    let (organization, node) = find(&target)?;
    home::choose(&organization);
    let name = label(&organization, &node);
    let filed = node.get("address").ok_or_else(|| {
        format!(
            "{name} has no address on file: {} node add ADDRESS gives it one",
            crate::NAME
        )
    })?;
    let credentials = credentials.unwrap_or_else(|| organization.join("admin.pki"));
    let reached = checked(&organization, &node, filed, &credentials)?;
    if implicit {
        eprintln!("{name} ({})", short(&node.serial));
    }
    Ok(reached)
}

/// The question a command that names no node asks: which, of those filed.
fn which() -> String {
    let mut by: std::collections::BTreeMap<String, Vec<String>> = Default::default();
    for (organization, node) in all() {
        let full = label(&organization, &node);
        if let Some((organization, name)) = full.split_once('/') {
            by.entry(organization.to_owned())
                .or_default()
                .push(name.to_owned());
        }
    }
    let width = by.keys().map(String::len).max().unwrap_or(0);
    let mut lines = vec!["which node? None is in use and none was named.".to_owned()];
    for (organization, names) in by {
        lines.push(format!("  {organization:width$}   {}", names.join(", ")));
    }
    lines.push(format!(
        "  name one with --node, or keep one with {} use NAME",
        crate::NAME
    ));
    lines.join("\n")
}

/// How long ago `seconds`, Unix seconds, was, as a person says it.
pub fn ago(seconds: &str) -> String {
    let Ok(then) = seconds.parse::<u64>() else {
        return "never".to_owned();
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs())
        .unwrap_or(then);
    match now.saturating_sub(then) {
        0..60 => "just now".to_owned(),
        n @ 60..3600 => format!("{} minutes ago", n / 60),
        n @ 3600..86400 => format!("{} hours ago", n / 3600),
        n => format!("{} days ago", n / 86400),
    }
}

/// A serial's first eight digits, as a person reads it.
pub fn short(serial: &str) -> String {
    serial.chars().take(8).collect()
}

/// The serial of the node answering at `address` with `credentials`, or
/// why none could be read.
pub fn answering(address: &str, credentials: &Path) -> Result<String, String> {
    serial_of(&Endpoint::address(
        address.to_owned(),
        credentials.to_owned(),
    ))
}

/// Keep the same peer when a caller also intends to use the endpoint.
pub(crate) fn serial_of(endpoint: &Endpoint) -> Result<String, String> {
    let client = endpoint
        .connect(Some(ANSWER))
        .map_err(|err| err.to_string())?;
    platform::release::serial(&client.certificate())
        .ok_or_else(|| format!("the node at {endpoint} showed no certificate"))
}

/// Where `node` answers as itself: at `filed`, or, if another machine
/// answers there or none does, at its name on the local network
/// (`<name>.local`), whose address is then kept.
fn checked(
    organization: &Path,
    node: &fleet::Node,
    filed: &str,
    credentials: &Path,
) -> Result<Endpoint, String> {
    let name = label(organization, node);
    let probe = |address: &str| {
        let endpoint = Endpoint::named(
            address.to_owned(),
            credentials.to_owned(),
            organization,
            &node.serial,
        )?;
        endpoint.connect(Some(ANSWER))?;
        Ok::<_, std::io::Error>(endpoint)
    };
    // Keep the authenticated selection, including its exact leaf, when
    // handing the endpoint to the command that will make the next call.
    let why = match probe(filed) {
        Ok(endpoint) => return Ok(endpoint),
        Err(why) => why,
    };
    let port = filed.rsplit_once(':').map_or("50000", |(_, port)| port);
    let mut also = String::new();
    if let Some(own) = node.get("name") {
        let local = format!("{own}.local:{port}");
        if local != filed {
            if let Ok(endpoint) = probe(&local) {
                fleet::record(organization, &node.serial, &[("address", &local)])?;
                eprintln!(
                    "{name} moved: found as {local}, its certificate matching; address saved"
                );
                return Ok(endpoint);
            }
            also = format!(", or as {local}");
        }
    }
    if why.kind() == std::io::ErrorKind::PermissionDenied {
        return Err(format!("{filed} is not {name}: {why}"));
    }
    let held = node
        .get("verified")
        .map_or("its checks have never held".to_owned(), |when| {
            format!("its checks last held {}", ago(when))
        });
    Err(format!(
        "{name} did not answer at {filed}{also}\n  {held}\n  ({why})"
    ))
}

/// Whether the credentials in `file` know nodes by `organization`'s node CA.
fn carries_node_ca_of(file: &Path, organization: &Path) -> bool {
    let held = crate::organization::read(file)
        .ok()
        .and_then(|bytes| platform::pki::Credentials::decode(&bytes));
    let ca = fs::read_to_string(organization.join("public/node-ca.crt")).ok();
    matches!((held, ca), (Some(held), Some(ca)) if held.ca.trim() == ca.trim())
}

/// Files the node answering at `address` in the organization whose
/// credentials it takes, as `name` or as its own hostname, and returns
/// its full name.
pub fn add(address: &str, name: Option<&str>) -> Result<String, String> {
    let mut tried = Vec::new();
    // The credentials the person named, tried with the organization whose
    // node CA they carry; else each organization's own admin's.
    let given = std::env::var_os(crate::variable("CREDENTIALS")).map(PathBuf::from);
    for organization in home::all_organizations() {
        let credentials = match &given {
            Some(file) if carries_node_ca_of(file, &organization) => file.clone(),
            Some(_) => continue,
            None => organization.join("admin.pki"),
        };
        if !crate::organization::exists(&credentials) {
            continue;
        }
        tried.push(label_of(&organization));
        let Ok(mut client) =
            Endpoint::address(address.to_owned(), credentials.clone()).connect(Some(ANSWER))
        else {
            continue;
        };
        let serial = platform::release::serial(&client.certificate())
            .ok_or_else(|| format!("the node at {address} showed no certificate"))?;
        let own = client
            .get(&store::Key::new(
                "network",
                "network.Hostname.v1.state",
                config::ONLY,
            ))
            .ok()
            .flatten()
            .and_then(|record| {
                store::Read::of(&record.spec)
                    .get("hostname")
                    .map(str::to_owned)
            });
        let name = name.map(str::to_owned).or(own).ok_or_else(|| {
            format!("the node at {address} gives no hostname: name it with --name")
        })?;
        if let Some((_, other)) = all().into_iter().find(|(folder, filed)| {
            *folder == organization && filed.get("name") == Some(&name) && filed.serial != serial
        }) {
            return Err(format!(
                "{}/{name} is another node already, {}: choose another name with --name",
                label_of(&organization),
                short(&other.serial)
            ));
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|since| since.as_secs().to_string())
            .unwrap_or_default();
        fleet::record(
            &organization,
            &serial,
            &[("name", &name), ("address", address), ("added", &now)],
        )?;
        return Ok(format!("{}/{name}", label_of(&organization)));
    }
    Err(match tried.is_empty() {
        true => format!(
            "no organization here has credentials to reach it with: {} organization ceremony makes one",
            crate::NAME
        ),
        false => format!(
            "the node at {address} took the credentials of none of {}, or didn't answer",
            tried.join(", ")
        ),
    } + &home::locked_note().map_or_else(String::new, |note| format!("\n{note}")))
}

/// An organization's name: its folder's.
fn label_of(organization: &Path) -> String {
    organization
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Takes node `name` off file, and out of use if it was.
pub fn remove(name: &str) -> Result<String, String> {
    let (organization, node) = find(name)?;
    let full = label(&organization, &node);
    forget(&organization, &node.serial)?;
    if in_use().as_deref() == Some(full.as_str()) {
        set_in_use(None)?;
    }
    Ok(full)
}

/// Takes node `serial`'s file out of `organization`, and the note of a
/// drill on it, whose way back means nothing once the node is off file.
fn forget(organization: &Path, serial: &str) -> Result<(), String> {
    let _writer = fleet::lock(organization)?;
    let file = organization.join(fleet::NODES).join(serial);
    crate::organization::remove(&file).map_err(|err| format!("{}: {err}", file.display()))?;
    crate::drill::Note::remove(&crate::drill::Note::path(organization, serial))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_node_taken_off_file_takes_its_drill_note() {
        let organization =
            std::env::temp_dir().join(format!("nodes-forget-{}", std::process::id()));
        fleet::record(&organization, "0a1b", &[("name", "rosey")]).unwrap();
        let note = crate::drill::Note::path(&organization, "0a1b");
        crate::drill::Note {
            after: 3,
            hash: "ab".to_owned(),
            ..Default::default()
        }
        .write(&note)
        .unwrap();
        forget(&organization, "0a1b").unwrap();
        assert!(fleet::all(&organization).is_empty());
        assert!(!note.exists());
        // A node with no note goes the same way.
        fleet::record(&organization, "0a1b", &[("name", "rosey")]).unwrap();
        forget(&organization, "0a1b").unwrap();
        std::fs::remove_dir_all(&organization).unwrap();
    }

    #[test]
    fn a_node_is_known_by_its_organization_and_name_or_serial_start() {
        let node = fleet::Node {
            serial: "0a1b3c4d5e6f".to_owned(),
            fields: [("name".to_owned(), "rosey".to_owned())].into(),
        };
        assert_eq!(
            label(Path::new("/home/.cli/organizations/haelan"), &node),
            "haelan/rosey"
        );
        let nameless = fleet::Node {
            serial: "0a1b3c4d5e6f".to_owned(),
            ..fleet::Node::default()
        };
        assert_eq!(label(Path::new("/x/acme"), &nameless), "acme/0a1b3c4d");
        assert_eq!(short("0a1b3c4d5e6f"), "0a1b3c4d");
    }
}
