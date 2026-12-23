// SPDX-License-Identifier: MPL-2.0

//! `cli organization rotate KEY`: a key replaced on every node of the
//! organization's, through `host::rotate`'s walk. So far the keys a
//! node trusts through a CA, which need nothing new of it: `admin`, the
//! person's credentials, which the access CA issues again, and `signer`,
//! theirs for config, which the config CA does. Each node is reached with
//! what's new, so it's proved to work there, and given a revocation of the
//! old certificate, signed, then read back. Once every node has it, the
//! new file takes the old one's place, and the old one is kept with the
//! rotation's history. The keys a node pins itself (release, db, the CAs)
//! and its recovery phrase follow as the node learns to take them.

use std::{
    io::{self, Write},
    path::{Path, PathBuf},
    time::Duration,
};

use host::{
    fleet::{self, Node},
    organization,
    rotate::{self, Step},
};
use store::Key;

use crate::{endpoint::Endpoint, home, made};

/// How long each call to a node may take.
const WAIT: Duration = Duration::from_secs(30);

/// The keys rotated so far, and what each is.
pub const KEYS: &[(&str, &str)] = &[
    ("admin", "your credentials, issued again by the access CA"),
    (
        "signer",
        "your signer of config, issued again by the config CA",
    ),
    (
        "recovery",
        "each node's break-glass recovery phrase, made again by the node",
    ),
    (
        "db",
        "Secure Boot's image key, a new one beside the old in each node's db",
    ),
];

/// Rotates `key` on the organization's nodes, or only on `addresses`,
/// once the person agrees to the plan, unless `yes`.
pub fn rotate(
    ceremony: &Path,
    key: &str,
    addresses: &[String],
    yes: bool,
    revoke_with: Option<&Path>,
) -> Result<(), String> {
    let organization = ceremony;
    let folder = rotate::folder(organization, key);
    // An unfinished rotation of credentials that have changed since, as
    // after they were issued again by hand, would give nodes a copy made
    // from the old ones: start afresh instead.
    let current = match key {
        "admin" => Some(home::credentials()),
        "signer" => home::in_organization("admin.signer.pki"),
        _ => None,
    };
    if let Some(current) = current
        && let Ok(now) = organization::read(&current)
    {
        let kept = |name: &str| organization::read(&folder.join(name)).ok();
        let (old, new) = match key {
            "admin" => (kept("old.pki"), kept("new.pki")),
            _ => (kept("old.signer.pki"), kept("new.signer.pki")),
        };
        if old.as_ref().is_some_and(|old| *old != now) && new.as_ref() != Some(&now) {
            organization::remove(&folder).map_err(|err| format!("{}: {err}", folder.display()))?;
            println!(
                "An unfinished rotation of {key} was made from credentials that have changed since: starting afresh."
            );
        }
    }
    let step: Box<dyn Finished> = match key {
        "admin" => Box::new(Admin::prepare(ceremony, &folder, revoke_with)?),
        "signer" => Box::new(Signer::prepare(ceremony, &folder, revoke_with)?),
        "db" => Box::new(Db::prepare(ceremony, &folder)?),
        "recovery" => Box::new(Recovery {
            organization: organization.to_owned(),
            credentials: home::credentials(),
        }),
        _ => {
            let known: Vec<&str> = KEYS.iter().map(|(name, _)| *name).collect();
            return Err(format!(
                "{key}: rotate one of {} so far; the others follow as nodes learn to take them",
                known.join(", ")
            ));
        }
    };
    let nodes = nodes(organization, addresses);
    if nodes.is_empty() {
        return Err(
            "the organization knows no nodes yet: name them with --node ADDRESS".to_owned(),
        );
    }
    println!("Rotating {key}: each node is given the new one and refuses the old.");
    for node in &nodes {
        println!("  {}: {}", rotate::name(node), step.plan(node));
    }
    if !yes && !agreed()? {
        return Err("not rotated: nothing was changed".to_owned());
    }
    let report = rotate::walk(organization, key, &nodes, step.as_ref(), &mut |line| {
        println!("  {line}")
    })?;
    let total = nodes.len();
    let have = report.done.len() + report.before.len();
    if !report.complete() {
        return Err(format!(
            "{have} of {total} nodes have the new {key}; run it again to give it to the rest (the old one stays in use until then)"
        ));
    }
    step.finish()?;
    let kept = rotate::finished(organization, key)?;
    println!(
        "All {total} nodes have the new {key}, and refuse the old. The old is kept, revoked, in {}.",
        kept.display()
    );
    Ok(())
}

