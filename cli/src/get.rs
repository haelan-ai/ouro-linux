// SPDX-License-Identifier: MPL-2.0

//! `cli get` and `cli fetch`, by the same address: a namespace,
//! such as `network`, or a type with an ID if one is wanted, such as
//! `network.Link.v1.configuration/eth0`, since a type already says what it is. `get` reads what the store keeps, which
//! persists; `fetch` takes what the node hands out once, and keeps no copy
//! of after.

use platform::screen;
use std::{collections::BTreeSet, ffi::OsStr, fmt, time::Duration};

use clap_complete::CompletionCandidate;

use store::{Event, Key, Record, names};

use host::history;

use crate::{class::Class, console::desired, endpoint::Endpoint, systems};

mod reference;

/// How long a read may take.
const READ: Duration = Duration::from_secs(10);
/// How long completing a word may wait for the node.
const COMPLETING: Duration = Duration::from_secs(2);

/// What `get` and `fetch` name: a namespace, a type, or one record. A
/// type has dots, such as `network.Link.v1.configuration`, and a namespace none. A type
/// names it in every namespace that holds it. An ID may hold `/`, as
/// `eth0:10.0.2.15/24` does, so everything after the type is the ID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    pub namespace: Option<String>,
    pub r#type: Option<String>,
    pub id: Option<String>,
}

impl Address {
    pub fn parse(arg: &str) -> Result<Self, String> {
        let (first, rest) = match arg.split_once('/') {
            Some((first, rest)) => (first, Some(rest)),
            None => (arg, None),
        };
        if rest == Some(config::ONLY) {
            return Err(format!("use {first} for the unnamed record"));
        }
        if first.is_empty() || rest.is_some_and(str::is_empty) {
            return Err(format!(
                "{arg:?} is not <namespace> or <type>[/<id>], such as network or network.Link.v1.configuration/eth0"
            ));
        }
        if first.contains('.')
            && (rest.is_some() || !store::names::is_namespace(first) || first.ends_with(".schema"))
        {
            return Ok(Self {
                namespace: None,
                r#type: Some(first.to_owned()),
                id: rest.map(str::to_owned),
            });
        }
        // A namespace alone: a type names its own, so nothing follows one.
        match rest {
            None => Ok(Self {
                namespace: Some(first.to_owned()),
                r#type: None,
                id: None,
            }),
            Some(rest) => Err(format!(
                "{arg:?}: a type names its namespace itself, so give it alone, such as {rest}"
            )),
        }
    }

    fn covers(&self, key: &Key) -> bool {
        self.namespace
            .as_ref()
            .is_none_or(|n| *n == key.namespace())
            && self.r#type.as_ref().is_none_or(|t| *t == key.r#type)
            && self.id.as_ref().is_none_or(|id| *id == key.id)
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let parts: Vec<&str> = [&self.namespace, &self.r#type, &self.id]
            .into_iter()
            .flatten()
            .map(String::as_str)
            .collect();
        write!(f, "{}", parts.join("/"))
    }
}

/// Everything the store holds now.
pub fn snapshot(endpoint: &Endpoint) -> Result<Vec<Record>, String> {
    let node = endpoint
        .connect(Some(READ))
        .map_err(|err| err.to_string())?;
    let mut watch = node.watch_all().map_err(|err| explain(&err.to_string()))?;
    match watch
        .next_event()
        .map_err(|err| explain(&err.to_string()))?
    {
        Event::Snapshot(records) => Ok(records),
        other => Err(format!("the store began with {other:?}, not a snapshot")),
    }
}

/// A transport's refusal of a message too large, as a person reads it: the
/// store's size against what one read carries. Anything else as it is.
pub fn explain(error: &str) -> String {
    let number = |after: &str| -> Option<u64> {
        let at = error.find(after)? + after.len();
        error[at..]
            .trim_start()
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse()
            .ok()
    };
    match (number("found"), number("limit is:")) {
        (Some(found), Some(limit)) if error.contains("message length too large") => format!(
            "the node's store is {} MB, more than one read carries ({} MB): it holds more than it should, often a history that grew past its bound",
            found >> 20,
            limit >> 20
        ),
        _ => error.to_owned(),
    }
}

/// What a form of `get` reads, as a whole-store read gives it: every
/// record of the types it uses, and of the secret types among them, what
/// waits to be fetched.
struct Read {
    records: Vec<Record>,
    secrets: Secrets,
}

/// The node's store as `get` reads it, on one connection: the types it
/// holds, counted, once; then only the types a form uses, each list read
/// to its end, or one record of each where the address names one.
struct Store {
    node: store::client::Client,
    /// Each type the caller reads any record of, and how many.
    types: Vec<(store::Collection, u64)>,
    /// Every schema, once read.
    schemas: Option<Vec<Record>>,
}

impl Store {
    fn open(endpoint: &Endpoint) -> Result<Self, String> {
        let mut node = endpoint
            .connect(Some(READ))
            .map_err(|err| err.to_string())?;
        let types = node
            .reader()
            .catalog(None)
            .map_err(|err| explain(&err.to_string()))?
            .into_iter()
            .filter(|entry| entry.records > 0)
            .map(|entry| (entry.collection, entry.records))
            .collect();
        Ok(Self {
            node,
            types,
            schemas: None,
        })
    }

