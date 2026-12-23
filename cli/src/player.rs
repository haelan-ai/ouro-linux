// SPDX-License-Identifier: MPL-2.0

//! `cli drill start FILE` and `cli drill stop`, at a terminal: what the drill
//! player says and asks. The player itself is the library's
//! (`host::drill`), which the app calls too; the way back is `config
//! revert`'s, its table and its question included (`diff::revert`).

use std::path::{Path, PathBuf};

use host::drill::{self, Drill, Note, Refusal, Said, Stopped};

use crate::{diff, endpoint::Endpoint, terminal::Interrupt};

/// Where this computer keeps the note of a drill on the node at
/// `endpoint`: beside the node's file in the organization in use, by the
/// serial of the certificate it answers with.
fn note(endpoint: &Endpoint) -> Result<PathBuf, String> {
    let organization = host::home::organization()
        .ok_or("a drill keeps its way back in the organization's folder, and none is in use")?;
    Note::of(&organization, endpoint)
}

/// Says each thing the player says, as a person reads it.
fn say(said: Said) {
    match said {
        Said::WayBack(command) => println!("the way back, if this stops halfway: {command}"),
        Said::Started { name, ask, seed } => {
            println!("drill: {name}\n{ask}\nseed: {seed}");
        }
        Said::Waiting(shows) => {
            println!("waiting until {shows} stops holding (Ctrl-C puts the config back)")
        }
        Said::PuttingBack => println!("putting the config back as it was when the drill started"),
        // Said once stop's change took.
        Said::Settling => {
            print!("{}", diff::APPLIED);
            println!("waiting until every condition holds");
        }
        Said::Unready => println!(
            "waiting until a condition stops holding, as the node misses what the drill needs from outside it; if it never does, stop anything already running for this drill (Ctrl-C puts the config back)"
        ),
        Said::Run(command) => {
            println!(
                "run this on this computer, in place of anything running for this drill:\n  {command}"
            )
        }
        Said::Marking => println!(
            "waiting until every condition holds and the node marks its config good (Ctrl-C puts the config back)"
        ),
    }
}

/// `cli drill start FILE`: starts the drill `file` describes on the node,
/// with `seed`, or one it picks and says.
pub fn start(
    endpoint: &Endpoint,
    signer: Option<&platform::pki::Credentials>,
    file: &Path,
    seed: Option<u64>,
) -> Result<(), String> {
    let text = std::fs::read_to_string(file).map_err(|err| format!("{}: {err}", file.display()))?;
    let drill = Drill::read(&text).map_err(|err| format!("{}: {err}", file.display()))?;
    let note = note(endpoint)?;
    let interrupt = Interrupt::catch();
    drill
        .start(
            endpoint,
            signer,
            seed.unwrap_or_else(drill::seed),
            &note,
            &mut say,
            &|| interrupt.as_ref().is_some_and(Interrupt::pressed),
        )
        .map_err(|refusal: Refusal| refusal.to_string())?;
    println!("the drill took: find it, and fix it with an ordinary change");
    Ok(())
}

/// `cli drill stop`: puts the config back as it was when the drill
/// started, as `config revert` does, its table and question included,
/// asking unless `yes`, then waits until every condition holds.
pub fn stop(
    endpoint: &Endpoint,
    signer: Option<&platform::pki::Credentials>,
    yes: bool,
) -> Result<(), String> {
    let note = note(endpoint)?;
    // Ctrl-C is read as a key only once the question is answered, since
    // the question reads the terminal too: from the first look at the
    // conditions on.
    let interrupt = std::cell::OnceCell::new();
    let (mut out, mut err, mut input) = (
        std::io::stdout(),
        std::io::stderr(),
        std::io::stdin().lock(),
    );
    let stopped = drill::stop(
        endpoint,
        signer,
        &note,
        &mut |revert| diff::confirm(revert, yes, (&mut out, &mut err, &mut input)),
        &mut say,
        &|| {
            interrupt
                .get_or_init(Interrupt::catch)
                .as_ref()
                .is_some_and(Interrupt::pressed)
        },
    );
    match stopped {
        Ok(Stopped::Already(after)) => print!("{}", diff::already(after)),
        Ok(Stopped::Declined | Stopped::Applied) => {}
        Err(Refusal::Refused(why)) => return Err(diff::refused(&why, signer.is_some())),
        Err(refusal) => return Err(refusal.to_string()),
    }
    Ok(())
}
