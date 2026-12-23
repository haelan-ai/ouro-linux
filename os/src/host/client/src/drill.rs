// SPDX-License-Identifier: MPL-2.0

//! Drills: a drill breaks one thing on a practice node on purpose, so a
//! person can find it by hand. A drill is a file, read here, and the wrong
//! value it plants is worked out here from what the node publishes: the
//! kind's own schema and the value the node is using now. One reader and
//! one way of picking, for the CLI and any client that links this library,
//! such as the app.
//!
//! ```yaml
//! name: a typo in your newest change
//! ask: Names stopped resolving. Find out why.
//! domain: clear
//! change:
//!   kind: network.Resolver.v1.configuration
//!   field: nameservers
//!   how: near
//! shows: network/resolvable
//! ```
//!
//! `name` and `ask` are shown to the person; `domain` is handed to the
//! caller as it is. `change` says what is broken: one top-level field of a
//! config kind's spec, and how its wrong value is picked; or whole
//! documents, as apply takes them, for a value no drawing gives. `shows` is
//! the condition that stops holding once it is.
//!
//! A drill may also say what comes before its change, `hidden`: whole
//! documents, as apply takes them, applied first as one change of their
//! own, that break nothing yet. Then the change, as another.
//!
//! ```yaml
//! hidden:
//!   - api:
//!       namespace: network
//!       kind: Route
//!       version: v1
//!       facet: configuration
//!     spec:
//!       name: lab
//!       to: 1.0.0.0/8
//!       via: 192.168.1.254
//! ```
//!
//! For drawn changes the player picks the value from the schema's types
//! by a seed. The same file, seed and real value give the same wrong value.
//! A local evaluator can also check the outcome using published observations.
//!
//! The player starts a drill only on a node that holds the practice mark
//! (`node.Practice.v1.configuration`), where every condition holds and
//! the latest known-good observation covers the live configuration.
//! It keeps the starting change, the
//! way back, in a note on the person's computer ([`Note`]), plants one
//! ordinary signed change, and returns once the node shows it. Stopping
//! puts the config back as it was then, with `config revert`'s own logic
//! ([`crate::history::prepare_revert`]). The node keeps no drill state, and
//! nothing sent to it names a drill.
//!
//! An optional `expect` grades a review on this computer. Its answers never
//! enter any submission. See [grade] for the checks before and after approval.

use std::{
    net::Ipv4Addr,
    path::{Path, PathBuf},
    time::Duration,
};

use config::schema::check_published;
use config::yaml::{self, Value};
use store::{Key, client::Client};

use crate::{
    endpoint::Endpoint,
    history::{self, History, Revert, Reverting},
    organization,
};

mod evaluation;
pub use evaluation::{Evidence, Expectation, Grade, PracticeRun, Verdict, grade, graded_run};

/// A drill, as its file says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drill {
    /// What it is, in a few words, shown to the person.
    pub name: String,
    /// What the person is asked to find, shown to them.
    pub ask: String,
    /// Kept as written, for the caller: the drill doesn't judge it.
    pub domain: String,
    /// What comes first, as a change of its own that breaks nothing yet:
    /// none for most drills.
    pub hidden: Vec<config::Document>,
    /// What it breaks, and how.
    pub change: Change,
    /// The condition that stops holding once it is broken, as
    /// `<namespace>/<name>`.
    pub shows: String,
    /// The host's answer key. Only the human-facing runner reads it.
    pub expect: Option<Expectation>,
}

/// What a drill breaks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
    /// One top-level field of a config kind's spec, its wrong value drawn.
    Drawn {
        /// The config kind's address, such as `network.Resolver.v1.configuration`.
        kind: String,
        /// The field of its spec.
        field: String,
        /// How the wrong value is picked.
        how: How,
    },
    /// Whole documents, as apply takes them, applied as one change.
    Documents(Vec<config::Document>),
    /// Nothing on the node: a part outside it, which the person runs on
    /// their own computer, given as the file's `outside`. Two commands for
    /// the person, said and never run: the part working, then half working.
    Outside {
        /// The command for the part working.
        good: String,
        /// The command for the part half working, the trouble itself.
        trouble: String,
    },
}

/// How a wrong value is picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// Another value of the same type that a person would read as a slip
    /// of the real one ([`near`]).
    Near,
}

/// A drill file's keys, each required.
const KEYS: [&str; 4] = ["name", "ask", "domain", "shows"];

/// Its keys that may be left out; it has exactly one of `change` and
/// `outside`.
const OPTIONAL: [&str; 4] = ["hidden", "change", "outside", "expect"];

/// Its outside part's keys, each required.
const OUTSIDE_KEYS: [&str; 2] = ["good", "trouble"];

/// Its change's keys, each required.
const CHANGE_KEYS: [&str; 3] = ["kind", "field", "how"];

impl Drill {
    /// The drill `text` describes, or why it describes none: exactly the
    /// keys a drill file has, each given, and no other.
    pub fn read(text: &str) -> Result<Self, String> {
        // Explain which required field the author left empty before
        // empty settings are treated as absent.
        let documents =
            yaml::parse_for_validation(text).map_err(|err| format!("the drill file: {err}"))?;
        let [(_, document)] = documents.as_slice() else {
            return Err("a drill file holds one document".to_owned());
        };
        let top = keys(document, "", &KEYS, &OPTIONAL)?;
        let hidden = match top.given("hidden") {
            Some(hidden) => self::documents(hidden, "hidden")?,
            None => Vec::new(),
        };
        let change = match (top.given("change"), top.given("outside")) {
            (Some(documents @ Value::List(_)), None) => {
                Change::Documents(self::documents(documents, "change")?)
            }
            (Some(drawn), None) => drawn_change(drawn)?,
            (None, Some(outside)) => {
                let outside = keys(outside, "outside.", &OUTSIDE_KEYS, &[])?;
                Change::Outside {
                    good: text_of(outside.get("good")?, "outside.good")?.to_owned(),
                    trouble: text_of(outside.get("trouble")?, "outside.trouble")?.to_owned(),
                }
            }
            (Some(_), Some(_)) => {
                return Err(
                    "the drill file has both change and outside: a drill has one of them"
                        .to_owned(),
                );
            }
            (None, None) => return Err("the drill file has no change or outside".to_owned()),
        };
        let shows = text_of(top.get("shows")?, "shows")?;
        condition(shows)?;
        Ok(Self {
            name: text_of(top.get("name")?, "name")?.to_owned(),
            ask: text_of(top.get("ask")?, "ask")?.to_owned(),
            domain: text_of(top.get("domain")?, "domain")?.to_owned(),
            hidden,
            change,
            shows: shows.to_owned(),
            expect: top
                .given("expect")
                .map(|source| Expectation::for_drill(source, shows))
                .transpose()?,
        })
    }

