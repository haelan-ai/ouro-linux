// SPDX-License-Identifier: MPL-2.0

//! Build two views from Cargo's description of the workspace.
//!
//! For dependency direction, a test, conditional target or optional feature
//! can import code just like an ordinary dependency. For machine access we
//! follow the dependencies selected by the requesting programs, so opting
//! into one feature on the gateway does not implicate every other caller.

use super::{
    Edge, PROTOCOL, PROTOCOL_FOLDER, Result, Role,
    portable::{self, dependencies, text},
    root,
};
use host::json::Json;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

pub(super) struct Workspace {
    pub edges: Vec<Edge>,
    pub packages: usize,
    pub build: Build,
}

pub(super) fn read() -> Result<Workspace> {
    assemble(&root().canonicalize()?, &portable::check()?)
}

fn directory(root: &Path, path: &Path) -> Result<PathBuf> {
    let folder = path.canonicalize()?;
    let relative = folder.strip_prefix(root)?;
    Role::of(relative).ok_or_else(|| format!("{} has no dependency role", relative.display()))?;
    Ok(relative.to_owned())
}

fn name(package: &Json) -> Result<&str> {
    text(package, "name").ok_or_else(|| "missing Cargo package name".into())
}

fn assemble(root: &Path, packages: &[Json]) -> Result<Workspace> {
    // Check every member, even one that has no dependencies or consumers.
    // Canonicalization keeps an alias or symlink from choosing a new role.
    let mut members = BTreeMap::new();
    for package in packages {
        let manifest = text(package, "manifest_path").ok_or("missing manifest path")?;
        let parent = Path::new(manifest)
            .parent()
            .ok_or("missing package directory")?;
        let folder = directory(root, parent)?;
        if (name(package)? == PROTOCOL) != (folder == Path::new(PROTOCOL_FOLDER)) {
            return Err(format!("only {PROTOCOL_FOLDER} can own the portable import").into());
        }
        if members.insert(folder, package).is_some() {
            return Err(format!("duplicate package directory for {manifest}").into());
        }
    }
    let mut build = BTreeMap::new();
    let mut edges = Vec::new();
    for (from, package) in &members {
        let source = name(package)?;
        build.entry(source.to_owned()).or_default();
        add_features(package, &mut build)?;
        for dep in dependencies(package)? {
            let Some(path) = text(dep, "path") else {
                continue;
            };
            // The portable check has already verified this single external
            // path, including package identity and version.
            if name(package)? == PROTOCOL && name(dep)? == "ouro" {
                continue;
            }
            let to = directory(root, Path::new(path))?;
            let target = members.get(&to).ok_or_else(|| {
                format!(
                    "{} depends on an unlisted package at {path}",
                    from.display()
                )
            })?;
            let dev = text(dep, "kind") == Some("dev");
            if !dev {
                require(source, dep, name(target)?, &mut build)?;
            }
            edges.push(Edge {
                from: from.clone(),
                to,
                dev,
            });
        }
    }
    Ok(Workspace {
        edges,
        build,
        packages: members.len(),
    })
}

/// Package names cannot contain a slash. A key like `platform/tpm`
/// therefore identifies a feature separately from the package. Asking
/// for one feature must never activate it for every user of the gateway.
type Build = BTreeMap<String, BTreeSet<String>>;

fn local_name(dep: &Json) -> Result<&str> {
    Ok(text(dep, "rename").unwrap_or(name(dep)?))
}

/// A dependency selects its own target features. For an optional package
/// these requirements begin only when Cargo activates `dep:<local name>`.
fn require(source: &str, dep: &Json, target: &str, build: &mut Build) -> Result {
    let start = if dep.get("optional") == Some(&Json::Bool(true)) {
        format!("{source}/dep:{}", local_name(dep)?)
    } else {
        source.to_owned()
    };
    let needs = build.entry(start).or_default();
    needs.insert(target.to_owned());
    if dep.get("uses_default_features") != Some(&Json::Bool(false)) {
        needs.insert(format!("{target}/default"));
    }
    let Some(Json::List(features)) = dep.get("features") else {
        return Err("missing dependency feature list".into());
    };
    for feature in features {
        let feature = feature.as_str().ok_or("invalid dependency feature")?;
        needs.insert(format!("{target}/{feature}"));
    }
    Ok(())
}

