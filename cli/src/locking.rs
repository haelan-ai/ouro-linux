// SPDX-License-Identifier: MPL-2.0

//! Sealing an organization, and opening it for a while: `cli
//! organization seal`, `cli unlock` and `cli lock`. Unlocking
//! starts a holder, this same cli as `organization hold`, handed the
//! file's key on a pipe, which keeps the organization open in memory until
//! it's locked, it's been idle `organization::IDLE`, or the terminal it
//! was started from closes.

use std::{
    env,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use host::{
    organization, piv,
    seal::{self, FileKey},
};

use crate::{home, terminal};

/// Seals `organization`'s folder: asks a passphrase twice, makes a
/// recovery key, and shows it once.
pub fn seal(organization: &Path) -> Result<(), String> {
    if organization::is_sealed(organization) {
        return Err(format!("{} is sealed already", organization.display()));
    }
    println!(
        "Sealing {}: {} go into one encrypted file. {}",
        organization.display(),
        match is_project(organization) {
            true => "its private keys, the release key's among them,",
            false =>
                "its private keys, your credentials and signer, the nodes it knows and what they handed out",
        },
        match is_project(organization) {
            true => "Its certificates stay beside it.",
            false => "Its certificates and releases stay beside it.",
        }
    );
    let phrase = loop {
        let phrase = ask("A passphrase, to unlock it day to day: ")?;
        if phrase.chars().count() < 12 {
            println!("Use at least 12 characters: a few words is good.");
            continue;
        }
        if ask("Again: ")? == phrase {
            break phrase;
        }
        println!("Those differ; once more.");
    };
    let recovery = seal::recovery_key()?;
    let key = FileKey::new()?;
    let slots = [
        key.phrase_slot("passphrase", &phrase)?,
        key.phrase_slot("recovery", &recovery)?,
    ];
    let sealed = organization::seal_folder(organization, &key, &slots)?;
    println!("Sealed {sealed} files, read back whole before the plain copies were removed.\n");
    println!("Its recovery key, which also unlocks it:\n\n    {recovery}\n");
    println!(concat!(
        "Write it down and keep it offline. It isn't shown again; lose it and the passphrase both, and its keys are gone. ",
        env!("CLI"),
        " unlock opens it."
    ));
    Ok(())
}

/// Opens `organization` until it's locked or idle.
pub fn unlock(organization: &Path) -> Result<(), String> {
    if !organization::is_sealed(organization) {
        return Err(format!(
            "{} isn't sealed: {} seals it",
            organization.display(),
            command(organization, "seal")
        ));
    }
    if organization::unlocked(organization) {
        println!("{} is unlocked already.", organization.display());
        return Ok(());
    }
    let key = open(organization)?;
    let mut holder = Command::new(env::current_exe().map_err(|err| err.to_string())?)
        .args(["organization", "hold"])
        .args(terminal_of(std::process::id()).map(|tty| format!("--terminal={tty}")))
        .arg(organization)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        // Said only if it stops before it's ready: why.
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("starting the holder: {err}"))?;
    holder
        .stdin
        .take()
        .ok_or("the holder took no key")?
        .write_all(key.export().as_bytes())
        .map_err(|err| format!("handing the holder its key: {err}"))?;
    let started = Instant::now();
    while !organization::unlocked(organization) {
        if let Ok(Some(status)) = holder.try_wait() {
            let mut why = String::new();
            if let Some(mut stderr) = holder.stderr.take() {
                let _ = stderr.read_to_string(&mut why);
            }
            let why = why.trim().trim_start_matches(concat!(env!("CLI"), ": "));
            return Err(match why.is_empty() {
                true => format!("the holder stopped: {status}"),
                false => format!("the holder stopped: {why}"),
            });
        }
        if started.elapsed() > Duration::from_secs(10) {
            return Err("the holder didn't start".to_owned());
        }
        thread::sleep(Duration::from_millis(50));
    }
    println!(
        concat!(
            "{} is unlocked until ",
            env!("CLI"),
            " lock, {} minutes with nothing asked of it, or this terminal closes."
        ),
        organization.display(),
        organization::IDLE.as_secs() / 60
    );
    Ok(())
}

