// SPDX-License-Identifier: MPL-2.0

//! Changing a Secure Boot variable, db, dbx, KEK or PK, with no new disk
//! keys: `boot.SecureBoot.v1.action`, an intent with a lifetime that needs
//! `upgrade`, carrying the authenticated write (an `.auth`, base64). It
//! takes two reboots, each answered or published:
//!
//! 1. The plugin has trust stage the write (`trust::secureboot`), answers
//!    `phase=staged` in `boot.SecureBoot.v1.result/<id>`, and waits until
//!    history confirms the handoff before reporting `rebooting`.
//! 2. Before the lock, the volume plugin has trust seal each disk's
//!    passphrase ahead, to PCR 7 as the write will leave it, and says
//!    `ahead=yes` on each volume. Once every disk is, this plugin has trust
//!    write the variable, and reboots.
//! 3. The firmware takes the write; the disks open with what was sealed
//!    ahead, and the old tokens go; trust forgets the update.
//!
//! Where it stands is `boot.SecureBoot.v1.state/held`, every boot: the
//! variable staged, `phase` (none, staged, written, done or failed),
//! `reason=`, and each variable's SHA-256 as the firmware holds it (`pk=`,
//! `kek=`, `db=`, `dbx=`), so a person sees the change took.

use std::{error::Error, path::Path, thread, time::Duration};

use config::handoff::BOOT;
use config::schema::{Described, Field, Nature, Observed, Shape};
use platform::Volume;
use store::{Collection, Event, Key, client::Client};
use syscall::{
    process::Pid,
    signal::{self, Signal},
};

use crate::NAMESPACE;

config::foundation::kind! {
    "boot.SecureBoot.v1" {
        action => SECURE_BOOT,
        result => SECURE_BOOT_RESULT,
        state => SECURE_BOOT_STATE,
    }
}
/// Where it stands, every boot.
const HELD: &str = "held";
/// How long the store keeps one.
const LIFETIME: Duration = Duration::from_secs(60 * 60);
/// What it publishes after its class.
const DESCRIPTION: &str = "changes a Secure Boot variable, db, dbx, KEK or PK, with an authenticated write, keeping the disk keys: sealed ahead on the next boot, written, and taken on the boot after; where it stands is boot.SecureBoot.v1.state/held";
static SHAPE: Shape = Shape::Map(&[
    Field {
        name: "variable",
        shape: Shape::Choice(&["db", "dbx", "KEK", "PK"]),
        required: true,
        description: "the variable to write",
    },
    Field {
        name: "update",
        shape: Shape::Text,
        required: true,
        description: "the authenticated write, an .auth file (EFI_VARIABLE_AUTHENTICATION_2 and the signature lists), in base64",
    },
]);

/// The current firmware observation has its own lifetime. An update
/// answer is bound to the exact request that caused it.
const UPDATING: Described = Described::new(
    SECURE_BOOT_STATE,
    "how far the pending update got on this boot and what the firmware holds",
    FIELDS,
);
const ANSWER: Described = Described::new_answer(
    SECURE_BOOT_RESULT,
    "the outcome of staging one authenticated variable update",
    FIELDS,
);
const FIELDS: &[Observed] = &[
    Observed {
        name: "phase",
        shape: Shape::Choice(&["none", "staged", "written", "rebooting", "done", "failed"]),
        nature: Nature::Fact,
        description: "where the update stands: none, staged, written, rebooting, then done, or failed",
    },
    Observed {
        name: "variable",
        shape: Shape::Text,
        nature: Nature::Fact,
        description: "the variable it changes: db, dbx, KEK or PK",
    },
    Observed {
        name: "reason",
        shape: Shape::Text,
        nature: Nature::Fact,
        description: "why it failed",
    },
    Observed {
        name: "pk",
        shape: Shape::Text,
        nature: Nature::Fact,
        description: "the SHA-256 of the firmware's PK as it stands",
    },
    Observed {
        name: "kek",
        shape: Shape::Text,
        nature: Nature::Fact,
        description: "the SHA-256 of the firmware's KEK as it stands",
    },
    Observed {
        name: "db",
        shape: Shape::Text,
        nature: Nature::Fact,
        description: "the SHA-256 of the firmware's db as it stands",
    },
    Observed {
        name: "dbx",
        shape: Shape::Text,
        nature: Nature::Fact,
        description: "the SHA-256 of the firmware's dbx as it stands",
    },
    Observed {
        name: "requester",
        shape: Shape::Text,
        nature: Nature::Fact,
        description: "who asked",
    },
];