/// What a rotation does once every node has the change.
trait Finished: Step {
    fn finish(&self) -> Result<(), String>;
}

/// The organization's nodes, or those at `addresses`: one the
/// organization knows by its address, else the address alone.
fn nodes(organization: &Path, addresses: &[String]) -> Vec<Node> {
    let known = fleet::all(organization);
    if addresses.is_empty() {
        return known;
    }
    addresses
        .iter()
        .map(|address| {
            let address = with_port(address);
            known
                .iter()
                .find(|node| node.get("address") == Some(address.as_str()))
                .cloned()
                .unwrap_or_else(|| Node {
                    serial: address.clone(),
                    fields: [("address".to_owned(), address)].into_iter().collect(),
                })
        })
        .collect()
}

fn with_port(address: &str) -> String {
    match address.contains(':') {
        true => address.to_owned(),
        false => format!("{address}:{}", store::API_PORT),
    }
}

/// Asks the person to agree to the plan.
fn agreed() -> Result<bool, String> {
    print!("Type yes to rotate: ");
    let _ = io::stdout().flush();
    let mut answer = String::new();
    io::stdin()
        .read_line(&mut answer)
        .map_err(|err| err.to_string())?;
    Ok(answer.trim() == "yes")
}

/// A file the rotation makes once, and gives every node, however many
/// runs that takes: kept in its folder as `name`, made by `make` the
/// first time.
fn once(
    folder: &Path,
    name: &str,
    make: impl FnOnce() -> Result<String, String>,
) -> Result<PathBuf, String> {
    let path = folder.join(name);
    if !organization::exists(&path) {
        let text = make()?;
        write_private(&path, &text)?;
    }
    Ok(path)
}

/// Writes `text` to `path`, readable by its owner alone: it holds a key.
fn write_private(path: &Path, text: &str) -> Result<(), String> {
    organization::write(path, text.as_bytes(), true)
        .map_err(|err| format!("{}: {err}", path.display()))
}

fn read(path: &Path) -> Result<platform::pki::Credentials, String> {
    organization::read(path)
        .ok()
        .and_then(|bytes| platform::pki::Credentials::decode(&bytes))
        .ok_or_else(|| format!("{} holds no credentials", path.display()))
}

/// Whether `signer` may sign a revocation, config of `trust`: `w` that
/// reaches it. A signer whose certificate carries no permissions holds
/// none.
pub fn may_revoke(signer: &platform::pki::Credentials) -> bool {
    let Some(der) = platform::release::der(&signer.certificate) else {
        return false;
    };
    let held = platform::pki::permissions(&der);
    platform::pki::may(&held, 'w', REVOCATION, platform::pki::Class::Config)
}

/// The type a revocation is.
const REVOCATION: &str = "trust.Revocation.v1.configuration";

/// Refuses, before anything changes, a signer that can't sign the
/// revocation a rotation gives each node.
fn revokes(signer: &platform::pki::Credentials) -> Result<(), String> {
    match may_revoke(signer) {
        true => Ok(()),
        false => Err(
            concat!("revoking it needs a signer with w:trust: name one with --revoke-with FILE, or make one with ", env!("CLI"), " organization signer --permit w:trust NAME")
                .to_owned(),
        ),
    }
}

/// The revocation document of the certificate in `file`, and its name.
fn revoking(file: &Path, reason: &str) -> Result<(String, String), String> {
    let document = crate::revocation(file, Some(reason))?;
    let name = config::parse(&document)?
        .into_iter()
        .next()
        .and_then(|document| document.name)
        .ok_or("the revocation names nothing")?;
    Ok((document, name))
}

