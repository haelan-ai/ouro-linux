// SPDX-License-Identifier: MPL-2.0

//! File, compose and deliver releases. The host owns the validated
//! composition and decides whether a completed trial can change trust.

use super::identity::made;
use crate::{home, terminal};
use host::endpoint::Endpoint;
use std::path::PathBuf;

/// Stamps the generic release at `generic` with the ceremony in `dir` and
/// the extensions packed at `extensions`, as `stamped`, once the plugins
/// they declare are accepted: by `yes`, or by answering.
pub(crate) fn stamp(
    dir: &std::path::Path,
    extensions: &[PathBuf],
    yes: bool,
    generic: &std::path::Path,
    stamped: &std::path::Path,
) -> Result<(), String> {
    let ceremony = made(dir)?;
    let release = host::stamp::read_release(generic)?;
    let extensions = extensions
        .iter()
        .map(|path| host::extension::read(path))
        .collect::<Result<Vec<_>, _>>()?;
    let prepared = host::stamp::Prepared::prepare(&ceremony, release, extensions)
        .map_err(|why| format!("{}: {why}", generic.display()))?;
    let approved = prepared.review(|record, declarations| {
        use host::stamp::Decision;
        if !declarations.is_empty() {
            println!(
                "release {}, {}, boot measurement sha256:{}",
                record.release.escape_debug(),
                record.image.name.escape_debug(),
                platform::release::hex(&record.authenticode)
            );
        }
        for declaration in declarations {
            println!(
                "the program {}, from the image {}:",
                declaration.name.escape_debug(),
                declaration
                    .extension
                    .as_deref()
                    .unwrap_or("")
                    .escape_debug()
            );
            for line in host::extension::grants(declaration) {
                // A signed argument may contain terminal controls. It
                // cannot be allowed to erase a grant from the prompt.
                println!("    {}", line.escape_debug());
            }
        }
        if declarations.is_empty() || yes {
            return Ok(Decision::Accept);
        }
        eprint!("accept these programs into the boot image? [y/N] ");
        let mut answer = String::new();
        std::io::stdin()
            .read_line(&mut answer)
            .map_err(|err| err.to_string())?;
        Ok(match answer.trim() {
            "y" | "yes" => Decision::Accept,
            _ => Decision::Decline,
        })
    })?;
    let (release, record) = approved
        .sign()
        .map_err(|why| format!("{}: {why}", generic.display()))?;
    host::stamp::write_release(stamped, &release)?;
    println!(
        "{} is release {}, its {} boot image stamped with {}'s anchors and signed with its db key",
        stamped.display(),
        record.release.escape_debug(),
        record.image.name.escape_debug(),
        dir.display()
    );
    for (name, _) in &release.extensions {
        let display = name.escape_debug();
        if record.extension(name).is_some() {
            println!("with the image {display}, added");
        } else {
            println!("with the image {display}, as the boot image pins it");
        }
    }
    println!(
        "the firmware will measure it as sha256:{}; the stamp is in it",
        platform::release::hex(&record.authenticode)
    );
    Ok(())
}

/// Packs the extension in `dir` as `file`, or as `<name>.tar` here.
/// `cli release add`: each generic release copied into this home's
/// releases, under the name the build gave it (or its manifest's), once it
/// reads as a release that a project known here signed: its signature is
/// checked here, and again when it's stamped.
pub(crate) fn add_releases(files: &[String]) -> Result<(), String> {
    let folder = home::releases();
    for given in files {
        let (file, downloaded) = local(given, &folder)?;
        let filed = host::stamp::read_release(&file).and_then(|release| {
            // Only a release its project signed: the project's own, or the
            // one each organization here takes releases from.
            let known: Vec<PathBuf> = std::iter::once(home::project())
                .chain(home::all_organizations())
                .map(|folder| folder.join("public"))
                .filter(|public| public.is_dir())
                .collect();
            host::stamp::signed_by(&release, &known)
                .map_err(|why| format!("{}: refused: {why}", file.display()))?;
            let name = host::stamp::named(&file, None)?;
            let replaced = folder.join(&name).exists();
            file_in(&folder, &file, &name)?;
            Ok((release, name, replaced))
        });
        if downloaded {
            let _ = std::fs::remove_file(&file);
            // and its folder, unless another download is in it
            if let Some(downloads) = file.parent() {
                let _ = std::fs::remove_dir(downloads);
            }
        }
        let (release, name, replaced) = filed?;
        // The board, as its file names it, <distribution>-<board>-<version>…:
        // what release stamp finds it by.
        let distribution = env!("DISTRIBUTION").to_lowercase().replace(' ', "-");
        let rest = name
            .strip_prefix(&format!("{distribution}-"))
            .unwrap_or(&name);
        let board = rest
            .match_indices('-')
            .find(|(at, _)| {
                let after = &rest[at + 1..];
                after.starts_with("dev-")
                    || after
                        .strip_prefix('v')
                        .is_some_and(|after| after.starts_with(|c: char| c.is_ascii_digit()))
            })
            .map_or(rest, |(at, _)| &rest[..at]);
        println!(
            "filed {name}, release {}{}: {} release stamp {board}",
            release.name,
            if replaced {
                ", replacing the one filed before"
            } else {
                ""
            },
            host::NAME,
        );
    }
    Ok(())
}