    /// What the drill breaks on the node `node`, read from what it
    /// publishes: for a drawn change, the kind, by its full type; the
    /// field's schema, from the kind's; and the value the node is using
    /// now, from the kind's state; none for whole documents, which the
    /// node's owners judge as they're applied. Refused if the node
    /// publishes no such config kind or field, or no condition `shows`.
    pub fn against(&self, node: &mut Client) -> Result<Option<Target>, String> {
        let shown = |node: &mut Client| {
            let (on, name) = condition(&self.shows)?;
            let conditions = node.conditions(Some(&on)).map_err(|err| err.to_string())?;
            if !conditions.iter().any(|c| c.name == name) {
                return Err(format!(
                    "the node publishes no condition {}: the drill can't show",
                    self.shows
                ));
            }
            Ok(())
        };
        let Change::Drawn { kind, field, .. } = &self.change else {
            shown(node)?;
            return Ok(None);
        };
        let types = node.types(None).map_err(|err| err.to_string())?;
        let published = crate::address::Published::from_schemas(
            types
                .iter()
                .map(|(collection, ..)| (collection.r#type.as_str(), None)),
        );
        let r#type = published.concrete(kind)?.r#type;
        let namespace = store::names::namespace(&r#type).to_owned();
        shown(node)?;

        let read = |node: &mut Client, r#type: String| {
            node.get(&Key::new(&namespace, &r#type, config::ONLY))
                .map(|record| record.map(|record| record.spec))
                .map_err(|err| err.to_string())
        };
        let schema = read(node, format!("{type}.{}", config::SCHEMA))?
            .ok_or_else(|| format!("the node publishes no schema for {type}"))?;
        let observation = store::telemetry::companion(
            &store::Collection::new(&namespace, &r#type),
            types.iter().map(|(collection, ..)| collection),
            |ty| read(node, ty.to_owned()),
        )?;
        let state = match observation {
            Some(ty) => read(node, ty.to_owned())?.unwrap_or_default(),
            None => Vec::new(),
        };
        target(&r#type, &String::from_utf8_lossy(&schema), field, &state).map(Some)
    }
}

/// A drawn change, as its keys say, or why it isn't one.
fn drawn_change(value: &Value) -> Result<Change, String> {
    let change = keys(value, "change.", &CHANGE_KEYS, &[])?;
    let how = match text_of(change.get("how")?, "change.how")? {
        "near" => How::Near,
        other => {
            return Err(format!(
                "the drill file's change.how is {other:?}: the one way is near"
            ));
        }
    };
    let kind = text_of(change.get("kind")?, "change.kind")?;
    if kind.contains('/') || kind.split('.').count() < 2 {
        return Err(format!(
            "the drill file's change.kind is {kind:?}: a config kind's address, such as network.Resolver.v1.configuration"
        ));
    }
    let field = text_of(change.get("field")?, "change.field")?;
    if field.contains(['.', '/', '[']) {
        return Err(format!(
            "the drill file's change.field is {field:?}: one top-level field of the kind's spec"
        ));
    }
    Ok(Change::Drawn {
        kind: kind.to_owned(),
        field: field.to_owned(),
        how,
    })
}

/// The whole documents `value` lists, each as apply takes it, or why it
/// lists none. `at` is the key it sits under, for errors.
fn documents(value: &Value, at: &str) -> Result<Vec<config::Document>, String> {
    let Value::List(items) = value else {
        return Err(format!("the drill file's {at} is not a list of documents"));
    };
    if items.is_empty() {
        return Err(format!("the drill file's {at} is empty"));
    }
    items
        .iter()
        .enumerate()
        .map(|(at_item, item)| {
            let parsed = config::parse(&yaml::render(item))
                .map_err(|why| format!("the drill file's {at}[{at_item}]: {why}"))?;
            match <[config::Document; 1]>::try_from(parsed) {
                Ok([document]) => Ok(document),
                Err(_) => Err(format!(
                    "the drill file's {at}[{at_item}] isn't one document"
                )),
            }
        })
        .collect()
}

/// `documents` as one text to apply.
fn text(documents: &[config::Document]) -> String {
    documents
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("---\n")
}

/// `shows` as the condition it names, its namespace and name, read as the
/// store reads a condition's address, or why it names none.
fn condition(shows: &str) -> Result<(String, String), String> {
    match store::links::address(&store::links::Mark::Condition, shows) {
        Some(store::links::Address::Condition { namespace, name }) => Ok((namespace, name)),
        _ => Err(format!(
            "the drill file's shows is {shows:?}: a condition, as <namespace>/<name>, such as network/resolvable"
        )),
    }
}

/// A mapping of a drill file, its keys checked: `at` is where it sits in
/// the file, for errors.
struct Keys<'a> {
    entries: &'a [(String, Value)],
    at: String,
}

impl<'a> Keys<'a> {
    /// The value of the required `key`, or why there is none.
    fn get(&self, key: &str) -> Result<&'a Value, String> {
        self.given(key)
            .ok_or_else(|| format!("the drill file has no {}{key}", self.at))
    }

    /// The value of `key`, if given.
    fn given(&self, key: &str) -> Option<&'a Value> {
        self.entries
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, value)| value)
    }
}

/// `document`, a mapping that has every key of `wanted`, any of
/// `optional`, and no other (YAML itself refuses a key given twice), or
/// why not. `at` is where it sits in the file, for errors.
fn keys<'a>(
    document: &'a Value,
    at: &str,
    wanted: &[&str],
    optional: &[&str],
) -> Result<Keys<'a>, String> {
    let Value::Map(entries) = document else {
        let at = at.strip_suffix('.').unwrap_or("top");
        return Err(format!("the drill file's {at} is not a mapping"));
    };
    for (key, _) in entries {
        if !wanted.contains(&key.as_str()) && !optional.contains(&key.as_str()) {
            return Err(format!(
                "the drill file has an unknown key {at}{key}: a drill file has {}",
                wanted
                    .iter()
                    .chain(optional)
                    .map(|key| format!("{at}{key}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
    }
    if let Some(missing) = wanted
        .iter()
        .find(|key| !entries.iter().any(|(k, _)| k == *key))
    {
        return Err(format!("the drill file has no {at}{missing}"));
    }
    Ok(Keys {
        entries,
        at: at.to_owned(),
    })
}

/// `value` as text that says something, or why not.
fn text_of<'a>(value: &'a Value, at: &str) -> Result<&'a str, String> {
    match value.as_str() {
        Some(text) if !text.trim().is_empty() => Ok(text),
        Some(_) => Err(format!("the drill file's {at} is empty")),
        None => Err(format!("the drill file's {at} is not text")),
    }
}

/// What a drill breaks, as the node publishes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// The config kind's full type, such as `network.Resolver.v1.configuration`.
    pub r#type: String,
    /// The field of its spec.
    pub field: String,
    /// The field's schema, as the kind's publishes it.
    pub shape: Value,
    /// The value the node is using now, from the kind's state.
    pub real: Value,
}

impl Target {
    /// The wrong value `seed` picks: [`near`] the real one.
    pub fn wrong(&self, seed: u64) -> Result<Value, String> {
        near(&self.shape, &self.real, &mut SplitMix64::new(seed))
            .map_err(|why| format!("{}'s {} has no near value: {why}", self.r#type, self.field))
    }
}

/// What a drill breaks, from the kind `r#type`'s published `schema`, its
/// `field`, and its state record `state`: refused for a kind a node has
/// several documents of, since the file doesn't say which; for a field
/// the kind doesn't have; and for one whose state is empty, since there
/// is nothing to be near.
pub fn target(r#type: &str, schema: &str, field: &str, state: &[u8]) -> Result<Target, String> {
    if !crate::address::config_kind(schema) {
        return Err(format!("{type} is not a config kind"));
    }
    // A kind whose documents are named has as many as are applied.
    if crate::address::takes_id(schema) {
        return Err(format!(
            "a node can have several {type} documents, and a drill file doesn't say which: drills break a kind a node has one of"
        ));
    }
    let shape = yaml::parse(schema)
        .ok()
        .and_then(|mut documents| documents.pop())
        .map(|(_, shape)| shape)
        .ok_or_else(|| format!("{type}'s schema can't be read"))?;
    let Some(Value::List(fields)) = shape.get("fields") else {
        return Err(format!("{type}'s schema names no fields"));
    };
    let shape = fields
        .iter()
        .find(|f| f.get("name").and_then(Value::as_str) == Some(field))
        .ok_or_else(|| format!("{type} has no field {field}"))?
        .clone();
    let real = store::Read::of(state).value(field).cloned();
    // A list of one item may be read back as the item.
    let real = match (shape.get("type").and_then(Value::as_str), real) {
        (Some("list"), Some(item @ Value::Scalar(_))) => Some(Value::List(vec![item])),
        (_, real) => real,
    };
    match real {
        Some(real) if !yaml::shape::unset(&real) => Ok(Target {
            r#type: r#type.to_owned(),
            field: field.to_owned(),
            shape,
            real,
        }),
        _ => Err(format!(
            "the node is using no {type} {field} now: there is nothing to be near"
        )),
    }
}

/// Another value for a field of the published schema `shape` that a
/// person would read as a slip of `real`, picked by `random`: it always
/// passes the field's schema and is never `real`.
///
/// - a whole number, or an IPv4 address (a number here): moved by a small
///   step, inside the schema's `min` and `max`;
/// - text: one letter or digit changed to another of its kind, still
///   valid for the field's format;
/// - a choice: another of its choices;
/// - a bool: the other one;
/// - a list: every item near its own, none equal to any real item, or the
///   trouble might not show, and no two the same.
///
/// Anything else, such as a nested mapping or a sensitive value, has no
/// rule, and is refused.
pub fn near(shape: &Value, real: &Value, random: &mut SplitMix64) -> Result<Value, String> {
    let text = |key: &str| shape.get(key).and_then(Value::as_str);
    let kind = text("type").unwrap_or_default();
    let wrong = match (kind, real) {
        (_, real) if yaml::shape::unset(real) => {
            return Err("it is empty, so there is nothing to be near".to_owned());
        }
        ("list", Value::List(items)) => {
            let item = shape
                .get("items")
                .ok_or("its schema doesn't say what its items are")?;
            let mut wrong: Vec<Value> = Vec::new();
            for real in items {
                // A few tries for a value no real item has, nor any wrong
                // one picked before it.
                let picked = (0..16)
                    .map(|_| near(item, real, random))
                    .find(|picked| match picked {
                        Ok(picked) => !items.contains(picked) && !wrong.contains(picked),
                        Err(_) => true,
                    })
                    .unwrap_or_else(|| {
                        Err("every near value of an item is another item, or another's".into())
                    })?;
                wrong.push(picked);
            }
            Value::List(wrong)
        }
        (_, Value::Scalar(real)) => Value::Scalar(scalar(shape, kind, real, random)?),
        ("map", _) => return Err("a mapping has no near rule".to_owned()),
        (kind, _) => return Err(format!("its value doesn't fit its type, {kind}")),
    };
    check_published(&wrong, shape, "value", &[])?;
    if &wrong == real {
        return Err("the only near value is the real one".to_owned());
    }
    Ok(wrong)
}

/// A near value for the scalar `real`, of the field `shape`, whose type
/// is `kind`.
fn scalar(
    shape: &Value,
    kind: &str,
    real: &str,
    random: &mut SplitMix64,
) -> Result<String, String> {
    let text = |key: &str| shape.get(key).and_then(Value::as_str);
    match kind {
        "bool" => match real {
            "true" => Ok("false".to_owned()),
            "false" => Ok("true".to_owned()),
            _ => Err(format!("{real:?} is not true or false")),
        },
        "integer" => {
            let real: i64 = real
                .parse()
                .map_err(|_| format!("{real:?} is not a whole number"))?;
            let bound = |key: &str| text(key).and_then(|n| n.parse::<i64>().ok());
            let (min, max) = (
                bound("min").unwrap_or(i64::MIN),
                bound("max").unwrap_or(i64::MAX),
            );
            let steps: Vec<i64> = STEPS
                .iter()
                .filter_map(|step| real.checked_add(*step))
                .filter(|n| (min..=max).contains(n))
                .collect();
            pick(&steps, random).map(|n| n.to_string()).ok_or_else(|| {
                format!("no whole number a small step from {real} is between {min} and {max}")
            })
        }
        "text" if text("sensitive") == Some("true") => {
            Err("it is sensitive, so its real value can't be read".to_owned())
        }
        "text" if shape.get("choices").is_some() => {
            let choices: Vec<&str> = match shape.get("choices") {
                Some(Value::List(choices)) => choices.iter().filter_map(Value::as_str).collect(),
                _ => Vec::new(),
            };
            let others: Vec<&str> = choices.into_iter().filter(|c| *c != real).collect();
            pick(&others, random)
                .map(str::to_owned)
                .ok_or_else(|| "it has no other choice".to_owned())
        }
        "text" => match real.parse::<Ipv4Addr>() {
            Ok(address) => {
                let number = u32::from(address);
                let steps: Vec<u32> = STEPS
                    .iter()
                    .filter_map(|step| number.checked_add_signed(*step as i32))
                    .collect();
                pick(&steps, random)
                    .map(|n| Ipv4Addr::from(n).to_string())
                    .ok_or_else(|| format!("no address is a small step from {real}"))
            }
            Err(_) => slip(shape, real, random),
        },
        kind => Err(format!("a {kind} has no near rule")),
    }
}

/// The small steps a number is moved by.
const STEPS: [i64; 6] = [-3, -2, -1, 1, 2, 3];

/// One of `items`, picked by `random`.
fn pick<T: Copy>(items: &[T], random: &mut SplitMix64) -> Option<T> {
    (!items.is_empty()).then(|| items[random.below(items.len())])
}

/// `real` with one letter or digit changed to another of its kind, valid
/// for the field's format: from a place `random` picks, each place in turn
/// until one is.
fn slip(shape: &Value, real: &str, random: &mut SplitMix64) -> Result<String, String> {
    const KINDS: [&str; 3] = [
        "0123456789",
        "abcdefghijklmnopqrstuvwxyz",
        "ABCDEFGHIJKLMNOPQRSTUVWXYZ",
    ];
    let chars: Vec<char> = real.chars().collect();
    let places: Vec<(usize, &str)> = chars
        .iter()
        .enumerate()
        .filter_map(|(at, c)| Some((at, KINDS.iter().find(|kind| kind.contains(*c))?)))
        .map(|(at, kind)| (at, *kind))
        .collect();
    if places.is_empty() {
        return Err(format!("{real:?} has no letter or digit to change"));
    }
    let start = random.below(places.len());
    for (at, kind) in places.iter().cycle().skip(start).take(places.len()) {
        let others: Vec<char> = kind.chars().filter(|c| *c != chars[*at]).collect();
        let mut changed = chars.clone();
        changed[*at] = others[random.below(others.len())];
        let changed: String = changed.into_iter().collect();
        if check_published(&Value::Scalar(changed.clone()), shape, "value", &[]).is_ok() {
            return Ok(changed);
        }
    }
    Err(format!("no one-letter change of {real:?} fits its format"))
}

/// SplitMix64 (Steele, Lea and Flood, 2014), the small generator a drill's
/// seed drives: the same seed gives the same numbers on every computer.
#[derive(Clone, Debug)]
pub struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    /// The next number.
    pub fn number(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// A number below `n`, which is above 0.
    pub fn below(&mut self, n: usize) -> usize {
        (self.number() % n as u64) as usize
    }
}

/// A seed for a drill started without one, from the clock: printed, so the
/// same drill can be given again.
pub fn seed() -> u64 {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos() as u64);
    // Small enough to type back.
    SplitMix64::new(nanos).number() % 1_000_000
}

/// The practice mark: the node's own config document that says drills may
/// run on it (`node.Practice.v1.configuration`, owned by the node program).
pub const MARK: (&str, &str) = ("node", "node.Practice.v1.configuration");

/// How often a wait looks at the node again.
const LOOK: Duration = Duration::from_secs(1);

/// How a person puts a config back without the drill's note.
const BY_HAND: &str = concat!(
    "put a config back by hand with ",
    env!("CLI"),
    " config revert CHANGE"
);

/// Why a drill didn't start or stop, each its own case, so a caller such as
/// the app can show which without reading the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The node holds no practice mark: its owner hasn't said it is for
    /// practice. On a stop, the change this computer's note names, if it
    /// keeps one, for the way back by hand.
    NoMark { after: Option<u64> },
    /// These conditions don't hold, each `<namespace>/<name>: <reason>`:
    /// the node isn't working now, so there is nothing to come back to.
    Unmet(Vec<String>),
    /// The drill doesn't fit this node, and why.
    DoesNotFit(String),
    /// The owner refused the planted change, and why: nothing changed.
    NotStarted(String),
    /// The owners refused putting the config back, and why: nothing
    /// changed, and the note stays.
    Refused(String),
    /// The person stopped the wait: the config is back as it was after the
    /// starting change, and the note is gone.
    DidNotTake,
    /// This computer keeps a note of a drill on this node: one is under
    /// way, and another would write over its way back.
    UnderWay,
    /// This computer keeps no note of a drill on this node.
    NoNote,
    /// The note's change isn't this node's (its hash differs, as on a node
    /// installed again): it can never lead back here, so it is taken away,
    /// and nothing is put back.
    NotThisNode { after: u64 },
    /// Reading or writing failed on the way.
    Failed(String),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let by_hand = BY_HAND;
        match self {
            Refusal::NoMark { after } => {
                write!(
                    f,
                    "the node isn't marked for practice: its owner applies node.Practice with drills: true first"
                )?;
                match after {
                    Some(after) => write!(
                        f,
                        "; {} config revert {after} puts the config back by hand",
                        env!("CLI")
                    ),
                    None => Ok(()),
                }
            }
            Refusal::Unmet(unmet) => write!(
                f,
                "not every condition holds, so the node has no working config to come back to:\n  {}",
                unmet.join("\n  ")
            ),
            Refusal::DoesNotFit(why) => write!(f, "the drill doesn't fit this node: {why}"),
            Refusal::NotStarted(why) => write!(
                f,
                "the drill could not start, and nothing changed:\n  {why}"
            ),
            Refusal::Refused(why) => write!(
                f,
                "the node refused putting the config back, and nothing changed:\n  {why}"
            ),
            Refusal::DidNotTake => write!(
                f,
                "the drill did not take: the config is back as it was when it started"
            ),
            Refusal::UnderWay => write!(
                f,
                "a drill is under way on this node: stop it first with {} drill stop",
                env!("CLI")
            ),
            Refusal::NoNote => write!(
                f,
                "this computer keeps no note of a drill on this node; {by_hand}"
            ),
            Refusal::NotThisNode { after } => write!(
                f,
                "the node's change #{after} isn't the one the drill started at (was the node installed again?): this computer's note of the drill is removed, and nothing was put back; {by_hand}"
            ),
            Refusal::Failed(why) => f.write_str(why),
        }
    }
}

