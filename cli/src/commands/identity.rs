// SPDX-License-Identifier: MPL-2.0

//! Key ceremonies, credentials and the trust decision made when adding
//! a project. Keep file selection and interactive prompts on the client.

use super::release::local;
use crate::{home, locking, rotation};

/// The document that revokes the certificate in `file`: the `certificate`
/// section of credentials or a signer, or the first certificate in PEM.
pub(crate) fn revocation(file: &std::path::Path, reason: Option<&str>) -> Result<String, String> {
    let text = std::fs::read_to_string(file).map_err(|err| format!("{}: {err}", file.display()))?;
    let pem = match text.split_once("[certificate]\n") {
        Some((_, rest)) => rest.split("\n[").next().unwrap_or(rest).to_owned(),
        None => text,
    };
    let der = platform::release::der(&pem)
        .ok_or_else(|| format!("{} holds no certificate", file.display()))?;
    let serial = platform::release::serial(&der)
        .ok_or_else(|| format!("{}'s certificate is malformed", file.display()))?;
    // Its name and the serial's start, since one person's credentials and
    // signer share a name, and each revocation is its own document.
    let name = match platform::pki::name(&der) {
        Some(name) => format!("{name}-{}", &serial[..serial.len().min(8)]),
        None => serial.clone(),
    };
    let mut document = format!(
        "api:\n  namespace: trust\n  kind: Revocation\n  version: v1\n  facet: configuration\nspec:\n  name: {name}\n  serial: {serial}\n"
    );
    if let Some(reason) = reason {
        document.push_str(&format!("  reason: \"{}\"\n", reason.replace('"', "'")));
    }
    config::parse(&document)?;
    Ok(document)
}

/// Makes `name` a signer of config, from the ceremony in `ceremony`, as
/// `file`.
pub(crate) fn signer(
    ceremony: &std::path::Path,
    name: &str,
    permit: &[String],
    file: &std::path::Path,
) -> Result<(), String> {
    let ceremony = made(ceremony)?;
    ceremony.config_ca()?;
    let permit: Vec<&str> = permit.iter().map(String::as_str).collect();
    let signer = ceremony.signer_with(name, &permit)?;
    // Its key is private: into the sealed file where the organization is
    // sealed, else readable by its owner alone.
    host::organization::write(file, signer.encode().as_bytes(), true)
        .map_err(|err| format!("{}: {err}", file.display()))?;
    println!(
        concat!(
            "{}: {name}, a signer of config the config CA issued, which may sign {}; sign applies with --signer {} or ",
            env!("CLI_VARIABLE"),
            "_SIGNER"
        ),
        file.display(),
        permit.join(","),
        file.display(),
        name = name
    );
    // A revocation, and so a rotation, needs a signer with w:trust: say
    // so when none of the organization's would have it.
    if let Some(dir) = file.parent() {
        let revokes = host::organization::list(dir)
            .iter()
            .filter(|name| name.ends_with(".signer.pki"))
            .filter_map(|name| host::organization::read(&dir.join(name)).ok())
            .filter_map(|bytes| platform::pki::Credentials::decode(&bytes))
            .any(|signer| rotation::may_revoke(&signer));
        if !revokes {
            eprintln!(
                concat!(
                    "warning: no signer in {} holds w:trust, which revoking a certificate, and so rotating a key, needs: make one with ",
                    env!("CLI"),
                    " organization signer --permit w:trust NAME"
                ),
                dir.display()
            );
        }
    }
    Ok(())
}

/// Runs the project's ceremony into `dir`, unless one is there.
pub(crate) fn project_ceremony(dir: &std::path::Path, yubikey: bool) -> Result<(), String> {
    let project = host::ceremony::Ceremony::new(dir);
    if project.exists() {
        println!(
            "{} holds the project's ceremony already, whose keys stay; its fingerprints:\n",
            dir.display()
        );
    } else {
        let card = yubikey.then(locking::card_for_roots).transpose()?;
        project.make_project(card)?;
        println!();
    }
    let fingerprints =
        std::fs::read_to_string(project.fingerprints()).map_err(|err| err.to_string())?;
    print!("{fingerprints}");
    println!(
        "Next: build its releases, signed with its release key: make release PROJECT={}",
        dir.display()
    );
    Ok(())
}

/// `cli project add`: files the project published at `source` as this
/// home's project, once its root is `root`, or the one the person confirms.
pub(crate) fn project_add(source: &str, root: Option<&str>, replace: bool) -> Result<(), String> {
    let given = root.map(given_root).transpose()?;
    let published = published(source, &home::home())?;
    if given.is_none() {
        println!(
            "{source}: its root certificate's SHA-256 is\n\n  {}\n\nFile it only if that is the one its maintainer gave you apart from this download.",
            published.root
        );
        use std::io::IsTerminal;
        if !std::io::stdin().is_terminal() {
            return Err(format!(
                "not filed: nobody here to confirm it; give it with --root {}",
                published.root
            ));
        }
        eprint!("file this project? [y/N] ");
        let mut answer = String::new();
        std::io::stdin()
            .read_line(&mut answer)
            .map_err(|err| err.to_string())?;
        if !matches!(answer.trim(), "y" | "yes") {
            return Err("not filed".to_owned());
        }
    }
    let said = file_project(
        &home::project(),
        &published,
        given.as_deref().unwrap_or(&published.root),
        replace,
    )?;
    println!("{said}");
    println!(
        "Next: {} organization ceremony <name>, which trusts its releases",
        host::NAME
    );
    Ok(())
}

/// `--root`, as a node shows a SHA-256.
pub(crate) fn given_root(root: &str) -> Result<String, String> {
    host::project::sha256(root).ok_or_else(|| {
        format!("--root {root}: a SHA-256 is sha256: and 64 hex digits, as a node shows it")
    })
}