/// `cli extension add`: each packed extension copied into this home's
/// extensions as `<its name>.tar`, once it reads as one.
pub(crate) fn add_extensions(files: &[String]) -> Result<(), String> {
    let folder = home::extensions();
    // Only an image a project signed: the home's own, or the one each
    // organization here takes releases from.
    let known: Vec<PathBuf> = std::iter::once(home::project())
        .chain(home::all_organizations())
        .map(|folder| folder.join("public"))
        .filter(|public| public.is_dir())
        .collect();
    for given in files {
        let (file, downloaded) = local(given, &folder)?;
        let filed = host::extension::read(&file).and_then(|extension| {
            host::extension::checked(&extension, &known)
                .map_err(|why| format!("{}: refused: {why}", file.display()))?;
            let name = format!("{}.tar", extension.name);
            let replaced = folder.join(&name).exists();
            file_in(&folder, &file, &name)?;
            Ok((extension, replaced))
        });
        if downloaded {
            let _ = std::fs::remove_file(&file);
            // and its folder, unless another download is in it
            if let Some(downloads) = file.parent() {
                let _ = std::fs::remove_dir(downloads);
            }
        }
        let (extension, replaced) = filed?;
        println!(
            "filed image {}{}: {} release stamp <release> --extension {}",
            extension.name,
            if replaced {
                ", replacing the one filed before"
            } else {
                ""
            },
            host::NAME,
            extension.name
        );
    }
    Ok(())
}

/// What `add` was given, as a file here: the file itself, or for an
/// http(s) URL the file downloaded with curl into `folder/.downloads`
/// under the URL's last part, so its name still says what it is; and
/// whether it was downloaded, to remove once filed.
pub(crate) fn local(given: &str, folder: &std::path::Path) -> Result<(PathBuf, bool), String> {
    if !(given.starts_with("https://") || given.starts_with("http://")) {
        return Ok((PathBuf::from(given), false));
    }
    let name = given
        .split(['?', '#'])
        .next()
        .and_then(|url| url.rsplit('/').next())
        .filter(|name| !name.is_empty() && *name != "." && *name != "..")
        .ok_or_else(|| format!("{given}: the URL names no file"))?;
    let downloads = folder.join(".downloads");
    std::fs::create_dir_all(&downloads).map_err(|err| format!("{}: {err}", downloads.display()))?;
    let file = downloads.join(name);
    eprintln!("downloading {given}");
    let status = std::process::Command::new("curl")
        .args(["-fL", "--proto", "=https,http", "--progress-bar", "-o"])
        .arg(&file)
        .arg(given)
        .status()
        .map_err(|err| format!("curl, to download {given}: {err}"))?;
    if !status.success() {
        let _ = std::fs::remove_file(&file);
        return Err(format!("{given}: the download failed ({status})"));
    }
    Ok((file, true))
}

/// `file` copied to `folder/name`, the folder made if need be.
fn file_in(folder: &std::path::Path, file: &std::path::Path, name: &str) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|err| format!("{}: {err}", folder.display()))?;
    let to = folder.join(name);
    std::fs::copy(file, &to)
        .map_err(|err| format!("{} to {}: {err}", file.display(), to.display()))?;
    Ok(())
}