/// Applies `revocation`, signed by `signer`, through `endpoint`, and
/// reads it back.
fn revoke(
    endpoint: &Endpoint,
    signer: &platform::pki::Credentials,
    revocation: &str,
    name: &str,
) -> Result<(), String> {
    let mut node = endpoint
        .connect(Some(WAIT))
        .map_err(|err| err.to_string())?;
    node.sign_as(signer).map_err(|err| err.to_string())?;
    let (active, verdicts) = node.apply(revocation).map_err(|err| err.to_string())?;
    if !active {
        let why: Vec<String> = verdicts
            .iter()
            .filter_map(|verdict| verdict.rejection.clone())
            .collect();
        return Err(format!("it refused the revocation: {}", why.join("; ")));
    }
    match node.get(&Key::of("trust.Revocation.v1.configuration", name)) {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err("it took the revocation, but doesn't hold it".to_owned()),
        Err(err) => Err(format!("reading the revocation back: {err}")),
    }
}

fn address(node: &Node) -> Result<&str, String> {
    node.get("address")
        .ok_or_else(|| "no address known for it: name it with --node ADDRESS".to_owned())
}

/// Explicitly supplied, unfiled addresses have no certificate serial yet.
/// For a filed installation, changing the caller's credentials must not
/// change which server is allowed to receive the revocation.
fn target(node: &Node, organization: &Path, file: &Path) -> Result<Endpoint, String> {
    let address = address(node)?;
    if node.serial == address {
        return Ok(Endpoint::address(address.to_owned(), file.to_owned()));
    }
    Endpoint::named(
        address.to_owned(),
        file.to_owned(),
        organization,
        &node.serial,
    )
    .map_err(|err| err.to_string())
}

/// The person's credentials, issued again with the same permissions.
struct Admin {
    organization: PathBuf,
    /// Where the credentials in use are.
    current: PathBuf,
    /// The new ones.
    new: PathBuf,
    /// Their signer, which signs each revocation.
    signer: platform::pki::Credentials,
    revocation: String,
    name: String,
}

impl Admin {
    fn prepare(ceremony: &Path, folder: &Path, revoke_with: Option<&Path>) -> Result<Self, String> {
        let current = home::credentials();
        let old = once(folder, "old.pki", || {
            organization::read_to_string(&current)
                .map_err(|err| format!("{}: {err}", current.display()))
        })?;
        let new = once(folder, "new.pki", || {
            let credentials = read(&old)?;
            let der = platform::release::der(&credentials.certificate)
                .ok_or("the credentials' certificate is malformed")?;
            let name = platform::pki::name(&der).ok_or("the credentials name no one")?;
            let permissions = platform::pki::permissions(&der);
            let permissions: Vec<&str> = permissions.iter().map(String::as_str).collect();
            Ok(made(ceremony)?.client(&name, &permissions)?.encode())
        })?;
        let (revocation, name) = revoking(&old, "rotated")?;
        let signer = match revoke_with {
            Some(path) => read(path)?,
            None => home::in_organization("admin.signer.pki")
                .ok_or(concat!(
                    "no organization: name one with ",
                    env!("CLI_VARIABLE"),
                    "_ORGANIZATION"
                ))
                .and_then(|path| {
                    read(&path).map_err(|_| {
                        concat!(
                            "a revocation is signed: make your signer with ",
                            env!("CLI"),
                            " organization signer admin"
                        )
                    })
                })?,
        };
        revokes(&signer)?;
        Ok(Self {
            organization: ceremony.to_owned(),
            current,
            new,
            signer,
            revocation,
            name,
        })
    }
}

impl Step for Admin {
    fn plan(&self, _node: &Node) -> String {
        format!(
            "takes your new credentials, then refuses the old ({})",
            self.name
        )
    }

    fn deliver(&self, node: &Node) -> Result<(), String> {
        // Reached with the new credentials, so they're proved to work.
        let endpoint = target(node, &self.organization, &self.new)?;
        revoke(&endpoint, &self.signer, &self.revocation, &self.name)
    }
}

