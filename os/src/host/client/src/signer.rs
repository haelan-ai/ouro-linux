// SPDX-License-Identifier: MPL-2.0

//! A person's signer of config and the node they mean: what every command
//! that signs an apply reads, the cli's own and a product's.

use std::path::Path;

use crate::home;

/// Chooses the organization of the node `named`, as `node list` names it
/// (`NAME` or `ORGANIZATION/NAME`), or of the node in use at a terminal;
/// none for an address.
pub fn choose_organization(named: Option<&str>) {
    let name = named.map(str::to_owned).or_else(|| {
        std::io::IsTerminal::is_terminal(&std::io::stdin())
            .then(crate::nodes::in_use)
            .flatten()
    });
    if let Some(name) =
        name.filter(|name| !name.contains(':') && !name.starts_with('/') && !name.starts_with('.'))
        && let Ok((organization, _)) = crate::nodes::find(&name)
    {
        home::choose(&organization);
    }
}

/// The signer's credentials: from `file`, if one is named, else the
/// person's own signer in the organization's folder, if there is one.
pub fn credentials(file: Option<&Path>) -> Result<Option<platform::pki::Credentials>, String> {
    if file.is_none()
        && let Some(organization) = home::organization()
        && crate::organization::locked(&organization)
    {
        return Err(format!(
            "{} is sealed and locked, and your signer with it: {} opens it",
            organization.display(),
            crate::organization::unlock_command(&organization)
        ));
    }
    let file = file.map(Path::to_owned).or_else(|| {
        home::in_organization("admin.signer.pki").filter(|file| crate::organization::exists(file))
    });
    let Some(file) = &file else {
        return Ok(None);
    };
    let text =
        crate::organization::read(file).map_err(|err| format!("{}: {err}", file.display()))?;
    platform::pki::Credentials::decode(&text)
        .map(Some)
        .ok_or_else(|| format!("{}: not a signer's credentials", file.display()))
}

/// What a refusal adds when nothing was signed: how to sign.
pub fn unsigned(signed: bool, why: &str) -> String {
    if signed || !why.contains("sign") {
        return String::new();
    }
    concat!(
        "\nsign it with --signer FILE or ",
        env!("CLI_VARIABLE"),
        "_SIGNER; ",
        env!("CLI"),
        " organization signer NAME makes one"
    )
    .to_owned()
}
