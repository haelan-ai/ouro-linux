// SPDX-License-Identifier: MPL-2.0

//! `cli shell`: a node's records walked as folders, with the commands
//! a Unix shell gives them. The tree is the store's own: `/<namespace>/`,
//! then a folder for each type, its name after the namespace, a facet its
//! own folder beside its kind's (`/network/Link.v1` holds the config,
//! `/network/Link.v1.state` what the node sees), then a record for each
//! ID.
//!
//! It runs on this computer: each line is a call cli makes anyway
//! (reading the store, applying, fetching), so nothing runs on the node,
//! and there's no way in but the one there is. What it can't show is what
//! the node doesn't publish as records yet.
//!
//! `cd`, `ls [-l]`, `pwd`, `cat`, `tree`, `watch`, `edit` (in your editor,
//! saved as a signed apply), `run` (an intent with a lifetime, its fields
//! as `field=value`), `fetch` (a secret, kept in the organization), `help`
//! and `exit`. A line's output can go to a program here, `ls | grep eth`,
//! or a file, `cat eth0 > eth0.yaml`. Tab completes names; ↑↓ go through
//! the lines typed before.

use std::{
    collections::BTreeSet,
    fs::{self, File},
    io::{self, Read, Write},
    process::{Command, Stdio},
    thread,
};

use platform::screen::Key;
use store::{Event, Key as RecordKey, Record};

use crate::{endpoint::Endpoint, get};

/// Where the shell stands: nothing (the root), a namespace, or a type's
/// folder in one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Place {
    pub namespace: Option<String>,
    /// The type's name after its namespace, such as `Link.v1.state`.
    pub folder: Option<String>,
}

impl Place {
    fn path(&self) -> String {
        match (&self.namespace, &self.folder) {
            (None, _) => "/".to_owned(),
            (Some(namespace), None) => format!("/{namespace}"),
            (Some(namespace), Some(folder)) => format!("/{namespace}/{folder}"),
        }
    }

    /// The full type of its folder.
    fn r#type(&self) -> Option<String> {
        Some(format!(
            "{}.{}",
            self.namespace.as_ref()?,
            self.folder.as_ref()?
        ))
    }
}

/// Where `path` leads from `from`, and the record it names past a folder:
/// `..`, `/`, absolute or relative, at most three deep.
pub fn resolve(from: &Place, path: &str) -> Result<(Place, Option<String>), String> {
    let mut parts: Vec<String> = match path.starts_with('/') {
        true => Vec::new(),
        false => [from.namespace.clone(), from.folder.clone()]
            .into_iter()
            .flatten()
            .collect(),
    };
    for part in path
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
    {
        match part {
            ".." => {
                parts.pop();
            }
            part => parts.push(part.to_owned()),
        }
    }
    if parts.len() > 3 {
        return Err(format!("{path}: a record has nothing under it"));
    }
    let mut parts = parts.into_iter();
    let namespace = parts.next();
    let folder = parts.next();
    let id = parts.next();
    Ok((Place { namespace, folder }, id))
}

/// How many of a type's records a listing shows before saying how many
/// more there are.
const SHOWN: u32 = 200;

/// The store as the shell reads it: which types there are and how many
/// records each holds, asked once a line; records only where it looks, a
/// page at a time, so a store of any size reads. A node a release behind,
/// without the call that counts types, is read whole, as before.
struct Store {
    client: std::cell::RefCell<store::client::Client>,
    /// Each type, and its records' count and bytes.
    types: Vec<(store::Collection, u64, u64)>,
    /// Every record, from a node that can't count its types.
    whole: Option<Vec<Record>>,
}