/// The project's public folder at `source`, read and checked: a folder
/// here, or for an http(s) address each file the list names downloaded as
/// `release add` downloads, into `home`'s `.downloads`, and removed once
/// read.
pub(crate) fn published(
    source: &str,
    home: &std::path::Path,
) -> Result<host::project::Published, String> {
    if !(source.starts_with("https://") || source.starts_with("http://")) {
        return host::project::read(source);
    }
    let base = source.trim_end_matches('/');
    let fetch = |name: &str| {
        let (file, _) = local(&format!("{base}/{name}"), home)?;
        let bytes = std::fs::read(&file).map_err(|err| format!("{}: {err}", file.display()));
        let _ = std::fs::remove_file(&file);
        if let Some(downloads) = file.parent() {
            let _ = std::fs::remove_dir(downloads);
        }
        bytes
    };
    host::project::read_with(source, &fetch)
}

/// Files `published` as `folder`, this home's project, once its root's
/// SHA-256 is `given`: another project's filed there only with `replace`,
/// and a project's own folder, its keys with it, never. Says what it did.
pub(crate) fn file_project(
    folder: &std::path::Path,
    published: &host::project::Published,
    given: &str,
    replace: bool,
) -> Result<String, String> {
    let source = &published.source;
    if given != published.root {
        return Err(format!(
            "{source}: refused: its root certificate's SHA-256 is {}, not the {given} given",
            published.root
        ));
    }
    let there = host::project::there(folder, published)?;
    if let host::project::There::Another(filed) = &there
        && !replace
    {
        return Err(format!(
            "{} holds another project already, whose root is {filed}, not this one's {}: --replace files this one in its place",
            folder.display(),
            published.root
        ));
    }
    if there == host::project::There::Other && !replace {
        return Err(format!(
            "{} holds something that isn't a project filed there: --replace files this one in its place",
            folder.display()
        ));
    }
    host::project::file(folder, published)?;
    Ok(format!(
        "filed the project from {source} in {}, its root {}{}",
        folder.display(),
        published.root,
        match there {
            host::project::There::Nothing => String::new(),
            host::project::There::Same => {
                ": the same project as before, its certificates as it publishes them now".to_owned()
            }
            host::project::There::Another(filed) => {
                format!(", in place of the project whose root was {filed}")
            }
            host::project::There::Other => ", in place of what was there".to_owned(),
        },
    ))
}

/// Runs an organization's key ceremony into `dir`, trusting the project in
/// `project` (this home's unless given), unless one is there.
pub(crate) fn ceremony(
    dir: &std::path::Path,
    yubikey: bool,
    project: Option<&std::path::Path>,
) -> Result<(), String> {
    let ceremony =
        host::ceremony::Ceremony::new(dir).with_cards(std::sync::Arc::new(locking::card));
    if ceremony.exists() {
        println!(
            "{} holds a ceremony already, whose keys stay; its fingerprints:\n",
            dir.display()
        );
    } else {
        let folder = project.map_or_else(home::project, std::path::Path::to_owned);
        let project = host::ceremony::Ceremony::new(&folder);
        if !project.exists() {
            return Err(format!(
                concat!(
                    "no project to trust in {}: file the one you take releases from with ",
                    env!("CLI"),
                    " project add ADDRESS --root SHA256, or name the folder it published with --project FOLDER"
                ),
                folder.display()
            ));
        }
        let card = yubikey.then(locking::card_for_roots).transpose()?;
        ceremony.make_organization(&project, card)?;
        println!();
    }
    let fingerprints =
        std::fs::read_to_string(ceremony.fingerprints()).map_err(|err| err.to_string())?;
    print!("{fingerprints}");
    // An organization nobody can reach a node with isn't finished: the
    // founder's credentials and signer, unless they're there.
    let credentials_file = dir.join("admin.pki");
    if !host::organization::exists(&credentials_file) {
        credentials(
            dir,
            &[platform::pki::ALL.to_owned()],
            "admin",
            &credentials_file,
        )?;
    }
    let signer_file = dir.join("admin.signer.pki");
    if !host::organization::exists(&signer_file) {
        signer(dir, "admin", &["w".to_owned()], &signer_file)?;
    }
    if !host::organization::exists(&dir.join(host::fleet::NODES))
        && std::fs::read_dir(dir.join("releases")).is_err()
    {
        println!("Next: {} release stamp <generic release>", host::NAME);
    }
    Ok(())
}

/// The ceremony in `dir`, which must have run.
pub(crate) fn made(dir: &std::path::Path) -> Result<host::ceremony::Ceremony, String> {
    let ceremony =
        host::ceremony::Ceremony::new(dir).with_cards(std::sync::Arc::new(locking::card));
    if !ceremony.exists() {
        return Err(format!(
            concat!(
                "{} holds no ceremony: ",
                env!("CLI"),
                " organization ceremony"
            ),
            dir.display()
        ));
    }
    Ok(ceremony)
}

/// Makes `name`'s credentials as `file`.
pub(crate) fn credentials(
    ceremony: &std::path::Path,
    permit: &[String],
    name: &str,
    file: &std::path::Path,
) -> Result<(), String> {
    let permit: Vec<&str> = permit.iter().map(String::as_str).collect();
    let credentials = made(ceremony)?.client(name, &permit)?;
    // Its key is private: into the sealed file where the organization is
    // sealed, else readable by its owner alone.
    host::organization::write(file, credentials.encode().as_bytes(), true)
        .map_err(|err| format!("{}: {err}", file.display()))?;
    println!(
        "{}: {name}'s credentials, which the access CA signed, permitting {}; every node {} installs takes them",
        file.display(),
        permit.join(", "),
        ceremony.display()
    );
    Ok(())
}
