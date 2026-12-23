// SPDX-License-Identifier: MPL-2.0

//! Keeping the screens live: one watch of the whole store of the node in
//! view, as `ouro` watches, on a thread of its own. Each change goes to the
//! screens as an event naming the type that changed, and they read again
//! what they show of it. A watch that breaks is opened again, and the
//! screens are told, so nothing stale passes for live.
//!
//! Events invalidate what the screens read. Only the authenticated
//! reader on the node can select the links visible for the next page.

use std::{
    collections::BTreeSet,
    io,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use serde::Serialize;
use store::Event;
use tauri::{AppHandle, Emitter, State};

use crate::read::connect_for;

/// How long connecting may take.
const CONNECT: Duration = Duration::from_secs(30);
/// How often the watch looks up from waiting: to hand on what it heard, and
/// to see whether it was ended. A busy node changes many times a second;
/// the screens hear its changes together, at most this often.
const LOOK: Duration = Duration::from_millis(500);
/// How long to wait before opening a broken watch again.
const AGAIN: Duration = Duration::from_secs(3);
/// How long the opening snapshot may take to come, in parts: the whole
/// store. Waiting less would lose the parts read so far.
const SNAPSHOT: Duration = Duration::from_secs(60);

/// Only the current subscription may announce changes.
#[derive(Default)]
pub struct Watching {
    now: Mutex<Option<Arc<AtomicBool>>>,
}

/// What changed since the last hand-off: each type a record changed in,
/// `condition` for a namespace's condition, or `*` after the watch was
/// opened again, when anything may have changed unseen.
#[derive(Clone, Serialize)]
struct Changed {
    node: String,
    types: Vec<String>,
}

/// Whether the watch is live, and why not.
#[derive(Clone, Serialize)]
struct Live {
    node: String,
    live: bool,
    reason: Option<String>,
}

/// Watches `node`'s store, ending the watch before it.
#[tauri::command]
pub fn watch(app: AppHandle, watching: State<'_, Watching>, node: String) {
    let ended = Arc::new(AtomicBool::new(false));
    if let Some(before) = watching
        .now
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .replace(ended.clone())
    {
        before.store(true, Ordering::Relaxed);
    }
    thread::spawn(move || {
        let mut first = true;
        while !ended.load(Ordering::Relaxed) {
            let why = follow(&app, &node, &ended, first);
            first = false;
            if ended.load(Ordering::Relaxed) {
                break;
            }
            let _ = app.emit(
                "store-live",
                Live {
                    node: node.clone(),
                    live: false,
                    reason: Some(why),
                },
            );
            thread::sleep(AGAIN);
        }
    });
}

/// Report why the stream closed so a new connection can replace it.
fn follow(app: &AppHandle, node: &str, ended: &AtomicBool, first: bool) -> String {
    let mut watch = match connect_for(node, CONNECT)
        .and_then(|client| client.watch_all().map_err(|err| err.to_string()))
    {
        Ok(watch) => watch,
        Err(why) => return why,
    };
    watch.set_timeout(Some(SNAPSHOT));
    let mut heard: BTreeSet<String> = BTreeSet::new();
    let mut handed = Instant::now();
    while !ended.load(Ordering::Relaxed) {
        let event = watch.next_event();
        if ended.load(Ordering::Relaxed) {
            break;
        }
        match event {
            Ok(Event::Snapshot(_)) => {
                // Waiting inside the watch keeps its connection answering the api's pings.
                watch.set_timeout(Some(LOOK));
                let _ = app.emit(
                    "store-live",
                    Live {
                        node: node.to_owned(),
                        live: true,
                        reason: None,
                    },
                );
                // Opened again: what changed meanwhile wasn't heard.
                if !first {
                    heard.insert("*".to_owned());
                }
            }
            Ok(Event::Created(record) | Event::Updated(record) | Event::Deleted(record)) => {
                heard.insert(record.key.r#type.clone());
            }
            Ok(Event::Condition(_) | Event::Cleared(_)) => {
                heard.insert("condition".to_owned());
            }
            Err(err) if err.kind() == io::ErrorKind::TimedOut => {}
            Err(err) => return err.to_string(),
        }
        if !heard.is_empty() && handed.elapsed() >= LOOK {
            let types = std::mem::take(&mut heard).into_iter().collect();
            let _ = app.emit(
                "store-changed",
                Changed {
                    node: node.to_owned(),
                    types,
                },
            );
            handed = Instant::now();
        }
    }
    String::new()
}
