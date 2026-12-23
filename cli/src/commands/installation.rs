// SPDX-License-Identifier: MPL-2.0

//! Prepare local media or confirm the destination of a network install.
//! The host verifies the stamped release before either operation.

use super::identity::made;
use crate::arguments::Signer;

/// Installs the stamped image at `image` on a new disk at `disk`.
pub(crate) fn install(
    ceremony: &std::path::Path,
    size: Option<u64>,
    state: Option<u64>,
    config: Option<&std::path::Path>,
    signer: &Signer,
    release: &std::path::Path,
    disk: &std::path::Path,
) -> Result<(), String> {
    let signer = signer.credentials()?.ok_or(concat!(
        "a node's first config is signed: name a signer with --signer FILE or ",
        env!("CLI_VARIABLE"),
        "_SIGNER; ",
        env!("CLI"),
        " organization signer NAME makes one"
    ))?;
    // A disk that's a file goes where it's named, its folder made first.
    if let Some(dir) = disk.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|err| format!("{}: {err}", dir.display()))?;
    }
    let first = host::install::First {
        documents: first_config(config)?,
        signer: &signer,
    };
    let installed =
        host::install::install_with(&made(ceremony)?, release, disk, size, state, &first)?;
    let stamp = &installed.stamp;
    remember(ceremony, &installed, None);
    println!(
        "{} is a node: release {}'s {} boot image, laid out for its board, and an identity the node CA signed",
        disk.display(),
        stamp.release,
        stamp.image.name,
    );
    for name in &installed.extensions {
        println!(
            "{}: the {name} image, as the boot image pins it, is in extensions-a",
            disk.display()
        );
    }
    println!(
        "{}/ holds {}'s Secure Boot keys for its firmware: with it in setup mode, enroll them in their order, PK last",
        disk.with_extension("enroll").display(),
        ceremony.display()
    );
    Ok(())
}

/// The first config: the documents in `config`, or the default.
fn first_config(config: Option<&std::path::Path>) -> Result<String, String> {
    match config {
        Some(file) => {
            std::fs::read_to_string(file).map_err(|err| format!("{}: {err}", file.display()))
        }
        None => Ok(host::install::DEFAULT_CONFIG.to_owned()),
    }
}

/// A network install's first config: the file given, or nothing, which
/// has the node's own working links make it (`install::from_links`).
fn first_config_over(config: Option<&std::path::Path>) -> Result<String, String> {
    match config {
        Some(_) => first_config(config),
        None => Ok(String::new()),
    }
}

/// Installs `release` on the node in install mode at `node`, onto its disk
/// `disk`, once the person approves the code it presents.
pub(crate) fn install_over(
    ceremony: &std::path::Path,
    node: &str,
    state: Option<u64>,
    config: Option<&std::path::Path>,
    signer: &Signer,
    release: &std::path::Path,
    disk: &std::path::Path,
) -> Result<(), String> {
    let signer = signer.credentials()?.ok_or(concat!(
        "a node's first config is signed: name a signer with --signer FILE or ",
        env!("CLI_VARIABLE"),
        "_SIGNER; ",
        env!("CLI"),
        " organization signer NAME makes one"
    ))?;
    let first = host::install::First {
        documents: first_config_over(config)?,
        signer: &signer,
    };
    let address = if node.contains(':') {
        node.to_owned()
    } else {
        format!("{node}:{}", store::API_PORT)
    };
    let disk = disk.to_string_lossy();
    let approve = |code: &str| {
        print!(
            "The node at {address} presents the code\n\n    {code}\n\nIs it the code the node's console shows? Type yes to install: "
        );
        let _ = std::io::Write::flush(&mut std::io::stdout());
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer).is_ok() && answer.trim() == "yes"
    };
    let erase = |disk: &str| {
        print!(
            "{disk} holds a node whose keys didn't open on that board. Type erase to replace it: "
        );
        let _ = std::io::Write::flush(&mut std::io::stdout());
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer).is_ok() && answer.trim() == "erase"
    };
    // The node's disks, when the one named isn't one of them: pick one.
    let pick = |listed: &str| {
        println!("{listed}");
        print!("Which disk? Its name, such as the first one listed, or Enter to stop: ");
        let _ = std::io::Write::flush(&mut std::io::stdout());
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer).ok()?;
        let answer = answer.trim();
        (!answer.is_empty()).then(|| answer.to_owned())
    };
    // A warning is something an install can't undo, such as Secure Boot
    // off: installed past one, only another install mends it.
    let proceed = |warned: &[String]| {
        print!(
            "The node warns of {}: installing now can't undo that. Type yes to install anyway: ",
            match warned.len() {
                1 => "that".to_owned(),
                n => format!("those {n}"),
            }
        );
        let _ = std::io::Write::flush(&mut std::io::stdout());
        let mut answer = String::new();
        std::io::stdin().read_line(&mut answer).is_ok() && answer.trim() == "yes"
    };
    let installed = host::install::install_over(
        &made(ceremony)?,
        release,
        &address,
        &disk,
        state,
        &first,
        &approve,
        &erase,
        &pick,
        &proceed,
    )?;
    remember(ceremony, &installed, Some(&address));
    println!(
        "{address} wrote release {}'s {} boot image to {}, with an identity the node CA signed, and reboots into it",
        installed.stamp.release, installed.stamp.image.name, installed.disk,
    );
    Ok(())
}

/// Keeps a node just installed among the organization's, in its folder's
/// `nodes/`; one that can't be kept is said, since the node is installed.
fn remember(
    organization: &std::path::Path,
    installed: &host::install::Installed,
    address: Option<&str>,
) {
    if let Err(err) = host::fleet::installed(
        organization,
        &installed.serial,
        &installed.disk,
        &installed.stamp.release,
        address,
    ) {
        eprintln!(
            "the node is installed, but the organization couldn't keep it in its list: {err}"
        );
    }
}