impl Finished for Admin {
    fn finish(&self) -> Result<(), String> {
        organization::read(&self.new)
            .and_then(|bytes| organization::write(&self.current, &bytes, true))
            .map_err(|err| format!("{}: {err}", self.current.display()))
    }
}

/// The person's signer of config, issued again.
struct Signer {
    organization: PathBuf,
    current: PathBuf,
    new: PathBuf,
    /// The new signer, which signs its predecessor's revocation, so each
    /// node is shown it's taken.
    signer: platform::pki::Credentials,
    /// The credentials the node is reached with.
    credentials: PathBuf,
    revocation: String,
    name: String,
}

impl Signer {
    fn prepare(ceremony: &Path, folder: &Path, revoke_with: Option<&Path>) -> Result<Self, String> {
        let current = home::in_organization("admin.signer.pki").ok_or(concat!(
            "no organization: name one with ",
            env!("CLI_VARIABLE"),
            "_ORGANIZATION"
        ))?;
        let old = once(folder, "old.signer.pki", || {
            organization::read_to_string(&current)
                .map_err(|err| format!("{}: {err}", current.display()))
        })?;
        // The old signer is revoked by config, which needs w:trust: by the
        // new one, which may sign what the old could, or the one named.
        let revoker = match revoke_with {
            Some(path) => Some(read(path)?),
            None => None,
        };
        match &revoker {
            Some(revoker) => revokes(revoker)?,
            None => revokes(&read(&old)?)?,
        }
        let new = once(folder, "new.signer.pki", || {
            let signer = read(&old)?;
            let der = platform::release::der(&signer.certificate)
                .ok_or("the signer's certificate is malformed")?;
            let name = platform::pki::name(&der).ok_or("the signer names no one")?;
            // What it may sign, as the old one could; one from before
            // signers carried permissions could sign any config.
            let permissions = platform::pki::permissions(&der);
            let permissions: Vec<&str> = match permissions.is_empty() {
                true => vec!["w"],
                false => permissions.iter().map(String::as_str).collect(),
            };
            Ok(made(ceremony)?.signer_with(&name, &permissions)?.encode())
        })?;
        let (revocation, name) = revoking(&old, "rotated")?;
        Ok(Self {
            organization: ceremony.to_owned(),
            current,
            signer: match revoker {
                Some(revoker) => revoker,
                None => read(&new)?,
            },
            new,
            credentials: home::credentials(),
            revocation,
            name,
        })
    }
}

impl Step for Signer {
    fn plan(&self, _node: &Node) -> String {
        format!(
            "takes config your new signer signs, then refuses the old ({})",
            self.name
        )
    }

    fn deliver(&self, node: &Node) -> Result<(), String> {
        let endpoint = target(node, &self.organization, &self.credentials)?;
        revoke(&endpoint, &self.signer, &self.revocation, &self.name)
    }
}

impl Finished for Signer {
    fn finish(&self) -> Result<(), String> {
        organization::read(&self.new)
            .and_then(|bytes| organization::write(&self.current, &bytes, true))
            .map_err(|err| format!("{}: {err}", self.current.display()))
    }
}

/// A node's break-glass recovery phrase, made again: the node is asked
/// for a new one (`trust.Rotation.v1.action`, `secret: recovery`), which replaces
/// the old there, and cli takes it at once and keeps it in the
/// organization's secrets, so it's never only on a screen.
struct Recovery {
    organization: PathBuf,
    credentials: PathBuf,
}

/// The intent that asks a node for a new recovery phrase.
const NEW_PHRASE: &str = "api:\n  namespace: trust\n  kind: Rotation\n  version: v1\n  facet: action\nspec:\n  secret: recovery\n";

impl Step for Recovery {
    fn plan(&self, _node: &Node) -> String {
        concat!(
            "makes a new recovery phrase, which ",
            env!("CLI"),
            " takes and keeps in the organization"
        )
        .to_owned()
    }

