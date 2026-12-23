// SPDX-License-Identifier: MPL-2.0

//! The API's PKI, from the development ceremony, cli's way
//! (`host::ceremony`): the admin's credentials, which the access CA
//! signs, as `cli organization credentials admin` makes them, and the test
//! signer's. A node's own identity comes with `cli node install`.

use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::{Result, bench, ceremony, exec, work};

/// Issue test credentials using the same permission parser and ceremony
/// that a person uses, then read back the exact file the CLI wrote.
pub fn issue(
    organization: &Path,
    kind: &str,
    name: &str,
    permissions: &[&str],
    path: &Path,
) -> Result<pki::Credentials> {
    exec(
        bench::command()?
            .args(["organization", kind, "--organization"])
            .arg(organization)
            .arg("--permit")
            .arg(permissions.join(","))
            .arg(name)
            .arg(path),
    )?;
    pki::Credentials::decode(&fs::read(path)?)
        .ok_or_else(|| format!("{} does not decode", path.display()).into())
}

/// Where xtask's admin credentials are: `xtask.admin.pki` in the work
/// directory, which xtask makes and remakes as it needs; never
/// `admin.pki`, a person's, which nodes installed from this ceremony may
/// be reached with.
pub fn admin_path() -> PathBuf {
    work().join("xtask.admin.pki")
}

/// What the test admin holds: everything, and the recovery phrase by name.
pub const ADMIN: [&str; 2] = [pki::ALL, "r:trust.Recovery"];

/// Where the test signer's credentials are kept, beside the admin's.
pub fn signer_path() -> PathBuf {
    work().join("signer.pki")
}

/// The test signer's credentials, which the config CA certified, made
/// once: what the run and its test programs sign config with.
pub fn signer() -> Result<pki::Credentials> {
    ceremony::ready()?;
    let path = signer_path();
    let made = |path: &Path| fs::metadata(path).and_then(|file| file.modified()).ok();
    if made(&path) >= made(&ceremony::certificate("config-ca"))
        && let Some(signer) = fs::read(&path)
            .ok()
            .and_then(|text| pki::Credentials::decode(&text))
    {
        return Ok(signer);
    }
    issue(&ceremony::dir(), "signer", "test", &["w"], &path)
}

/// The test admin's credentials, renewed when the ceremony changes.
pub fn admin() -> Result<pki::Credentials> {
    ceremony::ready()?;
    let path = admin_path();
    let made = |path: &Path| fs::metadata(path).and_then(|file| file.modified()).ok();
    let current = made(&path) >= made(&ceremony::certificate("access-ca"));
    if current
        && let Some(admin) = fs::read(&path)
            .ok()
            .and_then(|text| pki::Credentials::decode(&text))
        // Made before permissions were, it has none.
        && release::der(&admin.certificate)
            .is_some_and(|der| pki::permissions(&der) == ADMIN)
    {
        return Ok(admin);
    }
    issue(&ceremony::dir(), "credentials", "admin", &ADMIN, &path)
}

/// Client credentials for `name` with `permissions`, signed by the
/// ceremony's `issuer`, such as `access-ca`, made new each time; their
/// `ca` is the node CA.
pub fn client(name: &str, permissions: &[&str], issuer: &str) -> Result<pki::Credentials> {
    ceremony::ready()?;
    // The lab also exercises credentials with no permission or signed
    // by a different issuer. A person's command cannot issue those.
    if issuer != "access-ca" || permissions.is_empty() {
        return Ok(ceremony::ceremony().client_of(name, permissions, issuer)?);
    }
    let dir = work().join("test-credentials");
    fs::create_dir_all(&dir)?;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    issue(
        &ceremony::dir(),
        "credentials",
        name,
        permissions,
        &dir.join(format!("{id}.pki")),
    )
}
