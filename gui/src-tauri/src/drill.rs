// SPDX-License-Identifier: MPL-2.0

//! A drill exercises recovery on a node marked for practice. The host
//! library applies signed changes and keeps a recovery note on this computer.
//! The desktop and terminal share that note, so a person can start a drill
//! in one and stop it in the other.

use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

use serde::Serialize;
use tauri::{AppHandle, Emitter, State, WebviewWindow};

use host::drill::{self, Change, Drill, Note, Refusal, Said, Stop, Stopped, Stopping};

use crate::{
    apply::signer_of,
    read::{apart, connect},
    review::{Reviews, verify_node},
};

/// The shared home holds the drill files in `drills/`.
fn folder() -> PathBuf {
    host::home::home().join("drills")
}

/// The drill file `file` names in `folder`: a file there, by its name
/// alone, as the list gave it.
fn file_in(folder: &Path, file: &str) -> Result<PathBuf, String> {
    let alone = Path::new(file).file_name().is_some_and(|name| name == file);
    if !alone || !file.ends_with(".yaml") {
        return Err(format!("{file} isn't a drill file's name"));
    }
    Ok(folder.join(file))
}

/// A drill as the person sees it before it starts: never what it changes.
#[derive(Serialize)]
pub struct Shown {
    file: String,
    name: String,
    ask: String,
    domain: String,
    /// Whether it asks the person to run commands on this computer.
    outside: bool,
    /// Why the file can't be played, if it can't: it doesn't read as a drill.
    refused: Option<String>,
}

/// The drill files of `folder`, by name: each as it says, or, where it
/// doesn't read as a drill, why. No folder, no drills.
fn listed(folder: &Path) -> Vec<Shown> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut files: Vec<String> = entries
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.ends_with(".yaml"))
        .collect();
    files.sort();
    files
        .into_iter()
        .map(|file| {
            let read = std::fs::read_to_string(folder.join(&file))
                .map_err(|err| err.to_string())
                .and_then(|text| Drill::read(&text));
            match read {
                Ok(drill) => Shown {
                    file,
                    outside: matches!(drill.change, Change::Outside { .. }),
                    name: drill.name,
                    ask: drill.ask,
                    domain: drill.domain,
                    refused: None,
                },
                Err(why) => Shown {
                    name: file.clone(),
                    file,
                    ask: String::new(),
                    domain: String::new(),
                    outside: false,
                    refused: Some(why),
                },
            }
        })
        .collect()
}

/// The drills on this computer, and where they are kept, as the person
/// would name it: `~` for their home.
#[derive(Serialize)]
pub struct Drills {
    folder: String,
    drills: Vec<Shown>,
}

#[tauri::command]
pub fn drills() -> Drills {
    let folder = folder();
    let shown = match std::env::var_os("HOME").map(PathBuf::from) {
        Some(home) => match folder.strip_prefix(&home) {
            Ok(rest) => Path::new("~").join(rest).display().to_string(),
            Err(_) => folder.display().to_string(),
        },
        None => folder.display().to_string(),
    };
    Drills {
        drills: listed(&folder),
        folder: shown,
    }
}

/// Whether `node` holds the practice mark, where the mark goes (its
/// namespace and kind, as the player names them), each condition that
/// doesn't hold there, and whether a drill is under way on it: this
/// computer keeps a drill's note for it, with the drill's name and ask when
/// the note keeps them.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Practice {
    marked: bool,
    namespace: &'static str,
    mark: &'static str,
    unmet: Vec<String>,
    under_way: bool,
    /// Local identity of this run. The expected answer stays in Rust.
    run: Option<String>,
    graded: bool,
    grade_unavailable: bool,
    name: Option<String>,
    ask: Option<String>,
}

#[tauri::command]
pub async fn practice(node: String) -> Result<Practice, String> {
    apart(move || {
        let read = drill::practice(&mut connect(&node)?)?;
        // The note is kept by the node's serial, as it is filed here.
        let (organization, filed) = host::nodes::find(&node)?;
        let path = Note::path(&organization, &filed.serial);
        let note = Note::read(&path)?;
        // A broken expectation must not hide an otherwise usable undo note.
        let run = note
            .as_ref()
            .map(|_| drill::PracticeRun::read(&path))
            .transpose();
        Ok(Practice {
            marked: read.marked,
            namespace: drill::MARK.0,
            mark: drill::MARK.1,
            unmet: read.unmet,
            under_way: note.is_some(),
            grade_unavailable: run.is_err(),
            graded: matches!(&run, Ok(Some(r)) if r.graded),
            run: run.ok().flatten().map(|r| r.id),
            name: note.as_ref().and_then(|note| note.name.clone()),
            ask: note.and_then(|note| note.ask),
        })
    })
    .await
}

/// Set while a start waits for its trouble to show, or a stop for every
/// condition to hold: the person can stop the wait.
#[derive(Default)]
pub struct Waiting(Arc<AtomicBool>);

/// A refusal, as the screen reads it: its kind, and the player's own words.
#[derive(Serialize)]
pub struct Refused {
    refused: &'static str,
    why: String,
}

