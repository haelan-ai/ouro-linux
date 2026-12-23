// SPDX-License-Identifier: MPL-2.0

//! A successful local write is not yet a durable record. Power and Secure
//! Boot answers expire, so their owners persist one small marker per operation.
//! A rollback already has a persistent row. In either case history issues
//! the receipt only after seeing the row and its declaration together.

use super::{Described, Handoff, Hash, Key, Nature, Observed, Read, Shape};
use protocol::upgrade::lifecycle::{Attempt, Decision, decide};
use std::{
    collections::BTreeMap,
    error::Error,
    fs::File,
    io::Read as _,
    thread,
    time::{Duration, Instant},
};
use store::{Phase, Record, client::Client};

pub const NODE: Described = Described::new(
    "node.Handoff.v1.state",
    "the latest reboot or shutdown submitted to history",
    FIELDS,
);
pub const BOOT: Described = Described::new(
    "boot.Handoff.v1.state",
    "the latest staged or written Secure Boot update submitted to history",
    FIELDS,
);
const FIELDS: &[Observed] = &[
    Observed {
        name: "boot",
        shape: Shape::Text,
        nature: Nature::Fact,
        description: "the boot that requested the checkpoint",
    },
    Observed {
        name: "attempt",
        shape: Shape::Text,
        nature: Nature::Fact,
        description: "a fresh identifier for this attempt, including retries on the same boot",
    },
    Observed {
        name: "digest",
        shape: Shape::Text,
        nature: Nature::Fact,
        description: "digest of the exact address, revision and body before asking init",
    },
    Observed {
        name: "request",
        shape: Shape::Text,
        nature: Nature::Fact,
        description: "the request occurrence, when a client initiated this step",
    },
    Observed {
        name: "requester",
        shape: Shape::Text,
        nature: Nature::Fact,
        description: "who requested this operation",
    },
];

/// Request IDs have an apply number and a fresh occurrence. The number
/// locates the publication. It never suffices to match a direct request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Application {
    number: u64,
    intent: String,
    requester: String,
}

impl Application {
    fn new(action: &str, id: &str, requester: &str) -> Option<Self> {
        let mut parts = id.split('.');
        parts.next()?.parse::<u64>().ok()?;
        let number = parts.next()?.parse().ok()?;
        let occurrence = parts.next()?;
        if parts.next().is_some()
            || occurrence.len() != 32
            || !occurrence.bytes().all(|b| b.is_ascii_hexdigit())
            || requester.is_empty()
        {
            return None;
        }
        Some(Self {
            number,
            intent: format!("{action}/{id}"),
            requester: requester.to_owned(),
        })
    }

    fn matches(&self, header: &Admission) -> bool {
        if let Some(intent) = &header.intent {
            return intent == &self.intent && header.requester == self.requester;
        }
        // A signed envelope publishes before dispatch. It has no direct
        // intent field. Intake constructs this requester from the verified
        // envelope and dispatches at the number of its own publication.
        header.signer.as_ref().is_some_and(|signer| {
            !signer.is_empty()
                && self.requester.starts_with("envelope ")
                && self.requester.ends_with(&format!(", signed by {signer}"))
        })
    }
}

struct Admission {
    intent: Option<String>,
    requester: String,
    signer: Option<String>,
}

impl Admission {
    fn from_header(header: &Read) -> Self {
        Self {
            intent: header.get("intent").map(str::to_owned),
            requester: header.get("requester").unwrap_or_default().to_owned(),
            signer: header.get("signer").map(str::to_owned),
        }
    }
}

/// Only the current history worker fills this window, in publication order.
/// Keep the headers needed to match the intake's retained applications.
/// Bodies can contain secrets and are never copied into this window.
#[derive(Default)]
pub struct Admissions(BTreeMap<u64, Admission>);

impl Admissions {
    pub fn remember(&mut self, number: u64, header: &Read) {
        self.0.insert(number, Admission::from_header(header));
        while self.0.len() > crate::intake::KEPT as usize {
            self.0.pop_first();
        }
    }

    pub fn admits(&self, handoff: &Handoff) -> bool {
        handoff.application.as_ref().is_none_or(|app| {
            self.0
                .get(&app.number)
                .is_some_and(|entry| app.matches(entry))
        })
    }
}