/// Cargo expands implicit optional features in this table. A bundle can
/// name another feature, a dependency or a feature on that dependency.
fn add_features(package: &Json, build: &mut Build) -> Result {
    let source = name(package)?;
    let Some(Json::Object(features)) = package.get("features") else {
        return Err(format!("missing feature definitions for {source}").into());
    };
    for (feature, members) in features {
        let Json::List(members) = members else {
            return Err(format!("invalid Cargo feature {source}/{feature}").into());
        };
        let needs = build.entry(format!("{source}/{feature}")).or_default();
        for item in members {
            let item = item.as_str().ok_or("invalid feature member")?;
            let Some((local, requested)) = item.split_once('/') else {
                needs.insert(format!("{source}/{item}"));
                continue;
            };
            let alias = local.trim_end_matches('?');
            for dep in dependencies(package)? {
                if text(dep, "path").is_none()
                    || text(dep, "kind") == Some("dev")
                    || local_name(dep)? != alias
                {
                    continue;
                }
                // A weak request (`name?/feature`) does not activate its
                // dependency. Conservatively check the requested feature
                // in case another selection activates that dependency.
                if alias == local {
                    needs.insert(format!("{source}/dep:{alias}"));
                }
                needs.insert(format!("{}/{requested}", name(dep)?));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use host::json;

    #[test]
    fn even_an_isolated_package_needs_a_role() {
        let root = root().canonicalize().unwrap();
        let package = |dir: &str| {
            Json::Object(vec![
                ("name".into(), Json::Text("new".into())),
                ("dependencies".into(), Json::List(Vec::new())),
                ("features".into(), Json::Object(Vec::new())),
                (
                    "manifest_path".into(),
                    Json::Text(root.join(dir).join("Cargo.toml").display().to_string()),
                ),
            ])
        };
        assert!(assemble(&root, &[package("src/state/store")]).is_ok());
        assert!(assemble(&root, &[package("src/state")]).is_err());
        assert!(assemble(&root, &[package("proofs")]).is_err());
        assert!(assemble(&root, &[package(PROTOCOL_FOLDER)]).is_err());
    }

    #[test]
    fn a_renamed_feature_reaches_the_actual_machine_package() {
        let mut build = Build::new();
        let target = json::parse(
            r#"{"name":"platform","features":{"device":["dep:device"],"bundle":["device"],"default":["bundle"]},
                "dependencies":[{"name":"tpm","rename":"device","optional":true,"features":[]}]}"#,
        )
        .unwrap();
        add_features(&target, &mut build).unwrap();
        require(
            "platform",
            &dependencies(&target).unwrap()[0],
            "tpm",
            &mut build,
        )
        .unwrap();
        let ordinary =
            json::parse(r#"{"features":["other"],"uses_default_features":false}"#).unwrap();
        require("store", &ordinary, "platform", &mut build).unwrap();
        assert!(super::super::machine_reached(&build).is_empty());

        let selected =
            json::parse(r#"{"features":["device"],"uses_default_features":false}"#).unwrap();
        require("store", &selected, "platform", &mut build).unwrap();
        let default = json::parse(r#"{"features":[]}"#).unwrap();
        require("config", &default, "platform", &mut build).unwrap();
        let forward = json::parse(
            r#"{"name":"controller","features":{"default":["gateway/bundle"]},
                "dependencies":[{"name":"platform","rename":"gateway","path":"../machine"}]}"#,
        )
        .unwrap();
        add_features(&forward, &mut build).unwrap();
        let reached = super::super::machine_reached(&build);
        for library in ["store", "config", "controller"] {
            assert_eq!(
                reached.get(library),
                Some(&BTreeSet::from(["tpm".to_owned()]))
            );
        }
    }
}