    fn deliver(&self, node: &Node) -> Result<(), String> {
        let address = address(node)?;
        let endpoint = target(node, &self.organization, &self.credentials)?;
        let mut client = endpoint
            .connect(Some(WAIT))
            .map_err(|err| err.to_string())?;
        let (done, verdicts) = client.apply(NEW_PHRASE).map_err(|err| err.to_string())?;
        if !done {
            let why: Vec<String> = verdicts
                .iter()
                .filter_map(|verdict| verdict.rejection.clone())
                .collect();
            return Err(format!("it made no new phrase: {}", why.join("; ")));
        }
        let key = Key::only("trust.Recovery.v1.secret");
        let phrase = client
            .fetch(&key)
            .map_err(|err| format!("taking the new phrase: {err}"))?
            .ok_or("it made a new phrase, but someone took it first")?;
        let name = host::secrets::node_name(&self.organization, address);
        let name = match node.serial.contains(':') {
            true => name,
            false => node.serial.clone(),
        };
        host::secrets::keep(&self.organization, &name, address, &key, &phrase.spec)
    }
}

impl Finished for Recovery {
    fn finish(&self) -> Result<(), String> {
        println!(concat!(
            "Each node's new phrase is kept in the organization: ",
            env!("CLI"),
            " organization secrets shows them. Write them down and keep them offline."
        ));
        Ok(())
    }
}

/// Secure Boot's image key, db, made again: each node's db firmware
/// variable gets the new certificate beside the old, so the image it runs
/// still boots and the ones stamped from now on, signed by the new key,
/// do too. The write is KEK's, one `.auth` for every node
/// (`secureboot::update`), applied as `boot.SecureBoot.v1.action`; the node seals
/// its disk keys ahead to what the write leaves, and takes two reboots.
/// Once every node holds it, the new key is the ceremony's db.
struct Db {
    ceremony: PathBuf,
    /// The `.auth`, in base64.
    update: String,
    /// The SHA-256 of the db it leaves, as the node reports it held.
    leaves: String,
    credentials: PathBuf,
}

impl Db {
    fn prepare(ceremony: &Path, folder: &Path) -> Result<Self, String> {
        let made = made(ceremony)?;
        let der = |pem: &str| platform::release::der(pem).ok_or("a db certificate is malformed");
        let data = platform::release::secureboot::rotation(
            &der(&made.read("db")?)?,
            &der(&made.next_db()?)?,
        );
        let path = once(folder, "db.auth", || {
            let auth = host::secureboot::update(&made, "db", &data, utc_now())?;
            Ok(base64(&auth))
        })?;
        let update = organization::read_to_string(&path).map_err(|err| err.to_string())?;
        Ok(Self {
            ceremony: ceremony.to_owned(),
            update: update.trim().to_owned(),
            leaves: crate::trust::hex(&platform::attest::sha256(&data)),
            credentials: home::credentials(),
        })
    }

    /// What the node says of its Secure Boot variables: `phase`, `db`, `reason`.
    fn held(endpoint: &Endpoint) -> Option<(String, String, String)> {
        let mut node = endpoint.connect(Some(Duration::from_secs(10))).ok()?;
        let record = node
            .get(&Key::of("boot.SecureBoot.v1.state", "held"))
            .ok()??;
        let read = store::Read::of(&record.spec);
        let field = |name: &str| read.get(name).unwrap_or_default().to_owned();
        Some((field("phase"), field("db"), field("reason")))
    }
}

impl Step for Db {
    fn plan(&self, _node: &Node) -> String {
        "takes the new db beside the old: its disk keys sealed ahead, then two reboots".to_owned()
    }

