// SPDX-License-Identifier: MPL-2.0

//! Probes as data: what a plugin's eBPF probes read, each a declared
//! entry under its declaration's `reading` key, rather than code. An entry
//! names a kernel event, how it is read (a count, the last value, or a
//! span from it to another event), what the reading is kept by, an
//! optional filter, and the record field it feeds, whether that is a fact
//! or a measurement, and what it means: a record's description is built
//! from its entries, so an entry without a description doesn't build.
//!
//! ```text
//! reading:
//!   - event: raw_syscalls/sys_exit
//!     kind: count
//!     by: program
//!     when:
//!       ret:
//!         - EPERM
//!         - EACCES
//!     record: node.Failure.v1.state
//!     field: refusals
//!     value: measurement
//!     description: system calls the program was refused in the last minute
//!     limit:
//!       over: "0"
//!       fact: refused
//!       description: whether the program was refused a system call in the last minute
//!     keep: 32
//!     as: node.Refused.v1.state
//! ```
//!
//! - `event`: a tracepoint, `<category>/<name>`, or a list of them that
//!   feed the one field alike.
//! - `kind`: `count`, `last` or `span`; a count may `add` a field of the
//!   event in place of one; a span names the event that ends it (`until`)
//!   and the fields the two are matched on (`on`).
//! - `by`: a field of the event, or `program` (the program, by its
//!   cgroup); none keeps one reading.
//! - `when`: one field and up to four values the event must have, by the
//!   kernel's own names where it has them, else numbers.
//! - `record` and, on its first entry, `about`: the record it feeds, and
//!   what that record is.
//! - `field`, `value` (`fact` or `measurement`), `unit` and `description`:
//!   the record field it feeds, written as a field is in a schema.
//! - `limit`: a fact drawn from the measurement, its `fact` field and that
//!   field's `description`: `over` a count (or a duration, for a span), or a
//!   `share` such as `1/100` `of` another field of the record.
//! - `shown: while` on a limit: the record exists only while that fact
//!   holds. `since: loaded`: a count since the probes loaded, not over the
//!   window.
//! - `keep` and `as`: its events kept as records, the newest `keep`, each
//!   a record of `as` named by when it happened. `saved: no` is taken;
//!   `saved: yes`, keeping them across a reboot, is refused until something
//!   saves kept events. `quiet`: a duration after which only the first
//!   event is one.

use crate::{Key, assert_unique, has_key};
use yaml::Value;

/// How an entry reads its event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// How many times it happened, per key.
    Count,
    /// The last value of a field, per key.
    Last,
    /// The time from it to its `until` event, matched on `on`.
    Span,
}

/// Whether a field is a fact or a measurement, as a schema's `value:`
/// says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nature {
    Fact,
    Measurement,
}

/// Where a limit's fact holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bound {
    /// Over a count, or a duration for a span.
    Over(String),
    /// Over a share, such as `1/100`, of another field of the record.
    Share { share: (u64, u64), of: String },
}

/// A fact drawn from a measurement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Limit {
    pub bound: Bound,
    pub fact: String,
    pub description: String,
    /// The record exists only while this fact holds (`shown: while`): it is
    /// taken away when the fact stops holding.
    pub while_holds: bool,
}

/// One declared entry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reading {
    /// The events, each `<category>/<name>`, feeding the field alike.
    pub events: Vec<String>,
    pub kind: Kind,
    /// For a count: the field of the event it adds, in place of one.
    pub add: Option<String>,
    pub by: Option<String>,
    /// A field and the values it must have.
    pub when: Option<(String, Vec<String>)>,
    pub record: String,
    /// What the record is, given once a record, on its first entry.
    pub about: Option<String>,
    pub field: String,
    pub nature: Nature,
    pub unit: Option<String>,
    pub description: String,
    pub limit: Option<Limit>,
    /// For a span: the event that ends it, and the fields it's matched on.
    pub until: Option<String>,
    pub on: Vec<String>,
    /// Its events kept as records: how many, and under which record.
    pub keep: Option<(u32, String)>,
    /// Counted since the probes loaded (`since: loaded`), not over the
    /// window.
    pub since_loaded: bool,
    /// Only the first event after this long a quiet spell counts as one.
    pub quiet: Option<String>,
}