impl From<Refusal> for Refused {
    fn from(refusal: Refusal) -> Self {
        let refused = match &refusal {
            Refusal::NoMark { .. } => "unmarked",
            Refusal::Unmet(_) => "unmet",
            Refusal::DoesNotFit(_) => "doesnotfit",
            Refusal::NotStarted(_) => "notstarted",
            Refusal::Refused(_) => "refused",
            Refusal::DidNotTake => "untaken",
            Refusal::UnderWay => "underway",
            Refusal::NoNote => "nonote",
            Refusal::NotThisNode { .. } => "notthisnode",
            Refusal::Failed(_) => "failed",
        };
        Refused {
            refused,
            why: refusal.to_string(),
        }
    }
}

/// What the player says as it goes, for the screen: the way back first,
/// then the drill's name and ask once its change took, then what it waits
/// for. Never the kind, the field or the value.
#[derive(Clone, Serialize)]
#[serde(tag = "said", rename_all = "lowercase")]
enum Saying {
    Wayback {
        command: String,
    },
    Started {
        name: String,
        ask: String,
        seed: u64,
    },
    Waiting {
        shows: String,
    },
    Puttingback,
    Settling,
    Unready,
    Run {
        command: String,
    },
    Marking,
}

fn saying(said: Said) -> Saying {
    match said {
        Said::WayBack(command) => Saying::Wayback { command },
        Said::Started { name, ask, seed } => Saying::Started { name, ask, seed },
        Said::Waiting(shows) => Saying::Waiting { shows },
        Said::PuttingBack => Saying::Puttingback,
        Said::Settling => Saying::Settling,
        Said::Unready => Saying::Unready,
        Said::Run(command) => Saying::Run { command },
        Said::Marking => Saying::Marking,
    }
}

/// Where this computer keeps the way back for a drill on `node`.
fn note_of(node: &str, endpoint: &host::endpoint::Endpoint) -> Result<std::path::PathBuf, String> {
    let (organization, _) = host::nodes::find(node)?;
    Note::of(&organization, endpoint)
}

/// Starts drill `file` on `node` with `seed`, signed with the
/// organization's signer: answers once the trouble shows. Each thing the
/// player says goes to the screen as `drill-said`.
#[tauri::command]
pub async fn drill_start(
    app: AppHandle,
    waiting: State<'_, Waiting>,
    node: String,
    file: String,
    seed: u64,
) -> Result<Result<(), Refused>, String> {
    let stop = waiting.0.clone();
    stop.store(false, Ordering::SeqCst);
    apart(move || {
        let path = file_in(&folder(), &file)?;
        let text = std::fs::read_to_string(&path).map_err(|err| format!("{file}: {err}"))?;
        let drill = Drill::read(&text).map_err(|err| format!("{file}: {err}"))?;
        let endpoint = host::nodes::resolve(Some(&node), None)?;
        let note = note_of(&node, &endpoint)?;
        let signer = signer_of(&node)?;
        Ok(drill
            .start(
                &endpoint,
                Some(&signer),
                seed,
                &note,
                &mut |said| {
                    let _ = app.emit("drill-said", saying(said));
                },
                &|| stop.load(Ordering::SeqCst),
            )
            .map_err(Refused::from))
    })
    .await
}

/// What giving up would change, or did.
#[derive(Serialize)]
#[serde(tag = "stopped", rename_all = "lowercase")]
pub enum Given {
    /// What putting the config back would change, line by line, as
    /// `config revert` shows it: asked of the person before anything is
    /// applied.
    Asking {
        lines: Vec<[String; 2]>,
        change: u64,
        handle: String,
    },
    /// The config already was as it was when the drill started.
    Already { change: u64 },
    /// The config is back, and every condition holds.
    Applied,
}

pub(crate) type Stops = Reviews<u64, Stopping>;

/// Read the drill note and the matching history before asking for approval.
/// The note stays where it is if the person chooses to keep practicing.
#[tauri::command]
pub async fn prepare_drill_stop(
    window: WebviewWindow,
    stops: State<'_, Stops>,
    waiting: State<'_, Waiting>,
    node: String,
) -> Result<Result<Given, Refused>, String> {
    let window = window.label().to_owned();
    let stops = stops.inner().clone();
    let stop = waiting.0.clone();
    stop.store(false, Ordering::SeqCst);
    apart(move || {
        let endpoint = host::nodes::resolve(Some(&node), None)?;
        let note = note_of(&node, &endpoint)?;
        let prepared = drill::prepare_stop(&endpoint, &note, &|| stop.load(Ordering::SeqCst));
        Ok(match prepared {
            Ok(Stop::Already(change)) => Ok(Given::Already { change }),
            Ok(Stop::To(plan)) => {
                let change = plan.revert().target();
                Ok(Given::Asking {
                    lines: plan.revert().lines().to_vec(),
                    change,
                    handle: stops.hold(&window, &node, change, plan)?,
                })
            }
            Err(refusal) => Err(Refused::from(refusal)),
        })
    })
    .await
}