/// Only the owner may write each marker. Validate the operation against its
/// collection and scope a receipt to the boot, address and actual contents.
/// A reader's visibility of the source can differ from the writer's.
pub(super) fn pending(key: &Key, spec: &[u8], boot: &str) -> Option<Handoff> {
    if !matches!(
        key.r#type.as_str(),
        "boot.Try.v1.state" | "boot.Handoff.v1.state" | "node.Handoff.v1.state"
    ) {
        return None;
    }
    let yaml::Value::Map(mut values) = Read::declaration(spec)? else {
        return None;
    };
    values.retain(|(name, _)| name != "source");
    let fields = yaml::Value::Map(values);
    let field = |name: &str| fields.get(name)?.as_str();
    let application = match (key.namespace(), key.r#type.as_str(), key.id.as_str()) {
        ("boot", "boot.Try.v1.state", "A" | "B") => {
            if field("phase")? != "went-back" {
                return None;
            }
            field("last-seen")?.parse::<u64>().ok()?;
            None
        }
        (namespace, kind, operation) => {
            if field("boot")? != boot {
                return None;
            }
            Hash::parse(field("digest")?)?;
            Hash::parse(field("attempt")?)?;
            let action = match (namespace, kind, operation) {
                ("node", "node.Handoff.v1.state", "reboot") => Some("node.Reboot.v1.action"),
                ("node", "node.Handoff.v1.state", "shutdown") => Some("node.Shutdown.v1.action"),
                ("boot", "boot.Handoff.v1.state", "stage") => Some("boot.SecureBoot.v1.action"),
                ("boot", "boot.Handoff.v1.state", "write") => None,
                _ => return None,
            };
            match action {
                Some(action) => Some(Application::new(
                    action,
                    field("request")?,
                    field("requester")?,
                )?),
                None if fields.get("request").is_none() && fields.get("requester").is_none() => {
                    None
                }
                None => return None,
            }
        }
    };
    let result = Hash::of(format!("{boot}\n{key}\n{}", yaml::render(&fields)).as_bytes());
    Some(Handoff {
        id: format!("handoff-{result}"),
        result,
        application,
    })
}