/// Every key a probe reading entry may hold, each with what it means.
/// The parser looks each key up here first, so no key can be accepted
/// without a row.
pub const KEYS: &[Key] = &[
    Key::new(
        "event",
        "tracepoint (<category>/<name>) or list of tracepoints feeding this field",
    ),
    Key::new("kind", "how the event is read: count, last, or span"),
    Key::new("add", "event field to add instead of 1 on a count reading"),
    Key::new(
        "by",
        "event field, or program (by cgroup), that keys each reading",
    ),
    Key::new(
        "when",
        "map of one event field to one to four values the event must match",
    ),
    Key::new(
        "record",
        "observed record type (<namespace>.<Kind>.v<n> with an optional facet) this reading feeds",
    ),
    Key::new(
        "about",
        "what the record is, given once on its first reading entry",
    ),
    Key::new("field", "record field name fed by this reading"),
    Key::new("value", "whether the field is a fact or a measurement"),
    Key::new("unit", "unit of the field's values, such as bytes or ms"),
    Key::new("description", "what the field means, in a line"),
    Key::new(
        "limit",
        "threshold drawing a boolean fact from a measurement",
    ),
    Key::new(
        "until",
        "tracepoint (<category>/<name>) that ends a span reading",
    ),
    Key::new(
        "on",
        "event field or list of fields matching a span's start and until events",
    ),
    Key::new(
        "keep",
        "number of recent events to keep as individual records",
    ),
    Key::new(
        "as",
        "observed record type (<namespace>.<Kind>.v<n> with an optional facet) for kept events",
    ),
    Key::new(
        "saved",
        "whether kept events are saved across reboots (no; yes is not supported yet)",
    ),
    Key::new(
        "quiet",
        "duration of quiet after which only the first event counts as one",
    ),
    Key::new(
        "since",
        "count window start: loaded counts since the probes loaded rather than over the window",
    ),
];

/// Every key a reading's `limit` map may hold, each with what it means.
/// The parser looks each key up here first, so no key can be accepted
/// without a row.
pub const LIMIT_KEYS: &[Key] = &[
    Key::new(
        "over",
        "threshold count, or duration for a span, above which the limit's fact holds",
    ),
    Key::new(
        "share",
        "ratio <n>/<m> of another field above which the limit's fact holds",
    ),
    Key::new("of", "record field name that share is a fraction of"),
    Key::new("fact", "boolean fact field name drawn from this limit"),
    Key::new("description", "what the limit's fact means, in a line"),
    Key::new(
        "shown",
        "shown: while makes the record exist only while this limit's fact holds",
    ),
];

const _: () = {
    assert_unique(KEYS);
    assert_unique(LIMIT_KEYS);
};

/// A tracepoint, `<category>/<name>`, each a plain word.
fn event(text: &str) -> bool {
    let word = |part: &str| {
        !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    };
    text.split_once('/')
        .is_some_and(|(category, name)| word(category) && word(name))
}