impl From<String> for Refusal {
    fn from(why: String) -> Self {
        Refusal::Failed(why)
    }
}

/// What a drill says as it goes, for its caller to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    /// The command that puts the config back by hand, said before anything
    /// is applied.
    WayBack(String),
    /// The drill's name, its ask and its seed, once its change took. Never
    /// the kind, the field or the value.
    Started {
        name: String,
        ask: String,
        seed: u64,
    },
    /// What it waits for: the condition to stop holding.
    Waiting(String),
    /// Putting the config back, after an interrupt.
    PuttingBack,
    /// What `drill stop` waits for: every condition to hold.
    Settling,
    /// What a drill with an outside part waits for once what it hides is
    /// in: a condition to stop holding, as the node misses the part that
    /// isn't running yet.
    Unready,
    /// A command for the person to run on their own computer, from the
    /// drill file's `outside`; the player never runs it.
    Run(String),
    /// What a drill with an outside part waits for once the part works:
    /// every condition to hold, and the node to mark its config good since
    /// the drill started.
    Marking,
}

/// The way back from a drill, kept on the person's computer: the change
/// the node was at when the drill started, `config revert`'s "the config
/// after #N", and that change's hash; and the drill's own name and ask, so
/// whoever asks about it while it is on asks what the drill asks. It is not
/// drill state: whether a drill is on is read from the node ([`practice`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Note {
    pub after: u64,
    pub hash: String,
    /// The drill's `name`; none in a note written before notes kept it.
    pub name: Option<String>,
    /// The drill's `ask`; none in a note written before notes kept it.
    pub ask: Option<String>,
}

