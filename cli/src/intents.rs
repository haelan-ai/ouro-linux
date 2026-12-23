// SPDX-License-Identifier: MPL-2.0

//! Named intents: YAML documents kept in `~/.cli/intents/<name>.yaml`,
//! which `cli apply <name>` applies as it would a file, and fails on
//! when there is none. Everything a person applies is an intent, config and
//! a reboot alike: it is the file someone put there.
//! `cli intents install` puts the node's reboot and shutdown intents
//! there, as files to keep, change or delete.

use std::{
    fs,
    path::{Path, PathBuf},
};

/// What `apply` was given: a file, or an intent's name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    File(PathBuf),
    Named(String),
}

impl Target {
    /// A path, with a `/` or a YAML file's extension, or a file that is
    /// there, is a file, and `-` the standard input; anything else is a
    /// name.
    pub fn parse(arg: &str) -> Result<Self, String> {
        if arg.is_empty() {
            return Err("which file or intent?".to_owned());
        }
        if arg == "-" {
            return Ok(Self::File(PathBuf::from("/dev/stdin")));
        }
        let path = Path::new(arg);
        let file = arg.contains('/')
            || path
                .extension()
                .is_some_and(|extension| extension == "yaml" || extension == "yml")
            || path.is_file();
        Ok(if file {
            Self::File(path.to_owned())
        } else {
            Self::Named(arg.to_owned())
        })
    }

    /// The file to read: the one given, or the named intent's.
    pub fn file(&self) -> Result<PathBuf, String> {
        match self {
            Self::File(path) => Ok(path.clone()),
            Self::Named(name) => {
                let dir = folder()?;
                let file = dir.join(format!("{name}.yaml"));
                if file.is_file() {
                    return Ok(file);
                }
                let names = names(&dir);
                Err(format!(
                    "no intent named {name:?} in {}; there are: {}",
                    dir.display(),
                    if names.is_empty() {
                        concat!(
                            "none yet; ",
                            env!("CLI"),
                            " intents install puts reboot and shutdown there"
                        )
                        .to_owned()
                    } else {
                        names.join(", ")
                    }
                ))
            }
        }
    }
}

/// The folder intents are kept in.
pub fn folder() -> Result<PathBuf, String> {
    Ok(crate::home::home().join("intents"))
}

/// The node's reboot and shutdown intents, which [`install`] writes.
const POWER: &[(&str, &str)] = &[
    (
        "reboot",
        "api:\n  namespace: node\n  kind: Reboot\n  version: v1\n  facet: action\nspec:\n",
    ),
    (
        "shutdown",
        "api:\n  namespace: node\n  kind: Shutdown\n  version: v1\n  facet: action\nspec:\n",
    ),
];

/// Writes [`POWER`] into the intents folder, leaving any intent of the
/// same name that is there as it is.
pub fn install() -> Result<(), String> {
    let dir = folder()?;
    let (written, kept) = install_in(&dir)?;
    for name in &written {
        println!("{}", dir.join(format!("{name}.yaml")).display());
    }
    if !kept.is_empty() {
        println!("kept your own: {}", kept.join(", "));
    }
    Ok(())
}

/// [`install`] into `dir`: the names written, and those kept.
fn install_in(dir: &Path) -> Result<(Vec<&'static str>, Vec<&'static str>), String> {
    fs::create_dir_all(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    let (mut written, mut kept) = (Vec::new(), Vec::new());
    for (name, text) in POWER {
        let file = dir.join(format!("{name}.yaml"));
        if file.exists() {
            kept.push(*name);
            continue;
        }
        fs::write(&file, text).map_err(|err| format!("{}: {err}", file.display()))?;
        written.push(*name);
    }
    Ok((written, kept))
}

/// The intents in `dir`, by name.
pub fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            (path.extension()? == "yaml")
                .then(|| path.file_stem()?.to_str().map(str::to_owned))
                .flatten()
        })
        .collect();
    names.sort();
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_not_a_file() {
        assert_eq!(
            Target::parse("reboot").unwrap(),
            Target::Named("reboot".to_owned())
        );
        for file in ["site.yaml", "site.yml", "./reboot", "target/models/x.yaml"] {
            assert!(matches!(Target::parse(file), Ok(Target::File(_))), "{file}");
        }
        assert!(Target::parse("").is_err());
        assert_eq!(
            Target::parse("-").unwrap(),
            Target::File(PathBuf::from("/dev/stdin"))
        );
    }

    #[test]
    fn install_writes_reboot_and_shutdown_and_keeps_yours() {
        let dir = std::env::temp_dir().join(format!(
            concat!(env!("CLI"), "-install-{}"),
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("reboot.yaml"), "mine").unwrap();
        assert_eq!(
            install_in(&dir).unwrap(),
            (vec!["shutdown"], vec!["reboot"])
        );
        assert_eq!(fs::read_to_string(dir.join("reboot.yaml")).unwrap(), "mine");
        let shutdown = fs::read_to_string(dir.join("shutdown.yaml")).unwrap();
        assert_eq!(
            config::parse(&shutdown).unwrap()[0].id(),
            "node.Shutdown.v1.action"
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn names_are_the_yaml_files_in_the_folder() {
        let dir = std::env::temp_dir().join(format!(
            concat!(env!("CLI"), "-intents-{}"),
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("reboot.yaml"), "").unwrap();
        fs::write(dir.join("notes.txt"), "").unwrap();
        assert_eq!(names(&dir), ["reboot"]);
        assert!(names(&dir.join("missing")).is_empty());
        let _ = fs::remove_dir_all(dir);
    }
}
