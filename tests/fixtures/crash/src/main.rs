// SPDX-License-Identifier: MPL-2.0

//! Test program for programs starting again: ends a program init runs, as
//! a crash would. A client applies `fixture.Crash.v1` naming the program,
//! by the name its `node.Program.v1.state` has (`program: config`); this
//! answers `phase=running` in `fixture.Crash.v1.state/<id>`, sends the
//! program's process SIGKILL a moment later, so the history has kept the
//! intent first, and then answers `phase=done` with the `pid=` it ended.
//! init sees the program end and starts it again. It names no program
//! itself: the intent does. In test images only.

use std::{error::Error, thread, time::Duration};

use config::schema::{Field, Shape};
use store::{Collection, Event, Key, SOCKET, client::Client};
use syscall::{
    process::Pid,
    signal::{self, Signal},
};

const NAMESPACE: &str = "fixture";
const CRASH: &str = "fixture.Crash.v1";
/// How long the store keeps one.
const LIFETIME: Duration = Duration::from_secs(60 * 60);
/// How long after answering it ends the program: the intent is a change
/// the history keeps, and the program may be the one keeping it.
const AFTER: Duration = Duration::from_secs(2);
/// Where init's programs are published, by name, each with its `pid=`.
const PROGRAMS: (&str, &str) = ("node", "node.Program.v1.state");

/// A crash's fields, published with its class.
static SHAPE: Shape = Shape::Map(&[Field {
    name: "program",
    shape: Shape::Text,
    required: true,
    description: "the program to end, by the name its node.Program.v1.state has, such as config",
}]);
/// What a crash does, in a line.
const DESCRIPTION: &str =
    "ends a program init runs with SIGKILL, as a crash would, so init starts it again; for tests";

fn main() {
    loop {
        if let Err(err) = take() {
            println!("crash: taking crashes failed: {err}; again in a second");
        }
        thread::sleep(Duration::from_secs(1));
    }
}

/// A crash's answer, described.
const CRASHED: config::schema::Described = config::schema::Described::new_answer(
    "fixture.Crash.v1.state",
    "a crash asked for: the program ended with SIGKILL, or why not",
    &[
        config::schema::Observed {
            name: "phase",
            shape: config::schema::Shape::Choice(&["running", "done", "failed"]),
            nature: config::schema::Nature::Fact,
            description: "running once it found the program, then done, or failed",
        },
        config::schema::Observed {
            name: "reason",
            shape: config::schema::Shape::Text,
            nature: config::schema::Nature::Fact,
            description: "why it failed",
        },
        config::schema::Observed {
            name: "program",
            shape: config::schema::Shape::Text,
            nature: config::schema::Nature::Fact,
            description: "the program it ended",
        },
        config::schema::Observed {
            name: "pid",
            shape: config::schema::Shape::Integer {
                min: 0,
                max: i64::MAX,
            },
            nature: config::schema::Nature::Fact,
            description: "its process",
        },
        config::schema::Observed {
            name: "requester",
            shape: config::schema::Shape::Text,
            nature: config::schema::Nature::Fact,
            description: "who asked",
        },
    ],
);

fn take() -> Result<(), Box<dyn Error>> {
    let mut writer = Client::connect(SOCKET)?;
    let states = CRASHED.r#type();
    writer.claim_request(
        &Collection::new(NAMESPACE, CRASH),
        LIFETIME,
        &config::schema::published(&SHAPE, DESCRIPTION),
        states,
    )?;
    writer.claim_described(
        &[Collection::new(NAMESPACE, states)],
        &CRASHED.published(&[], &[]),
    )?;
    let mut watch = Client::connect(SOCKET)?.watch(&Collection::new(NAMESPACE, CRASH))?;
    loop {
        let Event::Created(intent) = watch.next_event()? else {
            continue;
        };
        let spec = String::from_utf8_lossy(&intent.spec).into_owned();
        let field = |name: &str| {
            spec.lines()
                .find_map(|line| line.strip_prefix(&format!("{name}: ")))
                .map(|value| value.trim().trim_matches('"').to_owned())
        };
        let requester = field("requester").unwrap_or_else(|| "someone".to_owned());
        let key = Key::new(NAMESPACE, states, &intent.key.id);
        let source = format!("{NAMESPACE}/{CRASH}/{}", intent.key.id);
        let found = match field("program") {
            Some(program) => running(&mut writer, &program).map(|pid| (program, pid)),
            None => Err("a crash names its program".to_owned()),
        };
        let (program, pid) = match found {
            Ok(found) => found,
            Err(why) => {
                println!("crash: {requester} asked to end a program: {why}");
                writer.create(key, CRASHED.write_failed(&why, &requester, &source))?;
                continue;
            }
        };
        // The first answer is the apply's verdict: at once.
        let ended = [
            (config::field!(CRASHED, "program"), program.clone()),
            (config::field!(CRASHED, "pid"), pid.to_string()),
        ];
        let answered = writer.create(
            key.clone(),
            CRASHED.write_answer("running", &ended, &requester, &source),
        )?;
        thread::sleep(AFTER);
        let result = match signal::send(Pid::from(pid), Signal::KILL) {
            Ok(()) => CRASHED.write_answer("done", &ended, &requester, &source),
            Err(err) => {
                let mut lines = vec![(
                    config::field!(CRASHED, "reason"),
                    format!("sending SIGKILL failed: {err}"),
                )];
                lines.extend(ended.iter().cloned());
                CRASHED.write_answer("failed", &lines, &requester, &source)
            }
        };
        println!(
            "crash: {requester} asked to end {program}, pid {pid}: {}",
            result.text().replace('\n', ", ")
        );
        writer.update(&key, answered.version, result)?;
    }
}

/// The process of the program init publishes as `program`, while it runs.
fn running(store: &mut Client, program: &str) -> Result<u32, String> {
    let record = store
        .get(&Key::new(PROGRAMS.0, PROGRAMS.1, program))
        .map_err(|err| err.to_string())?
        .ok_or_else(|| format!("init runs no program {program}"))?;
    store::Read::of(&record.spec)
        .get("pid")
        .and_then(|pid| pid.parse().ok())
        .ok_or_else(|| format!("{program} isn't running"))
}