impl Note {
    /// Where this computer keeps the note of a drill on the node at
    /// `endpoint` in `organization`: beside the node's file, by the serial
    /// of the certificate it answers with. The CLI and the app both find it
    /// here, so a drill one starts the other can stop.
    pub fn of(organization: &Path, endpoint: &Endpoint) -> Result<PathBuf, String> {
        if endpoint.remote().is_none() {
            return Err(
                "a drill keeps its way back by the node's certificate: reach the node by its address"
                    .to_owned(),
            );
        }
        let serial = crate::nodes::serial_of(endpoint)?;
        Ok(Self::path(organization, &serial))
    }

    /// Where the CLI keeps the note for node `serial` in `organization`:
    /// beside its file, `nodes/<serial>`, and named the same way.
    pub fn path(organization: &Path, serial: &str) -> PathBuf {
        organization
            .join(crate::fleet::NODES)
            .join(format!("{serial}.drill.yaml"))
    }

    /// The note at `path`, if there is one, read as every file of the
    /// organization is, sealed or not.
    pub fn read(path: &Path) -> Result<Option<Self>, String> {
        if !organization::exists(path) {
            return Ok(None);
        }
        let text = organization::read_to_string(path)
            .map_err(|err| format!("{}: {err}", path.display()))?;
        let read = store::Read::of(text.as_bytes());
        match (
            read.get("after").and_then(|after| after.parse().ok()),
            read.get("hash"),
        ) {
            (Some(after), Some(hash)) if !hash.is_empty() => Ok(Some(Note {
                after,
                hash: hash.to_owned(),
                name: read.get("name").map(str::to_owned),
                ask: read.get("ask").map(str::to_owned),
            })),
            _ => Err(format!("{} isn't a drill's note", path.display())),
        }
    }

