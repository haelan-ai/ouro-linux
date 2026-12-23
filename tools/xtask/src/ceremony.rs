// SPDX-License-Identifier: MPL-2.0

//! The key ceremony, on software keys, for development: cli's
//! (`cli organization ceremony`, `src/host/client/src/ceremony.rs`), into the
//! work directory's `ceremony` (`target/ceremony`, or `target/run/ceremony`
//! for `run`), or the organization `XTASK_CEREMONY` names, made the first
//! time a build needs a key. See there for what it makes.

use std::path::PathBuf;

use host::ceremony::Ceremony;

use crate::{Result, bench, exec, work};

/// The development ceremony.
pub fn ceremony() -> Ceremony {
    Ceremony::new(dir())
}

/// The ceremony's directory: the organization `XTASK_CEREMONY` names, as
/// make names its environment's, so a build is signed for the organization
/// its nodes belong to; else one of the work directory's own.
pub fn dir() -> PathBuf {
    std::env::var_os("XTASK_CEREMONY")
        .map(|path| crate::root().join(path))
        .unwrap_or_else(|| work().join("ceremony"))
}

/// The project `XTASK_PROJECT` names, which then signs every release
/// built with its release key, as its maintainer builds them, and nothing
/// is stamped: stamping is an organization's (`cli release stamp`).
/// Otherwise the development project signs and its organization stamps.
pub fn project() -> Result<Option<Ceremony>> {
    let Some(dir) = std::env::var_os("XTASK_PROJECT").map(PathBuf::from) else {
        return Ok(None);
    };
    let project = Ceremony::new(&dir);
    if !project.exists() {
        return Err(format!("{} holds no project's ceremony", dir.display()).into());
    }
    Ok(Some(project))
}

/// A certificate, by name, such as `db`.
pub fn certificate(name: &str) -> PathBuf {
    ceremony().certificate(name)
}

/// Holds the ceremony: makes every key unless they're made already, since
/// a new key couldn't boot a disk enrolled with the old one.
pub fn ready() -> Result {
    if !ceremony().exists() {
        found(&ceremony())?;
    }
    // Development signs its config: the config CA, made once, beside the
    // ceremony's other keys.
    Ok(ceremony().config_ca()?)
}

/// A test project owns its release key separately. Older local test
/// environments ran both ceremonies in the same directory.
pub fn development_project() -> Ceremony {
    let combined = ceremony();
    if combined.key("release").is_file() {
        return combined;
    }
    Ceremony::new(dir().with_file_name("project"))
}

/// Found the project first. Only its public certificates go to the
/// organization. Existing keys stay in place on repeated runs.
pub fn found(organization: &Ceremony) -> Result {
    let project = development_project();
    exec(
        bench::command()?
            .args(["project", "ceremony"])
            .arg(&project.dir),
    )?;
    exec(
        bench::command()?
            .args(["organization", "ceremony"])
            .arg(&organization.dir)
            .arg("--project")
            .arg(&project.dir),
    )
}