    /// Each type it holds, as namespace and type.
    fn held(&self) -> BTreeSet<(String, String)> {
        self.types
            .iter()
            .map(|(collection, _)| (collection.namespace().to_owned(), collection.r#type.clone()))
            .collect()
    }

    /// Every record of `collection`.
    fn list(&mut self, collection: &store::Collection) -> Result<Vec<Record>, String> {
        self.node
            .reader()
            .list(collection)
            .map_err(|err| explain(&err.to_string()))
    }

    /// Every schema the node publishes, read once.
    fn every_schema(&mut self) -> Result<Vec<Record>, String> {
        if let Some(schemas) = &self.schemas {
            return Ok(schemas.clone());
        }
        let mut schemas = Vec::new();
        for (collection, _) in self.types.clone() {
            if collection.r#type.ends_with(".schema") {
                schemas.extend(self.list(&collection)?);
            }
        }
        self.schemas = Some(schemas.clone());
        Ok(schemas)
    }

    /// `address` resolved: every schema read only for a kind written
    /// without its version.
    fn resolve(&mut self, address: &Address) -> Result<Address, String> {
        let short = address
            .r#type
            .as_deref()
            .is_some_and(|t| !host::address::versioned(t))
            || address.namespace.as_deref().is_some_and(|ns| {
                !self
                    .types
                    .iter()
                    .any(|(collection, _)| collection.namespace() == ns)
            });
        let published = match short {
            true => Some(published(&self.every_schema()?)),
            false => None,
        };
        resolve(&self.held(), published.as_ref(), address)
    }

    /// What `address`, resolved, needs read: a namespace, its every type;
    /// a type, its records and its state's, and the schemas of each
    /// version of its kind, which say its class and its short name; the
    /// node's systems beside its programs, which place them. Of a type
    /// whose kind is a secret, what waits to be fetched instead, which a
    /// whole-store read leaves out.
    fn read(&mut self, address: &Address) -> Result<Read, String> {
        let used = |collection: &store::Collection| {
            let r#type = collection.r#type.as_str();
            let Some(asked) = address.r#type.as_deref() else {
                return address.namespace.as_deref() == Some(collection.namespace());
            };
            if address
                .namespace
                .as_ref()
                .is_some_and(|n| *n != collection.namespace())
            {
                return false;
            }
            match r#type.ends_with(".schema") {
                true => {
                    store::names::qualified_kind(desired(r#type))
                        == store::names::qualified_kind(desired(asked))
                }
                false => {
                    within(asked, r#type)
                        || (desired(asked) == desired(systems::PROGRAMS)
                            && r#type == systems::SYSTEMS)
                }
            }
        };
        let picked: Vec<store::Collection> = self
            .types
            .iter()
            .map(|(collection, _)| collection.clone())
            .filter(used)
            .collect();
        let held = self.held();
        // Each picked type's kind's schema, read first: it says whether
        // the type is a secret.
        let kinds: BTreeSet<store::Collection> = picked
            .iter()
            .map(|c| {
                store::Collection::new(
                    c.namespace(),
                    &format!("{}.schema", names::described(&c.r#type)),
                )
            })
            .chain(
                picked
                    .iter()
                    .filter(|c| c.r#type.ends_with(".schema"))
                    .cloned(),
            )
            .filter(|c| held.contains(&(c.namespace().to_owned(), c.r#type.clone())))
            .collect();
        let mut records = Vec::new();
        for schema in &kinds {
            records.extend(self.list(schema)?);
        }
        let secret_types: BTreeSet<(String, String)> = records
            .iter()
            .filter(|record| Class::of(Some(&record.spec)) == Class::Secret)
            .filter_map(|record| {
                let r#type = record.key.r#type.strip_suffix(".schema")?;
                Some((record.key.namespace().to_owned(), r#type.to_owned()))
            })
            .collect();
        let mut waiting = Vec::new();
        for collection in picked.iter().filter(|c| !kinds.contains(*c)) {
            let named = (collection.namespace().to_owned(), collection.r#type.clone());
            if secret_types.contains(&named) {
                waiting.extend(self.list(collection)?);
                continue;
            }
            match &address.id {
                Some(id) => records.extend(
                    self.node
                        .reader()
                        .get(&Key::new(collection.namespace(), &collection.r#type, id))
                        .map_err(|err| explain(&err.to_string()))?,
                ),
                None => records.extend(self.list(collection)?),
            }
        }
        // In the order a whole-store read gives them.
        records.sort_by(|a, b| a.key.cmp(&b.key));
        waiting.sort_by(|a, b| a.key.cmp(&b.key));
        Ok(Read {
            records,
            secrets: (secret_types, waiting),
        })
    }
}

/// Prints what `address` names, or every namespace without one.
pub fn get(endpoint: &Endpoint, address: Option<&Address>) -> Result<(), String> {
    let mut store = Store::open(endpoint)?;
    // What these credentials hold, for what each kind lets them do; none
    // known on the node's own socket.
    let held = endpoint.access().map(|(_, held)| held);
    let Some(address) = address else {
        // Every namespace: the store's own counts, and every schema, for
        // each kind's class.
        let schemas = store.every_schema()?;
        print!("{}", screen::printable(&classes(&store.types, &schemas)));
        return Ok(());
    };
    let address = store.resolve(address)?;
    if let Some(found) = asked(&mut store.node, &address)? {
        print!(
            "{}",
            screen::printable(&String::from_utf8_lossy(&found.spec))
        );
        return Ok(());
    }
    let read = store.read(&address)?;
    print!(
        "{}",
        screen::printable(&text(&read, &address, held.as_deref())?)
    );
    Ok(())
}

/// What `get` prints of `address`, from `read`.
fn text(read: &Read, address: &Address, held: Option<&[String]>) -> Result<String, String> {
    let records = &read.records;
    let (secret_types, secrets) = &read.secrets;
    Ok(match address {
        // What is handed out once is never in the store's reads: say so.
        address
            if address.r#type.is_some()
                && secrets.iter().any(|secret| address.covers(&secret.key)) =>
        {
            return Err(format!(
                concat!(
                    "{address} is handed out once, not kept: ",
                    env!("CLI"),
                    " fetch {address}"
                ),
                address = address
            ));
        }
        address if address.r#type.is_none() => {
            let named: Vec<&Record> = records
                .iter()
                .filter(|record| address.covers(&record.key))
                .collect();
            let secrets: Vec<&Record> = secrets
                .iter()
                .filter(|secret| address.covers(&secret.key))
                .collect();
            if named.is_empty() && secrets.is_empty() {
                return Err(format!("the store holds nothing at {address}"));
            }
            let secret_types: BTreeSet<&str> = secret_types
                .iter()
                .filter(|(namespace, _)| address.namespace.as_ref().is_none_or(|n| n == namespace))
                .map(|(_, r#type)| r#type.as_str())
                .collect();
            kinds(&named, &secret_types, &secrets, held)
        }
        address
            if address.id.is_none()
                && address.r#type.as_deref().is_some_and(|t| desired(t) == t)
                && records.iter().any(|r| {
                    r.key.r#type.ends_with(".schema")
                        && address.r#type.as_deref() == Some(desired(&r.key.r#type))
                        && Class::of(Some(&r.spec)).is_intent()
                }) =>
        {
            let named: Vec<&Record> = records
                .iter()
                .filter(|record| {
                    address
                        .namespace
                        .as_ref()
                        .is_none_or(|n| *n == record.key.namespace())
                        && address.r#type.as_deref() == Some(desired(&record.key.r#type))
                        && !record.key.r#type.ends_with(".schema")
                })
                .collect();
            if named.is_empty() {
                return Err(format!("the store holds nothing at {address}"));
            }
            if compact(&named, records) {
                sides(&named, records)
            } else {
                facets_of(&named)
            }
        }
        address => shown(records, Some(address), "the store holds nothing")?,
    })
}

/// `address`, with a kind written short made whole: a type without its
/// version, `inference.Model`, or a kind alone, `model` or `Model`, is the
/// one type the store holds that it can mean. Where it could mean several,
/// it says which; where none, it stays as written.
///
/// `held` is each type the store holds, as namespace and type; `published`,
/// what it publishes of them, which only a kind without its version needs.
fn resolve(
    held: &BTreeSet<(String, String)>,
    published: Option<&host::address::Published>,
    address: &Address,
) -> Result<Address, String> {
    // A kind without its version: the latest the node publishes, and its
    // one record where it allows one, from the schemas just read.
    if let (Some(r#type), Some(published)) = (
        address
            .r#type
            .as_deref()
            .filter(|t| !host::address::versioned(t)),
        published,
    ) {
        let short = match &address.id {
            Some(id) => format!("{type}/{id}"),
            None => r#type.to_owned(),
        };
        if let Ok(resolved) = host::address::resolve(&short, Some(published)) {
            return Ok(Address {
                namespace: None,
                r#type: Some(resolved.r#type),
                id: resolved.id,
            });
        }
    }
    let holds = |r#type: &str| held.iter().any(|(_, t)| within(r#type, t));
    let written = match (&address.namespace, &address.r#type) {
        (_, Some(r#type)) if holds(r#type) => return Ok(address.clone()),
        (Some(namespace), None) if held.iter().any(|(n, _)| n == namespace) => {
            return Ok(address.clone());
        }
        (Some(namespace), None) => namespace.as_str(),
        (_, Some(r#type)) => r#type.as_str(),
        (None, None) => return Ok(address.clone()),
    };
    // A local spelling can match a kind from several namespaces. Never
    // use the version of one subject to disambiguate another.
    if names::versioned(written).is_some() {
        return Ok(address.clone());
    }
    let (local, tail) = written
        .split_once('.')
        .map_or((written, None), |(k, t)| (k, Some(t)));
    let mut kinds = BTreeSet::new();
    for (_, ty) in held {
        let Some((_, kind, _, facet)) = names::versioned(ty) else {
            continue;
        };
        let family = names::family(ty);
        if written == names::qualified_kind(ty)
            || (tail.is_none() && local.eq_ignore_ascii_case(kind))
        {
            kinds.insert(family);
        } else if let Some(tail) = tail
            && local.eq_ignore_ascii_case(kind)
            && (facet == Some(tail) || names::facet(ty) == Some(tail))
        {
            kinds.insert(if facet == Some(tail) {
                ty.as_str()
            } else {
                names::described(ty)
            });
        }
    }
    // Match an unversioned qualified facet from a snapshot without
    // schema records too. Only an actual address can supply it.
    if kinds.is_empty() && written.contains('.') {
        for (_, ty) in held {
            if let Some((_, _, _, Some(facet))) = names::versioned(ty)
                && format!("{}.{facet}", names::qualified_kind(ty)) == written
            {
                kinds.insert(ty);
            }
        }
    }
    if let Some(first) = kinds.first()
        && kinds
            .iter()
            .all(|t| names::qualified_kind(t) == names::qualified_kind(first))
        && let Some(published) = published
        && let Ok(latest) =
            host::address::resolve(&host::address::unversioned(first), Some(published))
    {
        return Ok(Address {
            namespace: None,
            r#type: Some(latest.r#type),
            id: address.id.clone().or(latest.id),
        });
    }
    match kinds.into_iter().collect::<Vec<_>>().as_slice() {
        [] => Ok(address.clone()),
        [one] => Ok(Address {
            namespace: None,
            r#type: Some((*one).to_owned()),
            id: address.id.clone(),
        }),
        several => Err(format!(
            "{written} could be {}: name one",
            several.join(" or ")
        )),
    }
}

/// A bare version names a subject. An explicit facet or generated
/// view always selects exactly itself, never a sibling.
fn within(asked: &str, ty: &str) -> bool {
    asked == ty || (asked == names::family(asked) && asked == names::family(ty))
}

/// The types `records` are of, as namespace and type.
fn types_of(records: &[Record]) -> BTreeSet<(String, String)> {
    records
        .iter()
        .map(|record| (record.key.namespace().to_owned(), record.key.r#type.clone()))
        .collect()
}

/// Only a published schema can put a record on the requested side.
fn declared(records: &[Record], ty: &str) -> Class {
    let schema = format!("{}.schema", names::described(ty));
    Class::of(
        records
            .iter()
            .find(|r| r.key.r#type == schema && r.key.namespace() == names::namespace(ty))
            .map(|r| r.spec.as_slice()),
    )
}

/// A namespace's kinds, a row each, whatever types a kind's records are
/// in: its class, and how many records are yours, the intents you
/// applied, and the node's, the state it writes and the secrets it holds.
/// A refusal, from however the node worded it (`reading <type> needs r
/// on it, …: this caller holds …`, `this call needs x:<kind>: this
/// client's certificate holds …`), as one line: the type, the letter it
/// needed, and what the credentials hold. `None` for any other error.
pub fn refusal(message: &str) -> Option<String> {
    let (before, held) = message.rsplit_once(" holds ")?;
    let (need, _) = before.rsplit_once(": this ")?;
    let (subject, rest) = need.rsplit_once(" needs ")?;
    let letter = rest
        .chars()
        .next()
        .filter(|c| matches!(c, 'r' | 'w' | 'x'))?;
    let after = &rest[1..];
    let r#type = match after.strip_prefix(':') {
        Some(reach) => reach.split([' ', ',']).next().unwrap_or(reach),
        None => subject.rsplit(' ').next().unwrap_or(subject),
    };
    let held = held.trim().trim_end_matches('.');
    Some(format!(
        "refused: {type} needs {letter}. Your credentials hold {held}."
    ))
}

/// The access class a type's class makes it, which fixes the letters it
/// allows: an intent with a lifetime runs, one without is config.
pub fn access(class: &Class) -> platform::pki::Class {
    match class {
        Class::Intent(Some(_)) => platform::pki::Class::Intent,
        Class::Intent(None) => platform::pki::Class::Config,
        Class::State => platform::pki::Class::State,
        Class::Secret => platform::pki::Class::Secret,
    }
}

/// The letters `class` allows, as `get` shows them: `rw`, `r` or `x`.
pub fn mode(class: &Class) -> String {
    access(class).letters().iter().collect()
}

/// Of the letters `class` allows on `kind`, those `held` grants: `—` for
/// none, `?` when what's held isn't known.
pub fn yours(held: Option<&[String]>, kind: &str, class: &Class) -> String {
    let Some(held) = held else {
        return "?".to_owned();
    };
    let access = access(class);
    let letters: String = access
        .letters()
        .iter()
        .filter(|letter| platform::pki::may(held, **letter, kind, access))
        .collect();
    if letters.is_empty() {
        "—".to_owned()
    } else {
        letters
    }
}

/// A published type gets its own class and permission row. A historical
/// row without a schema can still share its subject's old display label.
struct Labels<'a>(BTreeSet<&'a str>);

impl<'a> Labels<'a> {
    fn new(records: &[&'a Record]) -> Self {
        Self(
            records
                .iter()
                .filter_map(|r| r.key.r#type.strip_suffix(".schema"))
                .collect(),
        )
    }

    fn name<'b>(&self, ty: &'b str) -> &'b str {
        if self.0.contains(ty) {
            ty
        } else {
            names::family(ty)
        }
    }
}

fn kinds(
    records: &[&Record],
    secret_types: &BTreeSet<&str>,
    secrets: &[&Record],
    held: Option<&[String]>,
) -> String {
    let labels = Labels::new(records);
    let mut kinds: std::collections::BTreeMap<&str, (Option<&[u8]>, usize, usize)> =
        Default::default();
    for record in records {
        let r#type = record.key.r#type.as_str();
        let exact = names::described(r#type);
        let label = labels.name(exact);
        let (schema, yours, nodes) = kinds.entry(label).or_default();
        if r#type.ends_with(".schema") {
            if exact == label {
                *schema = Some(&record.spec);
            }
        } else if exact != label {
            *nodes += 1;
        } else {
            *yours += 1;
        }
    }
    // A secret kind shows what is waiting, not its state.
    let mut waiting = std::collections::BTreeMap::<&str, usize>::new();
    for kind in secret_types {
        kinds.entry(kind).or_default();
        waiting.insert(kind, 0);
    }
    for secret in secrets {
        kinds.entry(&secret.key.r#type).or_default();
        *waiting.entry(&secret.key.r#type).or_default() += 1;
    }
    let count = |n: usize| {
        if n == 0 {
            "—".to_owned()
        } else {
            n.to_string()
        }
    };
    let mut rows: Vec<(u8, [String; 6])> = kinds
        .into_iter()
        .map(|(kind, (schema, yours, nodes))| {
            if let Some(&n) = waiting.get(kind) {
                let nodes = match n {
                    0 => "none waiting".to_owned(),
                    n => format!(
                        concat!("{n} waiting: ", env!("CLI"), " fetch {kind}"),
                        kind = kind,
                        n = n
                    ),
                };
                let secret = Class::Secret;
                return (
                    secret.rank(),
                    [
                        kind.to_owned(),
                        secret.to_string(),
                        mode(&secret),
                        self::yours(held, kind, &secret),
                        count(0),
                        nodes,
                    ],
                );
            }
            let class = Class::of(schema);
            // A state kind's own records are the node's too.
            let (yours, nodes) = if class.is_intent() {
                (yours, nodes)
            } else {
                (0, yours + nodes)
            };
            (
                class.rank(),
                [
                    kind.to_owned(),
                    class.to_string(),
                    mode(&class),
                    self::yours(held, kind, &class),
                    count(yours),
                    count(nodes),
                ],
            )
        })
        .collect();
    // A group a class, intents first, each in order of kind.
    rows.sort();
    let ranks: Vec<u8> = rows.iter().map(|(rank, _)| *rank).collect();
    let published = published(records.iter().copied());
    let rows: Vec<[String; 6]> = rows
        .into_iter()
        .map(|(_, mut row)| {
            row[0] = host::address::short(&row[0], None, &published);
            row
        })
        .collect();
    let table = columns(
        &["KIND", "CLASS", "MODE", "YOU", "DESIRED", "OBSERVED"],
        &rows,
    );
    let mut lines = table.lines();
    let mut text = format!("{}\n", lines.next().unwrap_or_default());
    for (at, line) in lines.enumerate() {
        if at > 0 && ranks[at] != ranks[at - 1] {
            text.push('\n');
        }
        text.push_str(line);
        text.push('\n');
    }
    text
}

/// Pair at most one request type with at most one observed type.
/// Otherwise every facet gets a row, even if the IDs match.
fn compact(rows: &[&Record], records: &[Record]) -> bool {
    let mut seen = [None, None];
    rows.iter().all(|record| {
        let ty = record.key.r#type.as_str();
        let side = usize::from(declared(records, ty).is_intent());
        *seen[side].get_or_insert(ty) == ty
    })
}

fn shown_id(id: &str) -> String {
    if id == config::ONLY { "—" } else { id }.to_owned()
}

fn facets_of(records: &[&Record]) -> String {
    let rows: Vec<_> = records
        .iter()
        .map(|r| [r.key.r#type.clone(), shown_id(&r.key.id), summary(&r.spec)])
        .collect();
    columns(&["TYPE", "ID", "SPEC"], &rows)
}

/// Preserve a real bare record. A family without one presents all of its
/// matching data facets. Missing explicit facets never fall back.
fn selected<'a>(records: &'a [Record], address: &Address) -> Vec<&'a Record> {
    let named: Vec<_> = records.iter().filter(|r| address.covers(&r.key)).collect();
    let Some(ty) = address.r#type.as_deref().filter(|t| names::family(t) == *t) else {
        return named;
    };
    if !named.is_empty() {
        return named;
    }
    records
        .iter()
        .filter(|r| {
            let key = &r.key;
            key.namespace() == names::namespace(ty)
                && names::is_type(&key.r#type)
                && names::family(&key.r#type) == ty
                && address.id.as_ref().is_none_or(|id| id == &key.id)
        })
        .collect()
}

/// An intent kind's records by ID, yours beside the node's: what you
/// applied, and the state the node writes of it, each in short, with the
/// namespace when they are in more than one.
fn sides(records: &[&Record], schemas: &[Record]) -> String {
    let mut ids: std::collections::BTreeMap<(&str, &str), (String, String)> = Default::default();
    for record in records {
        let (yours, nodes) = ids
            .entry((record.key.namespace(), &record.key.id))
            .or_default();
        let side = if !declared(schemas, &record.key.r#type).is_intent() {
            nodes
        } else {
            yours
        };
        *side = summary(&record.spec);
    }
    let spread = ids
        .keys()
        .map(|(namespace, _)| *namespace)
        .collect::<BTreeSet<_>>()
        .len()
        > 1;
    let dash = |text: String| {
        if text.is_empty() {
            "—".to_owned()
        } else {
            text
        }
    };
    if spread {
        let rows: Vec<[String; 4]> = ids
            .into_iter()
            .map(|((namespace, id), (yours, nodes))| {
                [namespace.to_owned(), shown_id(id), dash(yours), dash(nodes)]
            })
            .collect();
        return columns(&["NAMESPACE", "ID", "DESIRED", "OBSERVED"], &rows);
    }
    let rows: Vec<[String; 3]> = ids
        .into_iter()
        .map(|((_, id), (yours, nodes))| [shown_id(id), dash(yours), dash(nodes)])
        .collect();
    columns(&["ID", "DESIRED", "OBSERVED"], &rows)
}

/// Prints what `address` names in `records`, or their namespaces.
fn show(records: &[Record], address: Option<&Address>, none: &str) -> Result<(), String> {
    print!("{}", screen::printable(&shown(records, address, none)?));
    Ok(())
}

/// What `show` prints, ending its last line.
fn shown(records: &[Record], address: Option<&Address>, none: &str) -> Result<String, String> {
    let mut text = match address {
        None => namespaces(records),
        Some(address) => {
            let named = selected(records, address);
            match (named.as_slice(), &address.id) {
                (many, _)
                    if many
                        .iter()
                        .map(|r| &r.key.r#type)
                        .collect::<BTreeSet<_>>()
                        .len()
                        > 1
                        && address.r#type.is_some() =>
                {
                    facets_of(many)
                }
                ([], _) => return Err(format!("{none} at {address}")),
                ([one], _) if address.r#type.is_some() && one.key.id == config::ONLY => {
                    readable(one, records)
                }
                ([one], Some(_)) => readable(one, records),
                (named, _) if address.r#type.is_none() => types(named),
                (named, _)
                    if named
                        .iter()
                        .all(|record| record.key.r#type == systems::PROGRAMS) =>
                {
                    programs(named, records)
                }
                (named, _)
                    if named
                        .iter()
                        .all(|record| record.key.r#type == history::CHANGE) =>
                {
                    log(named)
                }
                (named, _) => table(named),
            }
        }
    };
    if !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text)
}

/// One record as a person reads it: its name, then each field under the
/// last, a name column and its values, as its type's published schema
/// marks them (`good:`/`bad:` ✓ or ✗, `unit:`), every value of a list
/// together, values that name the same thing (`<thing>: <field>`) on one
/// line, and long ones wrapped. `-o yaml` gives it as it is.
fn readable(one: &Record, records: &[Record]) -> String {
    let schema = records.iter().find(|record| {
        record.key.namespace() == one.key.namespace()
            && record.key.r#type == format!("{}.schema", one.key.r#type)
    });
    let marked = schema.and_then(|schema| {
        view::marked::read(
            one.key.namespace(),
            &one.key.r#type,
            &String::from_utf8_lossy(&schema.spec),
        )
    });
    let field = |name: &str| {
        marked
            .as_ref()
            .and_then(|marked| marked.fields.iter().find(|field| field.name == name))
    };
    // Each field's values, in the order the record gives them, as the
    // store reads them: a list's items each, its cause last.
    let read = store::Read::of(&one.spec);
    let mut fields: Vec<(String, Vec<String>)> = Vec::new();
    let named = read.fields().into_iter().chain(
        read.source()
            .map(|source| ("source".to_owned(), source.to_owned())),
    );
    for (name, value) in named {
        match fields.iter_mut().find(|(known, _)| *known == name) {
            Some((_, values)) => values.push(value),
            None => fields.push((name, vec![value])),
        }
    }
    let width = fields
        .iter()
        .map(|(name, _)| name.chars().count())
        .max()
        .unwrap_or(0);
    let columns = std::env::var("COLUMNS")
        .ok()
        .and_then(|columns| columns.parse::<usize>().ok())
        .unwrap_or(80);
    let room = columns.saturating_sub(width + 5).max(20);
    let mut out = format!(
        "{}\n",
        host::address::short(&one.key.r#type, Some(&one.key.id), &published(records))
    );
    for (name, values) in fields {
        let shown: Vec<String> = values
            .iter()
            .map(|value| {
                let value = match field(&name).and_then(|field| field.unit.as_deref()) {
                    Some("bytes") => value
                        .parse::<u64>()
                        .map_or(value.clone(), view::node::bytes),
                    Some(unit) => format!("{value} {unit}"),
                    None => value.clone(),
                };
                match field(&name).and_then(|field| view::marked::judged(field, &value)) {
                    Some(good) => {
                        let mark = if good { "✓" } else { "✗" };
                        if view::marked::yes_or_no(&value) {
                            mark.to_owned()
                        } else {
                            format!("{mark} {value}")
                        }
                    }
                    None => value,
                }
            })
            .collect();
        let lines = grouped(&shown, room);
        for (at, line) in lines.iter().enumerate() {
            let label = if at == 0 { name.as_str() } else { "" };
            out.push_str(&format!("  {label:<width$}  {line}\n"));
        }
    }
    out
}

/// A field's values as lines `room` wide: values naming the same thing
/// (`<thing>: <field>`) on one line as `<thing>  <field>, <field>`, the
/// things lined up; short values side by side; a long one wrapped.
fn grouped(values: &[String], room: usize) -> Vec<String> {
    let mut things: Vec<(String, Vec<String>)> = Vec::new();
    let mut plain: Vec<String> = Vec::new();
    for value in values {
        match value.split_once(": ") {
            Some((thing, what)) if values.len() > 1 && !thing.contains(' ') => {
                match things.iter_mut().find(|(known, _)| known == thing) {
                    Some((_, whats)) => whats.push(what.to_owned()),
                    None => things.push((thing.to_owned(), vec![what.to_owned()])),
                }
            }
            _ => plain.push(value.clone()),
        }
    }
    let mut lines = Vec::new();
    let widest = things
        .iter()
        .map(|(thing, _)| thing.chars().count())
        .max()
        .unwrap_or(0);
    for (thing, whats) in things {
        lines.push(format!("{thing:<widest$}  {}", whats.join(", ")));
    }
    // Side by side while they fit, else each on its own, wrapped.
    let together = plain.join("   ");
    if plain.len() > 1 && together.chars().count() <= room {
        lines.push(together);
    } else {
        for value in plain {
            lines.extend(wrap(&value, room));
        }
    }
    lines
}

/// `text` in lines at most `room` wide, broken at spaces.
fn wrap(text: &str, room: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    for word in text.split(' ') {
        let line = lines.last_mut().expect("one line");
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > room {
            lines.push(word.to_owned());
        } else {
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
    }
    lines
}

/// `cli get -o yaml`: what `address` names, each record a document
/// in the form config is written in, `api:` then `spec:`, so config reads
/// back as it would be applied and what the node observes reads the same
/// way, its facet `state`.
pub fn get_yaml(endpoint: &Endpoint, address: Option<&Address>) -> Result<(), String> {
    let Some(address) = address else {
        return Err("-o yaml prints records: name a namespace, a type or one record".to_owned());
    };
    let mut store = Store::open(endpoint)?;
    let address = store.resolve(address)?;
    if let Some(found) = asked(&mut store.node, &address)? {
        print!("{}", screen::printable(&yaml(&[&found])));
        return Ok(());
    }
    let records = store.read(&address)?.records;
    let named: Vec<_> = selected(&records, &address)
        .into_iter()
        .filter(|r| {
            !r.key.r#type.ends_with(".schema")
                || address
                    .r#type
                    .as_deref()
                    .is_some_and(|ty| ty.ends_with(".schema"))
        })
        .collect();
    if named.is_empty() {
        return Err(format!("the store holds nothing at {address}"));
    }
    print!("{}", screen::printable(&yaml(&named)));
    Ok(())
}

/// A record the store answers only when asked for it, never in a listing:
/// a series, or its schema, read so; none for any other address.
fn asked(node: &mut store::client::Client, address: &Address) -> Result<Option<Record>, String> {
    let Some(r#type) = &address.r#type else {
        return Ok(None);
    };
    if !(r#type.ends_with(store::series::SUFFIX)
        || r#type.ends_with(&format!("{}.schema", store::series::SUFFIX)))
    {
        return Ok(None);
    }
    let namespace = address
        .namespace
        .clone()
        .unwrap_or_else(|| store::names::namespace(r#type).to_owned());
    let id = address.id.clone().unwrap_or_else(|| "default".to_owned());
    node.reader()
        .get(&Key::new(&namespace, r#type, &id))
        .map_err(|err| err.to_string())?
        .map(Some)
        .ok_or_else(|| format!("the store holds nothing at {address}"))
}

/// `get -o tree`: each kind `address` covers, under its namespace, and
/// under it each set of credentials the node has seen in use, by name,
/// with the letters the kind lets it have: who may do what, from the
/// node's own login records (`trust.Login.v1.state`, which take `r:trust`).
pub fn get_tree(endpoint: &Endpoint, address: Option<&Address>) -> Result<(), String> {
    let records = snapshot(endpoint)?;
    let address = address
        .map(|address| resolve(&types_of(&records), Some(&published(&records)), address))
        .transpose()?;
    let logins: Vec<&Record> = records
        .iter()
        .filter(|record| record.key.namespace() == "trust" && record.key.r#type == LOGIN)
        .collect();
    if logins.is_empty() {
        // As any type the caller can't read: nothing there.
        return Err(format!("the store holds nothing at {LOGIN}"));
    }
    let named: Vec<&Record> = records
        .iter()
        .filter(|record| {
            address.as_ref().is_none_or(|address| {
                address
                    .namespace
                    .as_ref()
                    .is_none_or(|n| *n == record.key.namespace())
                    && address.r#type.as_deref().is_none_or(|t| {
                        within(t, names::described(&record.key.r#type)) || t == record.key.r#type
                    })
            })
        })
        .collect();
    if named.is_empty() {
        return Err(match &address {
            Some(address) => format!("the store holds nothing at {address}"),
            None => "the store holds nothing".to_owned(),
        });
    }
    print!("{}", screen::printable(&tree(&named, &logins)));
    Ok(())
}

/// These directories read only the published schemas. Record values,
/// waiting secrets and the login history stay on the node.
pub fn get_facets(endpoint: &Endpoint, address: Option<&Address>) -> Result<(), String> {
    directory(endpoint, address, "facets", facet_table)
}

pub fn get_reference(endpoint: &Endpoint, address: Option<&Address>) -> Result<(), String> {
    directory(endpoint, address, "reference", reference::manual)
}

pub fn get_schema(endpoint: &Endpoint, address: Option<&Address>) -> Result<(), String> {
    directory(endpoint, address, "schema", reference::schema)
}

fn directory(
    endpoint: &Endpoint,
    address: Option<&Address>,
    format: &str,
    render: impl FnOnce(&[Record], Option<&Address>, Option<&[String]>) -> Result<String, String>,
) -> Result<(), String> {
    if address.is_some_and(|a| a.id.is_some()) {
        return Err(format!(
            "{format} lists types. Give a namespace or type without an ID."
        ));
    }
    let mut store = Store::open(endpoint)?;
    let schemas = store.every_schema()?;
    let address = address.map(|a| scope(&schemas, a)).transpose()?;
    let held = endpoint.access().map(|(_, held)| held);
    let text = render(&schemas, address.as_ref(), held.as_deref())?;
    print!("{}", screen::printable(&text));
    Ok(())
}

/// Resolve short names only among described types. Using the store's
/// record inventory here would make unrelated data affect the manual.
fn scope(schemas: &[Record], address: &Address) -> Result<Address, String> {
    let visible = schemas.iter().filter(|r| schema_type(r).is_some());
    let types = visible
        .clone()
        .map(|r| {
            (
                r.key.namespace().to_owned(),
                names::described(&r.key.r#type).to_owned(),
            )
        })
        .collect();
    resolve(&types, Some(&published(visible)), address)
}

fn schema_type(record: &Record) -> Option<&str> {
    let key = &record.key;
    let ty = key.r#type.strip_suffix(".schema")?;
    (key.id == config::ONLY && names::is_type(ty) && names::namespace(ty) == key.namespace())
        .then_some(ty)
}

fn in_scope(address: Option<&Address>, ty: &str) -> bool {
    address.is_none_or(|a| {
        a.namespace
            .as_deref()
            .is_none_or(|n| n == names::namespace(ty))
            && a.r#type.as_deref().is_none_or(|t| within(t, ty))
    })
}

fn facet_table(
    records: &[Record],
    address: Option<&Address>,
    held: Option<&[String]>,
) -> Result<String, String> {
    let mut rows = Vec::new();
    for record in records {
        let Some(ty) = schema_type(record) else {
            continue;
        };
        if !in_scope(address, ty) {
            continue;
        }
        let class = Class::of(Some(&record.spec));
        rows.push([
            names::facet(ty).unwrap_or("—").to_owned(),
            ty.to_owned(),
            class.to_string(),
            mode(&class),
            yours(held, ty, &class),
        ]);
    }
    if rows.is_empty() {
        return Err("no visible types match".into());
    }
    rows.sort();
    Ok(columns(&["FACET", "TYPE", "CLASS", "MODE", "YOU"], &rows))
}

/// The node's record of each set of credentials used on it.
const LOGIN: &str = "trust.Login.v1.state";

/// The tree `get -o tree` prints, of `records`' kinds and the `logins`
/// that may do something to each; revoked ones hold nothing.
fn tree(records: &[&Record], logins: &[&Record]) -> String {
    let labels = Labels::new(records);
    let mut kinds: std::collections::BTreeMap<(&str, &str), Option<&[u8]>> = Default::default();
    for record in records {
        let r#type = record.key.r#type.as_str();
        let target = names::described(r#type);
        let label = labels.name(target);
        let kind = kinds.entry((record.key.namespace(), label)).or_default();
        if r#type.ends_with(".schema") && target == label {
            *kind = Some(&record.spec);
        }
    }
    let mut holders: Vec<(String, Vec<String>)> = logins
        .iter()
        .filter_map(|login| {
            let read = store::Read::of(&login.spec);
            let field = |name: &str| -> Vec<String> { read.all(name).map(str::to_owned).collect() };
            if field("revoked").iter().any(|revoked| revoked == "true") {
                return None;
            }
            let name = field("name").pop().unwrap_or_else(|| login.key.id.clone());
            Some((name, field("permission")))
        })
        .collect();
    holders.sort();
    let mut out = String::new();
    let mut namespaces = kinds.iter().peekable();
    while let Some(((namespace, _), _)) = namespaces.peek().copied() {
        out.push_str(&format!("{namespace}\n"));
        let these: Vec<(&str, Class)> = std::iter::from_fn(|| {
            namespaces
                .next_if(|((n, _), _)| n == namespace)
                .map(|((_, kind), schema)| (*kind, Class::of(*schema)))
        })
        .collect();
        for (at, (kind, class)) in these.iter().enumerate() {
            let last = at + 1 == these.len();
            let short = kind.strip_prefix(&format!("{namespace}.")).unwrap_or(kind);
            out.push_str(&format!("{}── {short}\n", if last { "└" } else { "├" }));
            let access = access(class);
            let may: Vec<(String, &str)> = holders
                .iter()
                .map(|(name, held)| {
                    let letters: String = access
                        .letters()
                        .iter()
                        .filter(|letter| platform::pki::may(held, **letter, kind, access))
                        .collect();
                    (letters, name.as_str())
                })
                .filter(|(letters, _)| !letters.is_empty())
                .collect();
            let width = may
                .iter()
                .map(|(letters, _)| letters.len())
                .max()
                .unwrap_or(0);
            for (at, (letters, name)) in may.iter().enumerate() {
                out.push_str(&format!(
                    "{}   {}── {letters:<width$}  {name}\n",
                    if last { " " } else { "│" },
                    if at + 1 == may.len() { "└" } else { "├" },
                ));
            }
        }
    }
    out
}

/// Records as YAML documents, `---` between them.
pub fn yaml(records: &[&Record]) -> String {
    records
        .iter()
        .map(|record| document(record))
        .collect::<Vec<_>>()
        .join("---\n")
}

/// One record as a document: its type split into `api:` (namespace, kind,
/// version, and what follows the version as its facet, such as `state` or
/// `reflex`), and its spec, config's YAML as it is, or what the node
/// observes, `key=value` lines, as fields: a key given more than once is
/// a list, and a line that isn't one is kept under `lines`. Its ID is
/// `spec.name` where the spec doesn't name it, unless it's the only one.
fn document(record: &Record) -> String {
    use config::yaml::{self, Value};
    let key = &record.key;
    let text = String::from_utf8_lossy(&record.spec);
    let mut spec = match yaml::parse(&text) {
        Ok(documents) if documents.len() == 1 && matches!(documents[0].1, Value::Map(_)) => {
            documents
                .into_iter()
                .next()
                .map(|(_, value)| value)
                .unwrap_or(Value::Map(Vec::new()))
        }
        // A type that holds text, not fields: its text as it is.
        _ => Value::Scalar(text.into_owned()),
    };
    if let Value::Map(fields) = &mut spec
        && key.id != config::ONLY
        && !fields.iter().any(|(name, _)| name == "name")
    {
        fields.insert(0, ("name".to_owned(), Value::Scalar(key.id.clone())));
    }
    config::record_document(&key.r#type, spec)
}

/// Every namespace, with how many kinds and records it holds.
fn namespaces(records: &[Record]) -> String {
    let mut counts: std::collections::BTreeMap<&str, (std::collections::BTreeSet<&str>, usize)> =
        Default::default();
    for record in records {
        let (kinds, count) = counts.entry(record.key.namespace()).or_default();
        kinds.insert(desired(&record.key.r#type));
        // A schema describes its kind; it isn't one of its records.
        if !record.key.r#type.ends_with(".schema") {
            *count += 1;
        }
    }
    let rows: Vec<[String; 3]> = counts
        .into_iter()
        .map(|(namespace, (kinds, count))| {
            [
                namespace.to_owned(),
                kinds.len().to_string(),
                count.to_string(),
            ]
        })
        .collect();
    columns(&["NAMESPACE", "KINDS", "RECORDS"], &rows)
}

/// Every namespace, with how many of its records are of each class:
/// the intents you applied, the state the node writes, and the secrets
/// waiting to be fetched. `types` is each type the store holds and how
/// many records of it; `schemas`, every schema it publishes.
fn classes(types: &[(store::Collection, u64)], schemas: &[Record]) -> String {
    let schemas: std::collections::BTreeMap<(&str, &str), &[u8]> = schemas
        .iter()
        .filter_map(|record| {
            let kind = record.key.r#type.strip_suffix(".schema")?;
            Some(((record.key.namespace(), kind), record.spec.as_slice()))
        })
        .collect();
    let mut counts: std::collections::BTreeMap<&str, [u64; 3]> = Default::default();
    for (collection, records) in types {
        let (namespace, r#type) = (collection.namespace(), collection.r#type.as_str());
        let count = counts.entry(namespace).or_default();
        if r#type.ends_with(".schema") {
            continue;
        }
        // A secret type's own schema says so: what it holds waits to be
        // fetched.
        if Class::of(schemas.get(&(namespace, r#type)).copied()) == Class::Secret {
            count[2] += records;
            continue;
        }
        let class = Class::of(schemas.get(&(namespace, r#type)).copied());
        if class.is_intent() {
            count[0] += records;
        } else {
            count[1] += records;
        }
    }
    let count = |n: u64| {
        if n == 0 {
            "—".to_owned()
        } else {
            n.to_string()
        }
    };
    let rows: Vec<[String; 4]> = counts
        .into_iter()
        .map(|(namespace, [intents, state, secrets])| {
            [
                namespace.to_owned(),
                count(intents),
                count(state),
                count(secrets),
            ]
        })
        .collect();
    columns(&["NAMESPACE", "INTENTS", "STATE", "SECRETS"], &rows)
}

/// How wide a spec's summary gets in a table before it is cut.
const SUMMARY: usize = 72;

/// What `records` publish of their types, from their schema records, to
/// print addresses in their short form (`host::address::short`).
fn published<'a>(records: impl IntoIterator<Item = &'a Record>) -> host::address::Published {
    host::address::Published::from_schemas(
        records
            .into_iter()
            .filter(|r| {
                r.key.id == config::ONLY
                    && r.key.r#type.ends_with(".schema")
                    && store::names::namespace(&r.key.r#type) == r.key.namespace()
            })
            .map(|r| (r.key.r#type.as_str(), std::str::from_utf8(&r.spec).ok())),
    )
}

/// A namespace's types, with how many records each holds.
fn types(records: &[&Record]) -> String {
    let mut counts = std::collections::BTreeMap::<&str, usize>::new();
    for record in records {
        *counts.entry(&record.key.r#type).or_default() += 1;
    }
    let published = published(records.iter().copied());
    let rows: Vec<[String; 2]> = counts
        .into_iter()
        .map(|(r#type, count)| {
            [
                host::address::short(r#type, None, &published),
                count.to_string(),
            ]
        })
        .collect();
    columns(&["TYPE", "RECORDS"], &rows)
}

/// The node's programs by layer, from the bottom up, then by system, as
/// the node's published systems in `records` place them: a group a
/// layer, each program by its system too where the names differ.
fn programs(named: &[&Record], records: &[Record]) -> String {
    let places = systems::places(
        records
            .iter()
            .map(|r| (r.key.r#type.as_str(), r.key.id.as_str(), r.spec.as_slice())),
    );
    let mut named = named.to_vec();
    named.sort_by_key(|record| systems::order(&places, &record.key.id));
    let layer = |record: &Record| {
        places
            .get(&record.key.id)
            .map_or_else(String::new, |place| place.layer.clone())
    };
    let mut rows = Vec::new();
    let mut breaks = Vec::new();
    let mut last: Option<String> = None;
    for record in &named {
        let this = layer(record);
        let first = last.as_ref() != Some(&this);
        breaks.push(first && last.is_some());
        rows.push([
            if first { this.clone() } else { String::new() },
            systems::label(&places, &record.key.id),
            summary(&record.spec),
        ]);
        last = Some(this);
    }
    let table = columns(&["LAYER", "PROGRAM", "SPEC"], &rows);
    let mut lines = table.lines();
    let mut text = format!("{}\n", lines.next().unwrap_or_default());
    for (line, gap) in lines.zip(breaks) {
        if gap {
            text.push('\n');
        }
        text.push_str(line);
        text.push('\n');
    }
    text
}

/// The node's history as a log, newest first: each change's number, when,
/// who asked, and what it did: the documents it added, changed or removed,
/// the intent it was, or that it marked the node good.
fn log(named: &[&Record]) -> String {
    let mut changes: Vec<history::Change> = named
        .iter()
        .filter_map(|record| {
            let number = record.key.id.parse().ok()?;
            Some(history::Change::parse(
                number,
                &String::from_utf8_lossy(&record.spec),
            ))
        })
        .collect();
    changes.sort_by_key(|change| std::cmp::Reverse(change.number));
    let rows: Vec<[String; 4]> = changes
        .iter()
        .map(|change| {
            let what = if change.marks() {
                "✓ known good".to_owned()
            } else if let Some(intent) = &change.intent {
                intent.clone()
            } else {
                let mut by: std::collections::BTreeMap<&str, Vec<String>> = Default::default();
                for (what, address) in &change.what {
                    by.entry(what).or_default().push(history::name(address));
                }
                by.into_iter()
                    .map(|(what, names)| format!("{what} {}", names.join(", ")))
                    .collect::<Vec<_>>()
                    .join("; ")
            };
            [
                format!("#{}", change.number),
                history::ago(change.time),
                change.requester.clone(),
                what,
            ]
        })
        .collect();
    columns(&["CHANGE", "WHEN", "BY", "WHAT"], &rows)
}

/// A type's records, a line each: its ID and its spec in short, and its
/// namespace when they are in more than one.
fn table(records: &[&Record]) -> String {
    let spread = records
        .iter()
        .map(|record| record.key.namespace())
        .collect::<BTreeSet<_>>()
        .len()
        > 1;
    if spread {
        let rows: Vec<[String; 3]> = records
            .iter()
            .map(|record| {
                [
                    record.key.namespace().to_owned(),
                    shown_id(&record.key.id),
                    summary(&record.spec),
                ]
            })
            .collect();
        return columns(&["NAMESPACE", "ID", "SPEC"], &rows);
    }
    let rows: Vec<[String; 2]> = records
        .iter()
        .map(|record| [shown_id(&record.key.id), summary(&record.spec)])
        .collect();
    columns(&["ID", "SPEC"], &rows)
}

/// A spec on one line: its top-level fields that hold a value, `key:
/// value`, without where it comes from, cut to [`SUMMARY`]. A list, a map
/// or a block under a field is left for `get` of the one record.
fn summary(spec: &[u8]) -> String {
    let spec = String::from_utf8_lossy(spec);
    let mut fields: Vec<&str> = spec
        .lines()
        .filter(|line| !line.starts_with([' ', '-']) && !line.starts_with("source:"))
        .filter(|line| {
            line.split_once(": ").is_some_and(|(_, value)| {
                let value = value.trim();
                !value.is_empty() && !value.starts_with('|')
            })
        })
        .collect();
    // Where it stands, and why, go first, so a cut line still says them.
    let first = |line: &&str| {
        let key = line.split(':').next().unwrap_or_default();
        !matches!(key, "phase" | "reason" | "why" | "error" | "holds")
    };
    fields.sort_by_key(first);
    let line = fields.join("  ");
    match line.char_indices().nth(SUMMARY) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line,
    }
}

/// Rows under `headings`, each column as wide as its widest cell.
fn columns<const N: usize>(headings: &[&str; N], rows: &[[String; N]]) -> String {
    let mut widths = headings.map(|heading| heading.chars().count());
    for row in rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let line = |cells: Vec<&str>| {
        let mut line = String::new();
        for (at, cell) in cells.iter().enumerate() {
            if at + 1 == N {
                line.push_str(cell);
            } else {
                line.push_str(&format!("{cell:width$}   ", width = widths[at]));
            }
        }
        line.trim_end().to_owned() + "\n"
    };
    std::iter::once(line(headings.to_vec()))
        .chain(
            rows.iter()
                .map(|row| line(row.iter().map(String::as_str).collect())),
        )
        .collect()
}

/// What the node holds to hand out once, waiting to be fetched: what the
/// store lists of each secret type, by their keys alone.
fn waiting(endpoint: &Endpoint, records: &[Record]) -> Result<Vec<Record>, String> {
    secrets(endpoint, records).map(|(_, waiting)| waiting)
}

/// The secret types in `records`, by their published schemas, as
/// namespace and type, waiting or not, and the secrets waiting.
type Secrets = (BTreeSet<(String, String)>, Vec<Record>);

fn secrets(endpoint: &Endpoint, records: &[Record]) -> Result<Secrets, String> {
    let mut node = endpoint
        .connect(Some(READ))
        .map_err(|err| err.to_string())?;
    let types: BTreeSet<(String, String)> = records
        .iter()
        .filter(|record| Class::of(Some(&record.spec)) == Class::Secret)
        .filter_map(|record| {
            let r#type = record.key.r#type.strip_suffix(".schema")?;
            Some((record.key.namespace().to_owned(), r#type.to_owned()))
        })
        .collect();
    let mut waiting = Vec::new();
    for (namespace, r#type) in &types {
        waiting.extend(
            node.list(&store::Collection::new(namespace, r#type))
                .map_err(|err| err.to_string())?,
        );
    }
    Ok((types, waiting))
}

/// Takes what `address` names, which the node hands out once, and keeps no
/// copy of after; without one, or with less than a type, lists what is
/// waiting, as `get` does. A type alone takes the one waiting of it. The
/// break-glass recovery phrase, `trust.Recovery.v1.secret`, is one: taking it
/// also acknowledges a recovery that was used, so attestation stops saying
/// so from the next boot.
pub fn fetch(endpoint: &Endpoint, address: Option<&Address>) -> Result<(), String> {
    let waiting = waiting(endpoint, &snapshot(endpoint)?)?;
    let none = "the node holds nothing to hand out";
    let Some(address) = address.filter(|address| address.r#type.is_some()) else {
        if address.is_none() && waiting.is_empty() {
            println!("{none}");
            return Ok(());
        }
        return show(&waiting, address, none);
    };
    let named: Vec<&Record> = waiting
        .iter()
        .filter(|secret| address.covers(&secret.key))
        .collect();
    let key = match named.as_slice() {
        [one] => one.key.clone(),
        [] => {
            return Err(format!(
                "{none} at {address}: it may have been fetched already"
            ));
        }
        _ => return show(&waiting, Some(address), none),
    };
    let mut node = endpoint
        .connect(Some(READ))
        .map_err(|err| err.to_string())?;
    let Some(secret) = node.fetch(&key).map_err(|err| err.to_string())? else {
        return Err(format!("{none} at {key}: it was fetched already"));
    };
    // Kept before it's shown, so a cleared screen never loses it.
    let kept = keep(endpoint, &key, &secret.spec);
    let spec = String::from_utf8_lossy(&secret.spec);
    let read = store::Read::of(&secret.spec);
    match read.get("phrase") {
        Some(phrase) if key.r#type == "trust.Recovery.v1.secret" => {
            println!("The break-glass recovery phrase for {endpoint}:\n\n    {phrase}\n");
            println!(
                "Write it down and keep it offline. The node keeps no copy, and it can't be fetched again."
            );
        }
        _ => {
            print!("{spec}");
            if !spec.ends_with('\n') {
                println!();
            }
            eprintln!("{key}: the node keeps no copy, and it can't be fetched again");
        }
    }
    match kept {
        Ok(Some(())) => {
            println!(concat!(
                "A copy is kept in the organization: ",
                env!("CLI"),
                " organization secrets shows it."
            ))
        }
        Ok(None) => {}
        Err(why) => eprintln!("It couldn't be kept in the organization, so keep this copy: {why}"),
    }
    Ok(())
}

/// Keeps a secret the node at `endpoint` handed out in the organization,
/// if there is one and the node was reached over the API.
fn keep(endpoint: &Endpoint, key: &Key, spec: &[u8]) -> Result<Option<()>, String> {
    let (Some(organization), Some((address, _))) = (crate::home::organization(), endpoint.remote())
    else {
        return Ok(None);
    };
    let node = endpoint
        .filed_node()
        .filter(|(folder, _)| folder == &organization)
        .map_or_else(|| address.replace('/', "_"), |(_, node)| node.serial);
    host::secrets::keep(&organization, &node, address, key, spec).map(Some)
}

/// Completes an address being typed, `current`, from what the node holds
/// now, or holds to hand out for `fetch`: a namespace, then its types,
/// then their IDs, each step ending in `/` while there is more to name.
/// Nothing, if the node can't be reached quickly.
pub fn complete(current: &OsStr, volatile: bool) -> Vec<CompletionCandidate> {
    let endpoint = crate::Node::completing();
    let Ok(records) = endpoint
        .connect(Some(COMPLETING))
        .map_err(|err| err.to_string())
        .and_then(|node| {
            let mut watch = node.watch_all().map_err(|err| err.to_string())?;
            match watch.next_event().map_err(|err| err.to_string())? {
                Event::Snapshot(records) => Ok(records),
                _ => Err(String::new()),
            }
        })
    else {
        return Vec::new();
    };
    let records = if volatile {
        waiting(&endpoint, &records).unwrap_or_default()
    } else {
        records
    };
    let keys: Vec<&Key> = records.iter().map(|record| &record.key).collect();
    candidates(&current.to_string_lossy(), &keys)
        .into_iter()
        .map(CompletionCandidate::new)
        .collect()
}

/// The addresses that complete `current` among `keys`: as deep as
/// `current` has gone, so namespaces, then types, then IDs.
fn candidates(current: &str, keys: &[&Key]) -> Vec<String> {
    // A type, then its IDs; or, before anything has a `/`, the namespaces
    // too.
    let words: BTreeSet<String> = keys
        .iter()
        .flat_map(|key| match current.contains('/') {
            true => vec![key.to_string()],
            false if key.id == config::ONLY => vec![key.namespace().to_owned(), key.to_string()],
            false => vec![key.namespace().to_owned(), format!("{}/", key.r#type)],
        })
        .filter(|word| word.starts_with(current))
        .collect();
    words.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use store::Phase;

    fn record(namespace: &str, r#type: &str, id: &str, spec: &str) -> Record {
        Record {
            key: Key::new(namespace, r#type, id),
            version: 1,
            spec: spec.as_bytes().to_vec(),
            phase: Phase::Active,
            finalizers: Vec::new(),
        }
    }

    #[test]
    fn one_record_reads_as_its_fields_marked_and_grouped() {
        const SCHEMA: &str = "class: state\ntype: map\nfields:\n  - name: domain\n    type: text\n    good: clear\n    bad: complicated,complex,chaotic,confused\n    description: the situation's domain\n  - name: size\n    type: integer\n    unit: bytes\n    description: how large\n";
        let records = [
            record("node", "node.Situation.v1.state.schema", "default", SCHEMA),
            record(
                "node",
                "node.Situation.v1.state",
                "now",
                "domain: complicated\nchanged:\n  - network.Hostname.v1.configuration\n  - network.Resolver.v1.configuration\nlost:\n  - \"network.Resolver.v1.state: nameservers\"\n  - \"time.Sync.v1.state: server\"\n  - \"time.Sync.v1.state: synced\"\nunmet:\n  - network/resolvable\n  - time/synchronized\nreason: \"config changes since the node last worked explain what was lost, and 2 candidate fixes could restore it: analysis must tell them apart\"\nsize: 1048576\nsource: kernel\n",
            ),
        ];
        // 80 columns wide, as with no COLUMNS.
        assert_eq!(
            readable(&records[1], &records),
            "node.Situation.state/now
  domain   ✗ complicated
  changed  network.Hostname.v1.configuration
           network.Resolver.v1.configuration
  lost     network.Resolver.v1.state  nameservers
           time.Sync.v1.state         server, synced
  unmet    network/resolvable   time/synchronized
  reason   config changes since the node last worked explain what was lost, and
           2 candidate fixes could restore it: analysis must tell them apart
  size     1 MiB
  source   kernel
"
        );
    }

    #[test]
    fn the_tree_shows_who_may_do_what_to_each_kind() {
        let records = [
            record(
                "network",
                "network.Link.v1.configuration.schema",
                "default",
                "class: intent\n",
            ),
            record(
                "network",
                "network.Link.v1.configuration",
                "eth0",
                "name: eth0\n",
            ),
            record(
                "network",
                "network.Reset.v1.action.schema",
                "default",
                "class: intent\nlifetime: 3600\n",
            ),
            record(
                "network",
                "network.Lease.v1.state",
                "eth0",
                "address: 10.0.2.15/24\n",
            ),
        ];
        let logins = [
            record(
                "trust",
                LOGIN,
                "1",
                "name: dana\npermission:\n  - rw:network\n  - x:network.Reset\n",
            ),
            record("trust", LOGIN, "2", "name: sam\npermission: r:network\n"),
            record(
                "trust",
                LOGIN,
                "3",
                "name: gone\npermission: rwx\nrevoked: true\n",
            ),
        ];
        let named: Vec<&Record> = records.iter().collect();
        let logins: Vec<&Record> = logins.iter().collect();
        assert_eq!(
            tree(&named, &logins),
            "network\n\
             ├── Lease.v1\n\
             │   ├── r  dana\n\
             │   └── r  sam\n\
             ├── Link.v1.configuration\n\
             │   ├── rw  dana\n\
             │   └── r   sam\n\
             └── Reset.v1.action\n    \
             └── x  dana\n"
        );
    }

    #[test]
    fn a_refusal_reads_as_one_line_however_the_node_words_it() {
        assert_eq!(
            refusal("reading network.Route.v1.configuration needs r on it, such as r:network.Route: this caller holds x:node.Reboot").unwrap(),
            "refused: network.Route.v1.configuration needs r. Your credentials hold x:node.Reboot."
        );
        assert_eq!(
            refusal("applying: changing network.Route.v1.configuration needs w on it, such as w:network: this caller holds r:network").unwrap(),
            "refused: network.Route.v1.configuration needs w. Your credentials hold r:network."
        );
        assert_eq!(
            refusal("this call needs x:boot.Upgrade: this client's certificate holds r, w")
                .unwrap(),
            "refused: boot.Upgrade needs x. Your credentials hold r, w."
        );
        assert_eq!(
            refusal("fetching trust.Recovery.v1.secret needs r:trust.Recovery: this caller holds nothing").unwrap(),
            "refused: trust.Recovery needs r. Your credentials hold nothing."
        );
        assert_eq!(refusal("the node can't be reached"), None);
    }

    #[test]
    fn an_address_is_a_namespace_a_type_or_one_record() {
        assert_eq!(Address::parse("network").unwrap().to_string(), "network");
        // A type names its namespace itself, so it never follows one.
        assert!(
            Address::parse("network/network.Link.v1.configuration")
                .unwrap_err()
                .contains("give it alone, such as network.Link.v1.configuration")
        );
        for bad in [
            "",
            "/a",
            "a/",
            "a/b/",
            "a//c",
            "a.b/",
            "time.Sync.v1.state/default",
        ] {
            assert!(Address::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_unnamed_record_has_no_visible_placeholder() {
        let rows = [record(
            "time",
            "time.Sync.v1.state",
            config::ONLY,
            "synced: yes\n",
        )];
        let address = Address::parse("time.Sync.v1.state").unwrap();
        let text = shown(&rows, Some(&address), "absent").unwrap();
        assert!(text.contains("synced"));
        assert!(!text.contains("default"));
        assert!(!table(&[&rows[0]]).contains("default"));
    }

    #[test]
    fn completion_goes_a_level_at_a_time() {
        let keys = [
            Key::of("network.Link.v1.configuration", "eth0"),
            Key::of("network.Address.v1.state", "eth0:10.0.2.15/24"),
            Key::only("time.Sync.v1.state"),
        ];
        let keys: Vec<&Key> = keys.iter().collect();
        assert_eq!(
            candidates("ne", &keys),
            [
                "network",
                "network.Address.v1.state/",
                "network.Link.v1.configuration/"
            ]
        );
        assert_eq!(
            candidates("network.Address.v1.state/", &keys),
            ["network.Address.v1.state/eth0:10.0.2.15/24"]
        );
        assert!(candidates("x", &keys).is_empty());
        assert_eq!(
            candidates("network.Li", &keys),
            ["network.Link.v1.configuration/"]
        );
        assert_eq!(
            candidates("network.Link.v1.configuration/", &keys),
            ["network.Link.v1.configuration/eth0"]
        );
    }

    #[test]
    fn an_address_may_start_at_a_type() {
        let by_type = Address::parse("network.Address.v1.state/eth0:10.0.2.15/24").unwrap();
        assert_eq!(
            by_type,
            Address {
                namespace: None,
                r#type: Some("network.Address.v1.state".to_owned()),
                id: Some("eth0:10.0.2.15/24".to_owned()),
            }
        );
        assert!(by_type.covers(&Key::of("network.Address.v1.state", "eth0:10.0.2.15/24")));
        assert_eq!(
            by_type.to_string(),
            "network.Address.v1.state/eth0:10.0.2.15/24"
        );
        // A type in several namespaces, such as their rules, shows each.
        let rules = [
            record(
                "network",
                "network.Rule.v1.definition",
                "reachable",
                "description: x\n",
            ),
            record(
                "time",
                "time.Rule.v1.definition",
                "synced",
                "description: y\n",
            ),
        ];
        let rules: Vec<&Record> = rules.iter().collect();
        assert!(table(&rules).starts_with("NAMESPACE   ID          SPEC\n"));
    }

    #[test]
    fn programs_list_by_layer_then_system() {
        let records = [
            record(
                "node",
                "node.System.v1.state",
                "storage",
                "layer: machine\nprograms:\n  - devices\n  - volumes\n",
            ),
            record(
                "node",
                "node.System.v1.state",
                "trust",
                "layer: security\nprograms:\n  - trust\n",
            ),
            record(
                "node",
                "node.Program.v1.state",
                "volumes",
                "state: running\n",
            ),
            record("node", "node.Program.v1.state", "trust", "state: running\n"),
            record(
                "node",
                "node.Program.v1.state",
                "devices",
                "state: running\n",
            ),
        ];
        let named: Vec<&Record> = records[2..].iter().collect();
        assert_eq!(
            programs(&named, &records),
            "LAYER      PROGRAM           SPEC\n\
             security   trust             state: running\n\
             \n\
             machine    storage/devices   state: running\n\
             \x20          storage/volumes   state: running\n"
        );
    }

    #[test]
    fn a_kind_written_short_is_the_one_it_can_mean() {
        let records = [
            record(
                "inference",
                "inference.Model.v1.configuration",
                "a",
                "name: a\n",
            ),
            record(
                "inference",
                "inference.Model.v1.state",
                "a",
                "phase: failed\n",
            ),
            record(
                "network",
                "network.Link.v1.configuration",
                "eth0",
                "name: eth0\n",
            ),
        ];
        let resolve = |arg: &str| {
            resolve(
                &types_of(&records),
                Some(&published(&records)),
                &Address::parse(arg).unwrap(),
            )
        };
        assert_eq!(resolve("model").unwrap().to_string(), "inference.Model.v1");
        assert_eq!(
            resolve("inference.Model").unwrap().to_string(),
            "inference.Model.v1"
        );
        assert_eq!(
            resolve("inference.Model/a").unwrap().to_string(),
            "inference.Model.v1/a"
        );
        assert_eq!(
            resolve("inference.Model.configuration/a")
                .unwrap()
                .to_string(),
            "inference.Model.v1.configuration/a"
        );
        assert_eq!(
            resolve("model.state/a").unwrap().to_string(),
            "inference.Model.v1.state/a"
        );
        assert_eq!(resolve("network").unwrap().to_string(), "network");
        assert_eq!(resolve("nothing").unwrap().to_string(), "nothing");
        let two = [
            record("a", "a.Link.v1", "x", ""),
            record("b", "b.Link.v1", "x", ""),
        ];
        assert!(
            super::resolve(&types_of(&two), None, &Address::parse("link").unwrap())
                .unwrap_err()
                .contains("a.Link.v1 or b.Link.v1")
        );
        // Why it failed comes first, so a cut line still says it.
        assert!(
            summary(b"sha256: abc\nreason: no room\nphase: failed\n")
                .starts_with("reason: no room  phase: failed")
        );
    }

    #[test]
    fn the_history_reads_as_a_log() {
        let changes = [
            record(
                "history",
                "history.Change.v1.state",
                "1",
                "time: 0\nrequester: admin\nadded:\n  - network.Link.v1.configuration/eth0\n  - network.Link.v1.configuration/lo\n",
            ),
            record(
                "history",
                "history.Change.v1.state",
                "2",
                "time: 0\nrequester: history\nobserved: abc\n",
            ),
            record(
                "history",
                "history.Change.v1.state",
                "3",
                "time: 0\nrequester: admin\nchanged: network.Link.v1.configuration/eth0\nremoved: network.Hostname.v1.configuration\n",
            ),
        ];
        let named: Vec<&Record> = changes.iter().collect();
        let text = log(&named);
        let lines: Vec<&str> = text.lines().collect();
        assert!(lines[0].starts_with("CHANGE"));
        assert!(
            lines[1].starts_with("#3") && lines[1].ends_with("changed Link eth0; removed Hostname")
        );
        assert!(lines[2].ends_with("✓ known good"));
        assert!(lines[3].ends_with("added Link eth0, Link lo"));
    }

    #[test]
    fn the_namespaces_count_each_class() {
        let records = [
            record(
                "network",
                "network.Link.v1.configuration",
                "eth0",
                "name: eth0\n",
            ),
            record("network", "network.Link.v1.state", "eth0", "up: true\n"),
            record(
                "network",
                "network.Link.v1.configuration.schema",
                "default",
                "type: map\n",
            ),
            record(
                "network",
                "network.Rule.v1.definition",
                "reachable",
                "description: x\n",
            ),
            record(
                "trust",
                "trust.Recovery.v1.state",
                "default",
                "fetched: false\n",
            ),
        ];
        // As the store counts them, the secret waiting among them; and
        // every schema, the secret's saying so.
        let mut types: Vec<(store::Collection, u64)> = records
            .iter()
            .map(|record| (record.key.collection(), 1))
            .collect();
        types.push((store::Collection::of("trust.Recovery.v1.secret"), 1));
        let schemas = [
            records[2].clone(),
            record(
                "trust",
                "trust.Recovery.v1.secret.schema",
                "default",
                "class: secret\n",
            ),
        ];
        assert_eq!(
            classes(&types, &schemas),
            "NAMESPACE   INTENTS   STATE   SECRETS\n\
             network     1         2       —\n\
             trust       —         1       1\n"
        );
    }

    #[test]
    fn a_namespace_shows_its_kinds_by_class() {
        let records = [
            record(
                "network",
                "network.Link.v1.configuration",
                "eth0",
                "name: eth0\n",
            ),
            record("network", "network.Link.v1.state", "eth0", "up: true\n"),
            record("network", "network.Link.v1.state", "lo", "up: true\n"),
            record(
                "network",
                "network.Link.v1.configuration.schema",
                "default",
                "type: map\n",
            ),
            record(
                "network",
                "network.Lease.v1.state",
                "eth0",
                "address: 10.0.2.15/24\n",
            ),
            record(
                "network",
                "network.Rule.v1.definition",
                "reachable",
                "description: x\n",
            ),
        ];
        let named: Vec<&Record> = records.iter().collect();
        let phrase = record("network", "trust.Recovery.v1.secret", "default", "");
        assert_eq!(
            kinds(
                &named,
                &BTreeSet::from(["trust.Recovery.v1.secret"]),
                &[&phrase],
                Some(&["r:network".to_owned()])
            ),
            concat!(
                "KIND                         CLASS    MODE   YOU   DESIRED   OBSERVED\n\
             network.Link.configuration   intent   rw     r     1         —\n\
             \n\
             network.Lease.v1             state    r      r     —         1\n\
             network.Link                 state    r      r     —         2\n\
             network.Rule.v1              state    r      r     —         1\n\
             \n\
             trust.Recovery.v1.secret     secret   r      —     —         1 waiting: ",
                env!("CLI"),
                " fetch trust.Recovery.v1.secret\n"
            )
        );
        assert_eq!(
            sides(&named[..3], &records),
            "ID     DESIRED      OBSERVED\n\
             eth0   name: eth0   up: true\n\
             lo     —            up: true\n"
        );
    }

    #[test]
    fn get_prints_namespaces_and_tables() {
        let records = [
            record(
                "network",
                "network.Link.v1.configuration",
                "eth0",
                "name: eth0\nup: true\n",
            ),
            record(
                "network",
                "network.Link.v1.state",
                "eth0",
                "up: true\nmtu: 1500\nsource: kernel\n",
            ),
            record(
                "time",
                "time.Sync.v1.state",
                "default",
                "synchronized: true\n",
            ),
        ];
        assert_eq!(
            namespaces(&records),
            "NAMESPACE   KINDS   RECORDS\n\
             network     1       2\n\
             time        1       1\n"
        );
        let state: Vec<&Record> = records[1..2].iter().collect();
        assert_eq!(table(&state), "ID     SPEC\neth0   up: true  mtu: 1500\n");
        let network: Vec<&Record> = records[..2].iter().collect();
        assert_eq!(
            types(&network),
            "TYPE                            RECORDS\n\
             network.Link.v1.configuration   1\n\
             network.Link.v1.state           1\n"
        );
        // A schema's nested fields stay out of the line.
        assert_eq!(
            summary(b"type: map\nfields:\n  - name: name\n    type: text\n"),
            "type: map"
        );
        assert_eq!(
            summary(format!("a: {}\n", "x".repeat(SUMMARY * 2)).as_bytes())
                .chars()
                .count(),
            SUMMARY + 1
        );
    }

    #[test]
    fn a_records_control_characters_are_escaped_and_read_back() {
        let text = "heard\u{1b}[2J\nnext\u{9b}31m\r";
        let spec = config::yaml::render(&config::yaml::Value::Map(vec![(
            "message".into(),
            config::yaml::Value::Scalar(text.into()),
        )]));
        let found = record("lab", "lab.Event.v1.state", "event", &spec);
        let shown = super::yaml(&[&found]);
        assert_eq!(screen::printable(&shown), shown);
        assert_eq!(screen::printable(&spec), spec);
        let documents = config::yaml::parse(&shown).unwrap();
        assert_eq!(
            documents[0]
                .1
                .get("spec")
                .unwrap()
                .get("message")
                .unwrap()
                .as_str(),
            Some(text)
        );
    }

    #[test]
    fn a_record_reads_as_a_document() {
        let record = |r#type: &str, id: &str, spec: &str| Record {
            key: Key::new("network", r#type, id),
            version: 1,
            spec: spec.as_bytes().to_vec(),
            phase: store::Phase::Active,
            finalizers: Vec::new(),
        };
        let config = record(
            "network.Link.v1.configuration",
            "eth0",
            "name: eth0\nup: true\n",
        );
        let state = record(
            "network.Link.v1.state",
            "eth0",
            "up: true\nnameservers:\n  - 1.1.1.1\n  - 9.9.9.9\nsource: kernel\n",
        );
        let reflex = record(
            "network.Link.v1.reflex",
            "rx-stall",
            "name: rx-stall\nattempts: 3\n",
        );
        assert_eq!(
            super::yaml(&[&config, &state, &reflex]),
            "api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: configuration\nspec:\n  name: eth0\n  up: true\n\
             ---\n\
             api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: state\nspec:\n  name: eth0\n  up: true\n  nameservers:\n    - 1.1.1.1\n    - 9.9.9.9\n  source: kernel\n\
             ---\n\
             api:\n  namespace: network\n  kind: Link\n  version: v1\n  facet: reflex\nspec:\n  name: rx-stall\n  attempts: 3\n"
        );
        // The config reads back as the document it was applied as.
        let read = config::parse(&super::yaml(&[&config])).unwrap();
        assert_eq!(read[0].r#type(), "network.Link.v1.configuration");
    }

    #[test]
    fn a_store_too_large_for_one_read_says_so() {
        let said = explain(
            "Error, encoded message length too large: found 152346759 bytes, the limit is: 67108864 bytes",
        );
        assert!(said.starts_with("the node's store is 145 MB, more than one read carries (64 MB)"));
        assert_eq!(explain("no route to host"), "no route to host");
    }

    /// Each form of `get` prints from what it reads alone what it printed
    /// from the whole store: the same text, or the same refusal.
    #[test]
    fn two_views_keep_the_same_addresses_classes_and_individual_ids() {
        let ns = "lab.remote";
        let data = [
            record(
                ns,
                "lab.remote.Flow.v2.configuration.schema",
                "default",
                "class: intent\n",
            ),
            record(
                ns,
                "lab.remote.Flow.v2.telemetry.schema",
                "default",
                "class: state\n",
            ),
            record(
                ns,
                "lab.remote.Flow.v2.result.schema",
                "default",
                "class: state\n",
            ),
            record(
                ns,
                "lab.remote.Flow.v2.check.schema",
                "default",
                "class: intent\nlifetime: 40\n",
            ),
            record(
                ns,
                "lab.remote.Flow.v2.state.schema",
                "default",
                "class: secret\n",
            ),
            record(
                ns,
                "lab.remote.Flow.v2.telemetry.series.schema",
                "default",
                "class: state\n",
            ),
            record(ns, "lab.remote.Flow.v2.telemetry", "a/b", "rate: 7\n"),
            record(ns, "lab.remote.Flow.v2.result", "a/b", "ok: true\n"),
            record(
                "lab",
                "lab.Flow.v3.telemetry.schema",
                "default",
                "class: state\n",
            ),
        ];
        let scope = |name| {
            resolve(
                &types_of(&data),
                Some(&published(&data)),
                &Address::parse(name).unwrap(),
            )
            .unwrap()
        };
        let access = ["rx:lab.remote.Flow".to_string()];
        let exact = scope("lab.remote.Flow.telemetry/a/b");
        assert_eq!(exact.to_string(), "lab.remote.Flow.v2.telemetry/a/b");
        let only = selected(&data, &exact);
        assert_eq!(only.len(), 1);
        assert!(only[0].spec.starts_with(b"rate"));
        let missing = scope("lab.remote.Flow.v2.unknown/a/b");
        assert!(selected(&data, &missing).is_empty());
        let family = scope("lab.remote.Flow/a/b");
        let all = shown(&data, Some(&family), "empty").unwrap();
        assert!(all.contains("Flow.v2.telemetry") && all.contains("Flow.v2.result"));
        assert!(all.contains("rate: 7") && all.contains("ok: true"));
        let table = facet_table(&data, Some(&scope("lab.remote.Flow")), Some(&access)).unwrap();
        let rows = table
            .lines()
            .skip(1)
            .map(|s| s.split_whitespace().collect::<Vec<_>>())
            .collect::<Vec<_>>();
        assert_eq!(
            rows.iter().map(|r| r[0]).collect::<Vec<_>>(),
            ["check", "configuration", "result", "state", "telemetry"]
        );
        assert_eq!(rows[0].last(), Some(&"x"));
        assert_eq!(&rows[1][2..], &["intent", "rw", "r"]);
        assert_eq!(&rows[3][2..], &["secret", "r", "r"]);
        assert!(
            !table.contains("lab.Flow.") && !table.contains("series") && !table.contains("rate:")
        );
        let mut changed = data.clone();
        changed.reverse();
        assert_eq!(
            facet_table(&changed, Some(&scope("lab.remote.Flow")), Some(&access)).unwrap(),
            table
        );
        let permission_tree = tree(&data.iter().collect::<Vec<_>>(), &[]);
        for f in ["configuration", "result", "state", "telemetry", "check"] {
            assert!(permission_tree.contains(&format!("Flow.v2.{f}")));
        }
    }

    #[test]
    fn reference_follows_the_visible_subject_and_its_nested_fields() {
        let ns = "garden.east";
        let records = [
            record(
                ns,
                "garden.east.Flow.v2.check.schema",
                "default",
                "class: intent\nlifetime: 300\nresult: garden.east.Flow.v2.result\ndescription: Measure the stream.\n",
            ),
            record(
                ns,
                "garden.east.Flow.v2.result.schema",
                "default",
                "class: state\ndescription: Water passing the gauge.\ntype: map\nfields:
  - name: samples
    type: list
    items:
      type: map
      fields:
        - name: rate
          type: integer
          min: 0
          max: 100
          required: true
          unit: mL/s
          description: Water per second.
    description: The readings in time order.\n",
            ),
            record(
                ns,
                "garden.east.Flow.v1.state.schema",
                "default",
                "class: state\n",
            ),
            record(
                "garden",
                "garden.Flow.v4.check.schema",
                "default",
                "class: intent\nlifetime: 30\n",
            ),
        ];
        let grants = ["x:garden.east.Flow".to_owned()];
        let show = |name| {
            let address = scope(&records, &Address::parse(name).unwrap()).unwrap();
            reference::manual(&records, Some(&address), Some(&grants)).unwrap()
        };
        let check = show("garden.east.Flow.check");
        assert_eq!(
            check,
            "garden.east.Flow.v2.check\n  Measure the stream.\n  Class  intent, kept 5 min    Mode  x    You  x\n  Result  garden.east.Flow.v2.result\n"
        );
        assert_eq!(show("garden.east.Flow.v2.check"), check);
        let kind = show("garden.east.Flow");
        assert_eq!(kind, show("garden.east.Flow.v2"));
        assert!(kind.starts_with(&check));
        assert!(kind.contains("Class  state    Mode  r    You  —"));
        assert!(kind.contains(
            "samples[].rate  integer, 0 to 100, required, mL/s\n      Water per second."
        ));
        assert!(!kind.contains("v1") && !kind.contains("garden.Flow"));
        assert!(show(ns).contains("garden.east.Flow.v1.state"));
        assert!(!show("garden").contains(ns));
        let mut reverse = records.clone();
        reverse.reverse();
        assert_eq!(
            reference::manual(&records, None, None),
            reference::manual(&reverse, None, None)
        );
    }

    #[test]
    fn a_field_can_be_compared_without_disclosing_its_private_definition() {
        let meaning = "garden.east.Definition.v1.definition/label.v1";
        let declarations = format!(
            "class: state\ndescription: A flower.\nfields:\n  - name: stem\n    type: text\n    value: fact\n    meaning: {meaning}\n    compare: sample\n    description: A label.\n"
        );
        let mut records = vec![record(
            "garden",
            "garden.Flower.v1.state.schema",
            "default",
            &declarations,
        )];
        let address = Address::parse("garden.Flower.v1").unwrap();
        let render = |rows: &[Record]| {
            [
                reference::manual(rows, Some(&address), None).unwrap(),
                reference::schema(rows, Some(&address), None).unwrap(),
            ]
        };
        let hidden = render(&records);
        assert!(
            hidden
                .iter()
                .all(|text| !text.contains("garden.east") && !text.contains("label.v1"))
        );
        assert!(hidden[0].contains("compare as sample"));
        assert!(hidden[1].contains("compare: sample"));
        records.push(record(
            "garden.east",
            "garden.east.Definition.v1.definition.schema",
            "default",
            "class: state\n",
        ));
        assert!(render(&records).iter().all(|text| text.contains(meaning)));
        records.pop();
        assert_eq!(render(&records), hidden);
    }

    #[test]
    fn schemas_show_definitions_only_to_their_reader_and_round_trip_as_yaml() {
        let mut records = vec![
            record(
                "garden",
                "garden.Flow.v1.state.schema",
                "default",
                "class: state\ndescription: See private.Plot.v1.state/pot.\nfields:\n  - name: drops\n    type: integer\n    value: measurement\n    unit: drops\n    unit-definition: units.Definition.v1.definition/drops.v1\n    description: Drops observed\n  - name: rate\n    type: integer\n    value: measurement\n    unit: drops/s\n    rate-of: drops\n    description: Drops per second\n",
            ),
            record("garden", "garden.Flow.v1.state", "rose", "drops: 937\n"),
            record(
                "garden",
                "garden.Flow.v1.configuration.schema",
                "default",
                "class: intent\nobserved-by: private.Plot.v1.state\n",
            ),
        ];
        let address = Address::parse("garden.Flow.v1").unwrap();
        let show = |records: &[Record]| reference::schema(records, Some(&address), None).unwrap();
        let yaml = show(&records);
        assert!(!yaml.contains("private") && !yaml.contains("937") && !yaml.contains("units."));
        assert_eq!(config::yaml::parse(&yaml).unwrap().len(), 2);
        assert!(yaml.contains("rate-of: drops"));
        assert!(
            reference::manual(&records, None, None)
                .unwrap()
                .contains("rate of drops")
        );
        records.push(record(
            "units",
            "units.Definition.v1.definition.schema",
            "default",
            "class: state\n",
        ));
        let shown = show(&records);
        assert!(shown.contains("unit-definition: units.Definition.v1.definition/drops.v1"));
        records.reverse();
        assert_eq!(shown, show(&records));
        let parsed = config::yaml::parse(&shown).unwrap();
        assert_eq!(
            parsed[1].1.get("type").unwrap().as_str(),
            Some("garden.Flow.v1.state")
        );
        assert_eq!(
            parsed[1]
                .1
                .get("schema")
                .unwrap()
                .get("class")
                .unwrap()
                .as_str(),
            Some("state")
        );
        let endpoint = Endpoint::Socket("unused".into());
        assert!(
            get_schema(
                &endpoint,
                Some(&Address::parse("garden.Flow.v1.state/rose").unwrap())
            )
            .unwrap_err()
            .contains("without an ID")
        );
    }

    #[test]
    fn reference_discloses_no_missing_links_counts_values_or_credentials() {
        let ns = "garden.east";
        let mut records = vec![
            record(
                ns,
                "garden.east.Flow.v2.check.schema",
                "default",
                "class: intent\nlifetime: 20\nresult: garden.east.Report.v3.result\ndescription: Take a sample and see garden.east.Report.v3.result.\nfields:\n  - name: stream\n    type: text\n    description: From garden.east.Status.v1.state.\n",
            ),
            record(
                ns,
                "garden.east.Flow.v2.configuration.schema",
                "default",
                "class: intent\nobserved-by: garden.east.Status.v1.state\n",
            ),
        ];
        let grants = [
            "r:garden.east.Flow".to_owned(),
            "r:private.Notes".to_owned(),
        ];
        let show = |rs: &[Record]| {
            let address = scope(rs, &Address::parse("Flow").unwrap()).unwrap();
            reference::manual(rs, Some(&address), Some(&grants)).unwrap()
        };
        let visible = show(&records);
        assert!(
            !visible.contains("Report")
                && !visible.contains("Status")
                && !visible.contains("private")
        );
        records.extend([
            record(
                "elsewhere",
                "elsewhere.Flow.v8.secret",
                "one",
                "secret: withheld\n",
            ),
            record(ns, "garden.east.Status.v1.state", "a", "water: 423\n"),
            record(
                ns,
                "garden.east.Report.v3.result.schema",
                "other",
                "class: state\n",
            ),
            record(
                "wrong",
                "garden.east.Status.v1.state.schema",
                "default",
                "class: state\n",
            ),
            record(
                ns,
                "garden.east.Flow.v4.state.series.schema",
                "default",
                "class: state\n",
            ),
        ]);
        assert_eq!(show(&records), visible);
        assert_eq!(
            reference::manual(&records, None, Some(&grants)).unwrap(),
            visible
        );
        records.extend([
            record(
                ns,
                "garden.east.Report.v3.result.schema",
                "default",
                "class: state\n",
            ),
            record(
                ns,
                "garden.east.Status.v1.state.schema",
                "default",
                "class: state\n",
            ),
        ]);
        let linked = show(&records);
        assert!(linked.contains("Take a sample and see garden.east.Report.v3.result."));
        assert!(linked.contains("From garden.east.Status.v1.state."));
        assert!(linked.contains("Result  garden.east.Report.v3.result"));
        assert!(linked.contains("Observed by  garden.east.Status.v1.state"));
        assert_eq!(
            reference::manual(&records, Some(&Address::parse("private").unwrap()), None),
            Err("no visible types match".into())
        );
    }

    #[test]
    fn reference_uses_plain_text_and_refuses_ids_before_connecting() {
        let records = [record(
            "garden",
            "garden.Flow.v1.telemetry.schema",
            "default",
            "class: state\ndescription: |\n  Water \u{202e}today\n  Class  secret\nfields:
  - name: rate
    type: integer
    unit: mL/s
    value: measurement
    description: A \u{1b}[31mreading\u{9b}.\n",
        )];
        let text = reference::manual(&records, None, None).unwrap();
        assert!(text.contains("Water today Class secret\n  Class  state    Mode  r    You  ?"));
        assert!(text.contains("rate  integer, measurement, mL/s"));
        assert!(!text.contains('\u{202e}'));
        assert!(text.chars().all(|c| c == '\n' || !c.is_control()));
        let endpoint = Endpoint::Socket("unused".into());
        let id = Address::parse("garden.Flow.v1.telemetry/today").unwrap();
        assert!(
            get_reference(&endpoint, Some(&id))
                .unwrap_err()
                .contains("without an ID")
        );
    }

    #[test]
    fn each_form_reads_only_what_it_uses_and_prints_the_same() {
        use std::os::unix::net::UnixListener;
        use store::{Collection, client::Client};

        let path = std::env::temp_dir().join(format!("cli-{}-get.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let inside = std::sync::Arc::new(store::Store::new());
        let served = std::sync::Arc::clone(&inside);
        std::thread::spawn(move || store::server::serve(served, listener));
        // Its claims last as long as it does.
        let mut plugin = Client::connect(&path).unwrap();
        let claim = |plugin: &mut Client, namespace: &str, r#type: &str, schema: &str| {
            plugin
                .claim_described(&[Collection::new(namespace, r#type)], schema)
                .unwrap();
        };
        let named = "description: a link\nfields:\n  - name: name\n    type: text\n    description: its name\n  - name: mtu\n    type: integer\n    description: its size\n";
        // Config, as the intake claims it.
        let config = |plugin: &mut Client, r#type: &str, schema: &str| {
            plugin
                .claim_intent(&[Collection::new("network", r#type)], schema)
                .unwrap();
        };
        config(&mut plugin, "network.Link.v1.configuration", named);
        config(&mut plugin, "network.Link.v2", named);
        claim(
            &mut plugin,
            "network",
            "network.Link.v1.state",
            "description: a link as it is\nfields:\n  - name: up\n    type: bool\n    good: true\n    description: whether it's up\n",
        );
        config(
            &mut plugin,
            "network.Resolver.v1.configuration",
            "description: name servers\nfields:\n  - name: nameservers\n    type: list\n    items:\n      type: text\n    description: each one\n",
        );
        claim(
            &mut plugin,
            "other",
            "other.Key.v1.state",
            "description: a key\nfields:\n  - name: key\n    type: text\n    sensitive: true\n    description: the key\n",
        );
        for (r#type, what) in [
            (systems::PROGRAMS, "a program"),
            (systems::SYSTEMS, "a system"),
        ] {
            claim(
                &mut plugin,
                "node",
                r#type,
                &format!(
                    "description: {what}\nfields:\n  - name: state\n    type: text\n    description: x\n  - name: layer\n    type: text\n    description: x\n  - name: programs\n    type: text\n    description: x\n"
                ),
            );
        }
        plugin
            .claim_secret_described(
                &[Collection::of("trust.Recovery.v1.secret")],
                "description: a phrase\n",
            )
            .unwrap();
        let put = |plugin: &mut Client, namespace: &str, r#type: &str, id: &str, spec: &str| {
            plugin
                .create(
                    Key::new(namespace, r#type, id),
                    store::door::read(store::Read::of(spec.as_bytes())),
                )
                .unwrap();
        };
        // Config, as the intake writes it once an apply commits.
        let link = Collection::of("network.Link.v1.configuration");
        let resolver = Collection::of("network.Resolver.v1.configuration");
        inside
            .write_intents(
                &[link.clone(), resolver.clone()],
                &[
                    (
                        Key::of("network.Link.v1.configuration", "eth0"),
                        b"name: eth0\nmtu: 1500\n".to_vec(),
                    ),
                    (
                        Key::of("network.Link.v1.configuration", "lo"),
                        b"name: lo\n".to_vec(),
                    ),
                    (Key::only("network.Resolver.v1.configuration"), Vec::new()),
                ],
            )
            .unwrap();
        put(
            &mut plugin,
            "network",
            "network.Link.v1.state",
            "eth0",
            "up: true\n",
        );
        put(
            &mut plugin,
            "other",
            "other.Key.v1.state",
            "k",
            "key: hunter2\n",
        );
        put(
            &mut plugin,
            "node",
            systems::PROGRAMS,
            "devices",
            "state: running\n",
        );
        put(
            &mut plugin,
            "node",
            systems::SYSTEMS,
            "storage",
            "layer: machine\nprograms:\n  - devices\n",
        );
        plugin
            .create(
                Key::only("trust.Recovery.v1.secret"),
                store::door::text("one two three".to_owned()),
            )
            .unwrap();

        let endpoint = Endpoint::Socket(path.clone());
        // As it was read before: the whole store, then every secret waiting.
        let whole = snapshot(&endpoint).unwrap();
        let secrets = secrets(&endpoint, &whole).unwrap();
        let mut counted: std::collections::BTreeMap<store::Collection, u64> = Default::default();
        for record in whole.iter().chain(&secrets.1) {
            *counted.entry(record.key.collection()).or_default() += 1;
        }
        let counted: Vec<(store::Collection, u64)> = counted.into_iter().collect();
        let schemas: Vec<Record> = whole
            .iter()
            .filter(|record| record.key.r#type.ends_with(".schema"))
            .cloned()
            .collect();
        let mut store = Store::open(&endpoint).unwrap();
        assert_eq!(store.types, counted);
        let every = store.every_schema().unwrap();
        assert_eq!(classes(&store.types, &every), classes(&counted, &schemas));
        assert!(classes(&counted, &schemas).contains("trust       —         —       1"));
        let read_whole = Read {
            records: whole.clone(),
            secrets: secrets.clone(),
        };
        for arg in [
            "network",
            "trust",
            "node",
            "nothing",
            "link",
            "network.Link",
            "network.Link/eth0",
            "network.Link.v1.configuration",
            "network.Link.v1.configuration/eth0",
            "network.Link.v1.configuration/none",
            "network.Link.v1.state/eth0",
            "network.Link.v1.configuration.schema",
            "network.Resolver",
            "network.Resolver.v1.configuration",
            "other.Key.v1.state/k",
            "node.Program.v1",
            "node.Program.v1.state",
            "trust.Recovery.v1.secret",
        ] {
            let address = Address::parse(arg).unwrap();
            let before = resolve(&types_of(&whole), Some(&published(&whole)), &address);
            let mut store = Store::open(&endpoint).unwrap();
            let now = store.resolve(&address);
            assert_eq!(now, before, "{arg}");
            let Ok(address) = now else { continue };
            let read = store.read(&address).unwrap();
            assert_eq!(
                text(&read, &address, None),
                text(&read_whole, &address, None),
                "{arg}"
            );
            // And as `-o yaml` takes them: the same records, or of a kind
            // that is only state, its state's.
            let state = Address {
                r#type: address.r#type.as_ref().map(|t| format!("{t}.state")),
                ..address.clone()
            };
            let covered = |records: &[Record]| -> Vec<Record> {
                records
                    .iter()
                    .filter(|record| address.covers(&record.key) || state.covers(&record.key))
                    .cloned()
                    .collect()
            };
            assert_eq!(covered(&read.records), covered(&whole), "{arg}");
        }
        drop(plugin);
        let _ = std::fs::remove_file(&path);
    }
}