    /// Writes it at `path`: a start writes one only where there is none.
    pub fn write(&self, path: &Path) -> Result<(), String> {
        let mut fields = vec![
            ("after".to_owned(), Value::Scalar(self.after.to_string())),
            ("hash".to_owned(), Value::Scalar(self.hash.clone())),
        ];
        for (key, value) in [("name", &self.name), ("ask", &self.ask)] {
            if let Some(value) = value {
                fields.push((key.to_owned(), Value::Scalar(value.clone())));
            }
        }
        let text = yaml::render(&Value::Map(fields));
        organization::write(path, text.as_bytes(), false)
            .map_err(|err| format!("{}: {err}", path.display()))
    }

    /// Takes the note at `path` away, if there is one.
    pub fn remove(path: &Path) -> Result<(), String> {
        if !organization::exists(path) {
            return Ok(());
        }
        organization::remove(path).map_err(|err| format!("{}: {err}", path.display()))
    }
}

/// What the app shows of practice on a node, read from the node alone:
/// whether it holds the mark, and each condition that doesn't hold, as
/// `<namespace>/<name>: <reason>`. A drill is on where both are there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Practice {
    pub marked: bool,
    pub unmet: Vec<String>,
}

/// Practice on `node`, as [`Practice`] says.
pub fn practice(node: &mut Client) -> Result<Practice, String> {
    let marked = node
        .get(&Key::new(MARK.0, MARK.1, config::ONLY))
        .map_err(|err| err.to_string())?
        .is_some_and(|record| store::Read::of(&record.spec).get("drills") == Some("true"));
    let unmet = node
        .conditions(None)
        .map_err(|err| err.to_string())?
        .into_iter()
        .filter(|condition| !condition.status)
        .map(|condition| match condition.reason.as_str() {
            "" => format!("{}/{}", condition.namespace, condition.name),
            reason => format!("{}/{}: {reason}", condition.namespace, condition.name),
        })
        .collect();
    Ok(Practice { marked, unmet })
}

/// Waits until the node's history is back, as its anchor says: a node
/// answers before its history has read itself in after a boot.
fn history_in(node: &mut Client, cancelled: &dyn Fn() -> bool) -> Result<(), Refusal> {
    let anchor = Key::only(history::ANCHOR);
    while node.get(&anchor).map_err(|err| err.to_string())?.is_none() {
        if cancelled() {
            return Err(Refusal::Failed(
                "stopped before anything was applied".to_owned(),
            ));
        }
        std::thread::sleep(LOOK);
    }
    Ok(())
}

/// Bind the start to the same known-good observation the operator sees.
/// A healthy condition alone may still describe the previous configuration.
fn starting_change(
    node: &mut Client,
    cancelled: &dyn Fn() -> bool,
) -> Result<(History, u64), Refusal> {
    history_in(node, cancelled)?;
    let history = history::read_connected(
        node,
        &|h| h.current_mark().map(|m| m.number).into_iter().collect(),
        false,
    )?;
    let newest = *history
        .changes
        .keys()
        .next_back()
        .ok_or_else(|| Refusal::Failed("the node has no history yet".to_owned()))?;
    let Some(observed) = history.current_mark().and_then(|m| m.observed.as_deref()) else {
        return Err(Refusal::Failed(format!(
            "the configuration at change #{newest} has no current known-good snapshot. Start again once History marks it known good. Nothing was applied"
        )));
    };
    if node
        .get(&Key::of(history::BLOB, observed))
        .map_err(|err| err.to_string())?
        .is_none()
    {
        return Err(Refusal::Failed(
            "the known-good observation is unavailable. Nothing was applied".into(),
        ));
    }
    Ok((history, newest))
}