fn marker(
    record: &Record,
    boot: &str,
    attempt: Hash,
) -> Result<(Key, store::Written), Box<dyn Error>> {
    let key = &record.key;
    let fields = Read::of(&record.spec);
    let (schema, operation) = match (key.namespace(), key.r#type.as_str(), fields.get("phase")) {
        ("node", "node.Reboot.v1.result", Some("running")) => (&NODE, "reboot"),
        ("node", "node.Shutdown.v1.result", Some("running")) => (&NODE, "shutdown"),
        ("boot", "boot.SecureBoot.v1.result", Some("staged")) => (&BOOT, "stage"),
        ("boot", "boot.SecureBoot.v1.state", Some("written")) if key.id == "held" => {
            (&BOOT, "write")
        }
        _ => return Err("the record does not identify a power or firmware transition".into()),
    };
    if record.phase != Phase::Active || boot.is_empty() {
        return Err("missing active transition or boot identity".into());
    }
    let digest =
        Hash::of(format!("{key}\n{}\n{}", record.version, Hash::of(&record.spec)).as_bytes());
    let mut lines = vec![
        (schema.field("boot"), boot.to_owned()),
        (schema.field("attempt"), attempt.to_string()),
        (schema.field("digest"), digest.to_string()),
    ];
    if operation != "write" {
        let requester = fields.get("requester").ok_or("no requester")?;
        lines.push((schema.field("request"), key.id.clone()));
        lines.push((schema.field("requester"), requester.to_owned()));
    }
    Ok((
        Key::new(key.namespace(), schema.r#type(), operation),
        schema.write(&lines, &key.to_string()),
    ))
}

#[derive(Debug, PartialEq, Eq)]
pub enum Persistence {
    Checkpointed,
    /// Live media can receive power requests but cannot save them.
    NoPartition,
    /// The installer synced the new disk before requesting its reboot.
    Installed,
}

pub(crate) fn live_media(saved: &Record) -> bool {
    let fields = Read::of(&saved.spec);
    saved.key == Key::only(crate::SAVED)
        && saved.phase == Phase::Active
        && fields.get("loaded") == Some("false")
        && fields.get("why") == Some(crate::NO_PARTITION)
}

fn current(expected: &Record, actual: Option<&Record>) -> bool {
    actual.is_some_and(|row| {
        row.key == expected.key
            && row.phase == Phase::Active
            && row.version == expected.version
            && row.spec == expected.spec
    })
}

/// A blank installer has no history writer. Only its own reboot after a
/// completed install can leave through this path.
fn installed(saved: &Record, app: &Application, installer: u32, result: &Record) -> bool {
    let fields = Read::of(&saved.spec);
    saved.key == Key::only(crate::SAVED)
        && saved.phase == Phase::Active
        && fields.get("loaded") == Some("false")
        && fields.get("generation") == Some("0")
        && fields.get("why") == Some(crate::EMPTY)
        && app.intent.starts_with("node.Reboot.v1.action/")
        && app.requester == format!("user {installer} on the node")
        && result.key == Key::only("install.Install.v1.state")
        && result.phase == Phase::Active
        && Read::of(&result.spec).get("phase") == Some("done")
}

fn confirms(receipt: &Record, change: &Record, expected: Hash) -> bool {
    let fields = Read::of(&change.spec);
    receipt.phase == Phase::Active
        && change.phase == Phase::Active
        && fields.get("set-aside").is_none()
        && fields.get("checkpointed") == Some(expected.to_string().as_str())
}

/// Bound individual store calls as well as the wait. A polling interval
/// determines when we look again. Only positive evidence can end the wait
/// successfully. These writers normally use unbounded calls.
fn wait<T>(
    writer: &mut Client,
    limit: Duration,
    mut ready: impl FnMut(&mut Client) -> Result<Option<T>, Box<dyn Error>>,
) -> Result<T, Box<dyn Error>> {
    let deadline = Instant::now() + limit;
    let outcome = loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break Err("history handoff not confirmed before the deadline".into());
        }
        writer.set_timeout(Some(remaining.min(Duration::from_secs(3))));
        let observation = match ready(writer) {
            Err(error)
                if matches!(
                    error.downcast_ref::<store::client::Error>(),
                    Some(store::client::Error::Io(io)) if io.kind() == std::io::ErrorKind::TimedOut
                ) =>
            {
                Ok(None)
            }
            result => result,
        };
        match decide(observation, Instant::now() < deadline) {
            Decision::Confirmed(proof) => break Ok(proof),
            Decision::Rejected(error) => break Err(error),
            Decision::Unconfirmed => {
                break Err("history handoff not confirmed before the deadline".into());
            }
            Decision::Observe => thread::sleep(
                deadline
                    .saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(200)),
            ),
        }
    };
    writer.set_timeout(None);
    outcome
}

fn verified(
    writer: &mut Client,
    handoff: &Handoff,
    saved: &Record,
) -> Result<Option<()>, Box<dyn Error>> {
    let Some(receipt) = writer.get(&handoff.key())? else {
        return Ok(None);
    };
    let (key, expected) = handoff
        .evidence(&receipt.key, &receipt.spec)
        .ok_or("history checkpoint does not match this handoff")?;
    let change = writer
        .get(&key)?
        .ok_or("the checkpoint change is missing")?;
    if !confirms(&receipt, &change, expected) {
        return Err("history did not confirm this checkpoint".into());
    }
    if !current(saved, writer.get(&saved.key)?.as_ref()) {
        return Err("the handoff changed while waiting for history".into());
    }
    Ok(Some(()))
}

/// Compute the expected evidence from the actual row under review so a
/// caller cannot pair a valid receipt with some other unchanged result.
pub fn checkpoint(
    writer: &mut Client,
    saved: &Record,
    boot: &str,
    limit: Duration,
) -> Result<(), Box<dyn Error>> {
    let handoff =
        Handoff::pending(&saved.key, &saved.spec, boot).ok_or("invalid handoff for this boot")?;
    wait(writer, limit, |writer| verified(writer, &handoff, saved))
}

pub fn rollback(writer: &mut Client, trial: &Record) -> Result<(), Box<dyn Error>> {
    if trial.key.r#type != "boot.Try.v1.state" {
        return Err("the current trial does not record a rollback".into());
    }
    checkpoint(writer, trial, &platform::boot_id(), Duration::from_secs(10))
}

fn admitted_on_live_media(
    writer: &mut Client,
    app: &Application,
    storage: &Record,
) -> Result<Option<Persistence>, Box<dyn Error>> {
    let applied = Key::of(crate::APPLIED, &app.number.to_string());
    let Some(row) = writer.get(&applied)? else {
        return Ok(None);
    };
    if row.phase != Phase::Active || !app.matches(&Admission::from_header(&Read::of(&row.spec))) {
        return Err("the publication does not match this power request".into());
    }
    if !current(storage, writer.get(&storage.key)?.as_ref()) {
        return Err("the storage status changed while checking the power request".into());
    }
    Ok(Some(Persistence::NoPartition))
}

