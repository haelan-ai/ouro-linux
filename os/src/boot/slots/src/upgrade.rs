// SPDX-License-Identifier: MPL-2.0

//! Asking for an upgrade: `boot.Upgrade.v1.action`, an intent with a lifetime that
//! needs `upgrade`, naming a release by its image hash: `release`, for this
//! node with optional `measurement` and `transfer` to require one exact
//! upload, or `releases`, one `<member>=sha256:<hex>` line for each member of
//! a cluster that is to boot one, as an envelope carries it to them all.
//! A node finds its own line by the name its Member document gives it
//! (`cluster.Self.v1.state`); one not named is left alone. A release not
//! staged here is fetched from the members that keep it and staged first
//! (`fetch`). The plugin answers in `boot.Upgrade.v1.result/<id>`:
//! `phase=running` at once, with `step=` while it fetches, and
//! `step=rebooting` when it has chosen an exact trial. A reboot destroys
//! the live answer. Before arming the firmware, wait for history to confirm
//! the same answer on disk against the TPM. If that fails the current
//! slot stays in place. After reboot the recovered answer stays `running`
//! through the trial, then becomes `done` on commitment or `failed` on
//! rollback. A node omitted from a cluster request reports `done` with
//! a reason and leaves its boot selection alone.

use std::{
    error::Error,
    path::Path,
    sync::mpsc,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use config::schema::{Described, Field, Nature, Observed, Shape};
use store::{
    Collection, Event, Key,
    client::{Client, Selection, same_trial, trial_id},
};
use syscall::{
    process::Pid,
    signal::{self, Signal},
};

use crate::{NAMESPACE, SLOTS, fetch, staging};

const UPGRADE: &str = "boot.Upgrade.v1.action";
/// How long the store keeps one.
const LIFETIME: Duration = Duration::from_secs(60 * 60);
/// What it publishes after its class.
const DESCRIPTION: &str = "boots the staged release once, on trial, and commits it once its programs run and the store confirms recovery of saved records";
static SHAPE: Shape = Shape::Map(&[
    Field {
        name: "release",
        shape: Shape::Text,
        required: false,
        description: "the release's image hash, sha256:<hex>, as its manifest and boot.Staged.v1.state give it",
    },
    Field {
        name: "measurement",
        shape: Shape::Text,
        required: false,
        description: "the expected Authenticode digest, with transfer, for an exact upload",
    },
    Field {
        name: "transfer",
        shape: Shape::Text,
        required: false,
        description: "the completed upload, with measurement, for this node",
    },
    Field {
        name: "releases",
        shape: Shape::List(&Shape::Text),
        required: false,
        description: "instead of release, a line for each member to boot one, <member>=sha256:<hex>; a node not named is left alone",
    },
]);

/// An upgrade's answer, kept across the reboot it causes, and each field it may hold.
pub(super) const UPGRADING: Described = Described::new_answer(
    config::handoff::RESULT,
    "an upgrade asked for: its steps, and whether the new slot committed or the node went back",
    &[
        Observed {
            name: "phase",
            shape: Shape::Choice(&["running", "done", "failed"]),
            nature: Nature::Fact,
            description: "running while it fetches, stages and reboots, then done once the new slot commits, or failed",
        },
        Observed {
            name: "step",
            shape: Shape::Choice(&["fetching", "staging", "rebooting"]),
            nature: Nature::Fact,
            description: "what it's doing while running",
        },
        Observed {
            name: "slot",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the slot the release is booted from",
        },
        Observed {
            name: "boot",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the kernel's boot ID when it rebooted, to tell the boot after",
        },
        Observed {
            name: "at",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "when it rebooted",
        },
        Observed {
            name: "release",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the release asked for",
        },
        Observed {
            name: "measurement",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the Authenticode digest requested or selected for this trial",
        },
        Observed {
            name: "transfer",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the delivery requested or selected for this trial",
        },
        Observed {
            name: "try",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "the try of the slot it booted once, by its record's address, once it ended",
        },
        Observed {
            name: "why",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "why a node not named in the upgrade was left alone",
        },
        Observed {
            name: "reason",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "why it failed",
        },
        Observed {
            name: "requester",
            shape: Shape::Text,
            nature: Nature::Fact,
            description: "who asked",
        },
    ],
)
    .linked(&[("try", "record"), ("slot", "boot.Slot.v1.state")]);

/// Where a node finds the name its Member document gives it.
const SELF: (&str, &str, &str) = ("cluster", "cluster.Self.v1.state", "default");

/// Takes upgrade intents from the store on `socket`, forever, starting
/// again on a fresh connection if one breaks.
pub fn run(socket: &Path) -> ! {
    loop {
        if let Err(err) = take(socket) {
            println!("boot: taking upgrades failed: {err}; again in a second");
        }
        thread::sleep(Duration::from_secs(1));
    }
}

fn take(socket: &Path) -> Result<(), Box<dyn Error>> {
    let mut writer = Client::connect(socket)?;
    writer.claim_request(
        &Collection::of(UPGRADE),
        LIFETIME,
        &config::schema::published(&SHAPE, DESCRIPTION),
        UPGRADING.r#type(),
    )?;
    let states = UPGRADING.r#type();
    // Kept across the reboot an upgrade makes, so its answer says how the
    // new slot went.
    writer.claim_persisted_described(
        &[Collection::new(NAMESPACE, states)],
        true,
        &UPGRADING.published(&[], &[]),
    )?;
    let mut watch = Client::connect(socket)?.watch(&Collection::of(UPGRADE))?;
    // The intents on a thread of their own, so the answers of upgrades
    // that rebooted are followed between them.
    let (sender, intents) = mpsc::channel();
    thread::spawn(move || {
        while let Ok(event) = watch.next_event() {
            if sender.send(event).is_err() {
                return;
            }
        }
    });
    let mut boots = Boots;
    loop {
        if let Err(err) = boots.follow(&mut writer, states) {
            println!("boot: following upgrades that rebooted failed: {err}");
        }
        let event = match intents.recv_timeout(FOLLOW) {
            Ok(event) => event,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(mpsc::RecvTimeoutError::Disconnected) => return Err("the watch ended".into()),
        };
        let Event::Created(intent) = event else {
            continue;
        };
        let spec = String::from_utf8_lossy(&intent.spec).into_owned();
        let read = store::Read::of(&intent.spec);
        let field = |name: &str| read.get(name).map(str::to_owned);
        let exact = requested(&intent.spec);
        let requester = field("requester").unwrap_or_else(|| "someone".to_owned());
        let key = Key::new(NAMESPACE, states, &intent.key.id);
        let named = match listed(&spec) {
            Some(lines) => own(socket).map(|name| {
                let release = lines.iter().find_map(|line| {
                    let (member, release) = line.split_once('=')?;
                    (member == name).then(|| release.to_owned())
                });
                (Some(name), release)
            }),
            None => Ok((None, field("release"))),
        };
        let release = match &named {
            Ok((_, Some(release))) => release.clone(),
            _ => String::new(),
        };
        let source = intent.key.to_string();
        let asked = (config::field!(UPGRADING, "release"), release.clone());
        let boot = platform::boot_id();
        let answer = |phase: &str, lines: &[(config::schema::Name, String)]| {
            let mut lines = lines.to_vec();
            // A reboot during fetch or staging also needs a terminal
            // outcome. Record this boot before the first side effect.
            if phase == "running" {
                lines.push((config::field!(UPGRADING, "boot"), boot.clone()));
            }
            lines.push(asked.clone());
            if let Ok(Some((measurement, transfer))) = &exact {
                lines.extend(identity(measurement, transfer));
            }
            UPGRADING.write_answer(phase, &lines, &requester, &source)
        };
        // The first answer is the apply's verdict: at once.
        let mut running = writer.create(key.clone(), answer("running", &[]))?;
        let fetched = match (&exact, named) {
            (Err(why), _) => Err(why.clone()),
            (_, Err(why)) => Err(why),
            (_, Ok((Some(name), None))) => {
                println!("boot: {requester}'s upgrade doesn't name this node, {name}: left alone");
                writer.update(
                    &key,
                    running.version,
                    answer(
                        "done",
                        &[(
                            config::field!(UPGRADING, "why"),
                            format!("{name} isn't named"),
                        )],
                    ),
                )?;
                continue;
            }
            (_, Ok((_, None))) => Err("it names no release".to_owned()),
            (Ok(Some((measurement, transfer))), Ok((_, Some(_)))) => {
                // A missing exact upload must never turn into a cluster lookup.
                exact_selection(
                    staging::slots()?.find(&release, Some(transfer)),
                    &release,
                    measurement,
                    transfer,
                )
            }
            (Ok(None), Ok((_, Some(_)))) => {
                if let Some(selected) = staging::slots()?.find(&release, None) {
                    Ok(selected)
                } else {
                    println!(
                        "boot: fetching {release} from the cluster's members, for {requester}"
                    );
                    let mut said = Ok(());
                    let fetched = fetch::stage(&release, &mut |step| {
                        let spec = answer(
                            "running",
                            &[(config::field!(UPGRADING, "step"), step.to_string())],
                        );
                        said = said.clone().and_then(|()| {
                            writer
                                .update(&key, running.version, spec)
                                .map(|record| running = record)
                                .map_err(|err| err.to_string())
                        });
                    });
                    said.and(fetched)
                }
            }
        };
        // Bind the actual choice before scheduling firmware. Even a
        // release selected by a cluster policy has a precise identity now.
        let selected = fetched.as_ref().ok();
        let actual = selected
            .filter(|_| matches!(exact, Ok(None)))
            .map(|s| identity(s.measurement(), s.transfer()))
            .unwrap_or_default();
        let scheduled = fetched.and_then(|selected| {
            let mut lines = vec![
                (config::field!(UPGRADING, "step"), "rebooting".to_owned()),
                (
                    config::field!(UPGRADING, "slot"),
                    selected.slot().to_owned(),
                ),
                (config::field!(UPGRADING, "at"), now().to_string()),
            ];
            lines.extend(actual.clone());
            running = writer
                .update(&key, running.version, answer("running", &lines))
                .map_err(|err| err.to_string())?;
            // Wait without the slot lock. Once acquired, boot_once checks
            // the exact staged bytes again before it touches the firmware.
            let proof = checkpoint(&mut writer, &running, &boot, &selected)
                .map_err(|err| err.to_string())?;
            staging::slots()?
                .boot_once(proof)
                .map_err(|err| err.to_string())?;
            Ok(selected)
        });
        match scheduled {
            Ok(selected) => {
                let slot = selected.slot();
                println!(
                    "boot: booting slot {slot} once, the release {requester} asked for, {release}"
                );
                signal::send(Pid::INIT, Signal::INT)?;
            }
            Err(why) => {
                println!("boot: refused {requester}'s upgrade to {release}: {why}");
                let mut lines = actual;
                lines.push((config::field!(UPGRADING, "reason"), why));
                writer.update(&key, running.version, answer("failed", &lines))?;
            }
        }
    }
}

/// Only a live, checkpointed result can cross the boundary into firmware.
/// The slot writer consumes this once, with the trial and selection bound
/// together so it cannot substitute another request for the same slot.
pub(super) struct Checkpointed {
    trial: String,
    selected: Selection,
}

impl Checkpointed {
    pub(super) fn into_parts(self) -> (String, Selection) {
        (self.trial, self.selected)
    }
}

fn checkpoint(
    writer: &mut Client,
    running: &store::Record,
    boot: &str,
    selected: &Selection,
) -> Result<Checkpointed, Box<dyn Error>> {
    if running.key.r#type != config::handoff::RESULT
        || !matches_request(&running.spec, boot, selected)
    {
        return Err("the upgrade result does not identify this trial".into());
    }
    config::handoff::checkpoint(writer, running, boot, Duration::from_secs(90))?;
    Ok(Checkpointed {
        trial: trial_id(boot, &running.key.id),
        selected: selected.clone(),
    })
}

/// How often the answers of upgrades that rebooted are looked at again.
const FOLLOW: Duration = Duration::from_secs(2);

/// What the boot plugin says of a slot's try (`boot.Try.v1.state/<slot>`)
/// and of each slot (`boot.Slot.v1.state/<slot>`).
const TRY: &str = "boot.Try.v1.state";
const SLOT: &str = "boot.Slot.v1.state";

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

/// Follows each upgrade that rebooted into its slot, from the boot after:
/// it stays `running` while the slot is tried, and is `done` once the slot
/// commits, or `failed` once the node goes back to the slot it came from.
#[derive(Default)]
struct Boots;

impl Boots {
    fn follow(&mut self, writer: &mut Client, states: &str) -> Result<(), Box<dyn Error>> {
        let this = platform::boot_id();
        if this.is_empty() {
            return Err("cannot identify the current boot".into());
        }
        for record in writer.list(&Collection::new(NAMESPACE, states))? {
            let spec = String::from_utf8_lossy(&record.spec).into_owned();
            let read = store::Read::of(spec.as_bytes());
            if read.get("phase") != Some("running") {
                continue;
            }
            let Some(boot) = read.get("boot").filter(|boot| *boot != this) else {
                continue;
            };
            // A recovered answer can arrive before the history has put
            // back the try it names. Wait before interpreting its absence.
            if writer.get(&Key::only("history.Anchor.v1.state"))?.is_none() {
                continue;
            }
            let trial = trial_id(boot, &record.key.id);
            let (outcome, tried) = if read.get("step") == Some("rebooting")
                && let Some(selection) = from_result(&record.spec)
            {
                let Some((outcome, has_try)) = outcome(writer, &selection, &trial)? else {
                    continue;
                };
                let tried = if has_try {
                    Key::of(TRY, selection.slot()).to_string()
                } else {
                    String::new()
                };
                (outcome, tried)
            } else {
                (
                    failure("the node restarted without a complete boot selection".to_owned()),
                    String::new(),
                )
            };
            // Its cause from here on: the history's change that recorded
            // what was asked, as the intent itself goes with its lifetime.
            let change = recorded(writer, &record.key.id)?;
            let text = ended(outcome, &spec, change.as_deref(), &tried)?;
            println!(
                "boot: the upgrade {} ended: {}",
                record.key.id,
                text.text().lines().next().unwrap_or_default()
            );
            writer.update(&record.key, record.version, text)?;
        }
        Ok(())
    }
}

/// An answer's fields, each named through its schema.
type Fields = Vec<(config::schema::Name, String)>;

/// An upgrade's answer once it has ended, from `outcome`, how it ended, and
/// `spec`, what it said while it ran: the outcome first, then what it
/// said, less how far it had got and any field the outcome writes, so no
/// field is said twice; its cause as it was.
fn ended(
    outcome: Fields,
    spec: &str,
    change: Option<&str>,
    tried: &str,
) -> Result<store::Written, String> {
    let gone: Vec<&str> = [
        config::field!(UPGRADING, "step"),
        config::field!(UPGRADING, "boot"),
        config::field!(UPGRADING, "at"),
    ]
    .iter()
    .chain(outcome.iter().map(|(field, _)| field))
    .map(|field| UPGRADING.name(*field))
    .collect();
    let mut lines = outcome;
    lines.extend(
        UPGRADING
            .fields_in(spec.as_bytes())
            .into_iter()
            .filter(|(field, _)| {
                !gone.contains(&UPGRADING.name(*field)) && UPGRADING.name(*field) != "try"
            }),
    );
    if !tried.is_empty() {
        lines.push((config::field!(UPGRADING, "try"), tried.to_owned()));
    }
    // The change that recorded the ask, where the history has it; else the
    // ask itself, as it was.
    let asked = store::Read::of(spec.as_bytes());
    let cause = change.unwrap_or_else(|| asked.source().unwrap_or_default());
    Ok(UPGRADING.write(&lines, cause))
}

/// The live request may have expired. The request and result share an
/// ID by declaration. Match the exact request key recorded by history.
fn recorded(store: &mut Client, id: &str) -> Result<Option<String>, Box<dyn Error>> {
    let asked = Key::of(UPGRADE, id);
    let changes = store.list(&Collection::of("history.Change.v1.state"))?;
    Ok(changes.into_iter().find_map(|record| {
        let read = store::Read::of(&record.spec);
        if read.get("set-aside").is_some() {
            return None;
        }
        let store::links::Address::Record { key, field: None } =
            store::links::record(read.get("intent")?)?
        else {
            return None;
        };
        (key == asked).then(|| record.key.to_string())
    }))
}

/// Only the same admission and the same selection may finish a trial.
/// A clock can move backward, and two boots can start in the same second.
fn outcome(
    store: &mut Client,
    selection: &Selection,
    trial: &str,
) -> Result<Option<(Fields, bool)>, Box<dyn Error>> {
    // The controller updates the trial and slot records in sequence.
    // Never pair a previous trial phase with a just-committed slot.
    let _guard = staging::slots()?;
    let slot = selection.slot();
    let tried = store
        .get(&Key::of(TRY, slot))?
        .filter(|record| same_trial(&record.spec, trial, selection));
    let slot_state = store.get(&Key::of(SLOT, slot))?;
    let Some(slot_state) = slot_state else {
        return Ok(None);
    };
    let read = store::Read::of(&slot_state.spec);
    let attempt = tried.as_ref().map(|r| store::Read::of(&r.spec));
    if let Some(attempt) = &attempt
        && let Some(phase @ ("went-back" | "failed")) = attempt.get("phase")
    {
        let details = attempt.all("why").collect::<Vec<_>>().join("; ");
        let reason = if details.is_empty() {
            format!("slot {slot} {phase}")
        } else {
            format!("slot {slot} {phase}: {details}")
        };
        return Ok(Some((failure(reason), true)));
    }
    if read.get("booted") == Some("false") {
        // The firmware can reject a boot before any program gets to
        // record the try. Never link this failure to a stale trial.
        for other in SLOTS.into_iter().filter(|s| *s != slot) {
            if store
                .get(&Key::of(SLOT, other))?
                .is_some_and(|r| store::Read::of(&r.spec).get("booted") == Some("true"))
            {
                return Ok(Some((
                    failure(format!("the node came back up on slot {other}, not {slot}")),
                    tried.is_some(),
                )));
            }
        }
        return Ok(None);
    }
    let phase = attempt.as_ref().and_then(|a| a.get("phase"));
    Ok(committed(selection, phase, &read).map(|outcome| (outcome, tried.is_some())))
}

fn failure(reason: String) -> Fields {
    vec![
        (config::field!(UPGRADING, "phase"), "failed".to_owned()),
        (config::field!(UPGRADING, "reason"), reason),
    ]
}

/// A live slot alone cannot prove which action committed it. Likewise
/// a persisted commit alone cannot prove what the firmware just booted.
fn committed(selection: &Selection, phase: Option<&str>, slot: &store::Read) -> Option<Fields> {
    if slot.get("booted") != Some("true") || slot.get("committed") != Some("true") {
        return None;
    }
    if phase != Some("committed") || slot.get("measured") != Some(selection.measurement()) {
        return Some(failure(format!(
            "cannot verify the trial and measurement for slot {}",
            selection.slot()
        )));
    }
    Some(vec![
        (config::field!(UPGRADING, "phase"), "done".to_owned()),
        (
            config::field!(UPGRADING, "slot"),
            selection.slot().to_owned(),
        ),
    ])
}

/// The `releases` lines of an intent's spec, if it has them.
fn listed(spec: &str) -> Option<Vec<String>> {
    let documents = config::yaml::parse(spec).ok()?;
    let (_, value) = documents.first()?;
    match value.get("releases")? {
        config::yaml::Value::List(items) => Some(
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect(),
        ),
        _ => None,
    }
}

/// The name this node's Member document gives it, as the cluster says.
fn own(socket: &Path) -> Result<String, String> {
    let record = Client::connect(socket)
        .map_err(|err| err.to_string())
        .and_then(|mut store| {
            store
                .get(&Key::new(SELF.0, SELF.1, SELF.2))
                .map_err(|err| err.to_string())
        })
        .map_err(|err| format!("reading {}: {err}", SELF.1))?
        .ok_or("this node is in no cluster, so names no member")?;
    store::Read::of(&record.spec)
        .get("name")
        .map(str::to_owned)
        .ok_or_else(|| "no Member document pins this node's key, so it has no name".to_owned())
}

/// The two optional fields express one choice. A partial choice or a
/// choice attached to the cluster list has no unambiguous meaning.
fn requested(spec: &[u8]) -> Result<Option<(String, String)>, String> {
    let fields =
        store::Read::declaration(spec).ok_or("an upgrade must be one unambiguous mapping")?;
    let single = fields.get("release").is_some();
    let cluster = fields.get("releases").is_some();
    let field = |name: &str| {
        fields
            .get(name)
            .map(|value| {
                value
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| format!("{name} must be one value"))
            })
            .transpose()
    };
    let measurement = field("measurement")?;
    let transfer = field("transfer")?;
    match (measurement, transfer) {
        (None, None) if !(single && cluster) => Ok(None),
        (Some(measurement), Some(transfer))
            if single
                && !cluster
                && store::upload::valid(&transfer)
                && measurement.strip_prefix("sha256:").is_some_and(|hex| {
                    hex.len() == 64
                        && hex
                            .bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                }) =>
        {
            Ok(Some((measurement, transfer)))
        }
        _ => Err(
            "an exact upgrade needs release, measurement and transfer together for one node"
                .to_owned(),
        ),
    }
}