/// A field's or a fact's name: lowercase letters, digits and `_`.
fn name(text: &str) -> bool {
    !text.is_empty()
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// The reading declares an observed output. The address just names it.
/// Keep the existing version bound used by probe declarations.
fn output(text: &str) -> bool {
    protocol::names::is_type(text)
        && protocol::names::versioned(text)
            .is_some_and(|(_, _, version, _)| version[1..].parse::<u32>().is_ok())
}

/// A duration such as `100ms`, `10s` or `2m`.
pub fn duration(text: &str) -> Option<u64> {
    let (number, unit) = [("ms", 1u64), ("s", 1_000), ("m", 60_000)]
        .into_iter()
        .find_map(|(unit, ms)| Some((text.strip_suffix(unit)?, ms)))?;
    number.parse::<u64>().ok()?.checked_mul(unit)
}

/// A duration in milliseconds as [`duration`] reads it: the largest unit
/// that holds it whole.
pub fn spoken(ms: u64) -> String {
    if ms.is_multiple_of(60_000) {
        format!("{}m", ms / 60_000)
    } else if ms.is_multiple_of(1_000) {
        format!("{}s", ms / 1_000)
    } else {
        format!("{ms}ms")
    }
}

impl Reading {
    /// `value` as an entry, or what's wrong with it, naming its key.
    pub fn read(value: &Value) -> Result<Self, String> {
        let Value::Map(fields) = value else {
            return Err("an entry is a map of its keys".to_owned());
        };
        if let Some((key, _)) = fields.iter().find(|(key, _)| !has_key(KEYS, key)) {
            return Err(format!("{key} isn't a key an entry has"));
        }
        let text = |key: &str| value.get(key).and_then(Value::as_str);
        let required = |key: &str| {
            text(key)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .ok_or_else(|| format!("an entry gives its {key}, as text"))
        };
        let events: Vec<String> = match value.get("event") {
            Some(Value::Scalar(one)) => vec![one.clone()],
            Some(Value::List(items)) => items
                .iter()
                .map(|item| item.as_str().map(str::to_owned))
                .collect::<Option<_>>()
                .ok_or("event lists tracepoints")?,
            _ => return Err("an entry gives its event, as text".to_owned()),
        };
        if events.is_empty() {
            return Err("an entry gives its event, as text".to_owned());
        }
        if let Some(bad) = events.iter().find(|e| !event(e)) {
            return Err(format!("event {bad} isn't <category>/<name>"));
        }
        let kind = match required("kind")?.as_str() {
            "count" => Kind::Count,
            "last" => Kind::Last,
            "span" => Kind::Span,
            other => return Err(format!("kind {other} isn't count, last or span")),
        };
        let add = text("add").map(str::to_owned);
        match (&add, kind) {
            (Some(field), Kind::Count) if name(field) => {}
            (Some(field), Kind::Count) => return Err(format!("add {field} isn't a field's name")),
            (Some(_), _) => return Err("only a count adds a field".to_owned()),
            (None, _) => {}
        }
        let record = required("record")?;
        if !output(&record) {
            return Err(format!("record {record} isn't a state record's type"));
        }
        let about = text("about")
            .filter(|about| !about.is_empty())
            .map(str::to_owned);
        let field = required("field")?;
        if !name(&field) {
            return Err(format!("field {field} isn't a field's name"));
        }
        let nature = match required("value")?.as_str() {
            "fact" => Nature::Fact,
            "measurement" => Nature::Measurement,
            other => return Err(format!("value {other} isn't fact or measurement")),
        };
        let unit = text("unit").map(str::to_owned);
        let description = required("description")?;
        let by = text("by").map(str::to_owned);
        if let Some(by) = &by
            && !name(by)
        {
            return Err(format!("by {by} isn't a field's name or program"));
        }
        let when = match value.get("when") {
            None => None,
            Some(Value::Map(filters)) => match filters.as_slice() {
                [(field, values)] if name(field) => {
                    let values: Vec<String> = match values {
                        Value::Scalar(one) => vec![one.clone()],
                        Value::List(items) => items
                            .iter()
                            .map(|item| item.as_str().map(str::to_owned))
                            .collect::<Option<_>>()
                            .ok_or("when lists texts")?,
                        Value::Map(_) => return Err("when lists texts".to_owned()),
                    };
                    if values.is_empty() || values.len() > 4 {
                        return Err("when holds one to four values".to_owned());
                    }
                    Some((field.clone(), values))
                }
                _ => return Err("when is one field and its values".to_owned()),
            },
            Some(_) => return Err("when is a map".to_owned()),
        };
        let limit = match value.get("limit") {
            None => None,
            Some(limit @ Value::Map(entries)) => {
                if let Some((key, _)) = entries.iter().find(|(key, _)| !has_key(LIMIT_KEYS, key)) {
                    return Err(format!("{key} isn't a key a limit has"));
                }
                let part = |key: &str| {
                    limit
                        .get(key)
                        .and_then(Value::as_str)
                        .filter(|value| !value.is_empty())
                        .map(str::to_owned)
                        .ok_or_else(|| format!("a limit gives its {key}"))
                };
                let bound = match (limit.get("over"), limit.get("share")) {
                    (Some(_), None) => {
                        let over = part("over")?;
                        let counted = over.parse::<u64>().is_ok();
                        if !(counted || kind == Kind::Span && duration(&over).is_some()) {
                            return Err(format!(
                                "limit over {over} isn't a count, or a duration for a span"
                            ));
                        }
                        Bound::Over(over)
                    }
                    (None, Some(_)) => {
                        let share = part("share")?;
                        let parsed = share
                            .split_once('/')
                            .and_then(|(a, b)| {
                                Some((a.parse::<u64>().ok()?, b.parse::<u64>().ok()?))
                            })
                            .filter(|(_, of)| *of > 0)
                            .ok_or_else(|| format!("limit share {share} isn't <n>/<m>"))?;
                        let of = part("of")?;
                        if !name(&of) {
                            return Err(format!("the limit's of {of} isn't a field's name"));
                        }
                        Bound::Share { share: parsed, of }
                    }
                    _ => return Err("a limit gives over, or share and of".to_owned()),
                };
                let fact = part("fact")?;
                if !name(&fact) {
                    return Err(format!("the limit's fact {fact} isn't a field's name"));
                }
                let while_holds = match limit.get("shown").and_then(Value::as_str) {
                    None => false,
                    Some("while") => true,
                    Some(other) => return Err(format!("shown {other} isn't while")),
                };
                Some(Limit {
                    bound,
                    fact,
                    description: part("description")?,
                    while_holds,
                })
            }
            Some(_) => return Err("limit is a map".to_owned()),
        };
        let until = text("until").map(str::to_owned);
        let on: Vec<String> = match value.get("on") {
            None => Vec::new(),
            Some(Value::Scalar(one)) => vec![one.clone()],
            Some(Value::List(items)) => items
                .iter()
                .map(|item| item.as_str().map(str::to_owned))
                .collect::<Option<_>>()
                .ok_or("on lists fields")?,
            Some(Value::Map(_)) => return Err("on lists fields".to_owned()),
        };
        match (kind, &until) {
            (Kind::Span, Some(until)) if event(until) && !on.is_empty() => {}
            (Kind::Span, _) => {
                return Err(
                    "a span names its until event and the fields it's matched on".to_owned(),
                );
            }
            (_, Some(_)) => return Err("only a span has until".to_owned()),
            (_, None) if !on.is_empty() => return Err("only a span has on".to_owned()),
            _ => {}
        }
        let keep = match (text("keep"), text("as")) {
            (None, None) => None,
            (Some(count), Some(record)) => {
                let count = count
                    .parse::<u32>()
                    .ok()
                    .filter(|&count| count > 0)
                    .ok_or_else(|| format!("keep {count} isn't a count of events"))?;
                if !output(record) {
                    return Err(format!("as {record} isn't a state record's type"));
                }
                Some((count, record.to_owned()))
            }
            _ => return Err("keep and as come together".to_owned()),
        };
        let quiet = text("quiet").map(str::to_owned);
        if let Some(quiet) = &quiet
            && duration(quiet).is_none()
        {
            return Err(format!("quiet {quiet} isn't a duration, such as 10s"));
        }
        let since_loaded = match text("since") {
            None => false,
            Some("loaded") if kind == Kind::Count => true,
            Some("loaded") => return Err("only a count is kept since the probes loaded".to_owned()),
            Some(other) => return Err(format!("since {other} isn't loaded")),
        };
        // A key that's taken does something: nothing saves kept events
        // yet, so only saying they aren't saved is taken.
        match text("saved") {
            None | Some("no") => {}
            Some("yes") => {
                return Err(
                    "saved yes isn't taken yet: nothing saves kept events, so give saved: no or leave it out"
                        .to_owned(),
                );
            }
            Some(other) => return Err(format!("saved {other} isn't yes or no")),
        }
        Ok(Self {
            events,
            kind,
            add,
            by,
            when,
            record,
            about,
            field,
            nature,
            unit,
            description,
            limit,
            until,
            on,
            keep,
            since_loaded,
            quiet,
        })
    }

    /// As its declaration holds it.
    pub fn value(&self) -> Value {
        let text = |value: &str| Value::Scalar(value.to_owned());
        let event = match self.events.as_slice() {
            [one] => text(one),
            many => Value::List(many.iter().map(|e| text(e)).collect()),
        };
        let mut fields = vec![
            ("event".to_owned(), event),
            (
                "kind".to_owned(),
                text(match self.kind {
                    Kind::Count => "count",
                    Kind::Last => "last",
                    Kind::Span => "span",
                }),
            ),
        ];
        if let Some(add) = &self.add {
            fields.push(("add".to_owned(), text(add)));
        }
        if let Some(by) = &self.by {
            fields.push(("by".to_owned(), text(by)));
        }
        if let Some((field, values)) = &self.when {
            fields.push((
                "when".to_owned(),
                Value::Map(vec![(
                    field.clone(),
                    Value::List(values.iter().map(|v| text(v)).collect()),
                )]),
            ));
        }
        if let Some(until) = &self.until {
            fields.push(("until".to_owned(), text(until)));
            fields.push((
                "on".to_owned(),
                Value::List(self.on.iter().map(|v| text(v)).collect()),
            ));
        }
        fields.push(("record".to_owned(), text(&self.record)));
        if let Some(about) = &self.about {
            fields.push(("about".to_owned(), text(about)));
        }
        fields.push(("field".to_owned(), text(&self.field)));
        fields.push((
            "value".to_owned(),
            text(match self.nature {
                Nature::Fact => "fact",
                Nature::Measurement => "measurement",
            }),
        ));
        if let Some(unit) = &self.unit {
            fields.push(("unit".to_owned(), text(unit)));
        }
        fields.push(("description".to_owned(), text(&self.description)));
        if let Some(limit) = &self.limit {
            let mut parts = match &limit.bound {
                Bound::Over(over) => vec![("over".to_owned(), text(over))],
                Bound::Share { share, of } => vec![
                    (
                        "share".to_owned(),
                        text(&format!("{}/{}", share.0, share.1)),
                    ),
                    ("of".to_owned(), text(of)),
                ],
            };
            parts.push(("fact".to_owned(), text(&limit.fact)));
            parts.push(("description".to_owned(), text(&limit.description)));
            if limit.while_holds {
                parts.push(("shown".to_owned(), text("while")));
            }
            fields.push(("limit".to_owned(), Value::Map(parts)));
        }
        if let Some((count, record)) = &self.keep {
            fields.push(("keep".to_owned(), text(&count.to_string())));
            fields.push(("as".to_owned(), text(record)));
        }
        if let Some(quiet) = &self.quiet {
            fields.push(("quiet".to_owned(), text(quiet)));
        }
        if self.since_loaded {
            fields.push(("since".to_owned(), text("loaded")));
        }
        Value::Map(fields)
    }
}

/// Every entry of `value`, a declaration's `reading` list, or what's wrong
/// with one, by its place; and no record field fed twice.
pub fn readings(value: &Value) -> Result<Vec<Reading>, String> {
    let Value::List(items) = value else {
        return Err("reading is a list of entries".to_owned());
    };
    let mut out: Vec<Reading> = Vec::new();
    for (place, item) in items.iter().enumerate() {
        let reading = Reading::read(item).map_err(|why| format!("reading {place}: {why}"))?;
        let fed = |r: &Reading| {
            let mut fields = vec![(r.record.clone(), r.field.clone())];
            if let Some(limit) = &r.limit {
                fields.push((r.record.clone(), limit.fact.clone()));
            }
            fields
        };
        for (record, field) in fed(&reading) {
            if out
                .iter()
                .flat_map(fed)
                .any(|known| known == (record.clone(), field.clone()))
            {
                return Err(format!("reading {place}: {record}'s {field} is fed twice"));
            }
        }
        if reading.limit.as_ref().is_some_and(|l| l.while_holds)
            && out.iter().any(|r| {
                r.record == reading.record && r.limit.as_ref().is_some_and(|l| l.while_holds)
            })
        {
            return Err(format!(
                "reading {place}: {} says shown: while twice; once a record",
                reading.record
            ));
        }
        let first = !out.iter().any(|r| r.record == reading.record);
        match (first, &reading.about) {
            (true, None) => {
                return Err(format!(
                    "reading {place}: the first entry of {} says what it is, about",
                    reading.record
                ));
            }
            (false, Some(_)) => {
                return Err(format!(
                    "reading {place}: {} says what it is once, on its first entry",
                    reading.record
                ));
            }
            _ => {}
        }
        out.push(reading);
    }
    Ok(out)
}