/// Each variable it reports, and its vendor.
const VARIABLES: [(config::schema::Name, &str, &str); 4] = [
    (
        config::field!(UPDATING, "pk"),
        "PK",
        "8be4df61-93ca-11d2-aa0d-00e098032b8c",
    ),
    (
        config::field!(UPDATING, "kek"),
        "KEK",
        "8be4df61-93ca-11d2-aa0d-00e098032b8c",
    ),
    (
        config::field!(UPDATING, "db"),
        "db",
        "d719b2cb-3d3a-4596-a3bc-dad00e67656f",
    ),
    (
        config::field!(UPDATING, "dbx"),
        "dbx",
        "d719b2cb-3d3a-4596-a3bc-dad00e67656f",
    ),
];

/// Takes the intents, and moves a staged one on once the disks are open,
/// forever, starting again on a fresh connection if one breaks.
pub fn run(socket: &Path) -> ! {
    loop {
        if let Err(err) = take(socket) {
            println!("boot: taking Secure Boot updates failed: {err}; again in a second");
        }
        thread::sleep(Duration::from_secs(1));
    }
}

fn take(socket: &Path) -> Result<(), Box<dyn Error>> {
    let mut writer = Client::connect(socket)?;
    writer.claim_persisted_described(
        &[Collection::of(BOOT.r#type())],
        true,
        &BOOT.published(&[], &[]),
    )?;
    writer.claim_request(
        &Collection::of(SECURE_BOOT),
        LIFETIME,
        &config::schema::published(&SHAPE, DESCRIPTION),
        ANSWER.r#type(),
    )?;
    writer.claim_described(
        &[Collection::of(ANSWER.r#type())],
        &ANSWER.published(&[], &[]),
    )?;
    let states = UPDATING.r#type();
    writer.claim_described(
        &[Collection::new(NAMESPACE, states)],
        &UPDATING.published(&[], &[]),
    )?;
    let mut watch = Client::connect(socket)?.watch(&Collection::of(SECURE_BOOT))?;
    let mut trust = Client::connect_waiting(store::TRUST_SOCKET, Duration::from_secs(30))?;
    // Once a boot: a staged update moved on, once the disks are open.
    if !FOLLOWED.swap(true, std::sync::atomic::Ordering::SeqCst)
        && let Err(err) = follow(&mut writer, &mut trust, socket)
    {
        println!("boot: following the Secure Boot update failed: {err}");
    }
    loop {
        let Event::Created(intent) = watch.next_event()? else {
            continue;
        };
        let spec = store::Read::of(&intent.spec);
        let field = |name: &str| spec.get(name).map(str::to_owned);
        let requester = field("requester").unwrap_or_else(|| "someone".to_owned());
        let variable = field("variable").unwrap_or_default();
        let key = Key::of(ANSWER.r#type(), &intent.key.id);
        let source = intent.key.to_string();
        let named = (config::field!(ANSWER, "variable"), variable.clone());
        let staged = field("update")
            .and_then(|update| release::unbase64(&update))
            .ok_or_else(|| "the update isn't base64".to_owned())
            .and_then(|update| {
                trust
                    .stage_secure_boot(&variable, &update)
                    .map_err(|err| err.to_string())
            });
        match staged {
            Ok(()) => {
                // Let intake publish the request before waiting for history.
                // Staging already happened even if no reboot can be made.
                let answer = |phase| {
                    ANSWER.write_answer(phase, std::slice::from_ref(&named), &requester, &source)
                };
                let staged = writer.create(key.clone(), answer("staged"))?;
                let (version, why) = match config::handoff::transition(&mut writer, &staged) {
                    Ok(_) => {
                        let asking = writer.update(&key, staged.version, answer("rebooting"))?;
                        println!(
                            "boot: checkpointed {requester}'s write of {variable}, asking init to reboot"
                        );
                        match signal::send(Pid::INIT, Signal::INT) {
                            Ok(()) => continue,
                            Err(err) => (asking.version, format!("signaling init failed: {err}")),
                        }
                    }
                    Err(err) => (
                        staged.version,
                        format!("history handoff unconfirmed: {err}"),
                    ),
                };
                let reason = format!("the write of {variable} is staged but reboot failed: {why}");
                println!("boot: {reason}");
                writer.update(
                    &key,
                    version,
                    ANSWER.write_answer(
                        "failed",
                        &[(config::field!(ANSWER, "reason"), reason), named],
                        &requester,
                        &source,
                    ),
                )?;
            }
            Err(why) => {
                println!("boot: refused {requester}'s write of {variable}: {why}");
                writer.create(
                    key,
                    ANSWER.write_answer(
                        "failed",
                        &[(config::field!(ANSWER, "reason"), why), named],
                        &requester,
                        &source,
                    ),
                )?;
            }
        }
    }
}

/// Whether this boot followed the staged update yet.
static FOLLOWED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Once the disks are open: where the staged update stands, written if
/// every encrypted volume was sealed ahead, and the reboot that takes it.
fn follow(store: &mut Client, trust: &mut Client, socket: &Path) -> Result<(), Box<dyn Error>> {
    for (namespace, name) in <platform::Storage as platform::Want>::MET {
        if !Client::connect(socket)?.wait_for_condition(namespace, name, Duration::from_secs(120)) {
            return Err("the disks weren't opened in time".into());
        }
    }
    let volumes = store.list(&Collection::new(Volume::TYPE.0, Volume::TYPE.1))?;
    let encrypted: Vec<Volume> = volumes
        .iter()
        .filter_map(|record| Volume::read(&record.spec))
        .filter(|volume| volume.encrypted)
        .collect();
    let ahead = !encrypted.is_empty() && encrypted.iter().all(|volume| volume.ahead);
    let (variable, phase, reason) = trust.write_secure_boot(ahead)?;
    let mut lines = vec![(config::field!(UPDATING, "phase"), phase.clone())];
    if !variable.is_empty() {
        lines.push((config::field!(UPDATING, "variable"), variable.clone()));
    }
    if !reason.is_empty() {
        lines.push((config::field!(UPDATING, "reason"), reason.clone()));
    }
    for (field, name, vendor) in VARIABLES {
        if let Ok(Some((_, data))) = trust.get_variable(name, vendor) {
            let hash = trust.sha256(&mut data.as_slice())?;
            lines.push((field, format!("sha256:{}", release::hex(&hash))));
        }
    }
    let spec = UPDATING.write(&lines, "kernel");
    let key = Key::of(UPDATING.r#type(), HELD);
    let observed = match store.get(&key)? {
        None => store.create(key.clone(), spec)?,
        Some(old) => store.update(&key, old.version, spec)?,
    };
    if phase != "none" {
        println!("boot: the Secure Boot update of {variable} is {phase} {reason}");
    }
    if phase == "written" {
        // The firmware write cannot be undone here. Preserve the observation
        // and say separately why the second reboot could not be requested.
        let reboot = config::handoff::transition(store, &observed)
            .and_then(|_| Ok(signal::send(Pid::INIT, Signal::INT)?));
        if let Err(err) = reboot {
            lines.retain(|(field, _)| UPDATING.name(*field) != "reason");
            lines.push((
                config::field!(UPDATING, "reason"),
                format!("the variable was written but reboot failed: {err}"),
            ));
            store.update(&key, observed.version, UPDATING.write(&lines, "kernel"))?;
            return Err(err);
        }
    }
    Ok(())
}