impl Drill {
    /// Starts the drill on the node at `endpoint`, signed by `signer`, with
    /// the wrong value `seed` picks, keeping the way back in the note at
    /// `note`. Refused unless the node holds the mark, no drill is under way
    /// on it (this computer keeps no note there), and every condition
    /// holds. History must have observed this configuration as healthy.
    /// It says the way back before it plants. What the drill hides,
    /// if anything, comes first, as one ordinary signed change; if then not
    /// every condition holds, it puts the config back as it was after the
    /// starting change, and the drill doesn't fit this node. Then it plants
    /// one ordinary signed change, the kind's present document (or an empty
    /// one) with the one field wrong, based on the config it read, or the
    /// drill's whole documents, and waits until the node says `shows`
    /// doesn't hold: then the drill took. If `cancelled` says so while it
    /// waits, it puts the config back as it was after the starting change,
    /// without asking, and the drill did not take.
    pub fn start(
        &self,
        endpoint: &Endpoint,
        signer: Option<&platform::pki::Credentials>,
        seed: u64,
        note: &Path,
        say: &mut dyn FnMut(Said),
        cancelled: &dyn Fn() -> bool,
    ) -> Result<(), Refusal> {
        let mut node = endpoint.connect_once(None).map_err(|err| err.to_string())?;
        let now = practice(&mut node)?;
        if !now.marked {
            return Err(Refusal::NoMark { after: None });
        }
        // One under way keeps its note, its only way back, until it stops.
        if organization::exists(note) {
            return Err(Refusal::UnderWay);
        }
        if !now.unmet.is_empty() {
            return Err(Refusal::Unmet(now.unmet));
        }
        let target = self.against(&mut node).map_err(Refusal::DoesNotFit)?;
        self.can_be_put_back(&mut node)?;
        let (history, after) = starting_change(&mut node, cancelled)?;
        let mut base = node.config(None).map_err(|err| err.to_string())?;
        let mut restoration =
            history::Restoration::capture(&history, history.changes[&after].clone(), &base)?;
        let now = practice(&mut node)?;
        if !now.marked {
            return Err(Refusal::NoMark { after: None });
        }
        if !now.unmet.is_empty() {
            return Err(Refusal::Unmet(now.unmet));
        }
        if cancelled() {
            return Err(Refusal::Failed(
                "stopped before anything was applied".into(),
            ));
        }
        let wrong = match &target {
            Some(target) => Some(target.wrong(seed).map_err(Refusal::DoesNotFit)?),
            None => None,
        };
        // A drawn change, read before anything is applied, so a drill that
        // doesn't fit changes nothing.
        let mut planted = match (&target, &wrong) {
            (Some(target), Some(wrong)) => Some(drawn(&base, target, wrong)?),
            _ => None,
        };

        let start = Note {
            after,
            hash: history.changes[&after].hash.clone(),
            name: Some(self.name.clone()),
            ask: Some(self.ask.clone()),
        };
        let way_back = WayBack::reserve(note, start)?;
        say(Said::WayBack(format!(
            "{} config revert {after}",
            env!("CLI")
        )));
        if let Some(signer) = signer {
            node.sign_as(signer).map_err(|err| err.to_string())?;
        }
        // What it hides: one change, which breaks nothing yet, or the drill
        // doesn't fit this node.
        if !self.hidden.is_empty() {
            let (active, verdicts) = node
                .apply_with_parent(&text(&self.hidden), None, &base)
                .map_err(|err| err.to_string())?;
            if !active {
                way_back.remove()?;
                return Err(Refusal::NotStarted(rejections(&verdicts)));
            }
            restoration.accepted(&self.hidden);
            if let Change::Outside { good, .. } = &self.change {
                // What it hides leans on the part outside, not running yet:
                // the node misses it, which ends the spell of holding it was
                // in; with the part working, the next spell's mark marks what
                // it hides good, so going back to the mark doesn't undo it.
                say(Said::Unready);
                self.waiting(
                    (endpoint, &restoration, &way_back),
                    &mut node,
                    say,
                    cancelled,
                    &mut |node| Ok(!practice(node)?.unmet.is_empty()),
                )?;
                // That spell of holding is over: a mark it still had due
                // lands by now, and marks the config without the part.
                let missed = *history::read_connected(&mut node, &|_| Vec::new(), false)?
                    .changes
                    .keys()
                    .next_back()
                    .unwrap_or(&after);
                say(Said::Run(good.clone()));
                say(Said::Marking);
                self.waiting(
                    (endpoint, &restoration, &way_back),
                    &mut node,
                    say,
                    cancelled,
                    &mut |node| {
                        if !practice(node)?.unmet.is_empty() {
                            return Ok(false);
                        }
                        let history = history::read_connected(node, &|_| Vec::new(), false)?;
                        Ok(history
                            .current_mark()
                            .is_some_and(|mark| mark.number > missed))
                    },
                )?;
            } else {
                let unmet = practice(&mut node)?.unmet;
                if !unmet.is_empty() {
                    back(endpoint, &mut node, &restoration)?;
                    way_back.remove()?;
                    return Err(Refusal::DoesNotFit(format!(
                        "with what it hides, not every condition holds:\n  {}",
                        unmet.join("\n  ")
                    )));
                }
            }
            // Carry only the accepted setup forward. A concurrent edit
            // must not silently become the parent of the fault.
            base = node.config(None).map_err(|err| err.to_string())?;
            if !restoration.matches(&base)? {
                return Err(Refusal::Failed(
                    "configuration changed during setup. Review the saved way back before restoring".into(),
                ));
            }
            if let (Some(target), Some(wrong)) = (&target, &wrong) {
                planted = Some(drawn(&base, target, wrong)?);
            }
        }

        // Its outside part: the trouble is the person's to start; started
        // once it shows.
        if let Change::Outside { trouble, .. } = &self.change {
            say(Said::Run(trouble.clone()));
            say(Said::Waiting(self.shows.clone()));
            let (on, name) = condition(&self.shows)?;
            self.waiting(
                (endpoint, &restoration, &way_back),
                &mut node,
                say,
                cancelled,
                &mut |node| {
                    Ok(node
                        .conditions(Some(&on))
                        .map_err(|err| err.to_string())?
                        .iter()
                        .any(|condition| condition.name == name && !condition.status))
                },
            )?;
            self.keep_expectation(&mut node, &way_back, &restoration)?;
            say(Said::Started {
                name: self.name.clone(),
                ask: self.ask.clone(),
                seed,
            });
            return Ok(());
        }

        // Its change: the kind's present document, or an empty one, with
        // the field wrong and nothing else changed; or its whole documents.
        let documents = match &planted {
            Some(document) => std::slice::from_ref(document),
            None => {
                let Change::Documents(documents) = &self.change else {
                    return Err(Refusal::Failed(
                        "a drawn change found nothing to draw".to_owned(),
                    ));
                };
                documents.as_slice()
            }
        };
        let (active, verdicts) = node
            .apply_with_parent(&text(documents), None, &base)
            .map_err(|err| err.to_string())?;
        if !active {
            // What it hid goes too: the node is as it started.
            if !self.hidden.is_empty() {
                back(endpoint, &mut node, &restoration)?;
            }
            way_back.remove()?;
            return Err(Refusal::NotStarted(rejections(&verdicts)));
        }
        restoration.accepted(documents);
        say(Said::Started {
            name: self.name.clone(),
            ask: self.ask.clone(),
            seed,
        });

        say(Said::Waiting(self.shows.clone()));
        let (on, name) = condition(&self.shows)?;
        loop {
            let failed = node
                .conditions(Some(&on))
                .map_err(|err| err.to_string())?
                .iter()
                .any(|condition| condition.name == name && !condition.status);
            if failed {
                self.keep_expectation(&mut node, &way_back, &restoration)?;
                return Ok(());
            }
            if cancelled() {
                say(Said::PuttingBack);
                back(endpoint, &mut node, &restoration)?;
                way_back.remove()?;
                return Err(Refusal::DidNotTake);
            }
            std::thread::sleep(LOOK);
        }
    }
}