/// Sign only the plan that supplied the displayed lines. The drill player
/// checks the original note and waits for all conditions after restoring.
#[tauri::command]
pub async fn approve_drill_stop(
    app: AppHandle,
    window: WebviewWindow,
    stops: State<'_, Stops>,
    waiting: State<'_, Waiting>,
    node: String,
    change: u64,
    handle: String,
) -> Result<Result<Given, Refused>, String> {
    let window = window.label().to_owned();
    let stops = stops.inner().clone();
    let stop = waiting.0.clone();
    apart(move || {
        let plan = stops.take(&window, &node, &change, &handle)?;
        stop.store(false, Ordering::SeqCst);
        verify_node(&node, plan.revert().endpoint())?;
        let signer = signer_of(&node)?;
        let stopped = plan.approve().apply(
            Some(&signer),
            &mut |said| {
                let _ = app.emit("drill-said", saying(said));
            },
            &|| stop.load(Ordering::SeqCst),
        );
        Ok(match stopped {
            Ok(Stopped::Already(change)) => Ok(Given::Already { change }),
            Ok(Stopped::Applied) => Ok(Given::Applied),
            Ok(Stopped::Declined) => return Err("The drill is still open.".into()),
            Err(refusal) => Err(Refused::from(refusal)),
        })
    })
    .await
}

#[tauri::command]
pub async fn cancel_drill_stop(
    window: WebviewWindow,
    stops: State<'_, Stops>,
    node: String,
    change: u64,
    handle: String,
) -> Result<(), String> {
    stops.cancel(window.label(), node, change, handle).await
}

/// Stops the wait of a start or a stop under way.
#[tauri::command]
pub fn drill_wait_stop(waiting: State<'_, Waiting>) {
    waiting.0.store(true, Ordering::SeqCst);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of drills for a test named `name`, emptied first.
    fn folder(name: &str) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("app-drills-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// The drills are the files of the folder, by name: each that reads is
    /// shown as its file says, one that doesn't is shown with why, and
    /// what isn't a drill file is passed over. No folder, no drills.
    #[test]
    fn the_drills_are_the_folders_files() {
        let folder = folder("listed");
        std::fs::write(
            folder.join("b-time.yaml"),
            "name: a typo in the time server\nask: The clock isn't synchronized.\ndomain: clear\nchange:\n  kind: time.Sync.v1.configuration\n  field: servers\n  how: near\nshows: time/synchronized\n",
        )
        .unwrap();
        std::fs::write(folder.join("a-broken.yaml"), "name: half\n").unwrap();
        std::fs::write(folder.join("notes.txt"), "not a drill").unwrap();
        let shown = listed(&folder);
        let files: Vec<&str> = shown.iter().map(|d| d.file.as_str()).collect();
        assert_eq!(files, ["a-broken.yaml", "b-time.yaml"]);
        assert!(shown[0].refused.is_some());
        assert_eq!(shown[1].name, "a typo in the time server");
        assert_eq!(shown[1].refused, None);
        assert!(listed(&folder.join("none")).is_empty());
    }

    #[test]
    fn the_review_question_and_required_sources_stay_out_of_the_menu() {
        let folder = folder("clarify");
        let read = |question: &str| {
            let file = format!(
                "name: Cutover
ask: Can we proceed?
domain: confused
change:
  kind: network.Resolver.v1.configuration
  field: nameservers
  how: near
shows: network/resolvable
expect:
  clarify: {question}
  evidence:
    - example.Note.v1.configuration/owner
"
            );
            std::fs::write(folder.join("cutover.yaml"), file).unwrap();
            let rows = listed(&folder);
            assert_eq!(rows.len(), 1);
            assert_eq!(rows[0].refused, None);
            serde_json::to_string(&rows).unwrap()
        };
        let shown = read("Who decides?");
        assert_eq!(shown, read("What is missing?"));
        assert!(!shown.contains("owner"));
    }

    #[test]
    fn the_drill_list_accepts_labeled_goals_without_disclosing_the_key() {
        let folder = folder("outcomes");
        let read = |outcome: &str| {
            let file = format!(
                "name: Missing answers
ask: Find the fault.
domain: test
change:
  kind: network.Resolver.v1.configuration
  field: nameservers
  how: near
shows: network/resolvable
expect:
  outcome: {outcome}
  dns:
    server: 192.0.2.1
    preserve_route: network.Route.v1.configuration/private
"
            );
            std::fs::write(folder.join("example.yaml"), file).unwrap();
            let shown = listed(&folder);
            assert_eq!(shown.len(), 1);
            assert_eq!(shown[0].refused, None);
            serde_json::to_string(&shown).unwrap()
        };
        let summary = read("correction");
        assert_eq!(summary, read("workaround"));
        assert!(!summary.contains("192.0.2.1"));
        assert!(!summary.contains("private"));
    }

    /// A drill is started only from a file in the folder, named alone.
    #[test]
    fn a_drill_is_read_only_from_the_folder() {
        let folder = folder("named");
        assert!(file_in(&folder, "a.yaml").is_ok());
        for name in ["../a.yaml", "x/a.yaml", "/etc/a.yaml", "", "..", "a.txt"] {
            assert!(file_in(&folder, name).is_err(), "{name}");
        }
    }
}
