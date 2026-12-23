// SPDX-License-Identifier: MPL-2.0

//! `cli console`: the store as live tables, one level at a time, as the
//! `view` library draws them and the node's own console shares, with
//! what cli adds: editing and applying config, the guided fix, power,
//! and the trust badge and boot chain, each needing the person's
//! credentials.
//!
//! One loop owns the screen. Three threads feed it messages: one reads
//! keys, one follows the store's watch, and a timer ticks so lit rows go
//! dark and a resized window is redrawn.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    io::{self, ErrorKind},
    iter,
    sync::{
        Arc,
        mpsc::{self, Sender},
    },
    thread,
    time::{Duration, Instant},
};

use config::yaml::Value;
use protocol::client::watch::Observe;
use store::{Collection, Event, Key, Verdict};

use platform::screen::{Style, spread};
use view::{LABEL, Origin, Tab};
pub use view::{Level, desired};
use wizard::{Wizard, kind};

use crate::{
    endpoint::Endpoint,
    terminal::{self, Line, Terminal, fit},
    trust::{self, Badge},
};

/// How often the timer ticks.
const TICK: Duration = Duration::from_millis(250);
/// The wait before watching again after a watch ends. It doubles with each
/// failure in a row, up to `RETRY_DELAY_MAX`, as in the controller runtime.
const RETRY_DELAY: Duration = Duration::from_millis(100);
const RETRY_DELAY_MAX: Duration = Duration::from_secs(5);
/// How long to wait for a watch's snapshot. QEMU accepts a forwarded
/// connection before the machine is listening, and such a connection never
/// answers. Once the snapshot arrives, a quiet watch is just quiet.
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(2);
/// How long to wait for an apply's verdicts.
const APPLY_TIMEOUT: Duration = Duration::from_secs(15);

/// What the screen loop is told.
enum Message {
    Keys(Vec<terminal::Key>),
    Event(Event),
    Connection(Connection),
    /// How an apply of the edited document went.
    Applied(Edit, Result<(bool, Vec<Verdict>), String>),
    /// How asking the node to reboot or shut down went.
    Asked(Ask, Result<(), String>),
    /// What the node attested, verified, or why it didn't verify.
    Attested(Arc<()>, Result<platform::attest::Verified, String>),
    /// A line a program on the node logged, or the kernel.
    Log(platform::journal::Entry),
    Tick,
}

/// The state of the connection to the store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Connection {
    Connecting,
    Connected,
    /// The watch ended or never began, for this reason.
    Reconnecting(String),
}

/// Shows the store at `endpoint`, starting at `level`, until the user quits.
pub fn run(endpoint: &Endpoint, level: Option<Level>) -> io::Result<()> {
    let mut terminal = Terminal::open()?;
    let (messages, inbox) = mpsc::channel();

    let mut input = terminal.input()?;
    let keys = messages.clone();
    thread::spawn(move || {
        while let Ok(read) = input.read() {
            if keys.send(Message::Keys(read)).is_err() {
                break;
            }
        }
    });

    let applies = messages.clone();
    let messages_for_trust = messages.clone();
    let events = messages.clone();
    let watched = endpoint.clone();
    let logged = messages.clone();
    thread::spawn(move || watch(&watched, &events));
    let followed = endpoint.clone();
    thread::spawn(move || follow_logs(&followed, &logged));

    thread::spawn(move || {
        while messages.send(Message::Tick).is_ok() {
            thread::sleep(TICK);
        }
    });

    // A place named opens Records there; otherwise the console opens on
    // the node, as the node's own does.
    let mut console = Console::at(endpoint.clone(), level.clone().unwrap_or(Level::Store));
    if level.is_none() {
        console.tab = Tab::Node;
    }
    console.access = endpoint.access();
    let mut size = terminal.size()?;
    loop {
        let (columns, rows) = size;
        terminal.draw(&console.render(columns, rows, Instant::now()), columns)?;

        // Take everything waiting before drawing again, so a burst of
        // changes is one redraw.
        let first = inbox
            .recv()
            .map_err(|_| io::Error::other("every feed ended"))?;
        for message in iter::once(first).chain(inbox.try_iter()) {
            match message {
                Message::Keys(keys) => {
                    // Half the window, for Ctrl-d and Ctrl-u.
                    let half = (size.1 / 2).max(1);
                    for key in keys {
                        match console.press(key, half) {
                            Action::None => {}
                            Action::Quit => return Ok(()),
                            Action::Edit => edit(&mut terminal, &mut console, endpoint, &applies)?,
                            Action::Ask(power) => ask(&mut console, endpoint, power, &applies),
                            Action::Apply(edit, documents) => {
                                start_apply(&mut console, endpoint, &applies, edit, documents)
                            }
                            Action::Step => step_in_full(&mut terminal, &mut console),
                            // What the console holds of the node.
                            Action::Capture(path) => {
                                console.status = Some(match keep(&path, &console.capture()) {
                                    Ok(()) => {
                                        format!("captured what it last said in {}", path.display())
                                    }
                                    Err(err) => format!("capturing failed: {err}"),
                                });
                            }
                            Action::Fix(namespace) => match load(endpoint, Some(&namespace)) {
                                Ok(config) => console.fix(&namespace, config),
                                Err(err) => {
                                    console.status =
                                        Some(format!("loading {namespace} config failed: {err}"))
                                }
                            },
                        }
                    }
                }
                Message::Event(event) => {
                    let was = console.connection == Connection::Connected;
                    console.apply(event, Instant::now());
                    // Each time the node is reached, it attests again: it
                    // may have rebooted into something else.
                    if !was && console.connection == Connection::Connected {
                        let question = console.ask_for_quote();
                        let attested = messages_for_trust.clone();
                        let endpoint = endpoint.clone();
                        thread::spawn(move || {
                            let _ = attested
                                .send(Message::Attested(question, trust::attest(&endpoint)));
                        });
                    }
                }
                Message::Log(entry) => console.log(entry),
                Message::Attested(question, result) => console.attested(&question, result),
                Message::Connection(connection) => console.connected(connection, Instant::now()),
                Message::Applied(done, result) => {
                    console.applied(done, result);
                    // A refused edit opens again where it was made.
                    if let Some(level) = console.reopen.take() {
                        console.level = level;
                        edit(&mut terminal, &mut console, endpoint, &applies)?;
                    }
                }
                Message::Asked(power, result) => {
                    console.status = Some(match (result, power) {
                        (Ok(()), Ask::Purge) => {
                            "purged: the cached files are off the models partition".to_owned()
                        }
                        (Ok(()), _) => format!("{} asked; the node is going down", power.noun()),
                        (Err(why), _) => format!("{} failed: {why}", power.noun()),
                    });
                }
                Message::Tick => size = terminal.size()?,
            }
        }
    }
}

