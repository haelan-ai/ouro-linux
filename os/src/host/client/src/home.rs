// SPDX-License-Identifier: MPL-2.0

//! Where cli keeps what is a person's: its home, `~/.cli` unless
//! `CLI_HOME` names another (a development environment's, a test's),
//! and in it each organization the person works for, in
//! `organizations/<organization>/`:
//!
//! - `public/` and `private/`, its key ceremony's (the organization folder
//!   is the ceremony's folder), the private part only where keys are made
//!   or used;
//! - `admin.pki`, the person's credentials, and `admin.signer.pki`, their
//!   signer, which cli uses unless told otherwise;
//! - `use`, the node in use, by its full name (`nodes`);
//! - `releases/<name>.tar`, the stamped releases it knows nodes by.
//!
//! The organization is the one `CLI_ORGANIZATION` names, or, without
//! it, the only one there is. Intents stay the person's, in `intents/`.

use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// cli's home: `CLI_HOME`, or `~/.cli`.
pub fn home() -> PathBuf {
    match env::var_os(concat!(env!("CLI_VARIABLE"), "_HOME")) {
        Some(home) => PathBuf::from(home),
        None => env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default()
            .join(concat!(".", env!("CLI"))),
    }
}

/// The organizations' folder in `home`.
fn organizations(home: &Path) -> PathBuf {
    home.join("organizations")
}

/// Every organization's folder in cli's home.
pub fn all_organizations() -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = fs::read_dir(organizations(&home()))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    all.sort();
    all
}

/// The organization in use: `named`'s folder, or, without a name, the
/// only one in `home`; `None` when there is none, or more than one and
/// none named.
fn organization_in(home: &Path, named: Option<&str>) -> Option<PathBuf> {
    if let Some(name) = named.filter(|name| !name.is_empty()) {
        return Some(organizations(home).join(name));
    }
    let mut all: Vec<PathBuf> = fs::read_dir(organizations(home))
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    (all.len() == 1).then(|| all.remove(0))
}

/// The organization a node named on the command line belongs to, once
/// it's found: in use for the rest of the command.
static CHOSEN: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Puts `organization` in use for this command, as the node it reaches
/// picks it.
pub fn choose(organization: &Path) {
    let _ = CHOSEN.set(organization.to_owned());
}

/// The organization in use: the one the node named picks, or else as
/// [`organization_in`] finds it from `CLI_ORGANIZATION`, or else the one
/// `organization use` keeps.
pub fn organization() -> Option<PathBuf> {
    if let Some(chosen) = CHOSEN.get() {
        return Some(chosen.clone());
    }
    let named = env::var(concat!(env!("CLI_VARIABLE"), "_ORGANIZATION"))
        .ok()
        .filter(|name| !name.is_empty())
        .or_else(organization_in_use);
    organization_in(&home(), named.as_deref())
}

/// What's hidden now: each organization here that's sealed and locked,
/// whose nodes, credentials and signers can't be seen until it's
/// unlocked, and what unlocks it; `None` when none is.
pub fn locked_note() -> Option<String> {
    let locked: Vec<String> = all_organizations()
        .iter()
        .filter(|organization| crate::organization::locked(organization))
        .map(|organization| {
            format!(
                "{} is sealed and locked, so nothing inside it is seen: {}",
                organization.file_name().map_or_else(
                    || organization.display().to_string(),
                    |name| name.to_string_lossy().into_owned()
                ),
                crate::organization::unlock_command(organization)
            )
        })
        .collect();
    (!locked.is_empty()).then(|| locked.join("\n"))
}

/// The project's folder in this home: its maintainer's ceremony, the
/// root and release key its releases are signed with.
pub fn project() -> PathBuf {
    home().join("project")
}

/// Where `organization use` keeps the organization in use: its name.
fn organization_file() -> PathBuf {
    home().join("organization")
}

/// The organization `organization use` keeps, by name.
pub fn organization_in_use() -> Option<String> {
    fs::read_to_string(organization_file())
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|name| !name.is_empty())
}

/// Keeps `name`, an organization of this home, in use, or none.
pub fn set_organization_in_use(name: Option<&str>) -> Result<(), String> {
    let file = organization_file();
    let result = match name {
        Some(name) => {
            if name.contains('/')
                || !organizations(&home())
                    .join(name)
                    .join("public/fingerprints")
                    .exists()
            {
                return Err(format!(
                    "{name} isn't an organization in {}",
                    organizations(&home()).display()
                ));
            }
            fs::write(&file, format!("{name}\n"))
        }
        None => match fs::remove_file(&file) {
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
            other => other,
        },
    };
    result.map_err(|err| format!("{}: {err}", file.display()))
}

/// The organization's folder, or why there is none.
pub fn required() -> Result<PathBuf, String> {
    organization().ok_or_else(|| {
        format!(
            concat!(
                "which organization? Name one of {} with --organization, or keep one in use: ",
                env!("CLI"),
                " organization use NAME"
            ),
            organizations(&home()).display()
        )
    })
}

/// An organization's folder, one that holds its ceremony: `given`, its
/// name in this home (then in use for the command) or a folder's path,
/// or else the organization's in use.
pub fn ceremony(given: Option<&str>) -> Result<PathBuf, String> {
    let folder = founding(given)?;
    if !folder.join("public/fingerprints").exists() {
        let name = given.map_or_else(|| folder.display().to_string(), str::to_owned);
        return Err(format!(
            concat!(
                "{name} isn't an organization: {} holds no ceremony. ",
                env!("CLI"),
                " organization ceremony {name} founds one"
            ),
            folder.display(),
            name = name
        ));
    }
    Ok(folder)
}