/// The file's key, by a YubiKey enrolled and plugged in, its PIN and a
/// touch; else by the passphrase or the recovery key.
fn open(organization: &Path) -> Result<FileKey, String> {
    let path = organization.join(organization::SEALED);
    let sealed = std::fs::read(&path).map_err(|err| format!("{}: {err}", path.display()))?;
    let slots = seal::slots(&sealed)?;
    for slot in &slots {
        let Some(serial) = piv::serial_of(slot) else {
            continue;
        };
        let Ok((mut card, _)) = piv::Reader::open(Some(serial)) else {
            continue;
        };
        let pin = ask(&format!("PIN for YubiKey {serial}: "))?;
        piv::verify(&mut card, &pin)?;
        println!("Touch the YubiKey if it blinks.");
        return piv::open(&mut card, slot);
    }
    if !slots.iter().any(|slot| slot.kind == seal::Kind::Phrase) {
        return Err("plug in a YubiKey that opens it".to_owned());
    }
    let prompt = match slots.iter().any(|slot| slot.kind == seal::Kind::Piv) {
        true => "No enrolled YubiKey is plugged in. The passphrase, or the recovery key: ",
        false => "Passphrase, or the recovery key: ",
    };
    let phrase = ask(prompt)?;
    organization::open_with_phrase(organization, &phrase)
}

/// Adds the YubiKey plugged in as a way into the open `organization`.
pub fn enroll(organization: &Path) -> Result<(), String> {
    if !organization::unlocked(organization) {
        return Err(format!(
            "unlock it first: {}",
            command(organization, "unlock")
        ));
    }
    let (mut card, serial) = piv::Reader::open(None)?;
    // A key it makes, it can take away again alone.
    piv::deletes(&mut card)?;
    // A key of its own, made on the card in a slot nothing else uses.
    let slot = piv::empty_slot(&mut card)?;
    management(&mut card, serial)?;
    let public = piv::generate(&mut card, slot)?;
    organization::enroll_piv(organization, serial, slot, &public).map_err(|err| err.to_string())?;
    println!(
        "YubiKey {serial} now opens {}, with a key made on it in slot {slot:02X}: its PIN and a touch.",
        organization.display()
    );
    ways(organization)
}

/// The YubiKey plugged in, ready for a ceremony to make its root on: off
/// its factory PIN, PUK and management key, which anyone knows, the management
/// key proved, and the PIN, which each root needs once a session.
pub fn card_for_roots() -> Result<(Box<dyn piv::Card>, u32), String> {
    let (mut card, serial) = piv::Reader::open(None)?;
    if piv::default_pin(&mut card)? || piv::default_management(&mut card)? {
        return Err(format!(
            "YubiKey {serial} still has its factory PIN, PUK or management key, which anyone knows: change them first, with ykman piv access change-pin, change-puk and change-management-key -a AES256 --generate"
        ));
    }
    management(&mut card, serial)?;
    let pin = ask(&format!("PIN for YubiKey {serial}: "))?;
    piv::verify(&mut card, &pin)?;
    println!("The root is made on YubiKey {serial}. Touch it each time it blinks.");
    Ok((Box::new(card), serial))
}

/// The YubiKey with `serial`, plugged in, its PIN proved: what a ceremony
/// whose root it holds signs with.
pub fn card(serial: u32) -> Result<Box<dyn piv::Card>, String> {
    let (mut card, _) = piv::Reader::open(Some(serial))
        .map_err(|why| format!("plug in YubiKey {serial}, which holds a root: {why}"))?;
    let pin = ask(&format!("PIN for YubiKey {serial}: "))?;
    piv::verify(&mut card, &pin)?;
    Ok(Box::new(card))
}

/// Proves the card's management key: the factory one, or the person's.
fn management(card: &mut dyn piv::Card, serial: u32) -> Result<(), String> {
    let key = match piv::default_management(card)? {
        true => piv::DEFAULT_MANAGEMENT.to_vec(),
        false => {
            let hex = ask(&format!("Management key of YubiKey {serial}, in hex: "))?;
            (0..hex.len() / 2)
                .map(|at| u8::from_str_radix(hex.get(at * 2..at * 2 + 2).unwrap_or("zz"), 16))
                .collect::<Result<Vec<u8>, _>>()
                .map_err(|_| "a management key is hex".to_owned())?
        }
    };
    piv::authenticate(card, &key)
}

/// A YubiKey's way into an organization: its label, the card's serial,
/// its slot and its public key, from the sealed file, which isn't secret.
struct Way {
    organization: PathBuf,
    label: String,
    serial: u32,
    slot: u8,
    public: Vec<u8>,
}