    fn deliver(&self, node: &Node) -> Result<(), String> {
        let endpoint = target(node, &self.ceremony, &self.credentials)?;
        // Already holding it, as after a run that was cut short.
        if Self::held(&endpoint).is_some_and(|(_, db, _)| db == self.leaves) {
            return Ok(());
        }
        let document = format!(
            "api:\n  namespace: boot\n  kind: SecureBoot\n  version: v1\n  facet: action\nspec:\n  variable: db\n  update: {}\n",
            self.update
        );
        let mut client = endpoint
            .connect(Some(WAIT))
            .map_err(|err| err.to_string())?;
        let (taken, verdicts) = client.apply(&document).map_err(|err| err.to_string())?;
        if !taken {
            let why: Vec<String> = verdicts
                .into_iter()
                .filter_map(|verdict| verdict.rejection)
                .collect();
            return Err(format!("it refused the update: {}", why.join("; ")));
        }
        drop(client);
        // Through both reboots, a line each time where it stands changes.
        let name = rotate::name(node);
        let started = std::time::Instant::now();
        let mut said = String::new();
        while started.elapsed() < Duration::from_secs(20 * 60) {
            let now = match Self::held(&endpoint) {
                None => "rebooting".to_owned(),
                Some((phase, db, _)) if phase == "done" && db == self.leaves => return Ok(()),
                Some((phase, _, reason)) if phase == "failed" => {
                    return Err(format!("the node couldn't take it: {reason}"));
                }
                Some((phase, _, _)) => phase,
            };
            if now != said {
                println!("    {name}: {now}");
                said = now;
            }
            std::thread::sleep(Duration::from_secs(3));
        }
        Err("it didn't come back holding the new db within 20 minutes".to_owned())
    }
}

impl Finished for Db {
    fn finish(&self) -> Result<(), String> {
        let when = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|since| since.as_secs())
            .unwrap_or_default();
        made(&self.ceremony)?.promote_db(when)?;
        println!(
            "The new db is the ceremony's: stamp releases again so they're signed by it. The old certificate stays in each node's db, so the images they run still boot."
        );
        Ok(())
    }
}

/// Now, UTC, as an `.auth` file's time takes it: year, month, day, hour,
/// minute, second.
fn utc_now() -> (u16, u8, u8, u8, u8, u8) {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| since.as_secs())
        .unwrap_or_default();
    civil(seconds)
}

/// Seconds since 1970 as a UTC date and time (Howard Hinnant's days to
/// civil).
fn civil(seconds: u64) -> (u16, u8, u8, u8, u8, u8) {
    let days = (seconds / 86_400) as i64;
    let rest = seconds % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_part = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_part + 2) / 5 + 1;
    let month = if month_part < 10 {
        month_part + 3
    } else {
        month_part - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (
        year as u16,
        month as u8,
        day as u8,
        (rest / 3600) as u8,
        (rest / 60 % 60) as u8,
        (rest % 60) as u8,
    )
}

/// `bytes` in base64, padded.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (at, &byte)| n | u32::from(byte) << (16 - 8 * at));
        for at in 0..4 {
            match at <= chunk.len() {
                true => out.push(ALPHABET[(n >> (18 - 6 * at) & 63) as usize] as char),
                false => out.push('='),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_signer_reaching_trust_signs_a_revocation() {
        let dir = std::env::temp_dir().join(format!(
            concat!(env!("CLI"), "-revoker-{}"),
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let ceremony = host::ceremony::Ceremony::new(&dir);
        ceremony.make().unwrap();
        ceremony.config_ca().unwrap();
        let signer = |permit: &[&str]| ceremony.signer_with("ops", permit).unwrap();
        assert!(may_revoke(&signer(&["w"])));
        assert!(may_revoke(&signer(&["w:trust"])));
        assert!(may_revoke(&signer(&["w:network", "w:trust.Revocation"])));
        assert!(!may_revoke(&signer(&["w:network"])));
        assert!(
            revokes(&signer(&["w:network"]))
                .unwrap_err()
                .contains("w:trust")
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_time_reads_as_its_utc_date() {
        assert_eq!(civil(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(civil(1_797_336_808), (2026, 12, 15, 12, 13, 28));
        assert_eq!(civil(951_782_400), (2000, 2, 29, 0, 0, 0));
    }

    #[test]
    fn base64_reads_back() {
        for bytes in [&b"f"[..], b"fo", b"foo", b"foob", &[0, 255, 128, 7]] {
            assert_eq!(platform::release::unbase64(&base64(bytes)).unwrap(), bytes);
        }
    }
}