impl Drill {
    /// Waits until `done` says so, reading the node again each look. Stop
    /// waiting puts back what it hides, if anything, and takes the note
    /// away, as an interrupted start does.
    fn waiting(
        &self,
        (endpoint, restoration, way_back): (&Endpoint, &history::Restoration, &WayBack),
        node: &mut Client,
        say: &mut dyn FnMut(Said),
        cancelled: &dyn Fn() -> bool,
        done: &mut dyn FnMut(&mut Client) -> Result<bool, Refusal>,
    ) -> Result<(), Refusal> {
        loop {
            if done(node)? {
                return Ok(());
            }
            if cancelled() {
                say(Said::PuttingBack);
                if !self.hidden.is_empty() {
                    back(endpoint, node, restoration)?;
                }
                way_back.remove()?;
                return Err(Refusal::DidNotTake);
            }
            std::thread::sleep(LOOK);
        }
    }
}

/// The kind's document in the checked parent, or an empty one, with the field
/// `target` names set to `wrong` and nothing else changed.
fn drawn(base: &str, target: &Target, wrong: &Value) -> Result<config::Document, Refusal> {
    let mut document = config::parse(base)?
        .into_iter()
        .find(|document| document.r#type() == target.r#type)
        .map_or_else(|| empty(&target.r#type), Ok)?;
    let Value::Map(fields) = &mut document.spec else {
        return Err(Refusal::DoesNotFit(format!(
            "{}'s document holds no fields",
            target.r#type
        )));
    };
    match fields.iter_mut().find(|(name, _)| *name == target.field) {
        Some((_, value)) => *value = wrong.clone(),
        None => fields.push((target.field.clone(), wrong.clone())),
    }
    Ok(document)
}

/// The owners' reasons for refusing an apply, a line each.
fn rejections(verdicts: &[store::Verdict]) -> String {
    verdicts
        .iter()
        .filter_map(|verdict| verdict.rejection.clone())
        .collect::<Vec<_>>()
        .join("\n  ")
}

impl Drill {
    /// Refused unless every namespace its whole documents land in holds
    /// config on `node` now: one that holds none would be emptied again by
    /// the way back, with the rest of it, and a node refuses emptying a
    /// namespace in the same apply as anything else, so the drill couldn't
    /// be put back.
    fn can_be_put_back(&self, node: &mut Client) -> Result<(), Refusal> {
        let documents = match &self.change {
            Change::Documents(documents) => self.hidden.iter().chain(documents),
            Change::Drawn { .. } | Change::Outside { .. } => self.hidden.iter().chain(&[]),
        };
        let holding: std::collections::BTreeSet<String> =
            config::parse(&node.config(None).map_err(|err| err.to_string())?)?
                .into_iter()
                .map(|document| document.namespace)
                .collect();
        match documents
            .map(|document| &document.namespace)
            .find(|namespace| !holding.contains(*namespace))
        {
            Some(namespace) => Err(Refusal::DoesNotFit(format!(
                "{namespace} holds no config now, so the drill couldn't be put back"
            ))),
            None => Ok(()),
        }
    }
}

/// An empty document of the config kind `r#type`.
fn empty(r#type: &str) -> Result<config::Document, String> {
    let Some((namespace, kind, version, facet)) = store::names::versioned(r#type) else {
        return Err(format!("{type} isn't a kind's type"));
    };
    Ok(config::Document {
        namespace: namespace.to_owned(),
        kind: kind.to_owned(),
        version: version.to_owned(),
        facet: facet.map(str::to_owned),
        name: None,
        spec: Value::Map(Vec::new()),
        delete: false,
    })
}

/// Puts the config back as it was after change `after`, without asking,
/// once the history has recorded what came after it.
fn back(
    endpoint: &Endpoint,
    node: &mut Client,
    restoration: &history::Restoration,
) -> Result<(), Refusal> {
    let after = restoration.after();
    let history = loop {
        let history =
            history::read_connected(node, &|history| history.reverting(Some(after)), false)?;
        if history.changes.keys().next_back() > Some(&after) {
            break history;
        }
        std::thread::sleep(LOOK);
    };
    if let Some(why) = restoration.restore(endpoint, node, &history)? {
        return Err(Refusal::Failed(format!(
            "putting the config back was refused: {why}; {} config revert {after} puts it back by hand",
            env!("CLI")
        )));
    }
    Ok(())
}

/// What `drill stop` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stopped {
    /// The config was as it was after the starting change already, this
    /// change's number; the note is gone.
    Already(u64),
    /// `ask` said no: nothing changed, and the note stays.
    Declined,
    /// The config is back as it was after the starting change, as a new
    /// change, and every condition holds; the note is gone.
    Applied,
}

/// Stops the drill whose note is at `note` on the node at `endpoint`: puts
/// the config back as it was after the change the drill started at, with
/// `config revert`'s own logic ([`history::prepare_revert`]), signed by `signer`,
/// once `ask` says yes to what would change (it is handed the revert, to
/// show its lines), then waits until every condition holds, unless
/// `cancelled` says to stop waiting, and takes the note away. Refused on a
/// node without the mark (the note stays: it leads back once the node is
/// marked again), without a note, and where the note's change is not this
/// node's or not in its history once the history is back (the note goes: it
/// can never lead back here). With no change listed, the history may still
/// be read in, and the note stays.
pub fn stop(
    endpoint: &Endpoint,
    signer: Option<&platform::pki::Credentials>,
    note: &Path,
    ask: &mut dyn FnMut(&Revert) -> Result<bool, String>,
    say: &mut dyn FnMut(Said),
    cancelled: &dyn Fn() -> bool,
) -> Result<Stopped, Refusal> {
    match prepare_stop(endpoint, note, cancelled)? {
        Stop::Already(after) => Ok(Stopped::Already(after)),
        Stop::To(stopping) if ask(stopping.revert())? => {
            stopping.approve().apply(signer, say, cancelled)
        }
        Stop::To(_) => Ok(Stopped::Declined),
    }
}

/// A stop may need a person to review it in another window. The window
/// gets a description. The client keeps the note and the actual edit.
pub enum Stop {
    Already(u64),
    To(Stopping),
}

struct WayBack {
    path: PathBuf,
    note: Note,
}

impl WayBack {
    /// A terminal and a desktop can both be playing on this installation.
    /// Serialize only local note comparisons and writes, never a node call.
    fn lock(&self) -> Result<std::fs::File, String> {
        let parent = self.path.parent().unwrap_or_else(|| Path::new("."));
        let folder = if parent.ends_with(crate::fleet::NODES) {
            parent.parent().unwrap_or(parent)
        } else {
            parent
        };
        let folder = if folder.as_os_str().is_empty() {
            Path::new(".")
        } else {
            folder
        };
        std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
        crate::fleet::lock(folder)
    }

    fn reserve(path: &Path, note: Note) -> Result<Self, Refusal> {
        let way = Self {
            path: path.to_owned(),
            note,
        };
        let _writer = way.lock()?;
        if organization::exists(path) {
            return Err(Refusal::UnderWay);
        }
        way.note.write(path)?;
        Ok(way)
    }

    fn remove(&self) -> Result<(), Refusal> {
        let _writer = self.lock()?;
        self.check()?;
        Note::remove(&self.path)?;
        Ok(())
    }

    /// A note can be replaced by another drill while a prompt is open.
    /// That later drill has its own way back and needs its own decision.
    fn check(&self) -> Result<(), Refusal> {
        if Note::read(&self.path)?.as_ref() != Some(&self.note) {
            return Err(Refusal::Failed(
                "the drill note changed during review. Check which drill is running".to_owned(),
            ));
        }
        Ok(())
    }
}

pub struct Stopping {
    way_back: WayBack,
    revert: Revert,
}

impl Stopping {
    pub fn revert(&self) -> &Revert {
        &self.revert
    }

    pub fn approve(self) -> ApprovedStop {
        ApprovedStop {
            way_back: self.way_back,
            revert: self.revert.approve(),
        }
    }
}

#[must_use]
pub struct ApprovedStop {
    way_back: WayBack,
    revert: history::ApprovedRevert,
}

/// Check the practice mark and match the note against history on the
/// connection that will carry the edit. Dropping a pending stop cancels it.
pub fn prepare_stop(
    endpoint: &Endpoint,
    note: &Path,
    cancelled: &dyn Fn() -> bool,
) -> Result<Stop, Refusal> {
    let mut node = endpoint.connect_once(None).map_err(|err| err.to_string())?;
    let kept = Note::read(note)?;
    if !practice(&mut node)?.marked {
        return Err(Refusal::NoMark {
            after: kept.map(|kept| kept.after),
        });
    }
    let kept = kept.ok_or(Refusal::NoNote)?;
    let after = kept.after;
    history_in(&mut node, cancelled)?;
    let history =
        history::read_connected(&mut node, &|history| history.reverting(Some(after)), false)?;
    let way_back = WayBack {
        path: note.to_owned(),
        note: kept,
    };
    way_back.check()?;
    match history.changes.get(&after) {
        Some(change) if change.hash == way_back.note.hash => {}
        // The note can never lead back on this node: it goes.
        Some(_) => {
            way_back.remove()?;
            return Err(Refusal::NotThisNode { after });
        }
        // With none listed, the history may still be read in: the note stays.
        None if history.changes.is_empty() => {
            return Err(Refusal::Failed(history::missing(&history, after)));
        }
        // Forgotten, or past the newest, as on a node installed again: the
        // note can never lead back here, and goes.
        None => {
            way_back.remove()?;
            return Err(Refusal::Failed(format!(
                "{}: this computer's note of the drill is removed, and nothing was put back; {BY_HAND}",
                history::missing(&history, after)
            )));
        }
    }
    match history::prepare_read(endpoint, node, &history, Some(after))? {
        Reverting::Already(after) => {
            way_back.remove()?;
            Ok(Stop::Already(after))
        }
        Reverting::To(revert) => Ok(Stop::To(Stopping { way_back, revert })),
    }
}

impl ApprovedStop {
    /// Keep the original note on refusal or an uncertain outcome. Clear
    /// only that note once the node accepts and its conditions hold.
    pub fn apply(
        self,
        signer: Option<&platform::pki::Credentials>,
        say: &mut dyn FnMut(Said),
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Stopped, Refusal> {
        self.way_back.check()?;
        if cancelled() {
            return Err(Refusal::Failed(
                "stopped before anything was applied".to_owned(),
            ));
        }
        let (mut node, refusal) = self.revert.apply_and_return(signer)?;
        if let Some(why) = refusal {
            return Err(Refusal::Refused(why));
        }
        say(Said::Settling);
        while !practice(&mut node)?.unmet.is_empty() {
            if cancelled() {
                return Err(Refusal::Failed(
                    "stopped waiting: the config is back, and not every condition holds yet"
                        .to_owned(),
                ));
            }
            std::thread::sleep(LOOK);
        }
        self.way_back.remove()?;
        Ok(Stopped::Applied)
    }
}

#[cfg(test)]
mod tests;
