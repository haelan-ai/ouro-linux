// SPDX-License-Identifier: MPL-2.0

//! Check the two portable layers using Cargo's interpretation of the manifests.
//! This includes renamed, optional, test, build and target-specific dependencies
//! even when the current machine would never build them.
use super::{PROTOCOL, Result, root};
use host::json::{self, Json};
use std::{path::Path, process::Command};

/// Ask Cargo about every declaration, including inactive ones. Restrict the
/// answer to the local workspace so this check needs no registry access.
pub(crate) fn packages(directory: &Path) -> Result<Vec<Json>> {
    let output = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .current_dir(directory)
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--locked",
            "--offline",
        ])
        .output()?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).into_owned().into());
    }
    let metadata = json::parse(std::str::from_utf8(&output.stdout)?)?;
    let Some(Json::List(packages)) = metadata.get("packages") else {
        return Err("missing Cargo package list".into());
    };
    Ok(packages.clone())
}

pub(super) fn text<'a>(entry: &'a Json, key: &str) -> Option<&'a str> {
    entry.get(key)?.as_str()
}

pub(super) fn dependencies(package: &Json) -> Result<&[Json]> {
    match package.get("dependencies") {
        Some(Json::List(items)) => Ok(items),
        _ => Err("missing Cargo dependency list".into()),
    }
}

// All dependency kinds must be absent. Reject incomplete metadata as well.
fn standalone(packages: &[Json]) -> Result<&str> {
    let [library] = packages else {
        return Err("expected one portable library".into());
    };
    if text(library, "name") != Some("ouro") || !dependencies(library)?.is_empty() {
        return Err("the portable library must use only std".into());
    }
    text(library, "version").ok_or_else(|| "missing portable library version".into())
}

// Check the declared paths, including build, test and optional edges. A
// renamed dependency on a sibling application still makes the application
// necessary to build this workspace. Only protocol imports portable Ouro.
fn independent(name: &str, deps: &[Json], linux: &Path) -> Result {
    for dep in deps {
        let package = text(dep, "name").ok_or("missing dependency name")?;
        if package == "ouro-cli" || (name == "host" && matches!(package, "clap" | "clap_complete"))
        {
            return Err(
                format!("{name} must build without the terminal dependency {package}").into(),
            );
        }
        if let Some(path) = text(dep, "path")
            && !Path::new(path).canonicalize()?.starts_with(linux)
        {
            return Err(format!("{name} requires a separate checkout at {path}").into());
        }
    }
    Ok(())
}

pub(super) fn check() -> Result<Vec<Json>> {
    let linux = root().canonicalize()?;
    let base = root().join("../ouro").canonicalize()?;
    let base_packages = packages(&base)?;
    let version = standalone(&base_packages)?;
    let workspace = packages(root())?;
    let mut found = false;
    for package in &workspace {
        let name = text(package, "name").ok_or("missing Cargo package name")?;
        let deps = dependencies(package)?;
        if name == PROTOCOL {
            found = true;
            if !direct(deps, &base, version) {
                return Err("protocol must depend only on the adjacent portable library at its exact version".into());
            }
        } else {
            if deps.iter().any(|dep| text(dep, "name") == Some("ouro")) {
                return Err(
                    format!("{name} must reach the portable library through protocol").into(),
                );
            }
            independent(name, deps, &linux)?;
        }
        if name == "host" {
            let Some(Json::List(targets)) = package.get("targets") else {
                return Err("missing host library targets".into());
            };
            for target in targets {
                let Some(Json::List(kinds)) = target.get("kind") else {
                    return Err("missing host target kind".into());
                };
                if kinds.iter().any(|kind| kind.as_str() == Some("bin")) {
                    return Err("the host library cannot also own the terminal".into());
                }
            }
        }
    }
    if !found {
        return Err("missing protocol package".into());
    }
    Ok(workspace)
}

// A development dependency, registry namesake or conditional import
// would leave some builds without the same Foundation implementation.
fn direct(deps: &[Json], base: &Path, version: &str) -> bool {
    let [dep] = deps else { return false };
    text(dep, "name") == Some("ouro")
        && text(dep, "rename") == Some("systems")
        && text(dep, "req") == Some(format!("={version}").as_str())
        && text(dep, "path").map(Path::new) == Some(base)
        && dep.get("source") == Some(&Json::Null)
        && dep.get("kind") == Some(&Json::Null)
        && dep.get("target") == Some(&Json::Null)
        && dep.get("optional") == Some(&Json::Bool(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_cannot_become_a_required_checkout_through_an_alias() {
        let linux = root().canonicalize().unwrap();
        let path = |dir: &Path| {
            Json::Object(vec![
                ("name".into(), Json::Text("alias".into())),
                ("path".into(), Json::Text(dir.display().to_string())),
            ])
        };
        assert!(independent("host", &[path(&linux.join("src/machine"))], &linux).is_ok());
        assert!(independent("host", &[path(&linux.join(".."))], &linux).is_err());
        for name in ["ouro-cli", "clap", "clap_complete"] {
            let dependency = json::parse(&format!(
                r#"{{"name":"{name}","rename":"local","optional":true,"kind":"dev"}}"#
            ))
            .unwrap();
            assert!(independent("host", &[dependency], &linux).is_err());
        }
    }

    #[test]
    fn the_portable_library_cannot_acquire_a_dependency() {
        let package = |deps: &str| {
            json::parse(&format!(
                r#"{{"name":"ouro","version":"1.2.3","dependencies":{deps}}}"#
            ))
            .unwrap()
        };
        assert_eq!(standalone(&[package("[]")]).unwrap(), "1.2.3");
        assert!(standalone(&[package("null")]).is_err());
        assert!(standalone(&[package("[]"), package("[]")]).is_err());
        for deps in [
            r#"[{"name":"protocol"}]"#,
            r#"[{"name":"extra","kind":"dev"}]"#,
            r#"[{"name":"extra","kind":"build"}]"#,
            r#"[{"name":"extra","optional":true}]"#,
            r#"[{"name":"extra","target":"cfg(unix)"}]"#,
        ] {
            assert!(standalone(&[package(deps)]).is_err());
        }
    }

    #[test]
    fn only_one_unconditional_local_import_crosses_the_boundary() {
        let directory = Path::new("/source");
        let valid = r#"{"name":"ouro","rename":"systems","req":"=1.2.3","path":"/source","source":null,"kind":null,"target":null,"optional":false}"#;
        let check = |deps: &[Json]| direct(deps, directory, "1.2.3");
        let dep = json::parse(valid).unwrap();
        assert!(check(std::slice::from_ref(&dep)));
        assert!(!check(&[]));
        assert!(!check(&[dep.clone(), dep]));
        for (key, value) in [
            ("name", "other"),
            ("rename", "other"),
            ("req", "^1.2.3"),
            ("path", "/other"),
            ("source", "registry"),
            ("kind", "build"),
            ("kind", "dev"),
            ("target", "cfg(unix)"),
            ("optional", "true"),
        ] {
            let Json::Object(mut fields) = json::parse(valid).unwrap() else {
                unreachable!()
            };
            let (_, old) = fields.iter_mut().find(|(name, _)| name == key).unwrap();
            *old = if key == "optional" {
                Json::Bool(true)
            } else {
                Json::Text(value.into())
            };
            assert!(!check(&[Json::Object(fields)]), "{key}");
        }
    }
}