/// Every YubiKey's way into each organization in cli's home.
fn card_ways() -> Vec<Way> {
    sealable()
        .into_iter()
        .flat_map(|organization| {
            let slots = std::fs::read(organization.join(organization::SEALED))
                .ok()
                .and_then(|bytes| seal::slots(&bytes).ok())
                .unwrap_or_default();
            slots
                .into_iter()
                .filter_map(|slot| {
                    let serial = piv::serial_of(&slot)?;
                    let piv = *slot.parameters.get(4)?;
                    let public = slot.parameters.get(5 + 65..)?.to_vec();
                    Some(Way {
                        organization: organization.clone(),
                        label: slot.label,
                        serial,
                        slot: piv,
                        public,
                    })
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// Takes the way in called `label` away, or lists them without one; with
/// `clear`, a YubiKey's key goes from the card too, which must be plugged
/// in.
pub fn unenroll(organization: &Path, label: Option<&str>, clear: bool) -> Result<(), String> {
    if !organization::unlocked(organization) {
        return Err(format!(
            "unlock it first: {}",
            command(organization, "unlock")
        ));
    }
    let Some(label) = label else {
        if clear {
            return Err(concat!(
                "--clear takes the way named: ",
                env!("CLI"),
                " organization unenroll \"yubikey N\" --clear"
            )
            .to_owned());
        }
        return ways(organization);
    };
    let way = card_ways()
        .into_iter()
        .find(|way| way.organization == organization && way.label == label);
    // The card first, so its key is checked before the way goes.
    let card = match (clear, &way) {
        (false, _) => None,
        (true, None) => return Err(format!("{label} isn't a YubiKey: --clear clears one")),
        (true, Some(way)) => {
            let (mut card, _) = piv::Reader::open(Some(way.serial))
                .map_err(|why| format!("plug in YubiKey {}: {why}", way.serial))?;
            piv::deletes(&mut card)?;
            Some((card, way.slot, way.serial))
        }
    };
    organization::unenroll(organization, label).map_err(|err| err.to_string())?;
    println!("{label} no longer opens {}.", organization.display());
    if let Some((mut card, slot, serial)) = card {
        management(&mut card, serial)?;
        piv::delete(&mut card, slot)?;
        println!("Its key is deleted from slot {slot:02X} of YubiKey {serial}.");
    }
    ways(organization)
}

/// The keys on the plugged-in YubiKey's retired slots, where cli
/// makes its own, and which organization here each opens; with `clear`,
/// deletes the one in that slot, if no organization here uses it.
pub fn keys(clear: Option<&str>) -> Result<(), String> {
    let (mut card, serial) = piv::Reader::open(None)?;
    let (major, minor, patch) = piv::version(&mut card)?;
    let held = piv::keys(&mut card)?;
    let ways = card_ways();
    let whose = |key: &piv::Held| {
        ways.iter()
            .find(|way| way.serial == serial && way.slot == key.slot && way.public == key.public)
    };
    if let Some(slot) = clear {
        let slot = u8::from_str_radix(slot, 16)
            .map_err(|_| format!("{slot} isn't a slot: one of 82 to 95, as keys lists them"))?;
        let key = held
            .iter()
            .find(|key| key.slot == slot)
            .ok_or_else(|| format!("slot {slot:02X} of YubiKey {serial} holds no key"))?;
        if let Some((organization, root)) = root_in(serial, slot) {
            return Err(format!(
                "slot {slot:02X} holds the {root} of {}, which a ceremony made there and nothing replaces: retire that organization first (move its folder out of this home), and then this deletes it",
                organization.display()
            ));
        }
        if let Some(way) = whose(key) {
            return Err(format!(
                concat!(
                    "slot {slot:02X} still opens {}: ",
                    env!("CLI"),
                    " organization unenroll \"{}\" --clear takes it away there"
                ),
                way.organization.display(),
                way.label,
                slot = slot
            ));
        }
        piv::deletes(&mut card)?;
        management(&mut card, serial)?;
        piv::delete(&mut card, slot)?;
        println!("Deleted the key in slot {slot:02X} of YubiKey {serial}.");
        return Ok(());
    }
    println!("YubiKey {serial}, firmware {major}.{minor}.{patch}");
    if held.is_empty() {
        println!("No keys in its retired slots (82 to 95).");
        return Ok(());
    }
    for key in &held {
        let what = match (root_in(serial, key.slot), whose(key)) {
            (Some((organization, root)), _) => format!(
                "the {root} of {}",
                organization.file_name().map_or_else(
                    || organization.display().to_string(),
                    |name| name.to_string_lossy().into_owned()
                )
            ),
            (None, Some(way)) => format!(
                "opens {} as {}",
                way.organization.file_name().map_or_else(
                    || way.organization.display().to_string(),
                    |name| name.to_string_lossy().into_owned()
                ),
                way.label
            ),
            (None, None) => format!(
                concat!(
                    "opens no organization here: ",
                    env!("CLI"),
                    " organization keys --clear {:02X} deletes it"
                ),
                key.slot
            ),
        };
        let touch = if key.touch { ", a touch each use" } else { "" };
        println!("  {:02X}  {what}{touch}", key.slot);
    }
    Ok(())
}

/// Whether `folder` is this home's project, not an organization.
fn is_project(folder: &Path) -> bool {
    folder == home::project()
}

/// The command that does `what` (seal, unlock) to `folder`, as a person
/// types it: the project's, or that organization's by name.
fn command(folder: &Path, what: &str) -> String {
    let name = folder.file_name().map_or_else(
        || folder.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    );
    match (is_project(folder), what) {
        (true, "unlock") => format!("{} unlock --project", host::NAME),
        (true, what) => format!("{} project {what}", host::NAME),
        (false, "unlock") => format!("{} unlock --organization {name}", host::NAME),
        (false, what) => format!("{} organization {what} --organization {name}", host::NAME),
    }
}

/// Every folder here that keys can be sealed in: each organization, and
/// the project's, when there's one.
fn sealable() -> Vec<PathBuf> {
    let mut all = home::all_organizations();
    let project = home::project();
    if project.join("public/fingerprints").exists() {
        all.push(project);
    }
    all
}

/// The organization or project here, and which of its roots, that slot `slot` of the
/// card with `serial` holds, as its ceremony's `public/roots` says.
fn root_in(serial: u32, slot: u8) -> Option<(PathBuf, &'static str)> {
    let held = host::ceremony::Held { serial, slot };
    home::all_organizations()
        .into_iter()
        .find_map(|organization| {
            let ceremony = host::ceremony::Ceremony::new(&organization);
            host::ceremony::ROOTS
                .iter()
                .find(|(root, _)| ceremony.held(root) == Some(held))
                .map(|(root, _)| (organization.clone(), *root))
        })
}

fn ways(organization: &Path) -> Result<(), String> {
    let ways = organization::ways(organization).map_err(|err| err.to_string())?;
    println!("What opens it: {}", ways.join(", "));
    Ok(())
}

/// Locks `organization`: its holder forgets the key and goes.
pub fn lock(organization: &Path) -> Result<(), String> {
    if !organization::unlocked(organization) {
        println!("{} is locked.", organization.display());
        return Ok(());
    }
    organization::lock(organization).map_err(|err| err.to_string())?;
    println!("{} is locked.", organization.display());
    Ok(())
}

/// The terminal process `pid` runs on, as `ps` names it, such as
/// `ttys003`; `None` with no terminal, as a script's or CI's.
fn terminal_of(pid: u32) -> Option<String> {
    let output = Command::new("ps")
        .args(["-o", "tty=", "-p", &pid.to_string()])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let tty = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!tty.is_empty() && !tty.starts_with('?')).then_some(tty)
}

/// The holder itself: reads the key from its standard input and holds,
/// while some process other than itself is on `terminal`, the one
/// `cli unlock` ran on: closing the terminal locks it. With none, as
/// for a script, until it's locked or idle.
pub fn hold(organization: &Path, terminal: Option<&str>) -> Result<(), String> {
    let mut hex = String::new();
    std::io::stdin()
        .read_to_string(&mut hex)
        .map_err(|err| err.to_string())?;
    let key = FileKey::import(&hex).ok_or("the key handed over isn't one")?;
    let me = std::process::id().to_string();
    let alive = || {
        let Some(terminal) = terminal else {
            return true;
        };
        Command::new("ps")
            .args(["-o", "pid=", "-t", terminal])
            .stderr(Stdio::null())
            .output()
            .is_ok_and(|output| {
                String::from_utf8_lossy(&output.stdout)
                    .split_whitespace()
                    .any(|pid| pid != me)
            })
    };
    organization::hold(organization, key, organization::IDLE, alive, || {})
}

fn ask(prompt: &str) -> Result<String, String> {
    terminal::secret(prompt).map_err(|err| format!("reading it: {err}"))
}