/// An organization's folder as [`ceremony`] finds it, but one that may
/// hold nothing yet: where a ceremony founds one.
pub fn founding(given: Option<&str>) -> Result<PathBuf, String> {
    match given {
        // A folder, by its path; else a name in this home.
        Some(given) if given.contains('/') || given.starts_with('.') => Ok(PathBuf::from(given)),
        Some(name) => {
            let folder = organizations(&home()).join(name);
            choose(&folder);
            Ok(folder)
        }
        None => required(),
    }
}

/// A release, given as a stamped release's file or as the name the
/// organization filed it by (`releases/<name>.tar`, as `release stamp`
/// writes it): the file.
pub fn release(given: &Path) -> PathBuf {
    match in_organization("releases") {
        Some(folder) => filed(&folder, given),
        None => given.to_owned(),
    }
}

/// Where `release add` files generic releases, as their maintainer built
/// them, for an organization to stamp.
pub fn releases() -> PathBuf {
    home().join("releases")
}

/// Where `extension add` files packed extensions, each `<name>.tar`.
pub fn extensions() -> PathBuf {
    home().join("extensions")
}

/// A generic release, given as its file or as the name `release add` filed
/// it by (`spark`, the newest of that board's; `spark-v0.1.0`, that one):
/// the file.
pub fn generic(given: &Path) -> PathBuf {
    filed(&releases(), given)
}

/// An extension, given as its file or by its name (`inventory`, filed by
/// `extension add` as `extensions/inventory.tar`): the file.
pub fn extension(given: &Path) -> PathBuf {
    if given.exists() || given.components().count() > 1 {
        return given.to_owned();
    }
    let filed = extensions().join(format!("{}.tar", given.display()));
    if filed.exists() {
        filed
    } else {
        given.to_owned()
    }
}

/// The release in `folder` that `given` names, as [`release`] and
/// [`generic`] take it; `given` itself if it's a file or names none.
fn filed(folder: &Path, given: &Path) -> PathBuf {
    if given.exists() || given.components().count() > 1 {
        return given.to_owned();
    }
    // `jetson`, the newest of that board's; `jetson-v0.2.0`, that one; or
    // a file's whole name.
    let wanted = given.to_string_lossy().into_owned();
    let mut found: Vec<(std::time::SystemTime, PathBuf)> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            // <distribution>-<image>-<version>-arm64[.<organization>].tar,
            // a version starting dev- or v and a digit.
            let distribution = env!("DISTRIBUTION").to_lowercase().replace(' ', "-");
            let named = name
                .strip_prefix(&format!("{distribution}-"))
                .and_then(|rest| rest.split_once("-arm64"))
                .map(|(release, _)| release);
            let matches = name == wanted
                || named == Some(wanted.as_str())
                || named.is_some_and(|named| {
                    named
                        .strip_prefix(&format!("{wanted}-"))
                        .is_some_and(|rest| {
                            rest.starts_with("dev-")
                                || rest.strip_prefix('v').is_some_and(|rest| {
                                    rest.starts_with(|c: char| c.is_ascii_digit())
                                })
                        })
                });
            let modified = entry.metadata().and_then(|meta| meta.modified()).ok()?;
            matches.then(|| (modified, entry.path()))
        })
        .collect();
    found.sort();
    found
        .pop()
        .map(|(_, path)| path)
        .unwrap_or_else(|| given.to_owned())
}

/// `file` in the organization's folder, if there is an organization.
pub fn in_organization(file: &str) -> Option<PathBuf> {
    organization().map(|organization| organization.join(file))
}

/// The person's credentials: `CLI_CREDENTIALS`, or the
/// organization's `admin.pki`, or, with no organization, the home's.
pub fn credentials() -> PathBuf {
    env::var_os(concat!(env!("CLI_VARIABLE"), "_CREDENTIALS"))
        .map(PathBuf::from)
        .or_else(|| in_organization("admin.pki"))
        .unwrap_or_else(|| home().join("admin.pki"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_release_is_found_by_its_board_or_its_version() {
        let folder = env::temp_dir().join(format!(
            concat!(env!("CLI"), "-filed-{}"),
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let distribution = env!("DISTRIBUTION").to_lowercase().replace(' ', "-");
        let older = format!("{distribution}-spark-v0.1.0-arm64.tar");
        let newer = format!("{distribution}-spark-v0.2.0-arm64.tar");
        let start = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1000);
        for (at, name) in [(0, &older), (1, &newer)] {
            let file = fs::File::create(folder.join(name)).unwrap();
            file.set_modified(start + std::time::Duration::from_secs(at))
                .unwrap();
        }
        assert_eq!(filed(&folder, Path::new("spark")), folder.join(&newer));
        assert_eq!(
            filed(&folder, Path::new("spark-v0.1.0")),
            folder.join(&older)
        );
        assert_eq!(filed(&folder, Path::new(&older)), folder.join(&older));
        // Not filed: given back as it was, to say so when it's read.
        assert_eq!(filed(&folder, Path::new("jetson")), Path::new("jetson"));
        assert_eq!(filed(&folder, Path::new("spar")), Path::new("spar"));
        let _ = fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_organization_is_the_one_named_or_the_only_one() {
        let home = env::temp_dir().join(format!(
            concat!(env!("CLI"), "-home-{}"),
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&home);
        assert_eq!(organization_in(&home, None), None);
        fs::create_dir_all(organizations(&home).join("dev")).unwrap();
        assert_eq!(
            organization_in(&home, None),
            Some(organizations(&home).join("dev"))
        );
        fs::create_dir_all(organizations(&home).join("acme")).unwrap();
        // Two, and none named: cli doesn't guess.
        assert_eq!(organization_in(&home, None), None);
        assert_eq!(
            organization_in(&home, Some("acme")),
            Some(organizations(&home).join("acme"))
        );
        let _ = fs::remove_dir_all(home);
    }
}