/// Publish the marker only after the first answer has released intake.
/// History may see it before the application. It waits for both.
pub fn transition(writer: &mut Client, record: &Record) -> Result<Persistence, Box<dyn Error>> {
    transition_on(
        writer,
        record,
        &platform::boot_id(),
        Duration::from_secs(90),
        None,
    )
}

/// The node power controller knows the installer identity assigned by init.
pub fn power(
    writer: &mut Client,
    record: &Record,
    installer: u32,
) -> Result<Persistence, Box<dyn Error>> {
    transition_on(
        writer,
        record,
        &platform::boot_id(),
        Duration::from_secs(90),
        Some(installer),
    )
}

fn transition_on(
    writer: &mut Client,
    record: &Record,
    boot: &str,
    limit: Duration,
    installer: Option<u32>,
) -> Result<Persistence, Box<dyn Error>> {
    // Even a process restart that repeats the same observation must get
    // its own checkpoint. Never fall back to a timestamp on entropy failure.
    let mut attempt = [0; 32];
    File::open("/dev/urandom")?.read_exact(&mut attempt)?;
    let (key, spec) = marker(record, boot, Hash(attempt))?;
    let handoff = Handoff::pending(&key, &spec.to_bytes(), boot)
        .ok_or("incomplete power or firmware handoff")?;
    let mut attempt = Attempt::default();
    let mut submitted = None;
    let mut previous = None;
    wait(writer, limit, |writer| {
        if !attempt.sent() {
            if !current(record, writer.get(&record.key)?.as_ref()) {
                return Err("the transition changed before submission".into());
            }
            // On first boot the storage observation may arrive after the
            // power request. Never downgrade a submitted checkpoint request
            // to a volatile one when a service disappears.
            if key.namespace() == "node" {
                let storage = Key::only(crate::SAVED);
                let Some(saved) = writer.get(&storage)? else {
                    return Ok(None);
                };
                let app = handoff
                    .application
                    .as_ref()
                    .ok_or("missing power request")?;
                let completed = if let Some(uid) = installer
                    && app.requester == format!("user {uid} on the node")
                    && let Some(result) = writer.get(&Key::only("install.Install.v1.state"))?
                    && installed(&saved, app, uid, &result)
                {
                    Some(result)
                } else {
                    None
                };
                if live_media(&saved) || completed.is_some() {
                    let mut outcome = admitted_on_live_media(writer, app, &saved)?;
                    if let Some(result) = completed {
                        if !current(&result, writer.get(&result.key)?.as_ref()) {
                            return Err("the installation changed during admission".into());
                        }
                        outcome = outcome.map(|_| Persistence::Installed);
                    }
                    if !current(record, writer.get(&record.key)?.as_ref()) {
                        return Err("the power request changed during admission".into());
                    }
                    return Ok(outcome);
                }
            }
            previous = writer.get(&key)?.map(|old| old.version);
            // Claim the one write before the RPC. If its reply is lost,
            // only a read of this exact random attempt can resolve it.
            let reply = attempt
                .submit(|| match previous {
                    Some(version) => writer.update(&key, version, spec.clone()),
                    None => writer.create(key.clone(), spec.clone()),
                })
                .ok_or("handoff already submitted")?;
            submitted = Some(reply?);
        } else if submitted.is_none() {
            let Some(row) = writer.get(&key)? else {
                return Ok(None);
            };
            if row.phase == Phase::Active
                && Handoff::pending(&row.key, &row.spec, boot).as_ref() == Some(&handoff)
            {
                submitted = Some(row);
            } else if Some(row.version) == previous && row.phase == Phase::Active {
                return Ok(None);
            } else {
                return Err("another handoff replaced this attempt".into());
            }
        }
        let saved = submitted.as_ref().ok_or("handoff not submitted")?;
        if verified(writer, &handoff, saved)?.is_none() {
            return Ok(None);
        }
        if !current(record, writer.get(&record.key)?.as_ref()) {
            return Err("the transition changed while waiting for history".into());
        }
        Ok(Some(Persistence::Checkpointed))
    })
}

#[cfg(test)]
mod tests;
