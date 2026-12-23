// SPDX-License-Identifier: MPL-2.0

//! The host library verifies a stamped release and follows its installation.
//! The desktop shows the available releases and reports each step as it arrives.

use std::{path::PathBuf, thread, time::UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Emitter};

use crate::read::apart;

/// A stamped release the organization keeps, as `releases/<name>.tar`.
#[derive(Serialize)]
pub struct Stamped {
    /// The name `ouro upgrade` takes it by.
    name: String,
    bytes: u64,
    /// When it was written, in seconds since 1970.
    written: u64,
}

/// Every stamped release `organization` keeps, newest first.
#[tauri::command]
pub fn stamped(organization: String) -> Vec<Stamped> {
    let Some(folder) = releases(&organization) else {
        return Vec::new();
    };
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut all: Vec<Stamped> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension()? != "tar" {
                return None;
            }
            let meta = entry.metadata().ok()?;
            Some(Stamped {
                name: path.file_stem()?.to_string_lossy().into_owned(),
                bytes: meta.len(),
                written: meta
                    .modified()
                    .ok()
                    .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |since| since.as_secs()),
            })
        })
        .collect();
    all.sort_by(|a, b| b.written.cmp(&a.written));
    all
}

/// Where `organization` keeps its stamped releases.
fn releases(organization: &str) -> Option<PathBuf> {
    host::home::all_organizations()
        .into_iter()
        .find(|path| path.file_name().is_some_and(|name| name == organization))
        .map(|folder| folder.join("releases"))
}

/// The stamped release `organization` keeps as `name`.
fn release(organization: &str, name: &str) -> Result<PathBuf, String> {
    releases(organization)
        .map(|folder| folder.join(format!("{name}.tar")))
        .ok_or_else(|| format!("no organization {organization} on this computer"))
}

/// One step of an upgrade, as `host::upgrade::Step` says it, for the screen.
#[derive(Clone, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum Step {
    Extension {
        name: String,
        size: u64,
    },
    Uploading {
        sent: u64,
        size: u64,
    },
    Staged {
        image: String,
    },
    Asked {
        id: String,
    },
    Upgrade {
        id: String,
        phase: String,
        step: Option<String>,
        slot: Option<String>,
        reason: Option<String>,
    },
    Try {
        slot: String,
        phase: String,
        why: Vec<String>,
    },
}

impl From<host::upgrade::Step> for Step {
    fn from(step: host::upgrade::Step) -> Self {
        use host::upgrade::Step as Said;
        match step {
            Said::Extension { name, size } => Self::Extension { name, size },
            Said::Uploading { sent, size } => Self::Uploading { sent, size },
            Said::Staged { image } => Self::Staged { image },
            Said::Asked { id } => Self::Asked { id },
            Said::Upgrade {
                id,
                phase,
                step,
                slot,
                reason,
            } => Self::Upgrade {
                id,
                phase,
                step,
                slot,
                reason,
            },
            Said::Try { slot, phase, why } => Self::Try { slot, phase, why },
        }
    }
}

/// A step of the upgrade under way on `node`.
#[derive(Clone, Serialize)]
struct Stepped {
    node: String,
    step: Step,
}

/// How the upgrade ended: the slot that committed, or why it didn't; then
/// the image pinned for the node, or why it wasn't.
#[derive(Clone, Serialize)]
struct Done {
    node: String,
    committed: Option<String>,
    failed: Option<String>,
    pinned: Option<String>,
    not_pinned: Option<String>,
}