impl Store {
    fn read(endpoint: &Endpoint) -> Result<Self, String> {
        let mut client = endpoint
            .connect(Some(std::time::Duration::from_secs(30)))
            .map_err(|err| get::explain(&err.to_string()))?;
        match client.types(None) {
            Ok(types) => Ok(Self {
                client: std::cell::RefCell::new(client),
                types,
                whole: None,
            }),
            Err(store::client::Error::Io(err)) if err.kind() == io::ErrorKind::Unsupported => {
                let whole = get::snapshot(endpoint)?;
                let mut counted: std::collections::BTreeMap<(String, String), (u64, u64)> =
                    std::collections::BTreeMap::new();
                for record in &whole {
                    let count = counted
                        .entry((record.key.namespace().to_owned(), record.key.r#type.clone()))
                        .or_default();
                    count.0 += 1;
                    count.1 += record.spec.len() as u64;
                }
                let types = counted
                    .into_iter()
                    .map(|((namespace, r#type), (records, bytes))| {
                        (store::Collection::new(&namespace, &r#type), records, bytes)
                    })
                    .collect();
                Ok(Self {
                    client: std::cell::RefCell::new(client),
                    types,
                    whole: Some(whole),
                })
            }
            Err(err) => Err(get::explain(&err.to_string())),
        }
    }

    fn namespaces(&self) -> BTreeSet<String> {
        self.types
            .iter()
            .map(|(collection, ..)| collection.namespace().to_owned())
            .collect()
    }

    /// The types in `namespace`, as folders, their schemas left out.
    fn folders(&self, namespace: &str) -> BTreeSet<String> {
        self.types
            .iter()
            .filter(|(collection, ..)| collection.namespace() == namespace)
            .filter(|(collection, ..)| !collection.r#type.ends_with(".schema"))
            .filter_map(|(collection, ..)| {
                collection
                    .r#type
                    .strip_prefix(&format!("{namespace}."))
                    .map(str::to_owned)
            })
            .collect()
    }

    /// How many records a type holds, as the store counts them.
    fn count(&self, namespace: &str, r#type: &str) -> u64 {
        self.types
            .iter()
            .find(|(collection, ..)| {
                collection.namespace() == namespace && collection.r#type == r#type
            })
            .map_or(0, |(_, records, _)| *records)
    }

    /// A type's first `SHOWN` records, by ID.
    fn records(&self, namespace: &str, r#type: &str) -> Vec<Record> {
        if let Some(whole) = &self.whole {
            let mut records: Vec<Record> = whole
                .iter()
                .filter(|record| record.key.namespace() == namespace && record.key.r#type == r#type)
                .cloned()
                .collect();
            records.sort_by(|a, b| a.key.id.cmp(&b.key.id));
            records.truncate(SHOWN as usize);
            return records;
        }
        self.client
            .borrow_mut()
            .reader()
            .page(&store::Collection::new(namespace, r#type), None, SHOWN)
            .map(|page| page.rows)
            .unwrap_or_default()
    }

    /// One record, if it's there.
    fn get(&self, namespace: &str, r#type: &str, id: &str) -> Option<Record> {
        if let Some(whole) = &self.whole {
            return whole
                .iter()
                .find(|record| {
                    record.key.namespace() == namespace
                        && record.key.r#type == r#type
                        && record.key.id == id
                })
                .cloned();
        }
        self.client
            .borrow_mut()
            .reader()
            .get(&RecordKey::new(namespace, r#type, id))
            .ok()
            .flatten()
    }

    /// A type's class, as its published schema says.
    fn intent(&self, namespace: &str, ty: &str, timed: bool) -> bool {
        self.get(namespace, &format!("{ty}.schema"), config::ONLY)
            .is_some_and(|record| {
                let schema = store::Read::of(&record.spec);
                schema.get("class") == Some("intent") && schema.get("lifetime").is_some() == timed
            })
    }

    fn class(&self, namespace: &str, r#type: &str) -> String {
        self.get(namespace, &format!("{type}.schema"), config::ONLY)
            .and_then(|record| {
                String::from_utf8_lossy(&record.spec)
                    .lines()
                    .find_map(|line| line.strip_prefix("class:"))
                    .map(|class| class.trim().to_owned())
            })
            .unwrap_or_else(|| "—".to_owned())
    }

    /// The names under `place`, for `ls` and completion: a type's first
    /// `SHOWN` IDs.
    fn names(&self, place: &Place) -> Vec<String> {
        match (&place.namespace, place.r#type()) {
            (None, _) => self.namespaces().into_iter().collect(),
            (Some(namespace), None) => self.folders(namespace).into_iter().collect(),
            (Some(namespace), Some(r#type)) => self
                .records(namespace, &r#type)
                .into_iter()
                .map(|record| record.key.id)
                .collect(),
        }
    }

    /// How many under a type `names` left out.
    fn more(&self, place: &Place) -> u64 {
        match (&place.namespace, place.r#type()) {
            (Some(namespace), Some(r#type)) => self
                .count(namespace, &r#type)
                .saturating_sub(u64::from(SHOWN)),
            _ => 0,
        }
    }

    /// Whether `place` is there.
    fn has(&self, place: &Place) -> bool {
        match (&place.namespace, &place.folder) {
            (None, _) => true,
            (Some(namespace), None) => self.namespaces().contains(namespace),
            (Some(namespace), Some(folder)) => self.folders(namespace).contains(folder),
        }
    }
}

/// The shell itself, on the node at `endpoint`.
pub struct Shell {
    endpoint: Endpoint,
    signer: Option<platform::pki::Credentials>,
    place: Place,
    history: Vec<String>,
}

impl Shell {
    pub fn new(endpoint: Endpoint, signer: Option<platform::pki::Credentials>) -> Self {
        Self {
            endpoint,
            signer,
            place: Place::default(),
            history: Vec::new(),
        }
    }

    /// `dana@jetson:/network/Link.v1 $ `.
    fn prompt(&self, node: &str) -> String {
        let who = self
            .endpoint
            .access()
            .map(|(name, _)| name)
            .unwrap_or_else(|| "you".to_owned());
        format!("{who}@{node}:{} $ ", self.place.path())
    }

    /// Reads lines and runs them, until `exit` or Ctrl-D.
    pub fn run(&mut self) -> Result<(), String> {
        let node = Store::read(&self.endpoint)?
            .get("network", "network.Hostname.v1.state", config::ONLY)
            .and_then(|record| {
                store::Read::of(&record.spec)
                    .get("hostname")
                    .map(str::to_owned)
            })
            .unwrap_or_else(|| "node".to_owned());
        if io::IsTerminal::is_terminal(&io::stdin()) {
            println!(
                "{node}'s records, as folders. help lists the commands; exit or Ctrl-D leaves."
            );
        }
        loop {
            let prompt = self.prompt(&node);
            let Some(line) = self.read_line(&prompt)? else {
                println!();
                return Ok(());
            };
            let line = line.trim().to_owned();
            if line.is_empty() {
                continue;
            }
            if self.history.last() != Some(&line) {
                self.history.push(line.clone());
            }
            if matches!(line.as_str(), "exit" | "quit" | "logout") {
                return Ok(());
            }
            if let Err(why) = self.line(&line) {
                eprintln!("{}", get::refusal(&why).unwrap_or(why));
            }
        }
    }

    /// One line: a command, its output to the screen, a program here
    /// (`| program`) or a file (`> file`).
    fn line(&mut self, line: &str) -> Result<(), String> {
        let (command, sink) = match line.split_once('|') {
            Some((command, program)) => (command.trim(), Sink::Program(program.trim())),
            None => match line.split_once('>') {
                Some((command, file)) => (command.trim(), Sink::File(file.trim())),
                None => (line, Sink::Screen),
            },
        };
        let words: Vec<&str> = command.split_whitespace().collect();
        let Some((&name, args)) = words.split_first() else {
            return Ok(());
        };
        let output = match name {
            "pwd" => format!("{}\n", self.place.path()),
            "cd" => {
                self.cd(args.first().copied().unwrap_or("/"))?;
                String::new()
            }
            "ls" => self.ls(args)?,
            "cat" => self.cat(args)?,
            "tree" => self.tree(args.first().copied())?,
            "watch" => return self.watch(args.first().copied()),
            "edit" => return self.edit(args.first().copied()),
            "run" => self.run_intent(args)?,
            "fetch" => return self.fetch(args.first().copied()),
            "help" => HELP.to_owned(),
            other => return Err(format!("{other}: not a command here; help lists them")),
        };
        sink.take(&output)
    }

    fn cd(&mut self, path: &str) -> Result<(), String> {
        let (place, id) = resolve(&self.place, path)?;
        if id.is_some() {
            return Err(format!("{path}: a record, not a folder; cat shows it"));
        }
        let store = Store::read(&self.endpoint)?;
        if !store.has(&place) {
            return Err(format!("{path}: no such folder"));
        }
        self.place = place;
        Ok(())
    }

    fn ls(&self, args: &[&str]) -> Result<String, String> {
        let long = args.contains(&"-l");
        let path = args
            .iter()
            .find(|arg| !arg.starts_with('-'))
            .copied()
            .unwrap_or(".");
        let (place, id) = resolve(&self.place, path)?;
        let store = Store::read(&self.endpoint)?;
        if let Some(id) = id {
            return self.cat(&[path]).map(|_| format!("{id}\n"));
        }
        if !store.has(&place) {
            return Err(format!("{path}: no such folder"));
        }
        let names = store.names(&place);
        // A type with more than a listing shows says how many more.
        let more = match store.more(&place) {
            0 => String::new(),
            more => format!("… {more} more\n"),
        };
        if !long {
            let listed: String = names.iter().map(|name| format!("{name}\n")).collect();
            return Ok(listed + &more);
        }
        let rows: Vec<Vec<String>> = match (&place.namespace, place.r#type()) {
            (None, _) => names
                .iter()
                .map(|namespace| {
                    let folders = store.folders(namespace).len();
                    vec![namespace.clone(), format!("{folders} types")]
                })
                .collect(),
            // What each type allows, and what these credentials may do
            // there, first, as ls -l puts a file's mode.
            (Some(namespace), None) => {
                let held = self.endpoint.access().map(|(_, held)| held);
                names
                    .iter()
                    .map(|folder| {
                        let r#type = format!("{namespace}.{folder}");
                        let class = view::class::Class::of(
                            store
                                .get(namespace, &format!("{type}.schema"), config::ONLY)
                                .map(|schema| schema.spec)
                                .as_deref(),
                        );
                        vec![
                            get::mode(&class),
                            get::yours(held.as_deref(), &r#type, &class),
                            folder.clone(),
                            store.class(namespace, &r#type),
                            store.count(namespace, &r#type).to_string(),
                        ]
                    })
                    .collect()
            }
            (Some(namespace), Some(r#type)) => store
                .records(namespace, &r#type)
                .iter()
                .map(|record| {
                    let authority = store::Read::of(&record.spec)
                        .get("authority")
                        .unwrap_or("node")
                        .to_owned();
                    vec![
                        record.key.id.clone(),
                        format!("version {}", record.version),
                        authority,
                    ]
                })
                .collect(),
        };
        Ok(columns(&rows) + &more)
    }

    fn cat(&self, args: &[&str]) -> Result<String, String> {
        let Some(path) = args.first() else {
            return Err("cat takes a record".to_owned());
        };
        let (place, id) = resolve(&self.place, path)?;
        let (Some(namespace), Some(r#type), Some(id)) = (&place.namespace, place.r#type(), id)
        else {
            return Err(format!("{path}: a folder; ls lists it"));
        };
        let store = Store::read(&self.endpoint)?;
        let record = store
            .get(namespace, &r#type, &id)
            .ok_or_else(|| format!("{path}: no such record"))?;
        Ok(get::yaml(&[&record]))
    }

    fn tree(&self, path: Option<&str>) -> Result<String, String> {
        let (place, _) = resolve(&self.place, path.unwrap_or("."))?;
        let store = Store::read(&self.endpoint)?;
        let mut out = format!("{}\n", place.path());
        let namespaces: Vec<String> = match &place.namespace {
            Some(namespace) => vec![namespace.clone()],
            None => store.namespaces().into_iter().collect(),
        };
        let branch = |last: bool| {
            if last {
                ("└── ", "    ")
            } else {
                ("├── ", "│   ")
            }
        };
        for (n, namespace) in namespaces.iter().enumerate() {
            let mut indent = String::new();
            if place.namespace.is_none() {
                let (mark, more) = branch(n + 1 == namespaces.len());
                out.push_str(&format!("{mark}{namespace}\n"));
                indent = more.to_owned();
            }
            let folders: Vec<String> = match &place.folder {
                Some(folder) => vec![folder.clone()],
                None => store.folders(namespace).into_iter().collect(),
            };
            for (f, folder) in folders.iter().enumerate() {
                let mut inner = indent.clone();
                if place.folder.is_none() {
                    let (mark, more) = branch(f + 1 == folders.len());
                    out.push_str(&format!("{indent}{mark}{folder}\n"));
                    inner = format!("{indent}{more}");
                }
                let here = Place {
                    namespace: Some(namespace.clone()),
                    folder: Some(folder.clone()),
                };
                let mut ids = store.names(&here);
                if let more @ 1.. = store.more(&here) {
                    ids.push(format!("… {more} more"));
                }
                for (i, id) in ids.iter().enumerate() {
                    let (mark, _) = branch(i + 1 == ids.len());
                    out.push_str(&format!("{inner}{mark}{id}\n"));
                }
            }
        }
        Ok(out)
    }

    /// Each change under `path` as it happens, until Enter.
    fn watch(&self, path: Option<&str>) -> Result<(), String> {
        let (place, id) = resolve(&self.place, path.unwrap_or("."))?;
        let node = self.endpoint.connect(None).map_err(|err| err.to_string())?;
        // A type's folder watches that type alone; higher up, everything.
        let mut watch = match (&place.namespace, place.r#type()) {
            (Some(namespace), Some(r#type)) => {
                node.watch(&store::Collection::new(namespace, &r#type))
            }
            _ => node.watch_all(),
        }
        .map_err(|err| get::explain(&err.to_string()))?;
        let covers = |key: &RecordKey| {
            place
                .namespace
                .as_ref()
                .is_none_or(|namespace| *namespace == key.namespace())
                && place.r#type().is_none_or(|r#type| r#type == key.r#type)
                && id.as_ref().is_none_or(|id| *id == key.id)
        };
        println!("watching {}: Enter stops", place.path());
        let (stop, stopped) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let _ = io::stdin().read(&mut [0; 1]);
            let _ = stop.send(());
        });
        loop {
            if stopped.try_recv().is_ok() {
                return Ok(());
            }
            let event = watch.next_event().map_err(|err| err.to_string())?;
            let (what, key) = match &event {
                Event::Snapshot(_) => continue,
                Event::Created(record) => ("+", &record.key),
                Event::Updated(record) => ("~", &record.key),
                Event::Deleted(record) => ("-", &record.key),
                _ => continue,
            };
            if covers(key) {
                println!(
                    "{what} /{}/{}/{}",
                    key.namespace(),
                    key.r#type
                        .strip_prefix(&format!("{}.", key.namespace()))
                        .unwrap_or(&key.r#type),
                    key.id
                );
            }
        }
    }

    /// Opens a config document in the editor and applies what's saved,
    /// signed, made from what was read.
    fn edit(&self, path: Option<&str>) -> Result<(), String> {
        let path = path.ok_or("edit takes a document, such as edit eth0")?;
        let (place, id) = resolve(&self.place, path)?;
        let (Some(namespace), Some(r#type), Some(id)) = (&place.namespace, place.r#type(), id)
        else {
            return Err(format!("{path}: edit takes a document"));
        };
        let store = Store::read(&self.endpoint)?;
        if !store.intent(namespace, &r#type, false) {
            return Err(format!(
                "{path}: what the node writes; the config that makes it is edited in its kind's folder"
            ));
        }
        let record = store
            .get(namespace, &r#type, &id)
            .ok_or_else(|| format!("{path}: no such document"))?;
        let text = get::yaml(&[&record]);
        let editor = std::env::var("VISUAL")
            .or_else(|_| std::env::var("EDITOR"))
            .unwrap_or_else(|_| "vi".to_owned());
        let file = std::env::temp_dir().join(format!(
            concat!(env!("CLI"), "-{}-{id}.yaml"),
            std::process::id(),
            id = id
        ));
        fs::write(&file, &text).map_err(|err| err.to_string())?;
        let ran = Command::new(&editor).arg(&file).status();
        let edited = fs::read_to_string(&file).map_err(|err| err.to_string());
        let _ = fs::remove_file(&file);
        if !ran.is_ok_and(|status| status.success()) {
            return Err(format!("{editor} didn't finish: nothing was applied"));
        }
        let edited = edited?;
        if edited == text {
            println!("unchanged: nothing was applied");
            return Ok(());
        }
        config::parse(&edited)?;
        crate::apply(&self.endpoint, self.signer.as_ref(), None, &edited, false)
    }

    /// `run Kind field=value…`: applies an intent with a lifetime of the
    /// namespace here, such as `run Reset link=eth0` in `/network`.
    fn run_intent(&self, args: &[&str]) -> Result<String, String> {
        let Some((kind, fields)) = args.split_first() else {
            return Err("run takes a kind and its fields, such as run Reset link=eth0".to_owned());
        };
        let namespace = self
            .place
            .namespace
            .clone()
            .ok_or("run works in a namespace's folder: cd to one first")?;
        let store = Store::read(&self.endpoint)?;
        // Its newest version that's an intent with a lifetime.
        let mut choices = store
            .folders(&namespace)
            .into_iter()
            .map(|folder| format!("{namespace}.{folder}"))
            .filter(|ty| store::names::kind(ty) == *kind && store.intent(&namespace, ty, true))
            .collect::<Vec<_>>();
        let version = |ty: &String| {
            store::names::versioned(ty).and_then(|(_, _, v, _)| v[1..].parse::<u64>().ok())
        };
        choices.sort_by_key(version);
        let ty = choices
            .pop()
            .ok_or_else(|| format!("{kind}: no intent of that kind in {namespace}"))?;
        if choices
            .last()
            .is_some_and(|other| version(other) == version(&ty))
        {
            return Err(format!(
                "{kind} has several requests. Apply the exact document."
            ));
        }
        let mut spec = Vec::new();
        for field in fields {
            let (name, value) = field
                .split_once('=')
                .ok_or_else(|| format!("{field}: a field is name=value"))?;
            spec.push((
                name.to_owned(),
                config::yaml::Value::Scalar(value.to_owned()),
            ));
        }
        let document = config::record_document(&ty, config::yaml::Value::Map(spec));
        config::parse(&document)?;
        crate::apply(&self.endpoint, self.signer.as_ref(), None, &document, false)?;
        Ok(String::new())
    }

    fn fetch(&self, path: Option<&str>) -> Result<(), String> {
        let (place, id) = resolve(&self.place, path.unwrap_or("."))?;
        let address = get::Address {
            namespace: None,
            r#type: place.r#type(),
            id,
        };
        get::fetch(&self.endpoint, Some(&address))
    }

    /// One line from the person, with the line editor: ← → Home End and
    /// the rest of the console's keys, ↑↓ through what was typed before,
    /// Tab to complete a name. `None` at Ctrl-D on an empty line.
    fn read_line(&self, prompt: &str) -> Result<Option<String>, String> {
        // Lines piped in, from a script or CI: read plainly, no prompt, no
        // line editor, until they end.
        if !io::IsTerminal::is_terminal(&io::stdin()) {
            let mut line = String::new();
            return match io::stdin().read_line(&mut line) {
                Ok(0) => Ok(None),
                Ok(_) => Ok(Some(line.trim_end_matches(['\r', '\n']).to_owned())),
                Err(err) => Err(err.to_string()),
            };
        }
        let mut tty = File::options()
            .read(true)
            .write(true)
            .open("/dev/tty")
            .map_err(|err| err.to_string())?;
        let saved = stty(&tty, &["-g"])?;
        stty(&tty, &["-icanon", "-echo", "min", "1"])?;
        let result = (|| {
            let mut input = platform::screen::Input::default();
            let mut back = self.history.len();
            // What's on the line now: typing at its end writes only what was
            // typed, so the prompt is drawn once a line, and redrawn whole
            // only when an edit, a recall or a completion changes more.
            let mut shown: Option<String> = None;
            let mut draw = |tty: &mut File, input: &platform::screen::Input| {
                let text = input.text();
                let left = text.chars().count() - input.cursor();
                if left == 0
                    && let Some(added) = shown.as_deref().and_then(|was| text.strip_prefix(was))
                {
                    if !added.is_empty() {
                        let _ = tty.write_all(added.as_bytes());
                        let _ = tty.flush();
                    }
                    shown = Some(text);
                    return;
                }
                shown = (left == 0).then(|| text.clone());
                let mut out = format!("\r\x1b[K{prompt}{text}");
                if left > 0 {
                    out.push_str(&format!("\x1b[{left}D"));
                }
                let _ = tty.write_all(out.as_bytes());
                let _ = tty.flush();
            };
            draw(&mut tty, &input);
            let mut buffer = [0; 64];
            loop {
                let read = tty.read(&mut buffer).map_err(|err| err.to_string())?;
                for key in platform::screen::keys(&buffer[..read]) {
                    match key {
                        Key::Enter => {
                            draw(&mut tty, &input);
                            let _ = tty.write_all(b"\r\n");
                            return Ok(Some(input.text()));
                        }
                        Key::Ctrl('d') if input.is_empty() => return Ok(None),
                        Key::Ctrl('c') => {
                            let _ = tty.write_all(b"^C\r\n");
                            input = platform::screen::Input::default();
                        }
                        Key::Up if back > 0 => {
                            back -= 1;
                            input = platform::screen::Input::new(&self.history[back]);
                        }
                        Key::Down if back < self.history.len() => {
                            back += 1;
                            input = platform::screen::Input::new(
                                self.history.get(back).map_or("", String::as_str),
                            );
                        }
                        Key::Tab => {
                            if let Some(completed) = self.complete(&input.text()) {
                                input = platform::screen::Input::new(&completed);
                            }
                        }
                        key => {
                            input.press(key);
                        }
                    }
                }
                draw(&mut tty, &input);
            }
        })();
        stty(&tty, &[saved.trim()])?;
        result
    }

    /// `line` with its last word completed from the names where it points:
    /// all of it when only one fits, else as far as they agree.
    fn complete(&self, line: &str) -> Option<String> {
        let start = line.rfind(' ').map_or(0, |at| at + 1);
        let word = &line[start..];
        let (folder, partial) = match word.rfind('/') {
            Some(at) => (&word[..=at], &word[at + 1..]),
            None => ("", word),
        };
        let (place, id) =
            resolve(&self.place, if folder.is_empty() { "." } else { folder }).ok()?;
        if id.is_some() {
            return None;
        }
        let store = Store::read(&self.endpoint).ok()?;
        let fits: Vec<String> = store
            .names(&place)
            .into_iter()
            .filter(|name| name.starts_with(partial))
            .collect();
        let common = fits
            .iter()
            .skip(1)
            .fold(fits.first()?.clone(), |common, name| {
                common
                    .chars()
                    .zip(name.chars())
                    .take_while(|(a, b)| a == b)
                    .map(|(a, _)| a)
                    .collect()
            });
        let ending = match (fits.len(), place.folder.is_some()) {
            (1, false) => "/",
            (1, true) => " ",
            _ => "",
        };
        Some(format!("{}{folder}{common}{ending}", &line[..start]))
    }
}

/// Where a line's output goes.
enum Sink<'a> {
    Screen,
    Program(&'a str),
    File(&'a str),
}

impl Sink<'_> {
    fn take(self, output: &str) -> Result<(), String> {
        match self {
            Sink::Screen => {
                print!("{output}");
                let _ = io::stdout().flush();
                Ok(())
            }
            Sink::File(path) => fs::write(path, output).map_err(|err| format!("{path}: {err}")),
            // A program here, as the person's own shell runs it.
            Sink::Program(program) => {
                let mut child = Command::new("sh")
                    .args(["-c", program])
                    .stdin(Stdio::piped())
                    .spawn()
                    .map_err(|err| format!("{program}: {err}"))?;
                if let Some(mut stdin) = child.stdin.take() {
                    let _ = stdin.write_all(output.as_bytes());
                }
                child
                    .wait()
                    .map(drop)
                    .map_err(|err| format!("{program}: {err}"))
            }
        }
    }
}

/// Rows in aligned columns.
fn columns(rows: &[Vec<String>]) -> String {
    let widths: Vec<usize> = (0..rows.iter().map(Vec::len).max().unwrap_or(0))
        .map(|at| {
            rows.iter()
                .filter_map(|row| row.get(at))
                .map(|cell| cell.chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    rows.iter()
        .map(|row| {
            let line: Vec<String> = row
                .iter()
                .zip(&widths)
                .map(|(cell, width)| format!("{cell:<width$}"))
                .collect();
            format!("{}\n", line.join("   ").trim_end())
        })
        .collect()
}

fn stty(tty: &File, args: &[&str]) -> Result<String, String> {
    let output = Command::new("stty")
        .args(args)
        .stdin(tty.try_clone().map_err(|err| err.to_string())?)
        .output()
        .map_err(|err| err.to_string())?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

const HELP: &str = "\
cd PATH           go to a namespace (/network) or a type's folder (Link.v1, Link.v1.state)
ls [-l] [PATH]    what's there; -l with each type's class and records, each record's version and authority
pwd               where you are
cat RECORD        a record, as get -o yaml prints it
tree [PATH]       everything under a folder
watch [PATH]      each change as it happens, until Enter
edit DOCUMENT     a config document in your editor; saving applies it, signed
run KIND F=V…     an intent with a lifetime of the namespace here, such as run Reset link=eth0
fetch [PATH]      take what the node hands out once, kept in the organization
exit              leave (or Ctrl-D)
… | PROGRAM       a line's output to a program on this computer, such as ls | grep eth
… > FILE          a line's output to a file
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_resolve_as_folders_do() {
        let here = Place {
            namespace: Some("network".to_owned()),
            folder: Some("Link.v1".to_owned()),
        };
        let (place, id) = resolve(&here, "eth0").unwrap();
        assert_eq!(
            (place.path(), id.as_deref()),
            ("/network/Link.v1".to_owned(), Some("eth0"))
        );
        let (place, _) = resolve(&here, "../Link.v1.state").unwrap();
        assert_eq!(place.path(), "/network/Link.v1.state");
        assert_eq!(place.r#type().as_deref(), Some("network.Link.v1.state"));
        let (place, _) = resolve(&here, "/time").unwrap();
        assert_eq!(place.path(), "/time");
        let (place, _) = resolve(&here, "../..").unwrap();
        assert_eq!(place.path(), "/");
        assert!(resolve(&here, "eth0/more").is_err());
    }

    #[test]
    fn output_lines_up() {
        let rows = vec![
            vec!["Link.v1".to_owned(), "intent".to_owned(), "2".to_owned()],
            vec![
                "Link.v1.state".to_owned(),
                "state".to_owned(),
                "3".to_owned(),
            ],
        ];
        assert_eq!(
            columns(&rows),
            "Link.v1         intent   2\nLink.v1.state   state    3\n"
        );
    }
}