pub(crate) fn pack(dir: &std::path::Path, file: Option<PathBuf>) -> Result<(), String> {
    // Signed with the project's release key, as a release is: this home's
    // project, unlocked where it is sealed.
    let folder = home::project();
    let project = host::extension::packer(made(&folder).ok(), &folder)?;
    let extension = host::extension::pack(dir, &project)?;
    let file = file.unwrap_or_else(|| PathBuf::from(format!("{}.tar", extension.name)));
    host::extension::write(&file, &extension)?;
    let manifest = std::str::from_utf8(&extension.manifest)
        .ok()
        .and_then(platform::release::extension::Manifest::decode)
        .ok_or("the packed image's manifest doesn't read back")?;
    println!(
        "{} is the image {}, packed: it comes to the root hash sha256:{}, with {} file{}",
        file.display(),
        extension.name,
        platform::release::hex(&manifest.extension.hash),
        manifest.files.len(),
        if manifest.files.len() == 1 { "" } else { "s" }
    );
    for (name, _) in &extension.declarations {
        println!(
            "it declares the program {name}, which runs as user {} once an organization accepts it",
            host::extension::user(name)
        );
    }
    Ok(())
}

/// Upgrades the node at `endpoint` to the stamped release at `path`, and
/// once the new slot commits, pins the image it runs.
pub(crate) fn upgrade(endpoint: &Endpoint, path: &std::path::Path) -> Result<(), String> {
    let release = host::upgrade::read(path)?;
    let mut say = terminal::upgrade_progress();
    let completed = host::upgrade::run(endpoint, release, &mut say)?;
    pin(endpoint, completed);
    Ok(())
}

/// Stages the release at `path` on the node.
pub(crate) fn stage(endpoint: &Endpoint, path: &std::path::Path) -> Result<(), String> {
    let release = host::upgrade::read(path)?;
    let hash = host::upgrade::stage(endpoint, release, &mut terminal::upgrade_progress())?;
    println!(
        concat!(
            "staged {hash}; ",
            env!("CLI"),
            " upgrade boots it, now or in a maintenance window"
        ),
        hash = hash
    );
    Ok(())
}

/// Boots the release staged on the node, as `boot.Staged.v1.state` names
/// it, and follows it.
pub(crate) fn upgrade_staged(endpoint: &Endpoint) -> Result<(), String> {
    let completed = host::upgrade::run_staged(endpoint, &mut terminal::upgrade_progress())?;
    pin(endpoint, completed);
    Ok(())
}

/// Pins the image the node runs now, saying what was pinned or why not;
/// an upgrade doesn't fail for it.
fn pin(endpoint: &Endpoint, completed: host::upgrade::Completed) {
    match completed.pin() {
        Ok(image) => println!("pinned {image} for {endpoint}"),
        Err(why) => println!("the new boot image isn't pinned: {why}"),
    }
}

/// `release show`: a release's layers, a line each, what each holds
/// indented under it.
pub(crate) fn show_layers(layers: &host::layers::Layers) {
    use host::layers::{Program, Signer};
    let signer = |signer: &Signer, what: &str| {
        let key = signer
            .key
            .as_deref()
            .map(|key| format!(", {}…", &key[..19]))
            .unwrap_or_default();
        match &signer.by {
            Some(by) => format!("the {what}{key}, as {by} knows it"),
            None => format!("a {what} no project or organization here knows{key}"),
        }
    };
    let programs = |programs: &Option<Vec<Program>>, indent: &str| match programs {
        None => println!("{indent}programs: not shown, since the node doesn't show its boot image"),
        Some(programs) => {
            for program in programs {
                println!("{indent}program {}", program.name);
                for grant in &program.grants {
                    println!("{indent}  {grant}");
                }
            }
        }
    };
    let base = &layers.base;
    println!("release {}", base.release);
    println!("base, signed by {}", signer(&base.signer, "release key"));
    for image in &base.images {
        println!("  image {} {}", image.name, image.hash);
    }
    for pinned in &base.pinned {
        println!("  pins image {} {}", pinned.name, pinned.hash);
    }
    programs(&base.programs, "  ");
    println!("  {} files", base.files.len());
    if !layers.added.is_empty() {
        println!("added");
        for added in &layers.added {
            println!("  image {} {}", added.name, added.root);
            programs(&added.programs, "    ");
            println!("    {} files", added.files.len());
        }
    }
    match &layers.stamped {
        None => println!("not stamped"),
        Some(stamped) => {
            println!("stamped, signed by {}", signer(&stamped.signer, "db key"));
            println!("  authenticode {}", stamped.authenticode);
        }
    }
}