/// Opens config in the person's editor, and applies what they save, on
/// another thread so the screen stays live. At the top it is the whole
/// node's config, in a namespace the namespace's, and in a kind only that
/// kind's documents, or a starter document when it has none.
fn edit(
    terminal: &mut Terminal,
    console: &mut Console,
    endpoint: &Endpoint,
    applies: &Sender<Message>,
) -> io::Result<()> {
    // What another record controls is edited there: the config the
    // selected record comes from opens, with a note saying why.
    match console.controller() {
        Some(Ok(controlled)) => {
            return edit_controller(terminal, console, endpoint, applies, controlled);
        }
        Some(Err(why)) => {
            console.status = Some(why);
            return Ok(());
        }
        None => {}
    }
    if let Err(why) = console.editable() {
        console.status = Some(why);
        return Ok(());
    }
    let mut edit = Edit {
        level: console.level.clone(),
        text: String::new(),
        others: String::new(),
        base: None,
    };
    let namespace = match &edit.level {
        Level::Store => None,
        Level::Namespace(namespace) => Some(namespace.as_str()),
        Level::Type(records) | Level::Record(records, _) => Some(records.namespace()),
    };
    // The active config is loaded even for a draft: an apply replaces the
    // namespace's whole config, so the rest of it goes along unchanged.
    let config = match load(endpoint, namespace) {
        Ok(config) => config,
        Err(err) => {
            console.status = Some(format!("loading {} failed: {err}", edit.name()));
            return Ok(());
        }
    };
    edit.base = Some(Read {
        namespace: namespace.map(str::to_owned),
        text: config.clone(),
    });
    let active = match &edit.level {
        Level::Record(records, id) => match split_one(&config, &records.r#type, id) {
            Ok((one, others)) => {
                edit.others = others;
                one
            }
            Err(why) => {
                console.status = Some(format!("reading {} failed: {why}", edit.name()));
                return Ok(());
            }
        },
        Level::Type(records) => match split(&config, &records.r#type) {
            Ok((kind, others)) => {
                edit.others = others;
                kind
            }
            Err(why) => {
                console.status = Some(format!("reading {} failed: {why}", edit.name()));
                return Ok(());
            }
        },
        _ => config,
    };
    let before = active.clone();
    let drafted = console.draft(&edit.level).is_some();
    edit.text = match (console.draft(&edit.level), &edit.level) {
        (Some(draft), _) => draft.to_owned(),
        (None, Level::Type(records) | Level::Record(records, _)) if active.trim().is_empty() => {
            console.template(records)
        }
        (None, _) if active.trim().is_empty() => {
            console.status = Some(format!("{} is empty", edit.name()));
            return Ok(());
        }
        (None, _) => console.with_options(&active),
    };

    let file = match &edit.level {
        Level::Store => "node.yaml".to_owned(),
        Level::Namespace(namespace) => format!("{namespace}.yaml"),
        Level::Type(records) => format!("{}.yaml", records.r#type),
        Level::Record(records, id) => format!("{}-{id}.yaml", records.r#type),
    };
    let edited = match terminal.edit(&edit.text, &file) {
        Ok(edited) => edited,
        Err(err) => {
            console.status = Some(format!("editing failed: {err}"));
            return Ok(());
        }
    };
    let kept = console.kept.contains(&edit.level);
    if edited == edit.text && !kept {
        // Leaving a refused edit as it was abandons it.
        console.status = Some(if drafted {
            console.drafts.remove(&edit.level);
            "edit abandoned; nothing applied".to_owned()
        } else {
            "no change".to_owned()
        });
        return Ok(());
    }
    edit.text = edited;
    let documents = edit.documents();
    if is_empty(&documents) {
        console.status = Some("nothing to apply".to_owned());
        return Ok(());
    }
    submit(console, endpoint, applies, edit, documents, &before);
    Ok(())
}

/// Applies an edit, unless it changes config that other things come from:
/// then the person is told what else changes, and asked first.
fn submit(
    console: &mut Console,
    endpoint: &Endpoint,
    applies: &Sender<Message>,
    edit: Edit,
    documents: String,
    before: &str,
) {
    let changed = changed(before, &edit.text);
    let affected = console.affected(&changed);
    // An edit that already chose to keep what it affects isn't asked again.
    let kept = console.kept.remove(&edit.level);
    console.asked_before = before.to_owned();
    if affected.is_empty() || kept {
        start_apply(console, endpoint, applies, edit, documents);
    } else {
        console.ask_apply(edit, documents, &changed);
    }
}

/// Sends `documents` on another thread, and tells the screen loop how it
/// went.
fn start_apply(
    console: &mut Console,
    endpoint: &Endpoint,
    applies: &Sender<Message>,
    edit: Edit,
    documents: String,
) {
    console.status = Some(format!("applying {}…", edit.name()));
    let applies = applies.clone();
    let endpoint = endpoint.clone();
    thread::spawn(move || {
        let result =
            apply(&endpoint, &documents, edit.base.as_ref()).map_err(|err| err.to_string());
        let _ = applies.send(Message::Applied(edit, result));
    });
}

/// What an edit changes, one line per document: its kind and name, then
/// each field that differs, as `dhcp: true → false`.
fn describe(before: &str, after: &str) -> Vec<String> {
    let read = |text: &str| -> BTreeMap<String, Vec<(String, String)>> {
        config::parse(text)
            .unwrap_or_default()
            .into_iter()
            .map(|document| {
                let fields = match &document.spec {
                    Value::Map(fields) => fields
                        .iter()
                        .map(|(key, value)| {
                            let value = config::yaml::render(value).trim().to_owned();
                            (key.clone(), value)
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                let name = format!("{} {}", document.kind, document.record_id());
                (name, fields)
            })
            .collect()
    };
    let (before, after) = (read(before), read(after));
    after
        .iter()
        .filter_map(|(name, fields)| {
            let old = before.get(name);
            let mut differ: Vec<String> = fields
                .iter()
                .filter_map(|(key, value)| {
                    let was = old?.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
                    (was != Some(value.as_str()))
                        .then(|| format!("{key}: {} → {value}", was.unwrap_or("unset")))
                })
                .collect();
            if let Some(old) = old {
                differ.extend(
                    old.iter()
                        .filter(|(key, _)| !fields.iter().any(|(k, _)| k == key))
                        .map(|(key, value)| format!("{key}: {value} → unset")),
                );
            }
            match (old, differ.is_empty()) {
                (Some(_), true) => None,
                (None, _) => Some(format!("{name}   added")),
                (Some(_), false) => Some(format!("{name}   {}", differ.join(", "))),
            }
        })
        .collect()
}

/// The config documents an edit changes, adds or removes, by the desired
/// record each one is.
fn changed(before: &str, after: &str) -> Vec<Key> {
    let read = |text: &str| -> BTreeMap<Key, String> {
        config::parse(text)
            .unwrap_or_default()
            .iter()
            .map(|document| {
                let key = Key::new(
                    &document.namespace,
                    &document.r#type(),
                    document.record_id(),
                );
                (key, document.to_string())
            })
            .collect()
    };
    let (before, after) = (read(before), read(after));
    let keys: BTreeSet<&Key> = before.keys().chain(after.keys()).collect();
    keys.into_iter()
        .filter(|key| before.get(*key) != after.get(*key))
        .cloned()
        .collect()
}

/// Opens the config document that controls the selected record, with
/// `controlled.note` above it, and applies it with the rest of its
/// namespace's config.
fn edit_controller(
    terminal: &mut Terminal,
    console: &mut Console,
    endpoint: &Endpoint,
    applies: &Sender<Message>,
    controlled: Controlled,
) -> io::Result<()> {
    let key = &controlled.controller;
    let config = match load(endpoint, Some(key.namespace())) {
        Ok(config) => config,
        Err(err) => {
            console.status = Some(format!("loading {} config failed: {err}", key.namespace()));
            return Ok(());
        }
    };
    let (document, others) = match split_one(&config, &key.r#type, &key.id) {
        Ok((document, _)) if document.trim().is_empty() => {
            console.status = Some(format!("no config document for {}", controlled.name));
            return Ok(());
        }
        Ok(split) => split,
        Err(why) => {
            console.status = Some(format!("reading {} config failed: {why}", key.namespace()));
            return Ok(());
        }
    };
    let text = console.with_options(&document);
    let edited = match terminal.edit(&text, &format!("{}.yaml", key.r#type)) {
        Ok(edited) => edited,
        Err(err) => {
            console.status = Some(format!("editing failed: {err}"));
            return Ok(());
        }
    };
    if edited == text {
        console.status = Some("no change".to_owned());
        return Ok(());
    }
    let edit = Edit {
        level: Level::Type(key.collection()),
        text: edited,
        others,
        base: Some(Read {
            namespace: Some(key.namespace().to_owned()),
            text: config.clone(),
        }),
    };
    let documents = edit.documents();
    submit(console, endpoint, applies, edit, documents, &document);
    Ok(())
}

/// Splits a namespace's config into the document of type `r#type` for
/// the record `id` and the rest, each as YAML documents.
fn split_one(config: &str, r#type: &str, id: &str) -> Result<(String, String), String> {
    let (one, others): (Vec<_>, Vec<_>) = config::parse(config)?
        .into_iter()
        .partition(|document| document.r#type() == r#type && document.record_id() == id);
    let join = |documents: Vec<config::Document>| {
        documents
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("---\n")
    };
    Ok((join(one), join(others)))
}

/// Splits a namespace's config into the documents of type `r#type` and
/// the rest, each as YAML documents.
fn split(config: &str, r#type: &str) -> Result<(String, String), String> {
    let (kind, others): (Vec<_>, Vec<_>) = config::parse(config)?
        .into_iter()
        .partition(|document| document.r#type() == r#type);
    let join = |documents: Vec<config::Document>| {
        documents
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("---\n")
    };
    Ok((join(kind), join(others)))
}

/// Asks the node to reboot or shut down, on another thread.
fn ask(console: &mut Console, endpoint: &Endpoint, power: Ask, done: &Sender<Message>) {
    console.status = Some(format!("asking for a {}…", power.noun()));
    let done = done.clone();
    let endpoint = endpoint.clone();
    thread::spawn(move || {
        let asked = endpoint
            .connect(Some(APPLY_TIMEOUT))
            .map_err(store::client::Error::from)
            .and_then(|mut client| match power {
                Ask::Reboot => client.reboot(),
                Ask::Shutdown => client.shutdown(),
                Ask::Purge => client.apply(PURGE).and_then(|(done, verdicts)| match done {
                    true => Ok(()),
                    false => Err(store::client::Error::Io(std::io::Error::other(
                        verdicts
                            .into_iter()
                            .filter_map(|verdict| verdict.rejection)
                            .collect::<Vec<_>>()
                            .join("; "),
                    ))),
                }),
            });
        let _ = done.send(Message::Asked(power, asked.map_err(|err| err.to_string())));
    });
}

/// What a key asks of the screen loop, beyond moving around.
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    None,
    Quit,
    Edit,
    /// Edit the guided fix's step in full.
    Step,
    /// Start a guided fix for the rules this namespace breaks.
    Fix(String),
    Ask(Ask),
    /// Apply this edit, as these documents.
    Apply(Edit, String),
    /// Save a capture of the node at this path.
    Capture(std::path::PathBuf),
}

/// An action waiting for the person's yes.
#[derive(Debug, PartialEq, Eq)]
pub enum Confirm {
    Ask(Ask),
    /// An edit, the documents it applies, and what it affects.
    Apply(Box<Edit>, String, Vec<Key>),
}

/// The config that controls a record with none of its own.
#[derive(Debug)]
pub struct Controlled {
    /// The desired record whose document to edit.
    pub controller: Key,
    /// Its kind and name, such as `Link eth0`.
    pub name: String,
}

/// What the node can be asked to do with its power.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Reboot,
    Shutdown,
    /// Take the files no model names off the models partition.
    Purge,
}

impl Ask {
    fn noun(self) -> &'static str {
        match self {
            Self::Reboot => "reboot",
            Self::Shutdown => "shutdown",
            Self::Purge => "purge",
        }
    }
}

/// The intent that takes every cached model file off the node.
/// The models partition's files, which a purge takes the cached ones of.
const FILES: &str = "inference.File.v1.state";
const PURGE: &str =
    "api:\n  namespace: inference\n  kind: Purge\n  version: v1\n  facet: action\nspec:\n";

/// Opens the guided fix's step in the editor as a whole document, and takes
/// back what is saved.
fn step_in_full(terminal: &mut Terminal, console: &mut Console) {
    let Some(wizard) = &mut console.wizard else {
        return;
    };
    let Some(step) = wizard.steps.get(wizard.at) else {
        return;
    };
    let document = step.document();
    let file = format!("{}.yaml", step.r#type);
    match terminal.edit(&document, &file) {
        Ok(edited) if edited != document => wizard.set_full(edited),
        Ok(_) => {}
        Err(err) => console.status = Some(format!("editing failed: {err}")),
    }
}

/// Reads the config through the API, as YAML documents: one namespace's,
/// or the whole node's.
fn load(endpoint: &Endpoint, namespace: Option<&str>) -> store::client::Result<String> {
    endpoint.connect(Some(SNAPSHOT_TIMEOUT))?.config(namespace)
}

/// Sends `documents` to the config intake through the API.
fn apply(
    endpoint: &Endpoint,
    documents: &str,
    base: Option<&Read>,
) -> store::client::Result<(bool, Vec<Verdict>)> {
    // Owners have a few seconds each to give their verdicts.
    let mut node = endpoint.connect(Some(APPLY_TIMEOUT))?;
    match base {
        // An edit of what was read sets it in full: what the edit took out
        // is deleted.
        Some(base) => {
            let documents = config::replacing(&base.text, documents)
                .map_err(|why| store::client::Error::Io(std::io::Error::other(why)))?;
            node.apply_with_parent(&documents, base.namespace.as_deref(), &base.text)
        }
        None => node.apply(documents),
    }
}

/// Every tab, as the node's own console has them and Records.
/// By use, the first four as they were before the tabs the schemas name
/// (`Marked`) came.
const TABS: [Tab; 6] = [
    Tab::Node,
    Tab::Records,
    Tab::Logs,
    Tab::Kernel,
    Tab::Marked,
    Tab::Focus,
];

/// Follows every program's logs, the kernel's among them, from the last
/// the node keeps, and follows them again after a follow ends, until
/// nobody is listening.
fn follow_logs(endpoint: &Endpoint, messages: &Sender<Message>) {
    let mut delay = RETRY_DELAY;
    loop {
        let follow = endpoint
            .connect(Some(SNAPSHOT_TIMEOUT))
            .and_then(|mut node| {
                // A quiet node may log nothing for a long time.
                node.set_timeout(None);
                node.follow_logs(None, view::console::KEPT as u32)
            });
        if let Ok(mut logs) = follow {
            delay = RETRY_DELAY;
            while let Ok(Some(entry)) = logs.next_entry() {
                if messages.send(Message::Log(entry)).is_err() {
                    return;
                }
            }
        }
        thread::sleep(delay);
        delay = (delay * 2).min(RETRY_DELAY_MAX);
    }
}

/// Follows a watch on the whole store, and watches again after it ends,
/// until nobody is listening. A watcher that falls too far behind is
/// dropped, and the next watch starts with a fresh snapshot.
fn watch(endpoint: &Endpoint, messages: &Sender<Message>) {
    let mut delay = RETRY_DELAY;
    loop {
        let Some(err) = follow(endpoint, messages, &mut delay) else {
            return;
        };
        let why = match err.kind() {
            ErrorKind::UnexpectedEof => "the connection closed".to_owned(),
            ErrorKind::WouldBlock | ErrorKind::TimedOut => "no answer".to_owned(),
            _ => crate::get::explain(&err.to_string()),
        };
        if messages
            .send(Message::Connection(Connection::Reconnecting(why)))
            .is_err()
        {
            return;
        }
        thread::sleep(delay);
        delay = (delay * 2).min(RETRY_DELAY_MAX);
    }
}

/// Passes on the watch's events until it fails, and returns why. Returns
/// nothing once nobody is listening.
fn follow(
    endpoint: &Endpoint,
    messages: &Sender<Message>,
    delay: &mut Duration,
) -> Option<io::Error> {
    let watch = || endpoint.connect(Some(SNAPSHOT_TIMEOUT))?.watch_all();
    let mut watch = match watch() {
        Ok(watch) => watch,
        Err(err) => return Some(err),
    };
    loop {
        let [event] = match watch.observe(()) {
            Ok(batch) => batch,
            Err(err) => return Some(err),
        };
        if matches!(event, Event::Snapshot(_)) {
            watch.set_timeout(None);
            *delay = RETRY_DELAY;
        }
        messages.send(Message::Event(event)).ok()?;
    }
}

/// What cli's console shows: the store as the browser holds it, and
/// what cli adds, which changes the node or needs the person's
/// credentials: edits and their applies, the guided fix, power, and the
/// trust badge.
pub struct Console {
    /// The console cli shares with the node's own.
    shared: view::Console,
    endpoint: Endpoint,
    pub connection: Connection,
    /// An action waiting for the person to confirm it.
    pub confirming: Option<Confirm>,
    /// Where a refused edit was made, to open it again there.
    pub reopen: Option<Level>,
    /// Where an edit chose to keep what it affects as config, so it is
    /// applied as saved, without asking again.
    kept: HashSet<Level>,
    /// The guided fix in view, if any.
    pub wizard: Option<Wizard>,
    /// Where the guided fix was started, which its edit belongs to.
    wizard_level: Level,
    /// The config the guided fix was made from, as read.
    wizard_base: Option<Read>,
    /// A guided fix being applied, to pick up again if it is refused.
    applying: Option<Wizard>,
    /// What the config said before the edit waiting for an answer, for
    /// what it changes.
    asked_before: String,
    /// Whether `e` just offered the fix instead of the YAML.
    offered: bool,
    /// What cli makes of the node's attestation.
    pub trust: Option<Badge>,
    /// Which background check belongs to the current watch.
    pending_quote: Option<Arc<()>>,
    /// What the node verifiably booted and ran, for the boot chain.
    verified: Option<platform::attest::Verified>,
    /// The builds this computer knows, read at each attestation.
    builds: BTreeMap<String, String>,
    /// What the node ran that its release doesn't hold, by path, as of its
    /// attestation; `None` when its release isn't one this computer knows.
    unexpected: Option<Vec<String>>,
    /// Who cli's credentials say it is, and what they permit, scopes
    /// included.
    pub access: Option<(String, Vec<String>)>,
    /// Whether the boot chain is in view.
    chain: bool,
    /// Where a capture goes, while the person says where.
    saving: Option<platform::screen::Input>,
    /// When the connection to the node was lost, while it's lost: what's
    /// on screen is then what the node last said.
    lost: Option<Instant>,
    /// Edits an owner rejected, by the level they were made at, to open
    /// again instead of the active config.
    drafts: HashMap<Level, String>,
}

/// cli's console reads and moves as the shared one does.
impl std::ops::Deref for Console {
    type Target = view::Console;

    fn deref(&self) -> &view::Console {
        &self.shared
    }
}

impl std::ops::DerefMut for Console {
    fn deref_mut(&mut self) -> &mut view::Console {
        &mut self.shared
    }
}

impl Console {
    #[cfg(test)]
    pub fn new(endpoint: &str, level: Level) -> Self {
        Self::at(Endpoint::parse(endpoint), level)
    }

    fn at(endpoint: Endpoint, level: Level) -> Self {
        Self {
            shared: {
                let mut shared = view::Console::new(&TABS, Tab::Records, level);
                shared.focus.places = crate::focus::places();
                shared
            },
            endpoint,
            connection: Connection::Connecting,
            drafts: HashMap::new(),
            confirming: None,
            reopen: None,
            kept: HashSet::new(),
            wizard: None,
            wizard_level: Level::Store,
            wizard_base: None,
            applying: None,
            asked_before: String::new(),
            offered: false,
            trust: None,
            pending_quote: None,
            verified: None,
            builds: BTreeMap::new(),
            unexpected: None,
            access: None,
            chain: false,
            lost: None,
            saving: None,
        }
    }

    /// Takes in one event from the watch: a snapshot says it's connected.
    pub fn apply(&mut self, event: Event, now: Instant) {
        let back = matches!(event, Event::Snapshot(_));
        // Back from a restart it announced: say how long it took and which
        // slot it's on, on trial or committed.
        let returned = match (back, self.lost, self.going_down()) {
            (true, Some(lost), Some(_)) => Some(now.saturating_duration_since(lost)),
            _ => None,
        };
        if back {
            self.connected(Connection::Connected, now);
        }
        self.shared.apply(event, now);
        if let Some(took) = returned {
            self.status = Some(format!("back after {}{}", ago(took), self.booted()));
        }
    }

    /// The slot the node booted, and whether it's on trial or committed,
    /// as the boot plugin publishes its slots.
    /// Whether the tab in view shows the models partition's files and
    /// one is only cached, which P takes off (`inference.Purge.v1.action`).
    fn purgeable(&self) -> bool {
        let Tab::Table(tab) = &self.shared.tab else {
            return false;
        };
        let shows_files = view::marked::all(&self.browser.rows)
            .iter()
            .any(|marked| marked.tab.as_deref() == Some(tab) && marked.r#type == FILES);
        shows_files
            && self.browser.rows.values().any(|row| {
                row.record.key.r#type == FILES
                    && view::field_of(&row.record.spec, "cached").as_deref() == Some("true")
            })
    }

    fn booted(&self) -> String {
        self.rows
            .values()
            .filter(|row| row.record.key.r#type == "boot.Slot.v1.state")
            .find_map(|row| {
                let read = store::Read::of(&row.record.spec);
                (read.get("booted") == Some("true")).then(|| {
                    let committed = read.get("committed") == Some("true");
                    format!(
                        ": booted slot {}, {}",
                        row.record.key.id,
                        if committed { "committed" } else { "on trial" }
                    )
                })
            })
            .unwrap_or_default()
    }

    /// What the node said it was doing, if it said it was going down: any
    /// record that changed while the console watched with `phase=rebooting`
    /// (and the `slot=` it reboots into) or `phase=shutting-down`, as an
    /// upgrade's, a reboot's or a shutdown's answer says. The latest wins.
    fn going_down(&self) -> Option<String> {
        // Only what it said shortly before it went: an earlier restart's
        // answer stays in the store for an hour.
        let lost = self.lost?;
        self.rows
            .values()
            .filter(|row| {
                row.changed
                    .is_some_and(|changed| lost.saturating_duration_since(changed) < SAID)
            })
            .filter_map(|row| {
                let read = store::Read::of(&row.record.spec);
                let field = |key: &str| read.get(key).map(str::to_owned);
                let going = match field("phase").as_deref() {
                    Some("rebooting") => match field("slot") {
                        Some(slot) => format!("rebooting into slot {slot}"),
                        None => "rebooting".to_owned(),
                    },
                    Some("shutting-down") => "shutting down".to_owned(),
                    _ => return None,
                };
                Some((row.changed, going))
            })
            .max_by_key(|(changed, _)| *changed)
            .map(|(_, going)| going)
    }

    /// Takes in how the connection to the node stands, remembering when it
    /// was lost.
    pub fn connected(&mut self, connection: Connection, now: Instant) {
        match connection {
            Connection::Connected => self.lost = None,
            Connection::Reconnecting(_) => {
                self.lost.get_or_insert(now);
                self.pending_quote = None;
                self.verified = None;
                self.trust = None;
            }
            Connection::Connecting => {}
        }
        self.connection = connection;
    }

    /// Starts a guided fix for the rules `namespace`'s applied config
    /// breaks: a step for each kind they name that it doesn't hold, to add
    /// to `config`, the namespace's config, which goes along unchanged.
    pub fn fix(&mut self, namespace: &str, config: String) {
        let rejections: Vec<(String, String)> = self
            .broken(namespace)
            .into_iter()
            .map(|(rule, why)| (String::new(), format!("{namespace} requires {rule}: {why}")))
            .collect();
        let steps = self.rule_steps(&rejections, &config);
        if steps.is_empty() {
            self.status = Some(format!("{namespace} has nothing to fix"));
            return;
        }
        self.wizard_level = Level::Namespace(namespace.to_owned());
        self.wizard_base = Some(Read {
            namespace: Some(namespace.to_owned()),
            text: config.clone(),
        });
        self.wizard = Some(Wizard::new(String::new(), config, Vec::new(), steps));
        self.status = None;
    }

    /// When the selected record has no desired side of its own but its
    /// observed state comes from other config, that config: the document
    /// to edit, or why there is none. `None` when it isn't so.
    pub fn controller(&self) -> Option<Result<Controlled, String>> {
        let (records, id) = self.focus()?;
        let (desired, observed) = self.pair(records, id);
        // A kind that is config is edited as itself, even when what the
        // node now has comes from elsewhere: setting it overrides that.
        if desired.is_some() || self.editable().is_ok() {
            return None;
        }
        let observed = &observed?.record.key;
        let name = |key: &Key| format!("{} {}", kind(&key.r#type).0, key.id);
        match self.origin(observed) {
            Origin::Unknown => None,
            Origin::Kernel(_) => Some(Err(format!(
                "{} comes from the kernel, so it isn't config",
                name(observed)
            ))),
            Origin::Config(controller, _) => Some(Ok(Controlled {
                name: name(&controller),
                controller,
            })),
        }
    }

    /// Takes in one key: the guided fix's or a question's while one is
    /// open, else one that moves (`Browser::navigate`), else one of
    /// cli's. Says what the caller has to do.
    pub fn press(&mut self, key: terminal::Key, half: usize) -> Action {
        if key == terminal::Key::Ctrl('c') {
            return Action::Quit;
        }
        if let Some(wizard) = &mut self.wizard {
            return match wizard.press(key) {
                wizard::Asked::None => Action::None,
                wizard::Asked::Full => Action::Step,
                wizard::Asked::Apply => {
                    let wizard = self.wizard.take().expect("in view");
                    let edit = Edit {
                        level: self.wizard_level.clone(),
                        text: wizard.finished(),
                        others: wizard.others.clone(),
                        base: self.wizard_base.clone(),
                    };
                    let documents = edit.documents();
                    self.applying = Some(wizard);
                    Action::Apply(edit, documents)
                }
                wizard::Asked::Cancel => {
                    let wizard = self.wizard.take().expect("in view");
                    // The edit isn't lost: e opens it again.
                    self.drafts.insert(self.wizard_level.clone(), wizard.text);
                    self.status = Some("nothing applied; e opens your edit again".to_owned());
                    Action::None
                }
            };
        }
        // Where a capture goes is typed: Enter saves it there, Esc leaves.
        if let Some(path) = &mut self.saving {
            match key {
                terminal::Key::Enter if !path.text().trim().is_empty() => {
                    let path = self.saving.take().unwrap_or_default().text();
                    return Action::Capture(std::path::PathBuf::from(path.trim()));
                }
                terminal::Key::Escape => {
                    self.saving = None;
                    self.status = Some("nothing captured".to_owned());
                    return Action::None;
                }
                key => {
                    path.press(key);
                }
            }
            let prompt = saving_prompt(path);
            self.status = Some(prompt);
            return Action::None;
        }
        // An action waits for its confirmation; any other key cancels it.
        if let Some(confirm) = self.confirming.take() {
            let yes = key == terminal::Key::Char('y');
            return match confirm {
                Confirm::Ask(power) if yes => Action::Ask(power),
                Confirm::Ask(power) => {
                    self.status = Some(format!("{} canceled", power.noun()));
                    Action::None
                }
                Confirm::Apply(edit, documents, _) if yes => Action::Apply(*edit, documents),
                Confirm::Apply(edit, _, affected) if key == terminal::Key::Char('k') => {
                    self.keep(*edit, &affected);
                    Action::None
                }
                Confirm::Apply(edit, _, _) => {
                    // The edit isn't lost: e opens it again.
                    self.status = Some("not applied; e opens your edit again".to_owned());
                    self.drafts.insert(edit.level, edit.text);
                    Action::None
                }
            };
        }
        // The boot chain closes with b, h or Esc.
        if self.chain {
            match key {
                terminal::Key::Char('b') | terminal::Key::Escape | terminal::Key::Left => {
                    self.chain = false;
                }
                terminal::Key::Char('p') => self.pin_rebuild(),
                terminal::Key::Char('q') => return Action::Quit,
                _ => {}
            }
            return Action::None;
        }
        if self.shared.press(key, half) {
            // A place marked or unmarked is kept for the next time.
            if key == terminal::Key::Char('m')
                && self.shared.tab == Tab::Focus
                && let Err(err) = crate::focus::keep(&self.shared.focus.places)
            {
                self.status = Some(format!("the place wasn't kept: {err}"));
            }
            return Action::None;
        }
        let records = self.shared.tab == Tab::Records;
        match key {
            terminal::Key::Char('b') => self.chain = true,
            // A capture of the node, any time: it asks where first.
            terminal::Key::Char('c') => {
                let path = platform::screen::Input::new(
                    &captured_at(&self.endpoint.to_string())
                        .display()
                        .to_string(),
                );
                self.status = Some(saving_prompt(&path));
                self.saving = Some(path);
            }
            terminal::Key::Char('p') => self.pin_rebuild(),
            terminal::Key::Char('f') if records => match self.namespace() {
                Some(namespace) if !self.broken(namespace).is_empty() => {
                    return Action::Fix(namespace.to_owned());
                }
                _ => self.status = Some("nothing to fix here".to_owned()),
            },
            // In a namespace whose config breaks a rule, e first offers the
            // fix; pressed again, it opens the YAML.
            terminal::Key::Char('e') if records => {
                let offer = self
                    .namespace()
                    .map(|namespace| (namespace.to_owned(), self.broken(namespace)))
                    .filter(|(_, broken)| !broken.is_empty());
                match offer {
                    Some((namespace, broken)) if !self.offered => {
                        self.offered = true;
                        let rules: Vec<&str> =
                            broken.iter().map(|(rule, _)| rule.as_str()).collect();
                        self.status = Some(format!(
                            "{namespace} breaks {}: f fixes it step by step, e again opens the YAML",
                            rules.join(", ")
                        ));
                    }
                    _ => {
                        self.offered = false;
                        return Action::Edit;
                    }
                }
            }
            terminal::Key::Char('R') => self.confirm(Ask::Reboot),
            terminal::Key::Char('S') => self.confirm(Ask::Shutdown),
            terminal::Key::Char('P') if self.purgeable() => self.confirm(Ask::Purge),
            terminal::Key::Char('q') => return Action::Quit,
            _ => {}
        }
        Action::None
    }

    /// Starts a guided fix for `edit`: a step for each record in
    /// `affected` whose kind is config, to keep it as config, with the
    /// fields that matter filled with what the node has now.
    fn keep(&mut self, edit: Edit, affected: &[Key]) {
        let steps: Vec<wizard::Step> = affected
            .iter()
            .filter_map(|key| {
                let records = self.configuration_for(key)?;
                let why = self
                    .provenance(key)
                    .map_or_else(String::new, |from| format!("now from {from}"));
                self.step(&records, Some(key), why)
            })
            .collect();
        if steps.is_empty() {
            self.status = Some("none of them is config, so there is nothing to keep".to_owned());
            self.drafts.insert(edit.level.clone(), edit.text);
            return;
        }
        let changes = describe(&self.asked_before, &edit.text);
        self.status = None;
        self.level = edit.level.clone();
        self.wizard_level = edit.level;
        self.wizard_base = edit.base;
        self.wizard = Some(Wizard::new(edit.text, edit.others, changes, steps));
    }

    /// A step to add a document of type `records`, with the fields that
    /// matter: the required ones, and any the node observes of `kept`,
    /// filled with what it observes. `None` if the type isn't config.
    fn step(
        &self,
        collection: &Collection,
        kept: Option<&Key>,
        why: String,
    ) -> Option<wizard::Step> {
        let observed: Vec<(String, String)> = kept
            .and_then(|key| self.rows.get(key))
            .map(|row| observed(&row.record.spec))
            .unwrap_or_default();
        let (kind, _) = kind(&collection.r#type);
        let title = match kept {
            Some(key) => format!("{kind} {}", key.id),
            None => format!("a new {kind}"),
        };
        // A document's name can't hold `/`, which IDs such as
        // `eth0:10.0.2.15/24` do; it is named after the ID.
        let name = kept.map(|key| key.id.replace('/', "-"));
        wizard::Step::from_schema(
            collection.namespace(),
            &collection.r#type,
            title,
            why,
            &self.fields(collection.namespace(), &collection.r#type),
            &observed,
            name.as_deref(),
        )
    }

    /// For each rule a refusal says was broken, as `<namespace> requires
    /// <rule>`, a step to add each kind the rule names as able to keep it,
    /// unless `text` already holds a document of that kind.
    fn rule_steps(&self, rejections: &[(String, String)], text: &str) -> Vec<wizard::Step> {
        let whys: Vec<String> = rejections.iter().map(|(_, why)| why.clone()).collect();
        let mut list = |namespace: &str, r#type: &str| {
            self.rows
                .range(Key::new(namespace, r#type, "")..)
                .take_while(|(key, _)| key.namespace() == namespace && key.r#type == r#type)
                .map(|(key, row)| {
                    (
                        key.id.clone(),
                        String::from_utf8_lossy(&row.record.spec).into_owned(),
                    )
                })
                .collect()
        };
        let mut catalog: Vec<_> = self.rows.keys().map(Key::collection).collect();
        catalog.dedup();
        wizard::rule_steps(&whys, text, &catalog, &mut list)
    }

    /// Asks the person to confirm `power` before it is sent.
    pub fn confirm(&mut self, power: Ask) {
        self.confirming = Some(Confirm::Ask(power));
        let what = match power {
            Ask::Reboot => "Reboot the node",
            Ask::Shutdown => "Shut the node down",
            Ask::Purge => "Take the cached model files, which no model names, off the node",
        };
        self.status = Some(format!("{what}? y to confirm, any other key to cancel"));
    }

    /// What else an edit of `changed` changes, by kind and ID, such as
    /// `Address eth0:10.0.2.15/24`: every observed record, outside
    /// `changed` themselves, that comes from the config that changes; and
    /// that config is `changed`, and every document whose expressions read
    /// something that comes from config that changes, and so on, since its
    /// values move with it.
    pub fn affected(&self, changed: &[Key]) -> Vec<String> {
        let names: BTreeSet<String> = self
            .affected_keys(changed)
            .iter()
            .map(|key| format!("{} {}", kind(&key.r#type).0, key.id))
            .collect();
        names.into_iter().collect()
    }

    /// The observed records outside `changed` themselves that come from
    /// any of them.
    fn affected_keys(&self, changed: &[Key]) -> Vec<Key> {
        let comes_from = |key: &Key, config: &[Key]| matches!(self.origin(key), Origin::Config(from, _) if config.contains(&from));
        let mut config: Vec<Key> = changed.to_vec();
        loop {
            let readers: Vec<Key> = self
                .rows
                .keys()
                .filter(|key| self.config_type(key) && !config.contains(key))
                .filter(|key| self.reads(key).iter().any(|read| comes_from(read, &config)))
                .cloned()
                .collect();
            if readers.is_empty() {
                break;
            }
            config.extend(readers);
        }
        let observed = self
            .rows
            .keys()
            .filter(|key| self.observed_type(key))
            .filter(|key| {
                let own = changed.iter().any(|changed| {
                    key.namespace() == changed.namespace()
                        && store::names::family(&key.r#type)
                            == store::names::family(&changed.r#type)
                        && key.id == changed.id
                });
                !own && comes_from(key, &config)
            });
        let keys: BTreeSet<Key> = observed.chain(&config[changed.len()..]).cloned().collect();
        keys.into_iter().collect()
    }

    /// The observed records the document at `key` reads through its
    /// expressions, if it is a document.
    fn reads(&self, key: &Key) -> Vec<Key> {
        let Some(row) = self.rows.get(key) else {
            return Vec::new();
        };
        config::Document::from_record(key.namespace(), &key.r#type, &row.record.spec)
            .and_then(|document| config::expression::document_references(&document).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|read| Key::new(read.namespace(), &read.r#type, &read.id))
            .collect()
    }

    /// Asks the person to confirm an edit that changes what `affected`
    /// come from, naming them.
    pub fn ask_apply(&mut self, edit: Edit, documents: String, changed: &[Key]) {
        let affected = self.affected(changed);
        let names: Vec<String> = changed
            .iter()
            .map(|key| format!("{} {}", kind(&key.r#type).0, key.id))
            .collect();
        self.status = Some(format!(
            "{} also changes {}. y applies, k keeps them as config, any other key cancels",
            names.join(", "),
            affected.join(", ")
        ));
        let keys = self.affected_keys(changed);
        self.confirming = Some(Confirm::Apply(Box::new(edit), documents, keys));
    }

    /// The last rejected edit at `level`, to open instead of the active
    /// config.
    pub fn draft(&self, level: &Level) -> Option<&str> {
        self.drafts.get(level).map(String::as_str)
    }

    /// A document to start a kind that has none set: its `api`, then a
    /// spec built from the kind's published schema. Each field comes with
    /// its description; required fields the node already observes are
    /// filled in, and the rest are commented out, with what the node
    /// observes or the shape the schema asks for.
    pub fn template(&self, collection: &Collection) -> String {
        let (kind, _) = kind(&collection.r#type);
        let api = config::yaml::render(&config::yaml::Value::Map(vec![(
            "api".into(),
            config::record_api(&collection.r#type),
        )]));
        let mut text = format!(
            "# No {kind} is set yet. Fill in its spec and save to apply it,\n\
             # or quit without saving to leave it. A key left empty stays unset.\n\
             {api}spec:\n"
        );
        let name = self.focus().map(|(_, id)| id).or_else(|| {
            // An exact configuration list can be empty even when the
            // owner has observed one instance. Use that instance for the
            // starter only if the pairing and the ID are unambiguous.
            let mut observed = self.rows.keys().filter(|key| {
                key.namespace() == collection.namespace()
                    && store::names::family(&key.r#type) == store::names::family(&collection.r#type)
                    && self.observed_type(key)
            });
            let only = observed.next()?;
            observed.next().is_none().then_some(only.id.as_str())
        });
        let now = name.and_then(|name| self.pair(collection, name).1);
        // What the node has now comes from somewhere; setting it here
        // overrides that, so the starter says where.
        if let (Some(name), Some(from)) =
            (name, now.and_then(|row| self.provenance(&row.record.key)))
        {
            text = format!(
                "# The {kind} {name} now comes from {from}.\n\
                 # Setting it here overrides that.\n{text}"
            );
        }

        text.push_str(&self.spec(collection, name, false));
        text
    }

    /// The spec lines of a document of type `records` named `name`, laid
    /// out from the kind's schema. What the node observes of `name` fills in
    /// its required fields, or, to `keep` it as config, every field it has.
    fn spec(&self, collection: &Collection, name: Option<&str>, keep: bool) -> String {
        self.fields_from(collection, name, name.unwrap_or_default(), keep)
    }

    /// Spec lines named `name`, filled from what the node observes of `id`.
    fn fields_from(
        &self,
        collection: &Collection,
        name: Option<&str>,
        id: &str,
        keep: bool,
    ) -> String {
        let now = self.pair(collection, id).1;
        let observed: Vec<(String, String)> = now
            .map(|row| observed(&row.record.spec))
            .unwrap_or_default();
        let fields = self.fields(collection.namespace(), &collection.r#type);
        layout(
            fields
                .iter()
                .map(|field| (field, starter(field, name, &observed, keep))),
        )
    }

    /// Config documents as YAML, each followed by the fields its schema has
    /// and it doesn't set, as keys with no value, which leave a field
    /// unset. Text that doesn't read as documents is
    /// left as it is.
    pub fn with_options(&self, text: &str) -> String {
        let Ok(documents) = config::parse(text) else {
            return text.to_owned();
        };
        documents
            .iter()
            .map(|document| {
                let set: Vec<&str> = match &document.spec {
                    Value::Map(fields) => fields.iter().map(|(key, _)| key.as_str()).collect(),
                    _ => Vec::new(),
                };
                let unset: Vec<Value> = self
                    .fields(&document.namespace, &document.r#type())
                    .into_iter()
                    .filter(|field| {
                        field
                            .get("name")
                            .and_then(Value::as_str)
                            .is_some_and(|key| !set.contains(&key))
                    })
                    .collect();
                // What it leaves unset follows what it sets, after a blank
                // line.
                match layout(unset.iter().map(|field| (field, None))) {
                    unset if unset.is_empty() => document.to_string(),
                    unset => format!("{document}\n{unset}"),
                }
            })
            .collect::<Vec<_>>()
            .join("---\n")
    }

    /// Whether there is config to edit here, or why not. A kind is config
    /// when its owner publishes a schema for it; a namespace has config
    /// when it owns any such kind, and the node when any namespace does.
    pub fn editable(&self) -> Result<(), String> {
        match &self.level {
            Level::Type(records) | Level::Record(records, _) if self.schemas().next().is_none() => {
                Err(format!(
                    "{} is not config: it is what the node observes",
                    kind(&records.r#type).0
                ))
            }
            Level::Namespace(namespace) if self.schemas().next().is_none() => {
                Err(format!("{namespace} has no config"))
            }
            Level::Store if self.schemas().next().is_none() => {
                Err("nothing on the node takes config".to_owned())
            }
            _ => Ok(()),
        }
    }

    /// Takes in how an apply of `edit` went.
    pub fn applied(&mut self, edit: Edit, result: Result<(bool, Vec<Verdict>), String>) {
        let rejections: Vec<(String, String)> = match result {
            Ok((true, _)) => {
                self.drafts.remove(&edit.level);
                self.status = Some(format!("applied {}", edit.name()));
                return;
            }
            Ok((false, verdicts)) => verdicts
                .into_iter()
                .filter_map(|verdict| Some((verdict.document, verdict.rejection?)))
                .collect(),
            Err(why) => vec![(String::new(), format!("the apply failed: {why}"))],
        };
        let reasons: Vec<String> = rejections
            .iter()
            .map(|(document, why)| match document.as_str() {
                "" => why.clone(),
                document => format!("{document}: {why}"),
            })
            .collect();
        self.status = Some(format!("not applied: {}", reasons.join("; ")));
        // The edit opens again, marked where it was refused, to fix or to
        // leave unchanged, which abandons it, with a starter for each kind
        // that could keep a rule it broke and that it doesn't hold yet.
        // A refused guided fix picks up again at the step refused, with a
        // step added for each kind a broken rule needs.
        let stale = rejections.iter().any(|(document, why)| {
            document.is_empty() && why.contains("made against an older config")
        });
        if stale && let Some(wizard) = self.applying.take() {
            // The config changed underneath: the fix opens as a draft
            // against the config now applied.
            self.drafts
                .insert(self.wizard_level.clone(), wizard.finished());
            self.reopen = Some(self.wizard_level.clone());
            return;
        }
        if let Some(mut wizard) = self.applying.take() {
            let mut first = None;
            for (document, why) in &rejections {
                let refused = wizard.steps.iter().position(|step| {
                    config::parse(&step.document())
                        .ok()
                        .and_then(|documents| documents.first().map(config::Document::id))
                        .is_some_and(|id| id == *document)
                });
                if let Some(at) = refused {
                    wizard.steps[at].why = format!("refused: {why}");
                    first = Some(first.map_or(at, |first: usize| first.min(at)));
                }
            }
            let held = wizard.finished();
            let added = self.rule_steps(&rejections, &held);
            if !added.is_empty() {
                first = Some(first.unwrap_or(wizard.steps.len()));
                wizard.steps.extend(added);
            }
            if let Some(at) = first {
                wizard.at = at;
                wizard.field = 0;
                self.wizard = Some(wizard);
                return;
            }
        } else {
            let steps = self.rule_steps(&rejections, &edit.text);
            if !steps.is_empty() {
                let changes = describe(&self.asked_before, &edit.text);
                self.wizard_level = edit.level;
                self.wizard_base = edit.base;
                self.wizard = Some(Wizard::new(
                    mark(&edit.text, &[]),
                    edit.others,
                    changes,
                    steps,
                ));
                return;
            }
        }
        self.drafts
            .insert(edit.level.clone(), mark(&edit.text, &rejections));
        self.reopen = Some(edit.level);
    }

    /// The frame for a window `columns` wide and `rows` high, at `now`.
    pub fn render(&self, columns: usize, rows: usize, now: Instant) -> Vec<Line> {
        if let Some(wizard) = &self.wizard {
            let mut frame = vec![self.top_line(columns)];
            frame.extend(wizard.render(columns, rows - 1));
            return frame;
        }
        if self.chain {
            return self.chain_frame(columns, rows);
        }
        let keys = self.keys_line(columns.saturating_sub(self.shared.tabs_width()));
        let mut frame = self
            .shared
            .lines(columns, rows, now, self.top_line(columns), keys);
        // Lost, the node's last word is greyed out under a red line saying
        // so, and how long ago, so it can't be taken for the node now.
        if let (Some(lost), Connection::Reconnecting(why)) = (self.lost, &self.connection) {
            let last = frame.len().saturating_sub(1);
            for line in frame.iter_mut().take(last).skip(1) {
                *line = line.dimmed();
            }
            let since = ago(now.saturating_duration_since(lost));
            let top = match self.going_down() {
                // The node said it was going down: expected, not a fault.
                Some(going) => Line::of(
                    Style::Warn,
                    &spread(
                        &format!(
                            "◌ {} is {going}, {since} ago. Below is what it last said",
                            self.endpoint
                        ),
                        "waiting for it",
                        columns,
                    ),
                ),
                None => Line::of(
                    Style::Bad,
                    &spread(
                        &format!(
                            "✗ lost {} {since} ago: {why}. Below is what it last said; c captures it",
                            self.endpoint
                        ),
                        "trying again",
                        columns,
                    ),
                ),
            };
            if let Some(first) = frame.first_mut() {
                *first = top;
            }
        }
        frame
    }

    /// The keys that do something here, and the status beside them. A
    /// question waiting for its answer takes the whole line.
    fn keys_line(&self, columns: usize) -> Line {
        let records = self.shared.tab == Tab::Records;
        let when = |shown: bool, key: &str| shown.then(|| key.to_owned());
        // By reach: what this tab does, then views of the node, then its
        // power, set apart and dimmed, then quit, always last.
        let here: Vec<String> = self
            .shared
            .moves()
            .into_iter()
            .chain(when(records && self.editable().is_ok(), "e edit"))
            .chain(when(
                records
                    && self
                        .namespace()
                        .is_some_and(|namespace| !self.broken(namespace).is_empty()),
                "f fix",
            ))
            .chain(when(self.purgeable(), "P purge cached"))
            .collect();
        let views: Vec<String> = ["b boot chain".to_owned(), "c capture".to_owned()]
            .into_iter()
            .chain(when(
                matches!(self.trust, Some(Badge::Rebuilt { .. })),
                "p pin build",
            ))
            .collect();
        let groups: [(Style, Vec<String>); 4] = [
            (Style::Plain, here),
            (Style::Plain, views),
            (
                Style::Dim,
                vec!["R reboot".to_owned(), "S shut down".to_owned()],
            ),
            (Style::Plain, vec!["q quit".to_owned()]),
        ];
        let line = |within: &str, between: &str| {
            let mut line = Line::default();
            for (style, keys) in groups.iter().filter(|(_, keys)| !keys.is_empty()) {
                if !line.text().is_empty() {
                    line.push(Style::Dim, between);
                }
                line.push(*style, &keys.join(within));
            }
            line
        };
        // Every key is listed; on a narrow window they sit closer.
        let wide = line("   ", "  │  ");
        let keys = if wide.text().chars().count() <= columns {
            wide
        } else {
            line("  ", " │ ")
        };
        let asking = self.confirming.is_some() || self.searching.is_some() || self.saving.is_some();
        // A status too long to sit beside the keys takes the line, so it
        // can be read whole.
        let fits =
            |status: &str| keys.text().chars().count() + 4 + status.chars().count() <= columns;
        match (&self.status, asking) {
            (Some(status), true) => Line::new(status.clone()),
            (Some(status), false) if fits(status) => {
                let mut line = Line::new(format!("{status}    "));
                line.extend(keys);
                line
            }
            (Some(status), false) => Line::new(status.clone()),
            (None, _) => keys,
        }
    }

    /// The node, the connection to it, what it verifiably runs, and
    /// whether it is ready. A trust warning lights the line.
    fn top_line(&self, columns: usize) -> Line {
        let connection = match &self.connection {
            Connection::Connecting => "connecting".to_owned(),
            Connection::Connected => "connected".to_owned(),
            Connection::Reconnecting(why) => format!("reconnecting: {why}"),
        };
        // The badge gives way so the line, readiness included, fits.
        let left = format!("node  {}  {connection}", self.endpoint);
        let ready = self.readiness();
        let room = columns.saturating_sub(left.chars().count() + ready.chars().count() + 6);
        let mut badge = self.trust.as_ref().map(Badge::line).unwrap_or_default();
        // What the node says of its history after its last shutdown.
        let anchor = |name: &str| -> u64 {
            self.rows
                .get(&Key::only("history.Anchor.v1.state"))
                .and_then(|row| store::Read::of(&row.record.spec).get(name)?.parse().ok())
                .unwrap_or(0)
        };
        let (set_aside, lost) = (anchor("set-aside"), anchor("lost"));
        let plural =
            |n: u64, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        match self.proof() {
            Some(trust::Proof::To(number)) if number > 0 && set_aside == 0 && lost == 0 => {
                badge.push_str(&format!(
                    " · {}, all certified by its TPM",
                    plural(number, "change", "changes")
                ));
            }
            Some(trust::Proof::To(number)) if set_aside > 0 || lost > 0 => {
                badge.push_str(&format!(
                    " · {} certified by its TPM",
                    plural(number, "change", "changes")
                ));
                if set_aside > 0 {
                    badge.push_str(&format!(
                        ", {} set aside after an unclean shutdown, kept but not trusted",
                        plural(set_aside, "change", "changes")
                    ));
                }
                if lost > 0 {
                    badge.push_str(&format!(
                        ", {} lost to it",
                        plural(lost, "change", "changes")
                    ));
                }
                if let Some(at) = self.checkpointed() {
                    badge.push_str(&format!(", its checkpoint at change {at}"));
                }
            }
            Some(trust::Proof::Broken) => {
                badge = "✗ the node's history isn't the one its TPM certified".to_owned();
            }
            _ => {}
        }
        match &self.unexpected {
            Some(paths) if paths.is_empty() => badge.push_str(" · ran only its release"),
            Some(paths) => {
                badge = format!(
                    "✗ the node ran {} its release doesn't hold: {}",
                    if paths.len() == 1 {
                        "a program"
                    } else {
                        "programs"
                    },
                    paths.join(", ")
                );
            }
            None => {}
        }
        let badge = match badge.chars().count() {
            0 => String::new(),
            n if n <= room => format!("   {badge}"),
            _ if room > 1 => format!("   {}", fit(&badge, room)),
            _ => String::new(),
        };
        let text = spread(&format!("{left}{badge}"), &ready, columns);
        if self.trust.as_ref().is_some_and(Badge::warns)
            || self.proof() == Some(trust::Proof::Broken)
            || self
                .unexpected
                .as_ref()
                .is_some_and(|paths| !paths.is_empty())
        {
            Line::lit(text)
        } else {
            Line::new(text)
        }
    }

    /// How far the node's published history is proven by what it attested.
    /// The change the node's history checkpoint certifies, as attested.
    fn checkpointed(&self) -> Option<u64> {
        let certified = self.verified.as_ref()?.checkpoint?;
        let changes: Vec<(u64, String)> = self
            .rows
            .iter()
            .filter(|(key, _)| {
                key.namespace() == "history" && key.r#type == "history.Change.v1.state"
            })
            .filter_map(|(key, row)| {
                Some((
                    key.id.parse().ok()?,
                    String::from_utf8_lossy(&row.record.spec).into_owned(),
                ))
            })
            .collect();
        trust::prove_checkpoint(certified, &changes)
    }

    fn proof(&self) -> Option<trust::Proof> {
        let certified = self.verified.as_ref()?.history?;
        let changes: Vec<(u64, String)> = self
            .rows
            .iter()
            .filter(|(key, _)| {
                key.namespace() == "history" && key.r#type == "history.Change.v1.state"
            })
            .filter_map(|(key, row)| {
                let number = key.id.parse().ok()?;
                Some((
                    number,
                    String::from_utf8_lossy(&row.record.spec).into_owned(),
                ))
            })
            .collect();
        Some(trust::prove(certified, &changes))
    }

    /// A reconnect can overtake a slow quote. Give its replacement a
    /// distinct identity even when both checks reach the same certificate.
    fn ask_for_quote(&mut self) -> Arc<()> {
        self.trust = Some(Badge::Asking);
        self.pending_quote.insert(Arc::new(())).clone()
    }

    /// Only the current check can change the badge or write a pin.
    fn attested(&mut self, question: &Arc<()>, result: Result<platform::attest::Verified, String>) {
        if !self
            .pending_quote
            .as_ref()
            .is_some_and(|pending| Arc::ptr_eq(pending, question))
        {
            return;
        }
        self.pending_quote = None;
        match result {
            Ok(verified) => {
                let endpoint = self.endpoint.clone();
                let releases = trust::releases_for(&endpoint);
                self.unexpected = trust::unexpected(&verified, &releases);
                self.builds = releases
                    .into_iter()
                    .map(|(image, (name, _))| (image, name))
                    .collect();
                let (badge, keep) =
                    trust::judge(&verified, &self.builds, trust::pinned(&endpoint).as_ref());
                if let Some(pin) = keep
                    && let Err(err) = trust::pin(&endpoint, &pin)
                {
                    self.status = Some(format!("pinning the node failed: {err}"));
                }
                self.trust = Some(badge);
                self.verified = Some(verified);
            }
            Err(why) => {
                self.trust = Some(Badge::Failed(why));
                self.verified = None;
            }
        }
    }

    /// Pins the build the node runs now, when it is a rebuild of a pinned
    /// node: a known build, and the same attestation key.
    fn pin_rebuild(&mut self) {
        let (Some(Badge::Rebuilt { build, image }), Some(verified)) = (&self.trust, &self.verified)
        else {
            self.status = Some("nothing to pin".to_owned());
            return;
        };
        let pin = trust::Pin {
            key: trust::hex(&verified.key),
            image: image.clone(),
        };
        self.status = Some(match trust::pin(&self.endpoint, &pin) {
            Ok(()) => {
                let pinned = format!("pinned the {build} build");
                self.trust = Some(Badge::Trusted {
                    build: build.clone(),
                    image: image.clone(),
                });
                pinned
            }
            Err(err) => format!("pinning failed: {err}"),
        });
    }

    /// The boot chain: the firmware, the image it started, the key that
    /// attests to them, and each program the kernel measured.
    fn chain_frame(&self, columns: usize, rows: usize) -> Vec<Line> {
        let rule = "─".repeat(columns);
        let mut frame = vec![
            self.top_line(columns),
            Line::new("boot chain"),
            Line::new(rule.clone()),
        ];
        match &self.verified {
            None => frame.push(Line::new("nothing verified yet")),
            Some(verified) => {
                // What the badge's mark stands for, a check a line.
                let image = verified
                    .image
                    .map(|image| format!("sha256:{}", trust::hex(&image)));
                let build = image.as_ref().and_then(|image| self.builds.get(image));
                let checks = trust::checks(
                    verified,
                    build.map(String::as_str),
                    trust::pinned(&self.endpoint).as_ref(),
                    self.proof().as_ref(),
                    self.unexpected.as_deref(),
                );
                let width = checks
                    .iter()
                    .map(|check| check.what.len())
                    .max()
                    .unwrap_or(0);
                for check in &checks {
                    frame.push(Line::new(check.line(width)));
                }
                frame.push(Line::new(""));
                if let Some((name, permissions)) = &self.access {
                    frame.push(Line::new(format!(
                        "{:LABEL$}{name}, permitted {}",
                        "you are",
                        if permissions.is_empty() {
                            "nothing".to_owned()
                        } else {
                            permissions.join(", ")
                        }
                    )));
                }
                let image = verified
                    .image
                    .map(|image| format!("sha256:{}", trust::hex(&image)))
                    .unwrap_or_else(|| "none named".to_owned());
                let build = self.builds.get(&image).cloned();
                frame.push(Line::new(format!(
                    "{:LABEL$}PCRs 0–7, its log replayed to the quote",
                    "firmware"
                )));
                frame.push(Line::new(format!(
                    "{:LABEL$}{image}  {}",
                    "image",
                    build.map_or("not a known build".to_owned(), |build| format!(
                        "the {build} build"
                    ))
                )));
                frame.push(Line::new(format!(
                    "{:LABEL$}{}…",
                    "attested by",
                    &trust::hex(&verified.key)[..16]
                )));
                let history = match self.proof() {
                    None => "not certified by this node".to_owned(),
                    Some(trust::Proof::To(0)) => "no changes yet".to_owned(),
                    Some(trust::Proof::To(number)) => {
                        format!("every change to #{number}, by the TPM's history index")
                    }
                    Some(trust::Proof::Broken) => {
                        "✗ the published changes don't replay to what the TPM certified".to_owned()
                    }
                };
                frame.push(Line::new(format!("{:LABEL$}{history}", "history")));
                let width = verified
                    .programs
                    .iter()
                    .map(|(path, _)| path.chars().count())
                    .max()
                    .unwrap_or(0);
                frame.push(Line::new(format!(
                    "{:LABEL$}{}",
                    "release",
                    match &self.unexpected {
                        None => "not one this computer knows, so its programs aren't checked"
                            .to_owned(),
                        Some(paths) if paths.is_empty() => {
                            "every program it ran is in its release".to_owned()
                        }
                        Some(paths) => format!("✗ {} ran that its release doesn't hold", paths.len()),
                    }
                )));
                let mut label = "programs";
                for (path, hash) in &verified.programs {
                    let stranger = self
                        .unexpected
                        .as_ref()
                        .is_some_and(|paths| paths.contains(path));
                    frame.push(Line::new(format!(
                        "{label:LABEL$}{path:width$}   sha256:{}…{}",
                        &trust::hex(hash)[..16],
                        if stranger {
                            "   ✗ not in its release"
                        } else {
                            ""
                        }
                    )));
                    label = "";
                }
            }
        }
        let room = rows.saturating_sub(2);
        if frame.len() > room {
            let more = frame.len() - room + 1;
            frame.truncate(room - 1);
            frame.push(Line::new(format!("… {more} more")));
        }
        frame.resize(room, Line::new(""));
        frame.push(Line::new(rule));
        frame.push(Line::new(
            if matches!(self.trust, Some(Badge::Rebuilt { .. })) {
                "b back    p pin build    q quit"
            } else {
                "b back    q quit"
            },
        ));
        frame
    }
}

/// One field of a starter's spec, from its schema, and its note. The
/// spec's `name` is the selected record's, and a required field the node
/// observes is filled in with what it observes. Any other field is a key
/// with no value, which leaves it unset; its note says what the node
/// observes now, if anything.
fn starter(
    field: &Value,
    name: Option<&str>,
    observed: &[(String, String)],
    keep: bool,
) -> Option<Value> {
    let get = |key: &str| field.get(key).and_then(Value::as_str);
    let key = get("name")?;
    let required = get("required") == Some("true");
    // A list is observed as one line per item, under the field's name.
    let seen: Vec<Value> = observed
        .iter()
        .filter(|(k, _)| k == key)
        .map(|(_, v)| match (get("type"), v.as_str()) {
            (Some("bool"), "1") => Value::Scalar("true".to_owned()),
            (Some("bool"), "0") => Value::Scalar("false".to_owned()),
            _ => Value::Scalar(v.clone()),
        })
        .collect();
    let seen = match (get("type"), seen.len()) {
        (_, 0) => None,
        (Some("list"), _) => Some(Value::List(seen)),
        _ => seen.into_iter().next(),
    };
    match (key, name, seen) {
        ("name", Some(name), _) => Some(Value::Scalar(name.to_owned())),
        (_, _, Some(value)) if required || keep => Some(value),
        _ => None,
    }
}

/// A spec's fields as YAML lines, each with its value or none, which
/// leaves it unset: the required fields first, then a blank line and the
/// optional ones.
fn layout<'a>(fields: impl Iterator<Item = (&'a Value, Option<Value>)>) -> String {
    let (required, optional): (Vec<_>, Vec<_>) = fields
        .filter_map(|(field, value)| {
            let key = field.get("name").and_then(Value::as_str)?;
            let required = field.get("required").and_then(Value::as_str) == Some("true");
            let lines = match value {
                Some(value) => config::yaml::render(&Value::Map(vec![(key.to_owned(), value)]))
                    .lines()
                    .map(|line| format!("  {line}\n"))
                    .collect(),
                None => format!("  {key}:\n"),
            };
            Some((required, lines))
        })
        .partition(|(required, _)| *required);
    let lines =
        |fields: Vec<(bool, String)>| fields.into_iter().map(|(_, line)| line).collect::<String>();
    match (lines(required), lines(optional)) {
        (required, optional) if required.is_empty() || optional.is_empty() => required + &optional,
        (required, optional) => format!("{required}\n{optional}"),
    }
}

/// The question a capture asks: where, with what's typed so far.
fn saving_prompt(path: &platform::screen::Input) -> String {
    format!("capture to: {}  Enter saves, Esc cancels", path.marked())
}

/// Saves `capture` at `path`, its folder made first.
fn keep(path: &std::path::Path, capture: &str) -> io::Result<()> {
    if let Some(dir) = path.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, capture)
}

/// Where a capture of the node at `endpoint` goes unless the person says
/// otherwise: the organization's `captures` folder (or the home's, with
/// none), named for the node and when.
fn captured_at(endpoint: &str) -> std::path::PathBuf {
    let dir = crate::home::organization()
        .unwrap_or_else(crate::home::home)
        .join("captures");
    let when = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_secs());
    let node: String = endpoint
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' {
                c
            } else {
                '-'
            }
        })
        .collect();
    dir.join(format!("{node}-{when}.capture"))
}

/// How shortly before the node went that it must have said it was going
/// down, for the loss to read as expected.
const SAID: Duration = Duration::from_secs(300);

/// How long ago, in words: seconds, then minutes, then hours.
fn ago(time: Duration) -> String {
    match time.as_secs() {
        s if s < 60 => format!("{s} s"),
        s if s < 3600 => format!("{} min", s / 60),
        s => format!("{} h {} min", s / 3600, s / 60 % 60),
    }
}

/// What marks a refused field's line: the reason follows it.
const REFUSED: &str = "  # ✗ ";

/// `text` with the reasons it was refused: each beside the field it names,
/// such as `spec.hostname`, in the document it names, or else on top.
/// Marks from an earlier refusal are taken out first.
fn mark(text: &str, rejections: &[(String, String)]) -> String {
    let lines = text
        .lines()
        .filter(|line| !line.starts_with(REJECTED))
        .map(|line| match line.find(REFUSED) {
            Some(at) => line[..at].to_owned(),
            None => line.to_owned(),
        });
    // The documents, as their lines.
    let mut documents: Vec<Vec<String>> = vec![Vec::new()];
    for line in lines {
        if line.trim_end() == "---" {
            documents.push(Vec::new());
        } else {
            documents.last_mut().expect("never empty").push(line);
        }
    }

    let mut top = Vec::new();
    for (document, why) in rejections {
        let placed = documents.iter_mut().find_map(|lines| {
            let id = config::parse(&lines.join("\n")).ok()?.first()?.id();
            (id == *document).then_some(lines)
        });
        // A reason that names a field starts with its path, such as
        // `spec.routes[1].via: `.
        let field = why
            .split_once(": ")
            .filter(|(path, _)| path.starts_with("spec."))
            .map(|(path, reason)| {
                let last = path.rsplit('.').next().unwrap_or(path);
                (last.split('[').next().unwrap_or(last).to_owned(), reason)
            });
        let line = match (placed, &field) {
            (Some(lines), Some((field, _))) => lines.iter_mut().find(|line| {
                let line = line.trim_start().trim_start_matches("- ");
                line.strip_prefix(field.as_str())
                    .is_some_and(|rest| rest.starts_with(':'))
            }),
            _ => None,
        };
        match (line, field) {
            (Some(line), Some((_, reason))) => line.push_str(&format!("{REFUSED}{reason}")),
            _ if document.is_empty() => top.push(format!("{REJECTED}{why}")),
            _ => top.push(format!("{REJECTED}{document}: {why}")),
        }
    }

    let body = documents
        .into_iter()
        .map(|lines| {
            lines
                .into_iter()
                .map(|line| format!("{line}\n"))
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("---\n");
    top.into_iter()
        .map(|line| format!("{line}\n"))
        .collect::<String>()
        + &body
}

/// The line an edit's rejection reasons start with, as YAML comments the
/// next apply ignores.
const REJECTED: &str = "# not applied: ";

/// An edit of config: the whole node's, one namespace's, or one kind's.
/// Applying it replaces the config of every namespace it has documents
/// for.
#[derive(Debug, PartialEq, Eq)]
pub struct Edit {
    /// Where it was made, which says what it covers.
    pub level: Level,
    pub text: String,
    /// For one kind's edit, the rest of its namespace's config, which goes
    /// along unchanged.
    pub others: String,
    /// The config it was made from, as read, so an apply is refused if the
    /// config changed since.
    pub base: Option<Read>,
}

/// The config as `Client::config` gave it when an edit began: all of it,
/// or one namespace's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Read {
    pub namespace: Option<String>,
    pub text: String,
}

impl Edit {
    /// What it edits, in words.
    fn name(&self) -> String {
        match &self.level {
            Level::Store => "the node's config".to_owned(),
            Level::Namespace(namespace) => format!("{namespace} config"),
            Level::Type(records) => format!("{} config", kind(&records.r#type).0),
            Level::Record(records, id) => {
                format!("{} {id} config", kind(&records.r#type).0)
            }
        }
    }

    /// What to apply: the edit, after the rest of the namespace's config
    /// when it covers one kind. An edit left with nothing but comments
    /// removes what it covered.
    pub fn documents(&self) -> String {
        let edited = (!is_empty(&self.text)).then_some(self.text.as_str());
        [Some(self.others.as_str()), edited]
            .into_iter()
            .flatten()
            .filter(|text| !text.trim().is_empty())
            .map(|text| text.trim_end())
            .collect::<Vec<_>>()
            .join("\n---\n")
            + "\n"
    }
}

/// Whether YAML holds nothing but blank lines and comments.
fn is_empty(text: &str) -> bool {
    text.lines()
        .all(|line| line.trim().is_empty() || line.trim_start().starts_with('#'))
}

/// What a record observes, for the guided fix: its fields, as the store
/// reads them, a list's items each, without its cause.
fn observed(spec: &[u8]) -> Vec<(String, String)> {
    store::Read::of(spec).fields()
}

#[cfg(test)]
mod tests;
