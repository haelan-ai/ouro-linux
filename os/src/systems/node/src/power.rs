// SPDX-License-Identifier: MPL-2.0

//! Rebooting and powering off, as intents: a client applies
//! `node.Reboot.v1.action` or `node.Shutdown.v1.action`, which needs `power`; the node
//! plugin takes it, says so in `<type>.result/<id>` (`phase=running`, who
//! asked, `source=` the intent, then `phase=rebooting` or `shutting-down`
//! as it asks init), and asks init, by the signals init takes
//! them by: SIGINT to reboot, SIGTERM to power off. A handoff checkpoint
//! protects the request across a power cut. Live media has no partition,
//! so only the matching local application can be confirmed there.

use std::{error::Error, path::Path, thread, time::Duration};

use config::handoff::{NODE, Persistence};
use config::schema::{Described, Nature, Observed, Shape};
use platform::syscall::{
    process::Pid,
    signal::{self, Signal},
};
use store::{Collection, Event, Key, client::Client};

const NAMESPACE: &str = "node";
/// How long the store keeps one.
const LIFETIME: Duration = Duration::from_secs(60 * 60);
const INTENTS: [(&str, Signal, &Described); 2] = [
    ("node.Reboot.v1.action", Signal::INT, &REBOOTING),
    ("node.Shutdown.v1.action", Signal::TERM, &SHUTTING_DOWN),
];

/// What each publishes after its class: what it does, and its fields,
/// none, built through `config::schema::published`.
static SHAPE: Shape = Shape::Map(&[]);
const DESCRIPTIONS: [&str; 2] = [
    "restarts the node, after its programs stop and its disks are flushed",
    "powers the node off, after its programs stop and its disks are flushed",
];

/// A reboot's answer, and each field it may hold.
const REBOOTING: Described = Described::new_answer(
    "node.Reboot.v1.result",
    "a reboot asked for: whether the node is restarting",
    &[
        Observed {
            name: "phase",
            shape: Shape::Choice(&["running", "rebooting", "failed"]),
            nature: Nature::Fact,
            description: "running until the request is recorded, then rebooting or failed",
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
);

/// A shutdown's answer, and each field it may hold.
const SHUTTING_DOWN: Described = Described::new_answer(
    "node.Shutdown.v1.result",
    "a shutdown asked for: whether the node is powering off",
    &[
        Observed {
            name: "phase",
            shape: Shape::Choice(&["running", "shutting-down", "failed"]),
            nature: Nature::Fact,
            description: "running until the request is recorded, then shutting-down or failed",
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
);

/// Takes reboot and shutdown intents from the store on `socket`, forever,
/// starting again on a fresh connection if one breaks.
pub fn run(socket: &Path) -> ! {
    loop {
        if let Err(err) = take(socket) {
            println!("node: taking reboots and shutdowns failed: {err}; again in a second");
        }
        thread::sleep(Duration::from_secs(1));
    }
}

fn take(socket: &Path) -> Result<(), Box<dyn Error>> {
    let mut writer = Client::connect(socket)?;
    writer.claim_persisted_described(
        &[Collection::of(NODE.r#type())],
        true,
        &NODE.published(&[], &[]),
    )?;
    for ((r#type, _, answer), description) in INTENTS.iter().zip(DESCRIPTIONS) {
        writer.claim_request(
            &Collection::new(NAMESPACE, r#type),
            LIFETIME,
            &config::schema::published(&SHAPE, description),
            answer.r#type(),
        )?;

        writer.claim_described(
            &[Collection::new(NAMESPACE, answer.r#type())],
            &answer.published(&[], &[]),
        )?;
    }

    // One watch for both, in one place: the node goes down once.
    let (events, intents) = std::sync::mpsc::channel();
    for (r#type, signal, answers) in INTENTS {
        let mut watch = Client::connect(socket)?.watch(&Collection::new(NAMESPACE, r#type))?;
        let events = events.clone();
        thread::spawn(move || {
            while let Ok(event) = watch.next_event() {
                if events.send((r#type, signal, answers, event)).is_err() {
                    return;
                }
            }
        });
    }
    drop(events);
    let mut going = false;
    for (r#type, signal, answers, event) in intents {
        let Event::Created(intent) = event else {
            continue;
        };
        let requester = store::Read::of(&intent.spec)
            .get("requester")
            .unwrap_or("someone")
            .to_owned();
        let state = Key::new(NAMESPACE, answers.r#type(), &intent.key.id);
        let source = intent.key.to_string();
        let progress = if going {
            answers.write_failed("the node is going down already", &requester, &source)
        } else {
            answers.write_answer("running", &[], &requester, &source)
        };
        let answered = writer.create(state.clone(), progress)?;
        if !going {
            // Running releases intake to publish this application. A
            // checkpoint proves persistence, never delivery to the caller.
            match config::handoff::power(
                &mut writer,
                &answered,
                platform::syscall::identity::users::INSTALL,
            ) {
                Ok(Persistence::Checkpointed) => {}
                Ok(Persistence::Installed) => {
                    println!("node: installer reboot admitted after writing the new disk");
                }
                Ok(Persistence::NoPartition) => {
                    println!("node: power request admitted without persistence on live media");
                }
                Err(error) => {
                    let why =
                        format!("power request not confirmed, init was not signaled: {error}");
                    writer.update(
                        &state,
                        answered.version,
                        answers.write_failed(&why, &requester, &source),
                    )?;
                    println!("node: {why}");
                    continue;
                }
            }
            let phase = if signal == Signal::INT {
                "rebooting"
            } else {
                "shutting-down"
            };
            let asking = writer.update(
                &state,
                answered.version,
                answers.write_answer(phase, &[], &requester, &source),
            )?;
            println!(
                "node: {requester} asked for {type}/{}: asking init",
                intent.key.id
            );
            match signal::send(Pid::INIT, signal) {
                Ok(()) => going = true,
                Err(err) => {
                    let why = format!("signaling init failed: {err}");
                    writer.update(
                        &state,
                        asking.version,
                        answers.write_failed(&why, &requester, &source),
                    )?;
                    println!("node: {why}");
                }
            }
        }
    }
    Err("a watch of the intents ended".into())
}