fn exact_selection(
    selected: Option<Selection>,
    image: &str,
    measurement: &str,
    transfer: &str,
) -> Result<Selection, String> {
    selected
        .filter(|s| s.matches(image, measurement, transfer))
        .ok_or_else(|| {
            "the exact release, measurement and transfer are no longer staged".to_owned()
        })
}

fn identity(measurement: &str, transfer: &str) -> Fields {
    vec![
        (
            config::field!(UPGRADING, "measurement"),
            measurement.to_owned(),
        ),
        (config::field!(UPGRADING, "transfer"), transfer.to_owned()),
    ]
}

fn from_result(spec: &[u8]) -> Option<Selection> {
    let fields = store::Read::declaration(spec)?;
    let field = |name: &str| fields.get(name)?.as_str();
    let slot = field("slot")?;
    SLOTS.contains(&slot).then_some(())?;
    Selection::new(
        field("release")?,
        field("measurement")?,
        field("transfer")?,
        slot,
    )
}

pub(super) fn matches_request(spec: &[u8], boot: &str, selected: &Selection) -> bool {
    let read = store::Read::of(spec);
    read.get("phase") == Some("running")
        && read.get("step") == Some("rebooting")
        && read.get("boot") == Some(boot)
        && from_result(spec).as_ref() == Some(selected)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_commit_needs_the_live_slot_its_measurement_and_the_trial() {
        let selected = Selection::new("base", "stamp", "delivery", "B").unwrap();
        let phase = |evidence, spec: &[u8]| {
            committed(&selected, evidence, &store::Read::of(spec)).map(|result| result[0].1.clone())
        };
        let live = b"booted: true\ncommitted: true\nmeasured: stamp\n";
        assert_eq!(phase(Some("committed"), live).as_deref(), Some("done"));
        for evidence in [None, Some("trying"), Some("went-back"), Some("failed")] {
            assert_eq!(phase(evidence, live).as_deref(), Some("failed"));
        }
        assert_eq!(
            phase(Some("committed"), b"booted: true\ncommitted: true\n").as_deref(),
            Some("failed")
        );
        assert_eq!(
            phase(
                Some("committed"),
                b"booted: true\ncommitted: true\nmeasured: another\n"
            )
            .as_deref(),
            Some("failed")
        );
        assert_eq!(
            phase(
                Some("committed"),
                b"booted: false\ncommitted: false\nmeasured: stamp\n"
            ),
            None
        );
        assert_eq!(
            phase(
                Some("committed"),
                b"booted: true\ncommitted: false\nmeasured: stamp\n"
            ),
            None
        );
    }

    #[test]
    fn an_exact_upgrade_cannot_fall_back_to_a_base_only_fetch() {
        let image = format!("sha256:{}", "aa".repeat(32));
        let measurement = format!("sha256:{}", "bb".repeat(32));
        let transfer = "12".repeat(16);
        let base = format!("release: {image}\n");
        let one = format!("measurement: {measurement}\n");
        let two = format!("transfer: {transfer}\n");
        let cluster = format!("releases:\n  - member={image}\n");
        assert_eq!(requested(base.as_bytes()), Ok(None));
        assert_eq!(requested(cluster.as_bytes()), Ok(None));
        assert_eq!(
            requested(format!("{base}{one}{two}").as_bytes()),
            Ok(Some((measurement.clone(), transfer.clone())))
        );
        for invalid in [
            format!("{base}{one}"),
            format!("{base}{two}"),
            format!("{one}{two}"),
            format!("{cluster}{one}{two}"),
            format!("{base}{one}{two}{two}"),
            format!("{base}{one}transfer: bad\n"),
            format!("{base}{two}measurement: sha256:bad\n"),
        ] {
            assert!(requested(invalid.as_bytes()).is_err(), "{invalid}");
        }
        let selected = Selection::new(&image, &measurement, &transfer, "A");
        assert!(exact_selection(selected.clone(), &image, &measurement, &transfer).is_ok());
        assert!(exact_selection(selected.clone(), &image, "another", &transfer).is_err());
        assert!(exact_selection(selected, &image, &measurement, "earlier").is_err());
        assert!(exact_selection(None, &image, &measurement, &transfer).is_err());
    }

    #[test]
    fn only_this_boot_of_this_request_can_commit_its_selection() {
        let selected = Selection::new("base", "stamp", "delivery", "B").unwrap();
        let request = "phase: running\nstep: rebooting\nslot: B\nboot: before\nrelease: base\nmeasurement: stamp\ntransfer: delivery\n";
        assert!(matches_request(request.as_bytes(), "before", &selected));
        assert!(!matches_request(request.as_bytes(), "different", &selected));
        for changed in [
            "slot: B",
            "measurement: stamp",
            "transfer: delivery",
            "release: base",
            "phase: running",
            "step: rebooting",
        ] {
            assert!(!matches_request(
                request.replace(changed, "other: value").as_bytes(),
                "before",
                &selected
            ));
        }
        let trial = trial_id("before", "id");
        let report = "phase: committed\ntrial: before/id\nimage: base\nmeasurement: stamp\ntransfer: delivery\n";
        assert!(same_trial(report.as_bytes(), &trial, &selected));
        assert!(!same_trial(report.as_bytes(), "before/other", &selected));
        assert!(!same_trial(report.as_bytes(), "earlier/id", &selected));
        for changed in ["stamp", "delivery", "base"] {
            assert!(!same_trial(
                report.replace(changed, "other").as_bytes(),
                &trial,
                &selected
            ));
        }
        assert!(!same_trial(
            b"phase: committed\nlast-seen: 9999999999\n",
            &trial,
            &selected
        ));
        for phase in ["done", "failed"] {
            let result = ended(
                vec![(config::field!(UPGRADING, "phase"), phase.to_owned())],
                request,
                None,
                "",
            )
            .unwrap();
            assert_eq!(from_result(&result.to_bytes()).as_ref(), Some(&selected));
            assert!(store::Read::of(&result.to_bytes()).get("try").is_none());
        }
    }

    /// The mark leads from the field to the record it names.
    #[test]
    fn an_upgrades_slot_leads_to_the_slots_state() {
        // The store takes the claim with the mark.
        store::described::fields(&UPGRADING.published(&[], &[])).unwrap();
        let published = format!("class: state\n{}", UPGRADING.published(&[], &[]));
        let shape = store::described::shape(&published).unwrap();
        let read = store::Read::of(b"phase: running\nslot: B\n");
        let links: Vec<(String, String)> = store::links::links(&shape, &read.values)
            .into_iter()
            .map(|(field, address)| (field, address.to_string()))
            .collect();
        assert_eq!(
            links,
            [("slot".to_owned(), "boot.Slot.v1.state/B".to_owned())]
        );
    }

    /// A try that committed says its slot once, and what the running
    /// answer said less how far it got, its cause kept.
    #[test]
    fn an_ended_upgrade_says_each_field_once() {
        let running = "phase: running\nstep: rebooting\nslot: B\nboot: abc\nat: 12\nrelease: sha256:ff\nrequester: admin\nsource: boot.Upgrade.v1.action/1\n";
        let outcome = vec![
            (config::field!(UPGRADING, "phase"), "done".to_owned()),
            (config::field!(UPGRADING, "slot"), "B".to_owned()),
        ];
        assert_eq!(
            ended(
                outcome,
                running,
                Some("history.Change.v1.state/7"),
                "boot.Try.v1.state/B"
            )
            .unwrap()
            .text(),
            "phase: done\nslot: B\nrelease: sha256:ff\nrequester: admin\ntry: boot.Try.v1.state/B\nsource: history.Change.v1.state/7\n"
        );
        // One that failed has no slot of its own: the running one stays.
        let outcome = vec![
            (config::field!(UPGRADING, "phase"), "failed".to_owned()),
            (
                config::field!(UPGRADING, "reason"),
                "slot B went-back".to_owned(),
            ),
        ];
        assert_eq!(
            ended(outcome, running, None, "boot.Try.v1.state/B")
                .unwrap()
                .text(),
            "phase: failed\nreason: slot B went-back\nslot: B\nrelease: sha256:ff\nrequester: admin\ntry: boot.Try.v1.state/B\nsource: boot.Upgrade.v1.action/1\n"
        );
    }
}