/// Upgrades `node` to the release `organization` keeps as `release`, as
/// `ouro upgrade` does: sent, followed until the new slot commits, then
/// its image pinned. Each step comes as `upgrade-step`, the end as
/// `upgrade-done`.
#[tauri::command]
pub fn upgrade(
    app: AppHandle,
    organization: String,
    node: String,
    release: String,
) -> Result<(), String> {
    let endpoint = host::nodes::resolve(Some(&node), None)?;
    let path = self::release(&organization, &release)?;
    thread::spawn(move || {
        let ended = host::upgrade::read(&path).and_then(|release| {
            let mut say = |step: host::upgrade::Step| {
                let _ = app.emit(
                    "upgrade-step",
                    Stepped {
                        node: node.clone(),
                        step: step.into(),
                    },
                );
            };
            host::upgrade::run(&endpoint, release, &mut say)
        });
        let done = match ended {
            Ok(completed) => {
                let slot = completed.slot().to_owned();
                let pinned = completed.pin();
                Done {
                    node,
                    committed: Some(slot),
                    failed: None,
                    pinned: pinned.as_ref().ok().cloned(),
                    not_pinned: pinned.err(),
                }
            }
            Err(why) => Done {
                node,
                committed: None,
                failed: Some(why),
                pinned: None,
                not_pinned: None,
            },
        };
        let _ = app.emit("upgrade-done", done);
    });
    Ok(())
}

/// A release in its layers, as `ouro release show` reads it.
#[derive(Serialize)]
pub struct Layers {
    base: Base,
    added: Vec<Added>,
    stamped: Option<Stamp>,
}

/// The project's release: its images, the extensions it pins, its files,
/// the programs its boot image declares (none where they can't be read),
/// and who signed it.
#[derive(Serialize)]
struct Base {
    release: String,
    images: Vec<Named>,
    pinned: Vec<Named>,
    files: Vec<Named>,
    programs: Option<Vec<Program>>,
    signer: Signer,
}

/// An image the organization added, by its root hash, its programs and files.
#[derive(Serialize)]
struct Added {
    name: String,
    root: String,
    programs: Option<Vec<Program>>,
    files: Vec<Named>,
}

/// The organization's stamp: the boot image's Authenticode hash, and who signed it.
#[derive(Serialize)]
struct Stamp {
    authenticode: String,
    signer: Signer,
}

#[derive(Serialize)]
struct Named {
    name: String,
    hash: String,
}

/// A program a declaration starts, with what it's granted.
#[derive(Serialize)]
struct Program {
    name: String,
    grants: Vec<String>,
}

/// A signing key, by the sha256 of its certificate, and the project or
/// organization on this computer that knows it, if one does.
#[derive(Serialize)]
struct Signer {
    key: Option<String>,
    by: Option<String>,
}

impl From<host::layers::Layers> for Layers {
    fn from(layers: host::layers::Layers) -> Self {
        let named = |all: Vec<host::layers::Named>| -> Vec<Named> {
            all.into_iter()
                .map(|n| Named {
                    name: n.name,
                    hash: n.hash,
                })
                .collect()
        };
        let programs = |all: Option<Vec<host::layers::Program>>| {
            all.map(|all| {
                all.into_iter()
                    .map(|p| Program {
                        name: p.name,
                        grants: p.grants,
                    })
                    .collect()
            })
        };
        let signer = |s: host::layers::Signer| Signer {
            key: s.key,
            by: s.by,
        };
        let base = layers.base;
        Self {
            base: Base {
                release: base.release,
                images: named(base.images),
                pinned: named(base.pinned),
                files: named(base.files),
                programs: programs(base.programs),
                signer: signer(base.signer),
            },
            added: layers
                .added
                .into_iter()
                .map(|a| Added {
                    name: a.name,
                    root: a.root,
                    programs: programs(a.programs),
                    files: named(a.files),
                })
                .collect(),
            stamped: layers.stamped.map(|s| Stamp {
                authenticode: s.authenticode,
                signer: signer(s.signer),
            }),
        }
    }
}

/// The layers of the release `organization` keeps as `release`, or, with
/// none named, of the release `node` runs.
#[tauri::command]
pub async fn layers(
    organization: String,
    node: String,
    release: Option<String>,
) -> Result<Layers, String> {
    apart(move || {
        let layers = match release {
            Some(name) => host::layers::of_file(&self::release(&organization, &name)?)?,
            None => host::layers::running(&host::nodes::resolve(Some(&node), None)?)?,
        };
        Ok(layers.into())
    })
    .await
}
